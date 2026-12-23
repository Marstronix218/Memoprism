//! Resumable, verified download of the model file.
//!
//! The only outbound request Hushprism makes. It goes to the manifest's host over
//! HTTPS, follows redirects only to allow-listed HTTPS hosts, sends no
//! cookies, no credentials and no user data, and identifies itself with a
//! generic `Hushprism/<version>` user agent. Bytes stream into `<file>.part`, which
//! survives cancellation and app restarts so the next attempt resumes with an
//! HTTP Range request. The file only takes its final name after its size and
//! SHA-256 match the manifest.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};
use url::Url;

use super::manifest::ModelManifest;

const MAX_REDIRECTS: usize = 5;
const NETWORK_ATTEMPTS: u32 = 4;
const BUFFER_BYTES: usize = 256 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug)]
pub enum DownloadError {
    Cancelled,
    /// A URL or redirect target outside the allowlist, or not HTTPS.
    Disallowed(String),
    InsufficientSpace {
        needed: u64,
        available: u64,
    },
    Http(u16),
    Network(String),
    /// The finished file did not match the manifest; it has been deleted.
    Integrity(String),
    Io(io::Error),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "The download was cancelled."),
            Self::Disallowed(reason) => write!(f, "The download was blocked: {reason}"),
            Self::InsufficientSpace { needed, available } => write!(
                f,
                "Not enough free disk space: the model needs {:.1} GB and {:.1} GB is free.",
                *needed as f64 / 1e9,
                *available as f64 / 1e9
            ),
            Self::Http(status) => write!(f, "The download server answered with HTTP {status}."),
            Self::Network(reason) => write!(f, "The download was interrupted: {reason}"),
            Self::Integrity(reason) => {
                write!(f, "The downloaded file failed verification: {reason}")
            }
            Self::Io(error) => write!(f, "The model file could not be written: {error}"),
        }
    }
}

impl From<io::Error> for DownloadError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Which URLs the downloader may contact.
#[derive(Debug, Clone)]
pub struct DownloadPolicy {
    pub allowed_hosts: Vec<String>,
    pub allowed_host_suffixes: Vec<String>,
    pub require_https: bool,
}

impl DownloadPolicy {
    pub fn for_manifest(manifest: &ModelManifest) -> Self {
        Self {
            allowed_hosts: manifest
                .allowed_hosts
                .iter()
                .map(|host| host.to_string())
                .collect(),
            allowed_host_suffixes: manifest
                .allowed_host_suffixes
                .iter()
                .map(|suffix| suffix.to_string())
                .collect(),
            require_https: true,
        }
    }

    pub fn check(&self, url: &Url) -> Result<(), DownloadError> {
        let scheme_allowed = match url.scheme() {
            "https" => true,
            "http" => !self.require_https,
            _ => false,
        };
        if !scheme_allowed {
            return Err(DownloadError::Disallowed(format!(
                "{} is not an HTTPS URL",
                url.scheme()
            )));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(DownloadError::Disallowed(
                "URLs with credentials are not allowed".into(),
            ));
        }
        let host = url
            .host_str()
            .ok_or_else(|| DownloadError::Disallowed("the URL has no host".into()))?
            .to_ascii_lowercase();
        let allowed = self.allowed_hosts.contains(&host)
            || self
                .allowed_host_suffixes
                .iter()
                .any(|suffix| suffix.starts_with('.') && host.ends_with(suffix.as_str()));
        if allowed {
            Ok(())
        } else {
            Err(DownloadError::Disallowed(format!(
                "{host} is not an allowed download host"
            )))
        }
    }
}

/// What to fetch and how to verify it.
#[derive(Debug, Clone)]
pub struct DownloadSpec {
    pub url: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub sha256: String,
}

