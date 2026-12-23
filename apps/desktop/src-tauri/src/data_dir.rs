//! Where Hushprism keeps its database, sockets and models:
//! `~/Library/Application Support/com.hushprism.desktop`.
//!
//! Debug builds honour `HUSHPRISM_DATA_DIR` (an absolute path) so a native smoke
//! test can run against a throwaway directory. Release builds compile
//! [`override_dir`] to `None` and never read the variable. Shared with the
//! independently linked `hushprism-mcp` and `hushprism-native-host` binaries.

use std::{ffi::OsString, path::PathBuf};

#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub const OVERRIDE_ENV: &str = "HUSHPRISM_DATA_DIR";
const IDENTIFIER: &str = "com.hushprism.desktop";

/// The debug-only override, when `HUSHPRISM_DATA_DIR` is set.
#[cfg(debug_assertions)]
pub fn override_dir() -> Option<PathBuf> {
    parse_override(std::env::var_os(OVERRIDE_ENV))
}

/// Release builds never read `HUSHPRISM_DATA_DIR`.
#[cfg(not(debug_assertions))]
pub fn override_dir() -> Option<PathBuf> {
    None
}

/// The override, or the per-user application data directory.
#[allow(dead_code)] // The app resolves its default through Tauri instead.
pub fn app_data_dir() -> Option<PathBuf> {
    override_dir().or_else(|| dirs::data_dir().map(|directory| directory.join(IDENTIFIER)))
}

/// Accepts only a non-empty absolute path, so a typo never scatters data
/// relative to whatever directory the process was started from.
#[cfg_attr(not(debug_assertions), allow(dead_code))]
fn parse_override(value: Option<OsString>) -> Option<PathBuf> {
    let path = PathBuf::from(value?);
    if path.is_absolute() {
        Some(path)
    } else {
        eprintln!("{OVERRIDE_ENV} ignored: it must be an absolute path");
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_must_be_a_non_empty_absolute_path() {
        assert_eq!(parse_override(None), None);
        assert_eq!(parse_override(Some("".into())), None);
        assert_eq!(parse_override(Some("relative/dir".into())), None);
        assert_eq!(
            parse_override(Some("/private/tmp/hushprism-smoke".into())),
            Some(PathBuf::from("/private/tmp/hushprism-smoke"))
        );
    }

    #[test]
    fn default_directory_is_the_bundle_identifier_folder() {
        if override_dir().is_none() {
            let directory = app_data_dir().expect("data directory");
            assert!(directory.ends_with(IDENTIFIER));
        }
    }

    /// Runs under `cargo test --release`: the variable has no effect there.
    #[cfg(not(debug_assertions))]
    #[test]
    fn release_builds_ignore_the_override() {
        std::env::set_var(OVERRIDE_ENV, "/private/tmp/hushprism-smoke");
        assert_eq!(override_dir(), None);
        assert!(app_data_dir().is_some_and(|directory| directory.ends_with(IDENTIFIER)));
    }
}
