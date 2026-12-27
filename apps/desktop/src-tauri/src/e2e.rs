//! The parts that differ in the copy of Memoprism the click-through test
//! drives (`npm run test:app`, docs/testing.md). Compiled only with the `e2e`
//! feature, which a release build refuses.
//!
//! Such a copy contains a WebDriver server, so anything on this Mac could
//! control it while it runs. In return it never sees anything real: it starts
//! only on throwaway folders, reads the front window from a file the test
//! writes, and runs a stand-in for the 2.5 GB language model.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::{
    data_dir,
    model::manifest::{ModelManifest, QWEN3_4B_INSTRUCT_Q4_K_M},
    platform::ForegroundSample,
};

#[cfg(not(debug_assertions))]
compile_error!("the e2e feature lets other programs control Memoprism; never release it");

/// A JSON file with the app and window the collector should see in front.
const FRONT_WINDOW_ENV: &str = "MEMOPRISM_E2E_FRONT_WINDOW";
/// An executable that answers like llama-server. Unset: no model runtime.
const MODEL_SERVER_ENV: &str = "MEMOPRISM_E2E_MODEL_SERVER";

/// Stops the app unless both its data folder and its home folder are
/// throwaway ones. Everything Memoprism reads about a Mac outside its data
/// folder (browser history, editors, Git, Claude Desktop) is found through
/// `HOME`, so this keeps real files out of a test run on a real Mac.
pub fn require_throwaway_folders() {
    let account = account_home().expect("this account has a home folder");
    if let Err(problem) = check_folders(
        data_dir::override_dir().as_deref(),
        dirs::home_dir().as_deref(),
        &account,
    ) {
        panic!("refusing to start the test copy of Memoprism: {problem}");
    }
}

fn check_folders(data: Option<&Path>, home: Option<&Path>, account: &Path) -> Result<(), String> {
    let data = data.ok_or_else(|| format!("{} is not set", data_dir::OVERRIDE_ENV))?;
    let home = home.ok_or("HOME is not set")?;
    if data.starts_with(account.join("Library")) {
        return Err(format!("{} is not a throwaway folder", data.display()));
    }
    if home == account {
        return Err("HOME is this account's real home folder".into());
    }
    Ok(())
}

/// The home folder in the account database, whatever `HOME` says.
fn account_home() -> Option<PathBuf> {
    use std::{ffi::CStr, os::unix::ffi::OsStrExt};
    // SAFETY: called once at startup before other threads use the account
    // database; the returned strings are copied before anything else runs.
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if entry.is_null() || (*entry).pw_dir.is_null() {
            return None;
        }
        let home = CStr::from_ptr((*entry).pw_dir);
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(home.to_bytes())))
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FrontWindow {
    app_name: String,
    bundle_id: Option<String>,
    title: Option<String>,
    /// What a scriptable browser answers when asked for its window's mode.
    mode: Option<String>,
}

fn front_window() -> Option<FrontWindow> {
    let path = env::var_os(FRONT_WINDOW_ENV)?;
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Replaces the question to System Events.
pub(crate) fn active_window() -> Result<ForegroundSample, String> {
    let window = front_window().ok_or("The test shows no window.")?;
    Ok(ForegroundSample {
        app_name: window.app_name,
        bundle_id: window.bundle_id,
        title: window.title,
        pid: None,
    })
}

/// Someone is always at the test Mac.
pub(crate) fn inactive_user_seconds() -> Option<u64> {
    None
}

/// Replaces AppleScript questions to a browser about its windows.
pub(crate) fn run_script(_script: &str) -> Option<String> {
    front_window()?.mode
}

pub fn model_server() -> Option<PathBuf> {
    env::var_os(MODEL_SERVER_ENV)
        .map(PathBuf::from)
        .filter(|path| path.exists())
}

/// The real model's entry, except that its file is one line of text, which
/// the test puts in place. Nothing is ever downloaded.
pub fn model_manifest() -> &'static ModelManifest {
    static STAND_IN: ModelManifest = ModelManifest {
        file_name: "stand-in.gguf",
        url: "https://stand-in.invalid/stand-in.gguf",
        size_bytes: 30,
        sha256: "68b22e44060d309b8f5c4b28b4d14a1a2de813f89763854d0a09534df7f07205",
        allowed_hosts: &[],
        allowed_host_suffixes: &[],
        ..QWEN3_4B_INSTRUCT_Q4_K_M
    };
    &STAND_IN
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_copy_never_starts_on_real_folders() {
        let account = Path::new("/Users/someone");
        let data = Path::new("/private/tmp/memoprism-e2e/data");
        let home = Path::new("/private/tmp/memoprism-e2e/home");
        assert_eq!(check_folders(Some(data), Some(home), account), Ok(()));
        assert!(check_folders(None, Some(home), account).is_err());
        assert!(check_folders(Some(data), None, account).is_err());
        assert!(check_folders(Some(data), Some(account), account).is_err());
        let real = account.join("Library/Application Support/com.memoprism.desktop");
        assert!(check_folders(Some(&real), Some(home), account).is_err());
    }
}