impl From<&ModelManifest> for DownloadSpec {
    fn from(manifest: &ModelManifest) -> Self {
        Self {
            url: manifest.url.into(),
            file_name: manifest.file_name.into(),
            size_bytes: manifest.size_bytes,
            sha256: manifest.sha256.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DownloadEvent {
    Progress { bytes: u64, total: u64 },
    Verifying,
}

pub fn user_agent() -> String {
    format!("Hushprism/{}", env!("CARGO_PKG_VERSION"))
}

pub fn partial_path(dir: &Path, file_name: &str) -> PathBuf {
    dir.join(format!("{file_name}.part"))
}

/// Bytes already downloaded towards the next resume.
pub fn partial_bytes(dir: &Path, file_name: &str) -> u64 {
    fs::metadata(partial_path(dir, file_name))
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

/// Creates the model directory readable only by this user.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// The download needs the remaining bytes plus 10% of the file as headroom.
pub fn ensure_space(size: u64, already: u64, available: u64) -> Result<(), DownloadError> {
    let needed = (size + size / 10).saturating_sub(already);
    if available < needed {
        Err(DownloadError::InsufficientSpace { needed, available })
    } else {
        Ok(())
    }
}

pub fn available_space(dir: &Path) -> io::Result<u64> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let path = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is a valid NUL-terminated string and `stats` points to
    // writable memory of the right type; statvfs initializes it on success.
    let result = unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: statvfs returned 0, so the struct is initialized.
    let stats = unsafe { stats.assume_init() };
    #[allow(clippy::unnecessary_cast)]
    Ok(stats.f_bavail as u64 * stats.f_frsize as u64)
}

/// Opens a regular file without following a symlink in its last component,
/// so a verified record always describes the file that was read.
pub fn open_nofollow(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

/// Hashes an open file from its current position to the end.
pub fn sha256_open(file: &mut File, cancel: &AtomicBool) -> Result<String, DownloadError> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; BUFFER_BYTES];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn agent(policy: &DownloadPolicy) -> ureq::Agent {
    ureq::Agent::config_builder()
        // Redirects are followed by hand so every hop is checked.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .https_only(policy.require_https)
        // Environment proxies are ignored so the request goes only where the
        // allowlist says.
        .proxy(None)
        .user_agent(user_agent())
        .accept_encoding("identity")
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .build()
        .into()
}

/// A downloaded file whose SHA-256 matched, with the `fstat` metadata of the
/// very handle that was hashed (taken after it got its final name).
#[derive(Debug)]
pub struct Verified {
    pub path: PathBuf,
    pub metadata: fs::Metadata,
}

/// Downloads and verifies `spec` into `dir`, retrying interrupted transfers
/// by resuming the partial file.
pub fn download(
    spec: &DownloadSpec,
    dir: &Path,
    policy: &DownloadPolicy,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(DownloadEvent),
) -> Result<Verified, DownloadError> {
    ensure_private_dir(dir)?;
    let start = Url::parse(&spec.url)
        .map_err(|error| DownloadError::Disallowed(format!("invalid URL: {error}")))?;
    policy.check(&start)?;
    let part = partial_path(dir, &spec.file_name);
    if partial_bytes(dir, &spec.file_name) > spec.size_bytes {
        fs::remove_file(&part)?;
    }
    ensure_space(
        spec.size_bytes,
        partial_bytes(dir, &spec.file_name),
        available_space(dir)?,
    )?;
    let agent = agent(policy);
    let mut attempt = 0;
    loop {
        attempt += 1;
        match transfer(&agent, &start, &part, spec, policy, cancel, on_event) {
            Ok(()) => break,
            Err(DownloadError::Network(reason)) if attempt < NETWORK_ATTEMPTS => {
                eprintln!("model download attempt {attempt} interrupted: {reason}");
                wait_or_cancel(Duration::from_secs(1 << attempt), cancel)?;
            }
            Err(error) => return Err(error),
        }
    }
    on_event(DownloadEvent::Verifying);
    let mut file = open_nofollow(&part)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    let digest = sha256_open(&mut file, cancel)?;
    if !digest.eq_ignore_ascii_case(&spec.sha256) {
        drop(file);
        fs::remove_file(&part)?;
        return Err(DownloadError::Integrity(
            "its SHA-256 does not match the pinned value".into(),
        ));
    }
    let target = dir.join(&spec.file_name);
    fs::rename(&part, &target)?;
    Ok(Verified {
        path: target,
        metadata: file.metadata()?,
    })
}

fn wait_or_cancel(duration: Duration, cancel: &AtomicBool) -> Result<(), DownloadError> {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn network(error: impl std::fmt::Display) -> DownloadError {
    DownloadError::Network(error.to_string())
}

/// One request (plus redirects) that appends to the partial file until it
/// holds `spec.size_bytes` bytes.
fn transfer(
    agent: &ureq::Agent,
    start: &Url,
    part: &Path,
    spec: &DownloadSpec,
    policy: &DownloadPolicy,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(DownloadEvent),
) -> Result<(), DownloadError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }
    let mut offset = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if offset == spec.size_bytes {
        return Ok(());
    }
    let mut url = start.clone();
    let mut redirects = 0;
    let response = loop {
        let mut request = agent.get(url.as_str());
        if offset > 0 {
            request = request.header("Range", &format!("bytes={offset}-"));
        }
        let response = request.call().map_err(network)?;
        let status = response.status().as_u16();
        if !(300..400).contains(&status) {
            break response;
        }
        redirects += 1;
        if redirects > MAX_REDIRECTS {
            return Err(DownloadError::Disallowed("too many redirects".into()));
        }
        let location = response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| DownloadError::Network("redirect without a location".into()))?;
        let next = url
            .join(location)
            .map_err(|error| DownloadError::Disallowed(format!("invalid redirect: {error}")))?;
        policy.check(&next)?;
        url = next;
    };
    let status = response.status().as_u16();
    match status {
        206 => {
            let range_start = response
                .headers()
                .get("content-range")
                .and_then(|value| value.to_str().ok())
                .and_then(content_range_start);
            if range_start != Some(offset) {
                return Err(DownloadError::Network(
                    "the server resumed from an unexpected offset".into(),
                ));
            }
        }
        200 => {
            // The server ignored the Range header; start over.
            offset = 0;
        }
        416 => {
            // The stored range is no longer satisfiable; discard it and retry.
            fs::remove_file(part)?;
            return Err(DownloadError::Network(
                "the partial download could not be resumed".into(),
            ));
        }
        status => return Err(DownloadError::Http(status)),
    }
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(offset == 0)
        .append(offset > 0)
        .mode(0o600)
        .open(part)?;
    let mut reader = response.into_body().into_reader();
    let mut buffer = vec![0_u8; BUFFER_BYTES];
    let mut written = offset;
    let mut last_event = Instant::now() - PROGRESS_INTERVAL;
    on_event(DownloadEvent::Progress {
        bytes: written,
        total: spec.size_bytes,
    });
    loop {
        if cancel.load(Ordering::Relaxed) {
            file.sync_all()?;
            return Err(DownloadError::Cancelled);
        }
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                file.sync_all()?;
                return Err(network(error));
            }
        };
        if written + read as u64 > spec.size_bytes {
            drop(file);
            fs::remove_file(part)?;
            return Err(DownloadError::Integrity(
                "the server sent more data than expected".into(),
            ));
        }
        file.write_all(&buffer[..read])?;
        written += read as u64;
        if last_event.elapsed() >= PROGRESS_INTERVAL {
            last_event = Instant::now();
            on_event(DownloadEvent::Progress {
                bytes: written,
                total: spec.size_bytes,
            });
        }
    }
    file.sync_all()?;
    on_event(DownloadEvent::Progress {
        bytes: written,
        total: spec.size_bytes,
    });
    if written < spec.size_bytes {
        return Err(DownloadError::Network("the connection ended early".into()));
    }
    Ok(())
}

