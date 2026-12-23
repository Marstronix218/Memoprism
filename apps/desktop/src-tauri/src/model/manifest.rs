//! Pinned description of the local model Hushprism downloads on first run.
//!
//! The manifest is plain data so the default model can be swapped by editing
//! one entry: the URL is pinned to a repository revision and the file is
//! verified against its size and SHA-256 before it is ever loaded.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelManifest {
    pub id: &'static str,
    pub name: &'static str,
    pub file_name: &'static str,
    pub url: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
    pub license: &'static str,
    /// Context window Hushprism runs the model with (`-c`), not the model's maximum.
    pub context_window: u32,
    /// Hosts the download may start from or be redirected to, matched exactly.
    pub allowed_hosts: &'static [&'static str],
    /// Domain suffixes for the host's CDN redirect targets, such as
    /// `.hf.co` for `us.aws.cdn.hf.co`.
    pub allowed_host_suffixes: &'static [&'static str],
}

pub const QWEN3_4B_INSTRUCT_Q4_K_M: ModelManifest = ModelManifest {
    id: "qwen3-4b-instruct-2507-q4_k_m",
    name: "Qwen3 4B Instruct 2507 (Q4_K_M)",
    file_name: "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
    url: "https://huggingface.co/unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/a06e946bb6b655725eafa393f4a9745d460374c9/Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
    size_bytes: 2_497_281_120,
    sha256: "3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597",
    license: "Apache-2.0",
    context_window: 8_192,
    allowed_hosts: &["huggingface.co"],
    allowed_host_suffixes: &[".hf.co"],
};

pub fn default_manifest() -> &'static ModelManifest {
    &QWEN3_4B_INSTRUCT_Q4_K_M
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_manifest_is_pinned_and_internally_consistent() {
        let manifest = default_manifest();
        let url = url::Url::parse(manifest.url).unwrap();
        assert_eq!(url.scheme(), "https");
        assert!(manifest
            .allowed_hosts
            .contains(&url.host_str().unwrap_or_default()));
        assert!(url.path().ends_with(manifest.file_name));
        // The URL pins a full commit, never a moving branch such as `main`.
        assert!(url
            .path_segments()
            .unwrap()
            .any(|segment| segment.len() == 40 && segment.chars().all(|c| c.is_ascii_hexdigit())));
        assert_eq!(manifest.sha256.len(), 64);
        assert!(manifest.sha256.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(manifest.size_bytes > 1_000_000_000);
        assert_eq!(manifest.context_window, 8_192);
    }
}
