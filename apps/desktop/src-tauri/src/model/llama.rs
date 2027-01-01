//! The on-device model: a supervised `llama-server` child process.
//!
//! The server binary ships inside Memoprism.app; the model file is downloaded on
//! first run (see [`super::download`]).
//!
//! Transport: the server listens only on a Unix domain socket inside a 0700
//! directory, never on a TCP port, so no other user or process can bind its
//! address first and impersonate it. Requests carry a bearer key generated
//! fresh for every launch. The key reaches the child through the
//! `LLAMA_API_KEY` environment variable, so it never appears in its arguments
//! (visible to every user via `ps`); the child's environment is otherwise
//! cleared so stray `LLAMA_ARG_*` variables cannot reconfigure it.
//!
//! Logging: llama.cpp's own logger is disabled (`--log-disable`). Even at
//! warning level it echoes fragments of malformed requests, which may contain
//! prompts. What still reaches stdout/stderr (crash and assertion output) and
//! the supervisor's lifecycle lines go to a size-capped, 0600 file under the
//! app's `logs` directory. `/slots`, which would expose the last prompt, is off.

use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        ffi::OsStringExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, RwLock,
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{
    download::{self, DownloadError, DownloadEvent, DownloadPolicy, DownloadSpec},
    manifest::ModelManifest,
    unix_http, Completion, CompletionRequest, Locality, ModelAccess, ModelProvider, ModelStatus,
    StatusCell,
};
use crate::error::{AppError, AppResult};

const HEALTH_TIMEOUT: Duration = Duration::from_secs(180);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
/// Restarts after a crash before the supervisor gives up and reports an error.
const MAX_RESTARTS: u32 = 4;
/// A server that stayed up this long has its restart budget reset.
const STABLE_RUN: Duration = Duration::from_secs(120);
const LOG_CAP_BYTES: u64 = 1024 * 1024;
/// Longer lines are cut so one runaway line cannot fill the log.
const LOG_LINE_BYTES: usize = 4 * 1024;
/// `sun_path` holds 104 bytes including the terminating NUL.
const MAX_SOCKET_PATH_BYTES: usize = 103;
/// What the server may keep of earlier prompts besides the running one, so
/// that Ask's instructions and the user's facts are not read again for every
/// question. The server's own default is 8 GB, all the memory a small Mac has;
/// this holds a few long prompts, at about 150 KB for every token.
const PROMPT_CACHE_MIB: u32 = 1_024;
const SOCKET_NAME: &str = "llama.sock";
const JSON_TEMPERATURE: f64 = 0.2;
const CHAT_TEMPERATURE: f64 = 0.7;

/// Where the model, its logs and the server binary live.
#[derive(Debug, Clone)]
pub struct ModelPaths {
    pub models_dir: PathBuf,
    pub logs_dir: PathBuf,
    /// `None` when this build does not contain the bundled server.
    pub server_binary: Option<PathBuf>,
}

/// Static and live facts about the local model for the Settings screen.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub name: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub license: String,
    pub directory: String,
    pub partial_bytes: u64,
    pub installed: bool,
    pub runtime_available: bool,
    pub status: ModelStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Ready,
    Loading,
    Unavailable,
}

/// `GET /health` answers 200 once the model is loaded and 503 while loading.
pub fn parse_health(status: u16) -> Health {
    match status {
        200 => Health::Ready,
        503 => Health::Loading,
        _ => Health::Unavailable,
    }
}

/// Command-line arguments for one launch. The API key is deliberately not
/// among them; it is passed in the environment. `socket` must end in `.sock`,
/// which makes llama-server listen on a Unix socket instead of TCP.
pub fn server_arguments(model: &Path, socket: &Path, context_window: u32) -> Vec<String> {
    [
        "-m",
        &model.to_string_lossy(),
        "--host",
        &socket.to_string_lossy(),
        "-c",
        &context_window.to_string(),
        "-ngl",
        "all",
        "-np",
        "1",
        "--cache-ram",
        &PROMPT_CACHE_MIB.to_string(),
        "--no-webui",
        "--no-slots",
        "--offline",
        "--log-disable",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// 32 random bytes, hex encoded.
pub fn generate_api_key() -> AppResult<String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| AppError::ModelUnavailable(format!("No secure randomness: {error}")))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Creates `dir` (0700) or accepts an existing one only when it is a real
/// directory owned by this user with mode 0700.
fn private_owned_dir(dir: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = fs::symlink_metadata(dir)?;
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o777 != 0o700 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not a private directory", dir.display()),
        ));
    }
    Ok(())
}

/// The socket goes in the 0700 models directory, or, when that path is too
/// long for `sun_path`, in a 0700 `memoprism-<uid>` directory under `fallback_root`.
pub fn socket_path(models_dir: &Path, fallback_root: &Path) -> io::Result<PathBuf> {
    let preferred = models_dir.join(SOCKET_NAME);
    if preferred.as_os_str().len() <= MAX_SOCKET_PATH_BYTES {
        download::ensure_private_dir(models_dir)?;
        return Ok(preferred);
    }
    // SAFETY: getuid has no preconditions and cannot fail.
    let dir = fallback_root.join(format!("memoprism-{}", unsafe { libc::getuid() }));
    let fallback = dir.join(SOCKET_NAME);
    if fallback.as_os_str().len() > MAX_SOCKET_PATH_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no socket path fits the 104-byte limit",
        ));
    }
    private_owned_dir(&dir)?;
    Ok(fallback)
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The OpenAI-compatible body for `POST /v1/chat/completions`. With `stream`
/// the server sends the answer in pieces, read by [`AnswerPieces`].
pub fn chat_request_body(model_id: &str, req: &CompletionRequest, stream: bool) -> Value {
    let mut messages = vec![json!({"role":"system","content":req.system})];
    messages.extend(
        req.messages
            .iter()
            .map(|message| json!({"role":message.role,"content":message.content})),
    );
    let mut body = json!({
        "model": model_id,
        "messages": messages,
        "max_tokens": req.max_tokens,
        "temperature": if req.json_schema.is_some() { JSON_TEMPERATURE } else { CHAT_TEMPERATURE },
        "stream": stream,
    });
    if stream {
        body["stream_options"] = json!({"include_usage": true});
    }
    if let Some(schema) = &req.json_schema {
        body["response_format"] = json!({
            "type": "json_schema",
            "json_schema": {"name": "memoprism", "strict": true, "schema": schema}
        });
    }
    body
}

