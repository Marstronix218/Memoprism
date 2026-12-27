//! Connects Claude Desktop on the user's press: adds the one `memoprism` entry
//! to the settings file Claude Desktop reads its connections from, so nobody
//! has to edit it by hand. Everything else in the file is kept, the version
//! before the change stays next to it, and a file in an unexpected shape is
//! left alone. Claude Desktop still has to be approved in Memoprism before it
//! can read anything.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use serde_json::{json, Map, Value};

use crate::error::{AppError, AppResult};

const CONFIG_FILE: &str = "claude_desktop_config.json";
const BACKUP_FILE: &str = "claude_desktop_config.before-memoprism.json";
/// Far above any real settings file.
const MAX_BYTES: u64 = 1 << 20;

fn refused(message: &str) -> AppError {
    AppError::InvalidInput(message.into())
}

fn unexpected() -> AppError {
    refused("Claude Desktop's settings file isn't in the form Memoprism expects, so nothing was changed. You can add Memoprism by hand instead.")
}

/// The file's new contents: `current` with the `memoprism` entry set.
fn with_entry(current: &str, binary: &Path, token: &str) -> AppResult<String> {
    let mut root: Value = if current.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(current).map_err(|_| unexpected())?
    };
    root.as_object_mut()
        .ok_or_else(unexpected)?
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(unexpected)?
        .insert(
            "memoprism".into(),
            json!({
                "command": binary.to_string_lossy(),
                "args": [],
                "env": { "MEMOPRISM_CLIENT_TOKEN": token }
            }),
        );
    let mut text = serde_json::to_string_pretty(&root)?;
    text.push('\n');
    Ok(text)
}

fn read(path: &Path) -> AppResult<Option<String>> {
    match fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(found) if !found.is_file() || found.len() > MAX_BYTES => return Err(unexpected()),
        Ok(_) => {}
    }
    String::from_utf8(fs::read(path)?)
        .map(Some)
        .map_err(|_| unexpected())
}

/// Writes `text` next to `path`, readable only by the user (it can hold
/// tokens), then moves it into place, so a reader never sees half a file.
fn write_private(path: &Path, text: &str) -> AppResult<()> {
    let folder = path.parent().ok_or_else(unexpected)?;
    let draft = folder.join(format!(".memoprism-{}.tmp", uuid::Uuid::new_v4()));
    let written = (|| -> AppResult<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&draft)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&draft, path)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&draft);
    }
    written
}

/// Adds Memoprism to Claude Desktop's settings in `folder`.
fn connect_in(folder: &Path, binary: &Path, token: &str) -> AppResult<()> {
    if !folder.is_dir() {
        return Err(refused(
            "Memoprism couldn't find Claude Desktop on this Mac. Install it and open it once, then try again.",
        ));
    }
    // Someone who keeps the file elsewhere and links to it keeps the link.
    let path = match fs::canonicalize(folder.join(CONFIG_FILE)) {
        Ok(path) => path,
        Err(_) => folder.join(CONFIG_FILE),
    };
    let current = read(&path)?;
    let next = with_entry(current.as_deref().unwrap_or(""), binary, token)?;
    if let Some(current) = &current {
        write_private(&folder.join(BACKUP_FILE), current)?;
    }
    if read(&path)? != current {
        return Err(refused(
            "Claude Desktop's settings changed just now, so nothing was changed. Try again.",
        ));
    }
    write_private(&path, &next)
}

/// Claude Desktop's settings folder for this user.
fn folder() -> AppResult<PathBuf> {
    // A debug run on throwaway data must not touch the real Claude Desktop.
    if crate::data_dir::override_dir().is_some() {
        return Err(refused(
            "This test copy of Memoprism doesn't change Claude Desktop's settings.",
        ));
    }
    dirs::config_dir()
        .map(|folder| folder.join("Claude"))
        .ok_or_else(|| refused("Memoprism couldn't find your settings folder."))
}

pub(crate) fn connect(binary: &Path, token: &str) -> AppResult<()> {
    connect_in(&folder()?, binary, token)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BINARY: &str = "/Applications/Memoprism.app/Contents/MacOS/memoprism-mcp";

    fn json_of(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn adds_the_entry_and_keeps_everything_else() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(CONFIG_FILE);
        let before =
            r#"{"theme":"dark","mcpServers":{"files":{"command":"npx","args":["-y","files"]}}}"#;
        fs::write(&path, before).unwrap();
        connect_in(folder.path(), Path::new(BINARY), "one").unwrap();
        let after = json_of(&path);
        assert_eq!(after["theme"], "dark");
        assert_eq!(after["mcpServers"]["files"]["args"], json!(["-y", "files"]));
        assert_eq!(after["mcpServers"]["memoprism"]["command"], BINARY);
        assert_eq!(
            after["mcpServers"]["memoprism"]["env"]["MEMOPRISM_CLIENT_TOKEN"],
            "one"
        );
        let backup = folder.path().join(BACKUP_FILE);
        assert_eq!(fs::read_to_string(&backup).unwrap(), before);
        #[cfg(unix)]
        for file in [&path, &backup] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        // Again, with a new token: one entry, and no leftovers.
        connect_in(folder.path(), Path::new(BINARY), "two").unwrap();
        let again = json_of(&path);
        assert_eq!(again["mcpServers"].as_object().unwrap().len(), 2);
        assert_eq!(
            again["mcpServers"]["memoprism"]["env"]["MEMOPRISM_CLIENT_TOKEN"],
            "two"
        );
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[test]
    fn starts_the_file_when_there_is_none_or_it_is_empty() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(CONFIG_FILE);
        connect_in(folder.path(), Path::new(BINARY), "one").unwrap();
        assert!(json_of(&path)["mcpServers"]["memoprism"].is_object());
        assert!(!folder.path().join(BACKUP_FILE).exists());
        fs::write(&path, " \n").unwrap();
        connect_in(folder.path(), Path::new(BINARY), "one").unwrap();
        assert!(json_of(&path)["mcpServers"]["memoprism"].is_object());
    }

    #[test]
    fn leaves_a_file_it_does_not_understand_alone() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(CONFIG_FILE);
        for odd in ["{ not json", "[]", r#"{"mcpServers":[]}"#] {
            fs::write(&path, odd).unwrap();
            assert!(connect_in(folder.path(), Path::new(BINARY), "one").is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), odd);
        }
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
        let missing = folder.path().join("Claude");
        assert!(connect_in(&missing, Path::new(BINARY), "one").is_err());
        assert!(!missing.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_settings_file_stays_a_link() {
        let folder = tempfile::tempdir().unwrap();
        let kept = tempfile::tempdir().unwrap();
        let real = kept.path().join("claude.json");
        fs::write(&real, "{}").unwrap();
        let link = folder.path().join(CONFIG_FILE);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        connect_in(folder.path(), Path::new(BINARY), "one").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(json_of(&real)["mcpServers"]["memoprism"].is_object());
    }
}
