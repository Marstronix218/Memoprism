//! On-device language model seam.
//!
//! Everything that needs model output goes through [`ModelProvider`]; the task
//! prompts and output validation live in [`tasks`]. There is deliberately no
//! network-backed implementation: the only model Memoprism talks to runs locally,
//! as a `llama-server` child process bound to loopback ([`llama`]). The only
//! network request for inference setup is the model download ([`download`]).
//! Explicit beta sign-in and the update check are separate from the model and
//! activity store.

pub mod cancel;
pub mod download;
pub mod llama;
pub mod manifest;
pub mod tasks;
pub mod unix_http;

use std::sync::{Arc, RwLock};

use serde::Serialize;
use serde_json::Value;

use crate::{
    error::{AppError, AppResult},
    models::ChatMessage,
};

/// Lifecycle of the local model, serialized for the UI as `{"state":"ready"}`
/// or `{"state":"downloading","detail":{"progress":0.4,"bytes":1,"total":2}}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", content = "detail", rename_all = "camelCase")]
pub enum ModelStatus {
    NotInstalled,
    Downloading {
        progress: f64,
        bytes: u64,
        total: u64,
    },
    /// Checking the downloaded file's SHA-256.
    Verifying,
    Starting,
    Ready,
    Error(String),
}

/// Where a provider runs inference. Personal context may only be sent to an
/// [`Locality::OnDevice`] provider; see [`tasks`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locality {
    OnDevice,
    Remote,
}

type StatusListener = Box<dyn Fn(&ModelStatus) + Send + Sync>;

/// The current [`ModelStatus`] plus an optional listener told about every
/// change (the app forwards it to the UI as a `model-status` event).
#[derive(Default)]
pub struct StatusCell {
    status: RwLock<Option<ModelStatus>>,
    listener: RwLock<Option<StatusListener>>,
}

impl StatusCell {
    pub fn get(&self) -> ModelStatus {
        self.status
            .read()
            .ok()
            .and_then(|status| status.clone())
            .unwrap_or(ModelStatus::NotInstalled)
    }

    pub fn set(&self, status: ModelStatus) {
        if let Ok(mut current) = self.status.write() {
            if current.as_ref() == Some(&status) {
                return;
            }
            *current = Some(status.clone());
        }
        if let Ok(listener) = self.listener.read() {
            if let Some(listener) = listener.as_ref() {
                listener(&status);
            }
        }
    }