pub fn parse_chat_response(value: &Value, model_id: &str) -> AppResult<Completion> {
    let text = value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::Model("the response contained no message".into()))?;
    let usage = |key: &str| {
        value
            .pointer(&format!("/usage/{key}"))
            .and_then(Value::as_u64)
            .and_then(|tokens| u32::try_from(tokens).ok())
    };
    Ok(Completion {
        text: text.to_string(),
        input_tokens: usage("prompt_tokens"),
        output_tokens: usage("completion_tokens"),
        model: model_id.to_string(),
    })
}

/// Reads an answer sent in pieces: server-sent events, one `data:` line of
/// JSON per piece, then the token counts and `data: [DONE]`. A server that
/// answers in one JSON body instead leaves this empty.
#[derive(Default)]
struct AnswerPieces {
    /// The start of a line whose end has not arrived.
    line: Vec<u8>,
    text: String,
    usage: Value,
    error: Option<Value>,
    done: bool,
    any: bool,
}

impl AnswerPieces {
    /// Takes the next bytes and returns the text they complete.
    fn push(&mut self, bytes: &[u8]) -> String {
        let mut added = String::new();
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                let line = std::mem::take(&mut self.line);
                added.push_str(&self.event(&line));
            }
        }
        self.text.push_str(&added);
        added
    }

    fn event(&mut self, line: &[u8]) -> String {
        let Some(data) = line.strip_prefix(b"data:") else {
            return String::new();
        };
        self.any = true;
        let data = data.trim_ascii();
        if data == b"[DONE]" {
            self.done = true;
            return String::new();
        }
        let Ok(event) = serde_json::from_slice::<Value>(data) else {
            return String::new();
        };
        if event.get("error").is_some() {
            self.error = Some(event);
            return String::new();
        }
        // Only the last event carries the counts.
        if event["usage"].is_object() {
            self.usage = event["usage"].clone();
        }
        event
            .pointer("/choices/0/delta/content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The answer in the shape of one that was not sent in pieces.
    fn finish(self) -> AppResult<Value> {
        if let Some(error) = self.error {
            return Ok(error);
        }
        if !self.done {
            return Err(AppError::Model("the answer was cut off".into()));
        }
        Ok(json!({
            "choices": [{"message": {"role": "assistant", "content": self.text}}],
            "usage": self.usage,
        }))
    }
}

#[derive(Debug, Clone)]
struct Endpoint {
    socket: PathBuf,
    api_key: String,
}

/// Owns the child process; dropping it kills the server.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What was true of the model file when its SHA-256 last matched. Inode,
/// device and change time come from `fstat` on the hashed handle; any write,
/// replacement or metadata change (including restoring the mtime) alters the
/// change time, so the file is hashed again.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct VerifiedMarker {
    sha256: String,
    size: u64,
    dev: u64,
    ino: u64,
    ctime: i64,
    ctime_nsec: i64,
}

impl VerifiedMarker {
    fn of(sha256: &str, metadata: &fs::Metadata) -> Self {
        Self {
            sha256: sha256.into(),
            size: metadata.size(),
            dev: metadata.dev(),
            ino: metadata.ino(),
            ctime: metadata.ctime(),
            ctime_nsec: metadata.ctime_nsec(),
        }
    }
}

/// The PID file of a running server, enough to recognize that very process
/// later even if its PID has since been reused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct PidRecord {
    pid: i32,
    start_sec: u64,
    start_usec: u64,
    binary: PathBuf,
}

/// Start time and executable path of a live process.
#[cfg(target_os = "macos")]
fn process_identity(pid: i32) -> Option<(u64, u64, PathBuf)> {
    // SAFETY: proc_bsdinfo is plain data, so zeroed memory is a valid value.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a writable buffer of exactly `size` bytes.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    let mut buffer = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buffer` is writable for its full length.
    let length =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if length <= 0 {
        return None;
    }
    buffer.truncate(length as usize);
    Some((
        info.pbi_start_tvsec,
        info.pbi_start_tvusec,
        PathBuf::from(OsString::from_vec(buffer)),
    ))
}

#[cfg(not(target_os = "macos"))]
fn process_identity(_pid: i32) -> Option<(u64, u64, PathBuf)> {
    None
}

/// Sends SIGTERM only when `record` still describes the live process with
/// that PID (same start time) and that process runs `expected_binary`.
fn terminate_recorded(record: &PidRecord, expected_binary: &Path) -> bool {
    let expected = fs::canonicalize(expected_binary).unwrap_or_else(|_| expected_binary.into());
    let Some((start_sec, start_usec, binary)) = process_identity(record.pid) else {
        return false;
    };
    let matches = record.pid > 0
        && start_sec == record.start_sec
        && start_usec == record.start_usec
        && binary == record.binary
        && binary == expected;
    // SAFETY: kill has no memory-safety preconditions.
    matches && unsafe { libc::kill(record.pid, libc::SIGTERM) } == 0
}

/// Appends to a log file and rotates it to `<name>.1` once it reaches the cap,
/// so the logs never hold more than twice the cap.
struct CappedLog {
    path: PathBuf,
    file: Option<File>,
    written: u64,
}

impl CappedLog {
    fn open(path: PathBuf) -> Self {
        let written = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        Self {
            path,
            file: None,
            written,
        }
    }

    fn write_line(&mut self, line: &str) {
        let mut end = line.len().min(LOG_LINE_BYTES);
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        let line = &line[..end];
        if self.written + line.len() as u64 + 1 > LOG_CAP_BYTES {
            self.file = None;
            let _ = fs::rename(&self.path, self.path.with_extension("log.1"));
            self.written = 0;
        }
        if self.file.is_none() {
            self.file = OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&self.path)
                .ok();
            // `mode` only applies when the file is created.
            if let Some(file) = &self.file {
                let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
            }
        }
        if let Some(file) = self.file.as_mut() {
            if writeln!(file, "{line}").is_ok() {
                self.written += line.len() as u64 + 1;
            }
        }
    }
}

fn pump_log(source: impl Read + Send + 'static, log: Arc<Mutex<CappedLog>>) {
    std::thread::spawn(move || {
        for line in BufReader::new(source).lines() {
            let Ok(line) = line else { break };
            if let Ok(mut log) = log.lock() {
                log.write_line(&line);
            }
        }
    });
}

