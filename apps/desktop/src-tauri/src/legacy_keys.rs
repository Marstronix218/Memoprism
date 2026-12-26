//! Removes API keys that earlier Memoprism versions stored in the macOS Keychain.
//!
//! Memoprism no longer uses cloud models, so these items are dead credentials. They
//! are deleted with the system `security` tool rather than a Keychain crate.

use std::process::{Command, Stdio};

use crate::db::Database;

const LEGACY_SERVICE: &str = "com.knov.desktop.llm";
/// Keychain account names used by the removed provider integrations.
const LEGACY_ACCOUNTS: [&str; 3] = ["openai", "anthropic", "bedrock"];
/// `errSecItemNotFound`, reported by `security` when nothing matched.
const NOT_FOUND_EXIT_CODE: i32 = 44;

fn deletion_succeeded(exit_code: Option<i32>) -> bool {
    matches!(exit_code, Some(0) | Some(NOT_FOUND_EXIT_CODE))
}

/// Deletes every legacy item; returns true when none remain.
pub fn purge() -> bool {
    // The Keychain belongs to the real installation, not to a run on a
    // throwaway data folder.
    if !cfg!(target_os = "macos") || crate::data_dir::override_dir().is_some() {
        return true;
    }
    LEGACY_ACCOUNTS.iter().fold(true, |all_removed, account| {
        let status = Command::new("/usr/bin/security")
            .args([
                "delete-generic-password",
                "-s",
                LEGACY_SERVICE,
                "-a",
                account,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let removed = match status {
            Ok(status) => deletion_succeeded(status.code()),
            Err(error) => {
                eprintln!("legacy Keychain cleanup could not run: {error}");
                false
            }
        };
        all_removed && removed
    })
}

/// Runs the cleanup once per install on a background thread so startup is
/// not delayed; completion is recorded in settings.
pub fn purge_once_in_background(db: std::sync::Arc<Database>) {
    match db.settings() {
        Ok(settings) if !settings.legacy_keys_purged => {}
        _ => return,
    }
    std::thread::spawn(move || {
        if !purge() {
            return;
        }
        // Atomic so a settings save made meanwhile is not overwritten.
        let result = db.update_settings(|settings| {
            settings.legacy_keys_purged = true;
            Ok(())
        });
        if let Err(error) = result {
            eprintln!("legacy Keychain cleanup could not be recorded: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_items_count_as_removed() {
        assert!(deletion_succeeded(Some(0)));
        assert!(deletion_succeeded(Some(NOT_FOUND_EXIT_CODE)));
        assert!(!deletion_succeeded(Some(1)));
        assert!(!deletion_succeeded(None));
    }
}