    pub fn set_listener(&self, listener: impl Fn(&ModelStatus) + Send + Sync + 'static) {
        if let Ok(mut slot) = self.listener.write() {
            *slot = Some(Box::new(listener));
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub system: String,
    pub messages: Vec<ChatMessage>,
    pub max_tokens: u32,
    /// JSON Schema the output must satisfy, when the task expects JSON.
    pub json_schema: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct Completion {
    pub text: String,
    pub input_tokens: Option<u32>,
    pub output_tokens: Option<u32>,
    pub model: String,
}

/// Required to call [`ModelProvider::complete`]. Only this module can create
/// one, so every model call outside it goes through [`tasks`], which enforces
/// the locality and context-window rules first. Implementors receive it as a
/// parameter and need not create it. It carries the caller's way to stop the
/// request and to follow it.
pub struct ModelAccess {
    cancel: cancel::CancelToken,
    on_text: Option<OnText>,
}

/// Gets each piece of an answer as the model writes it. It is for showing
/// progress: a provider that cannot write in pieces never calls it, and the
/// [`Completion`] is always the whole answer.
pub type OnText = Arc<dyn Fn(&str) + Send + Sync>;

impl ModelAccess {
    pub(in crate::model) fn new() -> Self {
        Self::cancellable(cancel::CancelToken::default())
    }

    pub(in crate::model) fn cancellable(cancel: cancel::CancelToken) -> Self {
        Self {
            cancel,
            on_text: None,
        }
    }

    pub(in crate::model) fn followed_by(mut self, on_text: Option<OnText>) -> Self {
        self.on_text = on_text;
        self
    }

    pub(in crate::model) fn cancel_token(&self) -> &cancel::CancelToken {
        &self.cancel
    }

    pub(crate) fn on_text(&self) -> Option<&OnText> {
        self.on_text.as_ref()
    }
}

/// A local text model. `complete` may block for the duration of inference, so
/// async callers must run it on a blocking thread.
pub trait ModelProvider: Send + Sync {
    fn id(&self) -> &str;
    fn status(&self) -> ModelStatus;
    fn locality(&self) -> Locality;
    /// Total tokens per request: prompt plus `max_tokens`.
    fn context_window(&self) -> u32;
    fn complete(&self, req: CompletionRequest, access: ModelAccess) -> AppResult<Completion>;
}

/// The provider used while no local model is installed: every model-backed
/// feature reports itself unavailable and local-only features keep working.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableModel;

impl ModelProvider for UnavailableModel {
    fn id(&self) -> &str {
        "unavailable"
    }

    fn status(&self) -> ModelStatus {
        ModelStatus::NotInstalled
    }

    fn locality(&self) -> Locality {
        Locality::OnDevice
    }

    fn context_window(&self) -> u32 {
        manifest::default_manifest().context_window
    }

    fn complete(&self, _req: CompletionRequest, _access: ModelAccess) -> AppResult<Completion> {
        Err(AppError::ModelUnavailable(
            "Local model is not installed yet.".into(),
        ))
    }
}

pub fn is_ready(model: &dyn ModelProvider) -> bool {
    model.status() == ModelStatus::Ready
}

/// Fails fast with a user-facing error before any context is assembled.
pub fn ensure_ready(model: &dyn ModelProvider) -> AppResult<()> {
    if is_ready(model) {
        Ok(())
    } else {
        Err(AppError::ModelUnavailable(
            "The local model isn't ready yet.".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn unavailable_model_reports_not_installed_and_refuses_completions() {
        let model = UnavailableModel;
        assert_eq!(model.status(), ModelStatus::NotInstalled);
        assert!(!is_ready(&model));
        let error = model
            .complete(
                CompletionRequest {
                    system: "system".into(),
                    messages: vec![],
                    max_tokens: 16,
                    json_schema: None,
                },
                ModelAccess::new(),
            )
            .unwrap_err();
        assert!(matches!(error, AppError::ModelUnavailable(_)));
        assert_eq!(error.to_string(), "Local model is not installed yet.");
        assert_eq!(
            ensure_ready(&model).unwrap_err().to_string(),
            "The local model isn't ready yet."
        );
    }

    #[test]
    fn model_status_serializes_for_the_ui() {
        assert_eq!(
            serde_json::to_value(ModelStatus::NotInstalled).unwrap(),
            json!({"state":"notInstalled"})
        );
        assert_eq!(
            serde_json::to_value(ModelStatus::Downloading {
                progress: 0.5,
                bytes: 5,
                total: 10
            })
            .unwrap(),
            json!({"state":"downloading","detail":{"progress":0.5,"bytes":5,"total":10}})
        );
        assert_eq!(
            serde_json::to_value(ModelStatus::Verifying).unwrap(),
            json!({"state":"verifying"})
        );
        assert_eq!(
            serde_json::to_value(ModelStatus::Error("boom".into())).unwrap(),
            json!({"state":"error","detail":"boom"})
        );
    }

    fn rust_sources(directory: &Path, files: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_sources(&path, files);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                files.push(path);
            }
        }
    }

    fn sources() -> Vec<(std::path::PathBuf, String)> {
        let mut files = Vec::new();
        rust_sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        assert!(!files.is_empty());
        files
            .into_iter()
            .map(|file| {
                let source = std::fs::read_to_string(&file).unwrap();
                (file, source)
            })
            .collect()
    }

    #[test]
    fn no_source_file_references_cloud_model_endpoints() {
        // Built at runtime so this test does not match itself.
        let endpoints = [
            ["api.", "openai", ".com"].concat(),
            ["api.", "anthropic", ".com"].concat(),
            ["bedrock", "-runtime"].concat(),
            ["generativelanguage", ".googleapis", ".com"].concat(),
            ["openrouter", ".ai"].concat(),
        ];
        for (file, source) in sources() {
            for endpoint in &endpoints {
                assert!(
                    !source.contains(endpoint.as_str()),
                    "{} references {endpoint}",
                    file.display()
                );
            }
        }
    }

    fn relative(file: &Path) -> std::path::PathBuf {
        file.strip_prefix(Path::new(env!("CARGO_MANIFEST_DIR")).join("src"))
            .unwrap()
            .to_path_buf()
    }

    /// Everything before the file's `#[cfg(test)]` module.
    fn production_part(source: &str) -> &str {
        let marker = ["#[cfg(", "test)]"].concat();
        source.split(marker.as_str()).next().unwrap()
    }

    /// Only the downloader, explicit beta activation and the updater (see the
    /// next test) use HTTPS.
    /// llama-server is reached over a
    /// Unix socket, no other HTTP client crate is a dependency, and the download
    /// allowlist names nothing but Hugging Face.
    #[test]
    fn only_model_download_beta_activation_and_updates_use_https() {
        let client = ["ureq", "::"].concat();
        for (file, source) in sources() {
            if source.contains(client.as_str()) {
                if relative(&file) == Path::new("license.rs") {
                    let code = production_part(&source);
                    assert_eq!(code.matches("https://").count(), 1);
                    assert!(code.contains("https://memoprism.com/api/license"));
                    assert!(code.contains(".max_redirects(0)"));
                    assert!(code.contains(".https_only(true)"));
                    continue;
                }
                assert_eq!(
                    relative(&file),
                    Path::new("model").join("download.rs"),
                    "{} uses the HTTP client",
                    file.display()
                );
            }
        }
        let llama = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/model/llama.rs"),
        )
        .unwrap();
        let llama = production_part(&llama);
        assert!(llama.contains("unix_http::request("));
        for needle in [
            ["127.0", ".0.1"].concat(),
            ["local", "host"].concat(),
            ["\"--", "port\""].concat(),
            ["Tcp", "Listener"].concat(),
            ["Tcp", "Stream"].concat(),
            ["http", "://"].concat(),
        ] {
            assert!(!llama.contains(needle.as_str()), "llama.rs uses {needle}");
        }

        let manifest =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
                .unwrap();
        for crate_name in ["reqwest", "hyper", "isahc", "curl", "surf", "attohttpc"] {
            assert!(
                !manifest
                    .lines()
                    .any(|line| line.trim_start().starts_with(&format!("{crate_name} ="))),
                "Cargo.toml depends on {crate_name}"
            );
        }

        let model = manifest::default_manifest();
        assert!(model
            .allowed_hosts
            .iter()
            .all(|host| *host == "huggingface.co"));
        assert!(model
            .allowed_host_suffixes
            .iter()
            .all(|suffix| *suffix == ".hf.co"));
        let policy = download::DownloadPolicy::for_manifest(model);
        assert!(policy.require_https);
        for endpoint in [
            ["https://api.", "openai", ".com/v1"].concat(),
            ["https://api.", "anthropic", ".com/v1"].concat(),
            ["https://", "bedrock", "-runtime.us-east-1.amazonaws.com"].concat(),
        ] {
            assert!(policy.check(&url::Url::parse(&endpoint).unwrap()).is_err());
        }
    }

    /// The updater brings its own HTTP client. Only updates.rs uses it, it asks
    /// one fixed address over HTTPS, adds nothing to the request, and installs
    /// only what is signed for the version announced. lib.rs registers it; the
    /// webview gets no permission to call it directly.
    #[test]
    fn the_updater_asks_one_fixed_address_and_only_from_updates() {
        let plugin = ["tauri_plugin", "_updater"].concat();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        for (file, source) in sources() {
            let code = production_part(&source);
            // The whole file: lib.rs has test-only modules near its top.
            let uses = source.matches(plugin.as_str()).count();
            match relative(&file).to_str().unwrap() {
                "updates.rs" => {
                    assert!(code.contains(".https_only(!cfg!(test))"));
                    for addition in ["http://", ".header", ".endpoints(", ".pubkey(", ".proxy("] {
                        assert!(!code.contains(addition), "updates.rs uses {addition}");
                    }
                    assert!(!code.contains("version_comparator"));
                }
                "lib.rs" => {
                    assert_eq!(uses, 1);
                    assert!(source.contains(&format!("{plugin}::Builder::new().build()")));
                }
                other => assert_eq!(uses, 0, "{other} uses the updater"),
            }
        }

        let read = |path: &str| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(root.join(path)).unwrap()).unwrap()
        };
        let mut updater = read("tauri.conf.json")["plugins"]["updater"].clone();
        let pubkey = updater.as_object_mut().unwrap().remove("pubkey").unwrap();
        assert!(!pubkey.as_str().unwrap().is_empty());
        // Exactly this, so no option that accepts plain HTTP, bad
        // certificates or older versions can slip in.
        assert_eq!(
            updater,
            json!({
                "endpoints": ["https://memoprism.com/api/update"],
                "requireSignedVersion": true,
            })
        );
        // Every capability, so none can hand the page the plugin's own commands.
        let mut files = 0;
        for entry in std::fs::read_dir(root.join("capabilities")).unwrap() {
            let path = entry.unwrap().path();
            assert_eq!(
                read(path.to_str().unwrap())["permissions"],
                json!(["core:default"]),
                "{}",
                path.display()
            );
            files += 1;
        }
        assert!(files > 0);
        assert!(read("tauri.conf.json")["app"]["security"]["capabilities"].is_null());
    }

    /// Network primitives appear only where reviewed: the Unix-socket client
    /// for llama-server and the browser-extension native host, which talks to
    /// the app's own socket. Nothing opens TCP or UDP connections, shells out
    /// to curl, or renames the HTTP client to dodge the check above.
    #[test]
    fn network_primitives_appear_only_in_reviewed_files() {
        let unix_connect = ["UnixStream", "::connect"].concat();
        let allowed_unix: [std::path::PathBuf; 4] = [
            Path::new("model").join("unix_http.rs"),
            Path::new("bin").join("memoprism-native-host.rs"),
            Path::new("bin").join("memoprism-mcp.rs"),
            Path::new("mcp").join("transport_unix.rs"),
        ];
        let forbidden = [
            ["TcpStream", "::connect"].concat(),
            ["Udp", "Socket"].concat(),
            ["\"", "curl", "\""].concat(),
            ["use ", "ureq as"].concat(),
            ["extern crate ", "ureq as"].concat(),
        ];
        for (file, source) in sources() {
            let source = production_part(&source);
            for needle in &forbidden {
                assert!(
                    !source.contains(needle.as_str()),
                    "{} uses {needle}",
                    file.display()
                );
            }
            if source.contains(unix_connect.as_str()) {
                assert!(
                    allowed_unix.contains(&relative(&file)),
                    "{} opens a socket connection",
                    file.display()
                );
            }
        }
    }

    /// Parses Cargo.lock into package name -> dependency names. Entries are
    /// `"name"` or `"name version"`.
    fn lock_graph() -> std::collections::HashMap<String, Vec<String>> {
        let lock =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.lock"))
                .unwrap();
        let mut graph: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for block in lock.split("[[package]]").skip(1) {
            let name = block
                .lines()
                .find_map(|line| line.strip_prefix("name = \""))
                .map(|rest| rest.trim_end_matches('"').to_string())
                .unwrap();
            let mut dependencies = Vec::new();
            if let Some(list) = block.split("dependencies = [").nth(1) {
                for entry in list.split(']').next().unwrap().split(',') {
                    let entry = entry.trim().trim_matches('"');
                    if let Some(dependency) = entry.split(' ').next().filter(|d| !d.is_empty()) {
                        dependencies.push(dependency.to_string());
                    }
                }
            }
            graph.entry(name).or_default().extend(dependencies);
        }
        graph
    }

    /// No HTTP client crate is reachable from our own dependencies. Tauri's
    /// subtree is excluded: it links reqwest/hyper for the updater, which the
    /// test above limits to updates.rs, and the webview's CSP blocks remote
    /// origins (see the next test). ureq is our one direct client, limited to
    /// download.rs and license.rs by the HTTPS test.
    #[test]
    fn no_http_client_crate_is_reachable_outside_tauri() {
        let graph = lock_graph();
        let direct = graph
            .get("memoprism-desktop")
            .expect("memoprism-desktop in Cargo.lock");
        assert!(direct.iter().any(|dependency| dependency == "ureq"));
        // Reviewed direct dependencies that are not tauri crates. tiny_http is
        // the loopback server the browser extension talks to (inbound only).
        let allowlist = [
            "base64",
            "chrono",
            // macOS only: CoreFoundation bindings for the Accessibility reads
            // in screen_context (core-foundation-sys, libc; no I/O of its own).
            "core-foundation",
            "dirs",
            "getrandom",
            "libc",
            "percent-encoding",
            "ring",
            "rmcp",
            "rusqlite",
            "schemars",
            "serde",
            "serde_json",
            "sha2",
            "tempfile",
            "thiserror",
            "tiny_http",
            "tokio",
            "ureq",
            "url",
            "uuid",
        ];
        let mut queue: Vec<&str> = Vec::new();
        for dependency in direct {
            if dependency.starts_with("tauri") {
                continue;
            }
            assert!(
                allowlist.contains(&dependency.as_str()),
                "unreviewed direct dependency {dependency}; review it and add it to the allowlist"
            );
            queue.push(dependency);
        }
        let banned = [
            "reqwest",
            "hyper",
            "hyper-util",
            "hyper-tls",
            "hyper-rustls",
            "h2",
            "h3",
            "isahc",
            "curl",
            "curl-sys",
            "surf",
            "attohttpc",
            "awc",
        ];
        let mut seen = std::collections::HashSet::new();
        while let Some(name) = queue.pop() {
            if !seen.insert(name) {
                continue;
            }
            assert!(
                !banned.contains(&name),
                "{name} is reachable from Memoprism's own dependencies"
            );
            queue.extend(graph.get(name).into_iter().flatten().map(String::as_str));
        }
        assert!(seen.contains("ureq"));
    }

    /// The webview may talk only to the app itself and Tauri IPC.
    #[test]
    fn the_webview_csp_allows_no_remote_origins() {
        let config: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json"))
                .unwrap(),
        )
        .unwrap();
        let csp = config["app"]["security"]["csp"]
            .as_str()
            .expect("a CSP string");
        let directives: std::collections::HashMap<&str, Vec<&str>> = csp
            .split(';')
            .filter_map(|directive| {
                let mut parts = directive.split_whitespace();
                parts.next().map(|name| (name, parts.collect()))
            })
            .collect();
        assert_eq!(directives["default-src"], ["'self'"]);
        assert!(
            !directives.contains_key("script-src"),
            "script-src falls back to default-src"
        );
        let connect = &directives["connect-src"];
        for source in connect {
            assert!(
                ["'self'", "ipc:", "http://ipc.localhost"].contains(source),
                "connect-src allows {source}"
            );
        }
        for (name, sources) in &directives {
            for source in sources {
                assert!(
                    !source.contains('*')
                        && !matches!(*source, "http:" | "https:" | "ws:" | "wss:"),
                    "{name} allows {source}"
                );
                if source.contains("://") {
                    assert_eq!(*source, "http://ipc.localhost", "{name} allows {source}");
                }
            }
        }
    }

    /// Only the guarded task functions in tasks.rs may run a completion;
    /// `ModelAccess` enforces this at compile time and this catches new call
    /// sites inside the model module.
    #[test]
    fn completions_are_requested_only_from_tasks() {
        let call = [".", "complete("].concat();
        for (file, source) in sources() {
            if production_part(&source).contains(call.as_str()) {
                assert_eq!(
                    relative(&file),
                    Path::new("model").join("tasks.rs"),
                    "{} calls the model directly",
                    file.display()
                );
            }
        }
    }

    #[test]
    fn status_cell_notifies_on_change_only() {
        let cell = StatusCell::default();
        assert_eq!(cell.get(), ModelStatus::NotInstalled);
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        cell.set_listener(move |status| sink.lock().unwrap().push(status.clone()));
        cell.set(ModelStatus::Starting);
        cell.set(ModelStatus::Starting);
        cell.set(ModelStatus::Ready);
        assert_eq!(cell.get(), ModelStatus::Ready);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![ModelStatus::Starting, ModelStatus::Ready]
        );
    }
}