struct Inner {
    manifest: &'static ModelManifest,
    paths: ModelPaths,
    status: StatusCell,
    endpoint: RwLock<Option<Endpoint>>,
    child: Mutex<Option<ChildGuard>>,
    runtime_lock: Mutex<Option<File>>,
    /// Bumped to stop the current supervisor loop.
    generation: AtomicU64,
    cancel_download: AtomicBool,
    downloading: AtomicBool,
}

impl Inner {
    fn model_path(&self) -> PathBuf {
        self.paths.models_dir.join(self.manifest.file_name)
    }

    fn marker_path(&self) -> PathBuf {
        self.paths
            .models_dir
            .join(format!("{}.verified", self.manifest.file_name))
    }

    fn pid_path(&self) -> PathBuf {
        self.paths.models_dir.join("llama-server.pid")
    }

    fn log(&self) -> CappedLog {
        CappedLog::open(self.paths.logs_dir.join("llama-server.log"))
    }

    /// True when the model file is the very file whose SHA-256 last matched.
    fn is_verified(&self) -> bool {
        let Ok(metadata) =
            download::open_nofollow(&self.model_path()).and_then(|file| file.metadata())
        else {
            return false;
        };
        metadata.is_file()
            && metadata.size() == self.manifest.size_bytes
            && fs::read(self.marker_path())
                .ok()
                .and_then(|raw| serde_json::from_slice::<VerifiedMarker>(&raw).ok())
                .is_some_and(|marker| marker == VerifiedMarker::of(self.manifest.sha256, &metadata))
    }

    fn record_verified(&self, metadata: &fs::Metadata) -> io::Result<()> {
        let raw = serde_json::to_vec(&VerifiedMarker::of(self.manifest.sha256, metadata))
            .map_err(io::Error::other)?;
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(self.marker_path())?;
        file.write_all(&raw)
    }