/// Parses the first byte position of `Content-Range: bytes 100-199/200`.
fn content_range_start(value: &str) -> Option<u64> {
    value
        .strip_prefix("bytes ")?
        .split('-')
        .next()?
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        sync::{Arc, Mutex},
        thread::JoinHandle,
    };

    fn payload() -> Vec<u8> {
        (0..200_000_u32).map(|i| (i % 251) as u8).collect()
    }

    fn sha(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn local_policy() -> DownloadPolicy {
        DownloadPolicy {
            allowed_hosts: vec!["127.0.0.1".into()],
            allowed_host_suffixes: vec![],
            require_https: false,
        }
    }

    #[derive(Clone, Copy)]
    enum Behavior {
        /// Serve the body, honoring Range.
        Serve,
        /// Send headers for the whole remaining range but only half the body.
        CutHalfwayOnce,
        /// Redirect to the given location.
        Redirect(&'static str),
    }

    struct TestServer {
        url: String,
        ranges: Arc<Mutex<Vec<Option<String>>>>,
        _handle: JoinHandle<()>,
    }

    /// A minimal HTTP/1.1 server on a loopback port serving `body` at `/model`.
    fn serve(body: Vec<u8>, behavior: Behavior, connections: usize) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model", listener.local_addr().unwrap());
        let ranges = Arc::new(Mutex::new(Vec::new()));
        let seen = ranges.clone();
        let handle = std::thread::spawn(move || {
            let mut cut = matches!(behavior, Behavior::CutHalfwayOnce);
            for stream in listener.incoming().take(connections) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut range = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = Some(value.trim().trim_end_matches('-').to_string());
                    }
                }
                seen.lock().unwrap().push(range.clone());
                if let Behavior::Redirect(location) = behavior {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    continue;
                }
                let start = range.and_then(|r| r.parse::<usize>().ok()).unwrap_or(0);
                let slice = &body[start..];
                let head = if start > 0 {
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len() - 1,
                        body.len(),
                        slice.len()
                    )
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        slice.len()
                    )
                };
                let _ = stream.write_all(head.as_bytes());
                if cut {
                    cut = false;
                    let _ = stream.write_all(&slice[..slice.len() / 2]);
                } else {
                    let _ = stream.write_all(slice);
                }
                let _ = stream.flush();
            }
        });
        TestServer {
            url,
            ranges,
            _handle: handle,
        }
    }

    fn spec(url: &str, body: &[u8]) -> DownloadSpec {
        DownloadSpec {
            url: url.into(),
            file_name: "model.gguf".into(),
            size_bytes: body.len() as u64,
            sha256: sha(body),
        }
    }

    #[test]
    fn resumes_an_existing_partial_file_with_a_range_request() {
        let body = payload();
        let server = serve(body.clone(), Behavior::Serve, 1);
        let dir = tempfile::tempdir().unwrap();
        let models = dir.path().join("models");
        ensure_private_dir(&models).unwrap();
        fs::write(partial_path(&models, "model.gguf"), &body[..80_000]).unwrap();

        let mut events = Vec::new();
        let verified = download(
            &spec(&server.url, &body),
            &models,
            &local_policy(),
            &AtomicBool::new(false),
            &mut |event| events.push(event),
        )
        .unwrap();
        let path = verified.path;
        // The returned metadata describes the installed file itself.
        assert_eq!(verified.metadata.ino(), fs::metadata(&path).unwrap().ino());
        assert_eq!(
            verified.metadata.ctime_nsec(),
            fs::metadata(&path).unwrap().ctime_nsec()
        );

        assert_eq!(fs::read(&path).unwrap(), body);
        assert_eq!(*server.ranges.lock().unwrap(), vec![Some("80000".into())]);
        assert!(!partial_path(&models, "model.gguf").exists());
        assert_eq!(events.last(), Some(&DownloadEvent::Verifying));
        assert!(events.contains(&DownloadEvent::Progress {
            bytes: body.len() as u64,
            total: body.len() as u64
        }));
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&models), 0o700);
        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    fn an_interrupted_transfer_is_retried_from_where_it_stopped() {
        let body = payload();
        let server = serve(body.clone(), Behavior::CutHalfwayOnce, 2);
        let dir = tempfile::tempdir().unwrap();

        let path = download(
            &spec(&server.url, &body),
            dir.path(),
            &local_policy(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap()
        .path;

        assert_eq!(fs::read(path).unwrap(), body);
        let ranges = server.ranges.lock().unwrap().clone();
        assert_eq!(ranges.len(), 2);
        assert_eq!(ranges[0], None);
        let resumed_at: usize = ranges[1].as_deref().unwrap().parse().unwrap();
        assert!(resumed_at > 0 && resumed_at < body.len());
    }

    #[test]
    fn a_sha_mismatch_deletes_the_partial_file_and_never_installs_it() {
        let body = payload();
        let server = serve(body.clone(), Behavior::Serve, 1);
        let dir = tempfile::tempdir().unwrap();
        let mut wrong = spec(&server.url, &body);
        wrong.sha256 = sha(b"something else");

        let error = download(
            &wrong,
            dir.path(),
            &local_policy(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap_err();

        assert!(matches!(error, DownloadError::Integrity(_)), "{error}");
        assert!(!dir.path().join("model.gguf").exists());
        assert!(!partial_path(dir.path(), "model.gguf").exists());
    }

    #[test]
    fn redirects_to_other_hosts_are_rejected_before_they_are_followed() {
        let body = payload();
        let server = serve(
            body.clone(),
            Behavior::Redirect("http://downloads.example.com/model"),
            1,
        );
        let dir = tempfile::tempdir().unwrap();

        let error = download(
            &spec(&server.url, &body),
            dir.path(),
            &local_policy(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap_err();

        assert!(
            matches!(&error, DownloadError::Disallowed(reason) if reason.contains("downloads.example.com")),
            "{error}"
        );
        assert!(!dir.path().join("model.gguf").exists());
    }

    #[test]
    fn a_cancelled_download_keeps_nothing_installed() {
        let body = payload();
        let server = serve(body.clone(), Behavior::Serve, 1);
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(true);

        let error = download(
            &spec(&server.url, &body),
            dir.path(),
            &local_policy(),
            &cancel,
            &mut |_| {},
        )
        .unwrap_err();

        assert!(matches!(error, DownloadError::Cancelled));
        assert!(!dir.path().join("model.gguf").exists());
        drop(server);
    }

    #[test]
    fn the_manifest_policy_allows_only_huggingface_over_https() {
        let policy = DownloadPolicy::for_manifest(super::super::manifest::default_manifest());
        let allowed = |url: &str| policy.check(&Url::parse(url).unwrap()).is_ok();

        assert!(allowed(super::super::manifest::default_manifest().url));
        assert!(allowed("https://huggingface.co/x"));
        assert!(allowed("https://us.aws.cdn.hf.co/xet-bridge-us/abc"));
        assert!(allowed("https://cas-bridge.xethub.hf.co/abc"));

        assert!(!allowed("http://huggingface.co/x"));
        assert!(!allowed("http://us.aws.cdn.hf.co/x"));
        assert!(!allowed("ftp://huggingface.co/x"));
        assert!(!allowed("https://huggingface.co.evil.example/x"));
        assert!(!allowed("https://evilhf.co/x"));
        assert!(!allowed("https://hf.co.evil.example/x"));
        assert!(!allowed("https://user:pass@huggingface.co/x"));
        assert!(!allowed("https://example.com/x"));
        assert!(!allowed("https://127.0.0.1/x"));
    }

    #[test]
    fn free_space_must_cover_the_remaining_bytes_plus_ten_percent() {
        assert!(ensure_space(1_000, 0, 1_100).is_ok());
        assert!(matches!(
            ensure_space(1_000, 0, 1_099),
            Err(DownloadError::InsufficientSpace {
                needed: 1_100,
                available: 1_099
            })
        ));
        assert!(ensure_space(1_000, 600, 500).is_ok());
        assert!(available_space(Path::new("/")).unwrap() > 0);
    }

    #[test]
    fn parses_content_range_offsets() {
        assert_eq!(content_range_start("bytes 100-199/200"), Some(100));
        assert_eq!(content_range_start("bytes */200"), None);
        assert_eq!(content_range_start("items 1-2/3"), None);
    }
}