    /// Verifies a model file that has no valid marker (copied in by hand, or
    /// changed on disk). A file that fails is left alone but not loaded.
    fn verify_existing(&self) -> bool {
        if self.is_verified() {
            return true;
        }
        let Ok(mut file) = download::open_nofollow(&self.model_path()) else {
            return false;
        };
        if !file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.size() == self.manifest.size_bytes)
        {
            return false;
        }
        self.status.set(ModelStatus::Verifying);
        let matches = download::sha256_open(&mut file, &AtomicBool::new(false))
            .is_ok_and(|digest| digest.eq_ignore_ascii_case(self.manifest.sha256));
        matches
            && file
                .metadata()
                .and_then(|metadata| self.record_verified(&metadata))
                .is_ok()
    }

    /// Stops the current server and supervisor; returns the new generation.
    fn stop_server(&self) -> u64 {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut endpoint) = self.endpoint.write() {
            *endpoint = None;
        }
        if let Ok(mut child) = self.child.lock() {
            if let Some(owned) = child.take() {
                drop(owned);
                let _ = fs::remove_file(self.pid_path());
                if let Ok(socket) = self.socket_path() {
                    let _ = remove_if_present(&socket);
                }
            }
        }
        generation
    }

    fn stopped(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) != generation
    }

    fn socket_path(&self) -> io::Result<PathBuf> {
        socket_path(&self.paths.models_dir, &std::env::temp_dir())
    }

    fn claim_runtime(&self) -> AppResult<()> {
        let mut held = self
            .runtime_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if held.is_some() {
            return Ok(());
        }
        download::ensure_private_dir(&self.paths.models_dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.paths.models_dir.join("llama-server.lock"))?;
        // The lock is released even if Memoprism is abruptly stopped. Only its
        // holder may recover a previous runtime or bind the model socket.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(AppError::ModelUnavailable(
                "Another Memoprism instance is using the local model.".into(),
            ));
        }
        *held = Some(lock);
        Ok(())
    }

    /// A server left behind by a crashed Memoprism would keep gigabytes of memory;
    /// stop it, but only if the recorded process is still that exact server.
    fn kill_stale_server(&self, binary: &Path) -> AppResult<()> {
        let record = fs::read(self.pid_path())
            .ok()
            .and_then(|raw| serde_json::from_slice::<PidRecord>(&raw).ok());
        if let Some(record) = record {
            if terminate_recorded(&record, binary) {
                let deadline = Instant::now() + Duration::from_secs(3);
                while process_identity(record.pid).is_some_and(|(sec, usec, path)| {
                    sec == record.start_sec && usec == record.start_usec && path == record.binary
                }) {
                    if Instant::now() >= deadline {
                        return Err(AppError::ModelUnavailable(
                            "A previous model runtime has not exited yet. Retry in Settings."
                                .into(),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                self.log()
                    .write_line("stopped a llama-server left by an earlier run");
            }
        }
        let _ = fs::remove_file(self.pid_path());
        Ok(())
    }

    fn spawn_server(&self, binary: &Path) -> AppResult<(ChildGuard, Endpoint)> {
        download::ensure_private_dir(&self.paths.logs_dir)?;
        let socket = self.socket_path()?;
        remove_if_present(&socket)?;
        let api_key = generate_api_key()?;
        let mut command = Command::new(binary);
        command
            .args(server_arguments(
                &self.model_path(),
                &socket,
                self.manifest.context_window,
            ))
            .env_clear()
            .env("LLAMA_API_KEY", &api_key)
            .current_dir(&self.paths.models_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for variable in ["HOME", "TMPDIR"] {
            if let Some(value) = std::env::var_os(variable) {
                command.env(variable, value);
            }
        }
        let mut child = command.spawn()?;
        let log = Arc::new(Mutex::new(self.log()));
        if let Ok(mut log) = log.lock() {
            log.write_line(&format!("llama-server started (pid {})", child.id()));
        }
        if let Some(stdout) = child.stdout.take() {
            pump_log(stdout, log.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            pump_log(stderr, log);
        }
        let pid = child.id() as i32;
        if let Some((start_sec, start_usec, binary)) = process_identity(pid) {
            let record = PidRecord {
                pid,
                start_sec,
                start_usec,
                binary,
            };
            if let Ok(raw) = serde_json::to_vec(&record) {
                let _ = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(self.pid_path())
                    .and_then(|mut file| file.write_all(&raw));
            }
        }
        Ok((ChildGuard(child), Endpoint { socket, api_key }))
    }

    fn health(&self, socket: &Path) -> Health {
        match unix_http::request(socket, "GET", "/health", None, None, Duration::from_secs(2)) {
            Ok(response) => parse_health(response.status),
            Err(_) => Health::Unavailable,
        }
    }

    /// The child's exit status once it has exited.
    fn exit_status(&self) -> Option<ExitStatus> {
        self.child
            .lock()
            .ok()?
            .as_mut()
            .and_then(|guard| guard.0.try_wait().ok().flatten())
    }

    fn child_exited(&self) -> bool {
        self.child
            .lock()
            .ok()
            .and_then(|mut child| {
                child
                    .as_mut()
                    .map(|guard| !matches!(guard.0.try_wait(), Ok(None)))
            })
            .unwrap_or(true)
    }

    /// Launches the server and waits until it reports healthy.
    fn launch(&self, binary: &Path, generation: u64) -> AppResult<Endpoint> {
        let endpoint = {
            let mut child = self.child.lock().unwrap_or_else(|error| error.into_inner());
            if self.stopped(generation) {
                return Err(AppError::ModelUnavailable("stopped".into()));
            }
            let (guard, endpoint) = self.spawn_server(binary)?;
            *child = Some(guard);
            endpoint
        };
        let deadline = Instant::now() + HEALTH_TIMEOUT;
        loop {
            if self.stopped(generation) {
                return Err(AppError::ModelUnavailable("stopped".into()));
            }
            match self.health(&endpoint.socket) {
                // Only our own, still-running child may be declared ready.
                Health::Ready if !self.child_exited() => return Ok(endpoint),
                _ if self.child_exited() => {
                    return Err(AppError::ModelUnavailable(
                        "The model runtime exited while loading.".into(),
                    ));
                }
                _ if Instant::now() >= deadline => {
                    return Err(AppError::ModelUnavailable(
                        "The model runtime did not become ready in time.".into(),
                    ));
                }
                _ => std::thread::sleep(Duration::from_millis(250)),
            }
        }
    }

    /// Runs, watches and restarts the server until it is stopped or has
    /// crashed too often.
    fn supervise(self: Arc<Self>, generation: u64) {
        let Some(binary) = self.paths.server_binary.clone() else {
            self.status.set(ModelStatus::Error(
                "This build of Memoprism does not include the model runtime.".into(),
            ));
            return;
        };
        if let Err(error) = self.claim_runtime() {
            self.status.set(ModelStatus::Error(error.to_string()));
            return;
        }
        {
            let _child = self.child.lock().unwrap_or_else(|error| error.into_inner());
            if self.stopped(generation) {
                return;
            }
            if let Err(error) = self.kill_stale_server(&binary) {
                self.status.set(ModelStatus::Error(error.to_string()));
                return;
            }
        }
        let mut failures = 0;
        loop {
            if self.stopped(generation) {
                return;
            }
            self.status.set(ModelStatus::Starting);
            let launched = Instant::now();
            match self.launch(&binary, generation) {
                Ok(endpoint) => {
                    if let Ok(mut slot) = self.endpoint.write() {
                        *slot = Some(endpoint);
                    }
                    if self.stopped(generation) {
                        return;
                    }
                    self.status.set(ModelStatus::Ready);
                    while !self.stopped(generation) && !self.child_exited() {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    if self.stopped(generation) {
                        return;
                    }
                    if let Ok(mut slot) = self.endpoint.write() {
                        *slot = None;
                    }
                    let status = self
                        .exit_status()
                        .map_or_else(|| "unknown status".into(), |status| status.to_string());
                    self.log()
                        .write_line(&format!("llama-server exited unexpectedly: {status}"));
                    eprintln!("the local model runtime exited unexpectedly: {status}");
                    if launched.elapsed() >= STABLE_RUN {
                        failures = 0;
                    }
                }
                Err(error) => {
                    if self.stopped(generation) {
                        return;
                    }
                    self.log()
                        .write_line(&format!("llama-server failed to start: {error}"));
                    eprintln!("the local model runtime failed to start: {error}");
                }
            }
            if let Ok(mut child) = self.child.lock() {
                child.take();
            }
            failures += 1;
            if failures > MAX_RESTARTS {
                self.status.set(ModelStatus::Error(
                    "The local model stopped repeatedly. Use Retry in Settings; the log is in Memoprism's logs folder."
                        .into(),
                ));
                return;
            }
            self.status.set(ModelStatus::Starting);
            let deadline = Instant::now() + restart_delay(failures);
            while Instant::now() < deadline {
                if self.stopped(generation) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.stop_server();
    }
}

/// Exponential backoff: 1s, 2s, 4s, 8s… capped at 30s.
pub fn restart_delay(failures: u32) -> Duration {
    Duration::from_secs((1_u64 << failures.saturating_sub(1).min(5)).min(30))
}

/// The local model, served by the bundled llama-server.
pub struct LlamaServerModel {
    inner: Arc<Inner>,
}

impl LlamaServerModel {
    pub fn new(manifest: &'static ModelManifest, paths: ModelPaths) -> Self {
        Self {
            inner: Arc::new(Inner {
                manifest,
                paths,
                status: StatusCell::default(),
                endpoint: RwLock::new(None),
                child: Mutex::new(None),
                runtime_lock: Mutex::new(None),
                generation: AtomicU64::new(0),
                cancel_download: AtomicBool::new(false),
                downloading: AtomicBool::new(false),
            }),
        }
    }

    pub fn set_status_listener(&self, listener: impl Fn(&ModelStatus) + Send + Sync + 'static) {
        self.inner.status.set_listener(listener);
    }

    fn start_supervisor(&self) {
        let generation = self.inner.stop_server();
        let inner = self.inner.clone();
        std::thread::spawn(move || inner.supervise(generation));
    }

    /// At launch: start the server when a verified model is on disk,
    /// otherwise report that the model still needs downloading.
    pub fn start_if_installed(&self) {
        let inner = self.inner.clone();
        let model = Self {
            inner: inner.clone(),
        };
        std::thread::spawn(move || {
            if inner.model_path().exists() {
                if let Err(error) = inner.claim_runtime() {
                    inner.status.set(ModelStatus::Error(error.to_string()));
                    return;
                }
            }
            if inner.verify_existing() {
                model.start_supervisor();
            } else {
                inner.status.set(ModelStatus::NotInstalled);
            }
        });
    }

    /// At launch: the model is part of Memoprism, so start it when it is on
    /// disk and otherwise start (or resume) the download without waiting for
    /// the user. A build without the bundled runtime only reports the status,
    /// so development builds never fetch 2.5 GB they cannot run.
    pub fn ensure_installed(&self) {
        if !self.runtime_available() {
            self.start_if_installed();
            return;
        }
        if let Err(error) = self.download() {
            self.inner.status.set(ModelStatus::Error(error.to_string()));
        }
    }

    fn runtime_available(&self) -> bool {
        self.inner
            .paths
            .server_binary
            .as_deref()
            .is_some_and(Path::exists)
    }

    /// Starts or resumes the download. When the model is already installed
    /// this restarts the server instead, which is what "Retry" means after a
    /// runtime error.
    pub fn download(&self) -> AppResult<()> {
        self.inner.claim_runtime()?;
        if self.inner.is_verified() {
            self.start_supervisor();
            return Ok(());
        }
        if self.inner.downloading.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        self.inner.cancel_download.store(false, Ordering::SeqCst);
        let inner = self.inner.clone();
        let model = Self {
            inner: inner.clone(),
        };
        std::thread::spawn(move || {
            // A model file copied in by hand only needs verifying.
            if inner.verify_existing() {
                inner.downloading.store(false, Ordering::SeqCst);
                model.start_supervisor();
                return;
            }
            let spec = DownloadSpec::from(inner.manifest);
            let policy = DownloadPolicy::for_manifest(inner.manifest);
            let total = inner.manifest.size_bytes;
            let resumed = download::partial_bytes(&inner.paths.models_dir, &spec.file_name);
            inner.status.set(ModelStatus::Downloading {
                progress: resumed as f64 / total as f64,
                bytes: resumed,
                total,
            });
            let result = download::download(
                &spec,
                &inner.paths.models_dir,
                &policy,
                &inner.cancel_download,
                &mut |event| match event {
                    DownloadEvent::Progress { bytes, total } => {
                        inner.status.set(ModelStatus::Downloading {
                            progress: (bytes as f64 / total.max(1) as f64 * 1000.0).floor()
                                / 1000.0,
                            bytes,
                            total,
                        })
                    }
                    DownloadEvent::Verifying => inner.status.set(ModelStatus::Verifying),
                },
            );
            let outcome = result.and_then(|verified| {
                inner
                    .record_verified(&verified.metadata)
                    .map_err(DownloadError::from)
            });
            inner.downloading.store(false, Ordering::SeqCst);
            match outcome {
                Ok(()) => model.start_supervisor(),
                Err(DownloadError::Cancelled) => inner.status.set(ModelStatus::NotInstalled),
                Err(error) => {
                    eprintln!("model download failed: {error}");
                    inner.status.set(ModelStatus::Error(error.to_string()));
                }
            }
        });
        Ok(())
    }

    /// Stops an active download (on shutdown); the partial file is kept so the
    /// next launch resumes it.
    pub fn cancel_download(&self) {
        self.inner.cancel_download.store(true, Ordering::SeqCst);
    }

    /// Stops the server; called when the app exits. Lets go of the runtime too:
    /// after an update the new version starts before this process is gone.
    pub fn shutdown(&self) {
        self.cancel_download();
        self.inner.stop_server();
        *self
            .inner
            .runtime_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
    }

    pub fn info(&self) -> ModelInfo {
        let manifest = self.inner.manifest;
        ModelInfo {
            name: manifest.name.into(),
            file_name: manifest.file_name.into(),
            size_bytes: manifest.size_bytes,
            license: manifest.license.into(),
            directory: self.inner.paths.models_dir.to_string_lossy().into_owned(),
            partial_bytes: download::partial_bytes(
                &self.inner.paths.models_dir,
                manifest.file_name,
            ),
            installed: self.inner.is_verified(),
            runtime_available: self.runtime_available(),
            status: self.inner.status.get(),
        }
    }
}

impl ModelProvider for LlamaServerModel {
    fn id(&self) -> &str {
        self.inner.manifest.id
    }

    fn status(&self) -> ModelStatus {
        self.inner.status.get()
    }

    fn locality(&self) -> Locality {
        Locality::OnDevice
    }

    fn context_window(&self) -> u32 {
        self.inner.manifest.context_window
    }

    fn complete(&self, req: CompletionRequest, access: ModelAccess) -> AppResult<Completion> {
        let endpoint = self
            .inner
            .endpoint
            .read()
            .ok()
            .and_then(|endpoint| endpoint.clone())
            .ok_or_else(|| AppError::ModelUnavailable("The local model isn't ready yet.".into()))?;
        let on_text = access.on_text();
        let body = serde_json::to_vec(&chat_request_body(self.id(), &req, on_text.is_some()))?;
        let mut pieces = AnswerPieces::default();
        let response = unix_http::request_cancellable(
            &endpoint.socket,
            "POST",
            "/v1/chat/completions",
            Some(&endpoint.api_key),
            Some(&body),
            REQUEST_TIMEOUT,
            access.cancel_token(),
            &mut |bytes| {
                let Some(on_text) = on_text else { return };
                let added = pieces.push(bytes);
                if !added.is_empty() {
                    on_text(&added);
                }
            },
        )
        .map_err(|error| {
            AppError::ModelUnavailable(format!(
                "The local model did not answer ({error}). Try again in a moment."
            ))
        })?;
        let value: Value = if pieces.any {
            pieces.finish()?
        } else {
            serde_json::from_slice(&response.body).map_err(|_| {
                AppError::Model(format!("HTTP {} with a non-JSON body", response.status))
            })?
        };
        if response.status != 200 || value.get("error").is_some() {
            // The server's message can quote the request, so only its error
            // type is passed on.
            let kind = value
                .pointer("/error/type")
                .and_then(Value::as_str)
                .filter(|kind| kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or("unknown_error");
            return Err(AppError::Model(format!("HTTP {}: {kind}", response.status)));
        }
        parse_chat_response(&value, self.id())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ChatMessage;
    use std::os::unix::fs::PermissionsExt;

    fn request(schema: Option<Value>) -> CompletionRequest {
        CompletionRequest {
            system: "system text".into(),
            messages: vec![ChatMessage {
                role: "user".into(),
                content: "question".into(),
            }],
            max_tokens: 64,
            json_schema: schema,
        }
    }

    #[test]
    fn server_arguments_use_a_unix_socket_and_never_carry_the_key() {
        let key = generate_api_key().unwrap();
        let args = server_arguments(
            Path::new("/models/m.gguf"),
            Path::new("/models/llama.sock"),
            8192,
        );
        let joined = args.join(" ");
        assert!(joined.contains("-m /models/m.gguf"));
        assert!(joined.contains("--host /models/llama.sock"));
        assert!(!args.iter().any(|arg| arg == "--port"));
        assert!(!joined.contains("127.0.0.1"));
        assert!(joined.contains("-c 8192"));
        assert!(joined.contains("-ngl all"));
        assert!(joined.contains("-np 1"));
        assert!(joined.contains("--cache-ram 1024"));
        for flag in ["--no-webui", "--no-slots", "--offline", "--log-disable"] {
            assert!(args.contains(&flag.to_string()), "{flag}");
        }
        assert!(!args.iter().any(|arg| arg.contains("api-key")));
        assert!(!joined.contains(&key));
        assert!(!args.iter().any(|arg| arg == "-v" || arg == "--verbose"));
    }

    #[test]
    fn socket_paths_fit_sun_path_and_fall_back_to_a_private_directory() {
        let root = tempfile::tempdir().unwrap();
        let models = root.path().join("models");
        let socket = socket_path(&models, root.path()).unwrap();
        assert_eq!(socket, models.join("llama.sock"));
        assert_eq!(
            fs::metadata(&models).unwrap().permissions().mode() & 0o777,
            0o700
        );

        let long = root.path().join("x".repeat(120)).join("models");
        let fallback_root = tempfile::tempdir().unwrap();
        let socket = socket_path(&long, fallback_root.path()).unwrap();
        assert!(socket.as_os_str().len() <= MAX_SOCKET_PATH_BYTES);
        let dir = socket.parent().unwrap();
        assert!(dir
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("memoprism-"));
        assert_eq!(
            fs::metadata(dir).unwrap().permissions().mode() & 0o777,
            0o700
        );

        // A pre-existing directory someone else could open is refused.
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(socket_path(&long, fallback_root.path()).is_err());
        // So is a symlink planted in its place.
        fs::remove_dir(dir).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), dir).unwrap();
        assert!(socket_path(&long, fallback_root.path()).is_err());
    }

    fn manifest_for(bytes: &[u8]) -> &'static ModelManifest {
        let sha = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(bytes));
        Box::leak(Box::new(ModelManifest {
            file_name: "model.gguf",
            size_bytes: bytes.len() as u64,
            sha256: Box::leak(sha.into_boxed_str()),
            ..super::super::manifest::default_manifest().clone()
        }))
    }

    #[test]
    fn the_verified_marker_survives_nothing_but_the_hashed_file() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = b"model weights".to_vec();
        let model = LlamaServerModel::new(manifest_for(&bytes), paths(dir.path(), None));
        let models = dir.path().join("models");
        download::ensure_private_dir(&models).unwrap();
        let path = models.join("model.gguf");
        fs::write(&path, &bytes).unwrap();

        assert!(!model.inner.is_verified());
        assert!(model.inner.verify_existing());
        assert!(model.inner.is_verified());

        // Rewriting the same size and restoring the old mtime is detected.
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&path, b"model weighTS").unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert!(!model.inner.is_verified());
        assert!(!model.inner.verify_existing());

        // Replacing the file with a symlink to a matching copy is refused.
        let copy = dir.path().join("copy.gguf");
        fs::write(&copy, &bytes).unwrap();
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&copy, &path).unwrap();
        assert!(!model.inner.verify_existing());
        assert!(!model.inner.is_verified());
    }

    #[test]
    fn only_the_recorded_process_is_terminated() {
        let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        let (start_sec, start_usec, binary) = process_identity(pid).unwrap();
        assert_eq!(binary, fs::canonicalize("/bin/sleep").unwrap());
        let record = PidRecord {
            pid,
            start_sec,
            start_usec,
            binary: binary.clone(),
        };

        // A reused PID (different start time) or another binary is left alone.
        let reused = PidRecord {
            start_usec: start_usec.wrapping_add(1),
            ..record.clone()
        };
        assert!(!terminate_recorded(&reused, &binary));
        assert!(!terminate_recorded(&record, Path::new("/bin/cat")));
        assert!(child.try_wait().unwrap().is_none());

        assert!(terminate_recorded(&record, &binary));
        let status = child.wait().unwrap();
        assert!(!status.success());
    }

    #[test]
    fn shutdown_leaves_the_runtime_to_the_next_memoprism() {
        let dir = tempfile::tempdir().unwrap();
        let new = || {
            LlamaServerModel::new(
                super::super::manifest::default_manifest(),
                paths(dir.path(), None),
            )
        };
        let (old, updated) = (new(), new());
        old.inner.claim_runtime().unwrap();
        assert!(updated.inner.claim_runtime().is_err());
        old.shutdown();
        updated.inner.claim_runtime().unwrap();
    }

    #[test]
    fn startup_preserves_stale_identity_until_recovery_and_locks_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fs::canonicalize("/bin/sleep").unwrap();
        let model = LlamaServerModel::new(
            super::super::manifest::default_manifest(),
            paths(dir.path(), Some(binary.clone())),
        );
        model.inner.claim_runtime().unwrap();
        let other = LlamaServerModel::new(
            super::super::manifest::default_manifest(),
            paths(dir.path(), Some(binary.clone())),
        );
        assert!(other.inner.claim_runtime().is_err());
        let mut child = Command::new(&binary).arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        let (start_sec, start_usec, recorded_binary) = process_identity(pid).unwrap();
        let record = PidRecord {
            pid,
            start_sec,
            start_usec,
            binary: recorded_binary,
        };
        fs::write(model.inner.pid_path(), serde_json::to_vec(&record).unwrap()).unwrap();
        model.inner.stop_server();
        assert!(model.inner.pid_path().exists());
        let reap = std::thread::spawn(move || child.wait().unwrap());
        model.inner.kill_stale_server(&binary).unwrap();
        assert!(!reap.join().unwrap().success());
        assert!(!model.inner.pid_path().exists());
    }

    #[test]
    fn api_keys_are_32_random_bytes_in_hex() {
        let first = generate_api_key().unwrap();
        let second = generate_api_key().unwrap();
        assert_eq!(first.len(), 64);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }

    #[test]
    fn health_distinguishes_loading_from_ready() {
        assert_eq!(parse_health(200), Health::Ready);
        assert_eq!(parse_health(503), Health::Loading);
        assert_eq!(parse_health(401), Health::Unavailable);
        assert_eq!(parse_health(500), Health::Unavailable);
    }

    #[test]
    fn restart_backoff_grows_exponentially_and_is_capped() {
        assert_eq!(restart_delay(1), Duration::from_secs(1));
        assert_eq!(restart_delay(2), Duration::from_secs(2));
        assert_eq!(restart_delay(4), Duration::from_secs(8));
        assert_eq!(restart_delay(20), Duration::from_secs(30));
    }

    #[test]
    fn json_tasks_map_to_a_strict_json_schema_response_format() {
        let schema = json!({"type":"object","properties":{"a":{"type":"string"}},"required":["a"]});
        let body = chat_request_body("m", &request(Some(schema.clone())), false);
        assert_eq!(
            body["response_format"],
            json!({"type":"json_schema","json_schema":{"name":"memoprism","strict":true,"schema":schema}})
        );
        assert_eq!(body["temperature"], json!(JSON_TEMPERATURE));
        assert_eq!(body["max_tokens"], json!(64));
        assert_eq!(body["stream"], json!(false));
        assert_eq!(
            body["messages"],
            json!([
                {"role":"system","content":"system text"},
                {"role":"user","content":"question"}
            ])
        );
    }

    #[test]
    fn chat_requests_have_no_response_format() {
        let body = chat_request_body("m", &request(None), false);
        assert!(body.get("response_format").is_none());
        assert_eq!(body["temperature"], json!(CHAT_TEMPERATURE));
    }

    #[test]
    fn a_followed_request_asks_for_pieces_and_their_token_counts() {
        let body = chat_request_body("m", &request(None), true);
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"]["include_usage"], true);
    }

    /// As the bundled llama-server (b13545) sends it, shortened.
    const PIECES: &str = concat!(
        r#"data: {"choices":[{"index":0,"delta":{"role":"assistant","content":null}}]}"#,
        "\n\n",
        r#"data: {"choices":[{"index":0,"delta":{"content":"In "}}]}"#,
        "\n\n",
        r#"data: {"choices":[{"index":0,"delta":{"content":"京都"}}]}"#,
        "\n\n",
        r#"data: {"choices":[{"finish_reason":"stop","index":0,"delta":{}}]}"#,
        "\n\n",
        r#"data: {"choices":[],"usage":{"completion_tokens":2,"prompt_tokens":7}}"#,
        "\n\n",
        "data: [DONE]\n\n",
    );

    #[test]
    fn pieces_make_the_answer_however_the_bytes_are_split() {
        for size in [1, 5, 64, PIECES.len()] {
            let mut pieces = AnswerPieces::default();
            let shown = PIECES
                .as_bytes()
                .chunks(size)
                .map(|bytes| pieces.push(bytes))
                .collect::<String>();
            assert_eq!(shown, "In 京都");
            let answer = parse_chat_response(&pieces.finish().unwrap(), "m").unwrap();
            assert_eq!(answer.text, "In 京都");
            assert_eq!(
                (answer.input_tokens, answer.output_tokens),
                (Some(7), Some(2))
            );
        }
        let mut cut_off = AnswerPieces::default();
        cut_off.push(PIECES.split("data: [DONE]").next().unwrap().as_bytes());
        assert!(cut_off.finish().is_err());
    }

    /// A model whose server answers every request with `response`.
    fn served(dir: &Path, response: String) -> LlamaServerModel {
        let socket = dir.join("s.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"}") {
                    let mut byte = [0; 4096];
                    let read = stream.read(&mut byte).unwrap();
                    request.extend_from_slice(&byte[..read]);
                }
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        let model =
            LlamaServerModel::new(super::super::manifest::default_manifest(), paths(dir, None));
        *model.inner.endpoint.write().unwrap() = Some(Endpoint {
            socket,
            api_key: "key".into(),
        });
        model
    }

    /// The answer and the pieces it came in.
    fn followed(model: &LlamaServerModel) -> (AppResult<Completion>, Vec<String>) {
        let shown = Arc::new(Mutex::new(Vec::new()));
        let sink = shown.clone();
        let access = ModelAccess::new().followed_by(Some(Arc::new(move |piece: &str| {
            sink.lock().unwrap().push(piece.to_string())
        })));
        let answer = model.complete(request(None), access);
        let shown = shown.lock().unwrap().clone();
        (answer, shown)
    }

    #[test]
    fn a_followed_answer_is_shown_in_pieces_and_returned_whole() {
        let dir = tempfile::tempdir().unwrap();
        let chunks = PIECES
            .split_inclusive("\n\n")
            .map(|event| format!("{:x}\r\n{event}\r\n", event.len()))
            .collect::<String>();
        let model = served(
            dir.path(),
            format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{chunks}0\r\n\r\n"),
        );
        let (answer, shown) = followed(&model);
        assert_eq!(answer.unwrap().text, "In 京都");
        assert_eq!(shown, ["In ", "京都"]);
    }

    #[test]
    fn a_server_that_answers_in_one_body_still_answers_a_followed_request() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"{"choices":[{"message":{"content":"Whole"}}]}"#;
        let head = |status: &str, body: &str| {
            format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        let (answer, shown) = followed(&served(dir.path(), head("200 OK", body)));
        assert_eq!(answer.unwrap().text, "Whole");
        assert!(shown.is_empty());

        let dir = tempfile::tempdir().unwrap();
        let refused =
            r#"{"error":{"message":"quotes the prompt","type":"exceed_context_size_error"}}"#;
        let (answer, shown) = followed(&served(dir.path(), head("400 Bad Request", refused)));
        let error = answer.unwrap_err().to_string();
        assert!(error.contains("exceed_context_size_error") && !error.contains("quotes"));
        assert!(shown.is_empty());
    }

    #[test]
    fn parses_text_and_token_usage() {
        let completion = parse_chat_response(
            &json!({
                "choices":[{"message":{"role":"assistant","content":"{\"a\":\"b\"}"}}],
                "usage":{"prompt_tokens":120,"completion_tokens":7,"total_tokens":127}
            }),
            "m",
        )
        .unwrap();
        assert_eq!(completion.text, "{\"a\":\"b\"}");
        assert_eq!(completion.input_tokens, Some(120));
        assert_eq!(completion.output_tokens, Some(7));
        assert_eq!(completion.model, "m");
        assert!(matches!(
            parse_chat_response(&json!({"choices":[]}), "m"),
            Err(AppError::Model(_))
        ));
    }

    #[test]
    fn capped_log_truncates_long_lines_and_tightens_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("llama-server.log");
        fs::write(&path, "").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let mut log = CappedLog::open(path.clone());
        log.write_line(&"é".repeat(5_000));
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.len() <= LOG_LINE_BYTES + 1);
        assert!(written.ends_with("é\n"));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn capped_log_rotates_instead_of_growing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("llama-server.log");
        let mut log = CappedLog::open(path.clone());
        let line = "x".repeat(1000);
        for _ in 0..2_500 {
            log.write_line(&line);
        }
        assert!(fs::metadata(&path).unwrap().len() <= LOG_CAP_BYTES);
        assert!(fs::metadata(path.with_extension("log.1")).unwrap().len() <= LOG_CAP_BYTES);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    fn paths(dir: &Path, binary: Option<PathBuf>) -> ModelPaths {
        ModelPaths {
            models_dir: dir.join("models"),
            logs_dir: dir.join("logs"),
            server_binary: binary,
        }
    }

    #[test]
    fn a_missing_model_is_reported_not_installed_and_refuses_completions() {
        let dir = tempfile::tempdir().unwrap();
        let model = LlamaServerModel::new(
            super::super::manifest::default_manifest(),
            paths(dir.path(), None),
        );
        let info = model.info();
        assert!(!info.installed);
        assert!(!info.runtime_available);
        assert_eq!(info.partial_bytes, 0);
        assert_eq!(model.status(), ModelStatus::NotInstalled);
        assert_eq!(model.locality(), Locality::OnDevice);
        assert!(matches!(
            model.complete(request(None), ModelAccess::new()),
            Err(AppError::ModelUnavailable(_))
        ));
    }

    /// Opt-in end-to-end check: `MEMOPRISM_TEST_MODEL_PATH=/path/to/model.gguf
    /// cargo test -- --ignored llama_server_answers_with_schema_constrained_json`.
    /// Needs `scripts/fetch-llama.sh` to have run.
    #[test]
    #[ignore = "starts the bundled llama-server against a locally downloaded model"]
    fn llama_server_answers_with_schema_constrained_json() {
        let Some(model_path) = std::env::var_os("MEMOPRISM_TEST_MODEL_PATH").map(PathBuf::from)
        else {
            eprintln!("MEMOPRISM_TEST_MODEL_PATH is not set; skipping");
            return;
        };
        let manifest = super::super::manifest::default_manifest();
        assert_eq!(
            model_path.file_name().unwrap().to_string_lossy(),
            manifest.file_name
        );
        let binary = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/llama/llama-server");
        assert!(binary.exists(), "run scripts/fetch-llama.sh first");
        let logs = tempfile::tempdir().unwrap();
        let model = LlamaServerModel::new(
            manifest,
            ModelPaths {
                models_dir: model_path.parent().unwrap().to_path_buf(),
                logs_dir: logs.path().to_path_buf(),
                server_binary: Some(binary),
            },
        );
        model.start_if_installed();
        let deadline = Instant::now() + Duration::from_secs(300);
        while model.status() != ModelStatus::Ready {
            assert!(
                !matches!(model.status(), ModelStatus::Error(_)),
                "model did not start: {:?}",
                model.status()
            );
            assert!(Instant::now() < deadline, "model did not become ready");
            std::thread::sleep(Duration::from_millis(250));
        }
        let endpoint = model.inner.endpoint.read().unwrap().clone().unwrap();
        assert!(endpoint.socket.to_string_lossy().ends_with(".sock"));
        let server_pid = fs::read(model.inner.pid_path())
            .ok()
            .and_then(|raw| serde_json::from_slice::<PidRecord>(&raw).ok())
            .expect("pid record")
            .pid;
        // Nothing listens on TCP.
        let lsof = Command::new("/usr/sbin/lsof")
            .args(["-a", "-p", &server_pid.to_string(), "-iTCP", "-sTCP:LISTEN"])
            .output()
            .unwrap();
        assert!(lsof.stdout.is_empty(), "llama-server listens on TCP");
        // Requests without the key are refused.
        let unauthorized = unix_http::request(
            &endpoint.socket,
            "POST",
            "/v1/chat/completions",
            None,
            Some(br#"{"messages":[{"role":"user","content":"hi"}]}"#),
            Duration::from_secs(30),
        )
        .unwrap();
        assert_eq!(unauthorized.status, 401);

        let sentinel = "zebra-umbrella-7731";
        let schema = json!({
            "type":"object",
            "properties":{"city":{"type":"string"},"population":{"type":"integer"}},
            "required":["city","population"],
            "additionalProperties":false
        });
        let completion = model
            .complete(
                CompletionRequest {
                    system: "Answer with JSON only.".into(),
                    messages: vec![ChatMessage {
                        role: "user".into(),
                        content: format!(
                            "Reference code {sentinel}. Give the capital of France and a rough population."
                        ),
                    }],
                    max_tokens: 128,
                    json_schema: Some(schema),
                },
                ModelAccess::new(),
            )
            .unwrap();
        let value: Value = serde_json::from_str(&completion.text).unwrap();
        assert!(value["city"].as_str().unwrap().contains("Paris"));
        assert!(value["population"].is_u64());
        assert!(completion.input_tokens.unwrap() > 0);
        assert!(completion.output_tokens.unwrap() > 0);

        // Requests the server rejects: llama.cpp quotes these in its own
        // warnings, which must not reach the log.
        let malformed = format!(r#"{{"messages":[{{"role":"user","content":"{sentinel} broken"#);
        let rejected = unix_http::request(
            &endpoint.socket,
            "POST",
            "/v1/chat/completions",
            Some(&endpoint.api_key),
            Some(malformed.as_bytes()),
            Duration::from_secs(30),
        )
        .unwrap();
        assert_eq!(rejected.status, 400);
        let schema_error = model
            .complete(
                CompletionRequest {
                    system: "Answer with JSON only.".into(),
                    messages: vec![ChatMessage {
                        role: "user".into(),
                        content: format!("{sentinel} again"),
                    }],
                    max_tokens: 16,
                    json_schema: Some(json!({"type": format!("not-a-type-{sentinel}")})),
                },
                ModelAccess::new(),
            )
            .unwrap_err();
        // The returned error carries the error type, not the quoted request.
        assert!(
            !schema_error.to_string().contains(sentinel),
            "{schema_error}"
        );

        model.shutdown();
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            !endpoint.socket.exists(),
            "the socket is removed on shutdown"
        );
        assert!(
            process_identity(server_pid).is_none(),
            "the server was stopped"
        );
        let log = fs::read_to_string(logs.path().join("llama-server.log")).unwrap_or_default();
        assert!(log.contains("llama-server started"));
        assert!(
            !log.contains(sentinel),
            "the server log contains the prompt"
        );
    }
}
