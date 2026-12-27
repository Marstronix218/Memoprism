//! Safari history import.
//!
//! The default profile keeps its history in `~/Library/Safari/History.db`.
//! Each additional Safari profile (Safari 17+) keeps its own `History.db` in
//! Safari's container, under
//! `~/Library/Containers/com.apple.Safari/Data/Library/Safari/Profiles/<id>/`,
//! and is named by a row of that container's `SafariTabs.db` (`bookmarks`
//! with `subtype = 2`, matched on `server_id` or `external_uuid`).
//!
//! Both places are protected by macOS privacy controls: without Full Disk
//! Access, opening the files fails with "Operation not permitted" even though
//! the folders exist. Discovery reports such profiles as unavailable rather
//! than failing. Reading another app's container can also make macOS ask the
//! user for access, so discovery only looks in Safari's container once the
//! default `History.db` has opened, which shows Memoprism already has Full Disk
//! Access.
//!
//! The databases are opened read-only and only filtered events are stored.
//! `History.db` is a WAL database, so a normal SQLite read (which sees the
//! committed rows still in `History.db-wal`) is preferred. Only when that is
//! blocked by a lock is the main file read into memory, and only if the WAL
//! is empty, so recent visits are never silently dropped.

use std::{
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use chrono::Utc;
use rusqlite::{types::ValueRef, Connection, OpenFlags};

use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    models::{ActivityEvent, ActivitySource, ChromeProfile, Settings},
    platform::{
        file_signature, fingerprint, nonempty, search_query_unless_excluded, Browser,
        MAX_HISTORY_SNAPSHOT_BYTES,
    },
};

/// Seconds between the Unix epoch and Safari's (2001-01-01 UTC).
const SAFARI_EPOCH_OFFSET: i64 = 978_307_200;
const HISTORY_FILE: &str = "History.db";
const DEFAULT_PROFILE_DIRECTORY: &str = "Default";
const FULL_DISK_ACCESS_NOTE: &str =
    "Allow Memoprism in System Settings → Privacy & Security → Full Disk Access, then reopen Memoprism.";

/// What opening a file read-only showed.
#[derive(Debug, PartialEq, Eq)]
enum Access {
    Missing,
    Readable,
    Denied,
    Failed,
}

fn probe(path: &Path) -> Access {
    let opened = fs::File::open(path).and_then(|mut file| {
        let mut header = [0u8; 16];
        file.read(&mut header).map(|_| ())
    });
    match opened {
        Ok(()) => Access::Readable,
        Err(error) if error.kind() == ErrorKind::NotFound => Access::Missing,
        Err(error) if error.kind() == ErrorKind::PermissionDenied => Access::Denied,
        Err(_) => Access::Failed,
    }
}

/// Safari's container folder holding per-profile data, beside `root`
/// (`~/Library/Safari`).
fn container_dir(root: &Path) -> Option<PathBuf> {
    root.parent()
        .map(|library| library.join("Containers/com.apple.Safari/Data/Library/Safari"))
}

/// The browser's profiles, and whether its profile list was read reliably
/// (so stored profiles it no longer lists may be forgotten).
///
/// Safari's container is only probed once the default `History.db` was
/// readable: without Full Disk Access, touching it may make macOS prompt
/// for access to another app's data. When the container is not probed, the
/// list is not reliable, so stored extra profiles are kept.
pub fn discover_profiles(
    browser: &Browser,
    root: &Path,
    settings: &Settings,
) -> (Vec<ChromeProfile>, bool) {
    let mut found: Vec<(String, Option<String>, PathBuf, Access)> = Vec::new();

    let default_access = probe(&root.join(HISTORY_FILE));
    let mut reliable = default_access == Access::Readable;
    if default_access != Access::Missing {
        found.push((
            DEFAULT_PROFILE_DIRECTORY.into(),
            None,
            root.to_path_buf(),
            default_access,
        ));
    }

    if let Some(container) = container_dir(root).filter(|_| reliable) {
        match extra_profile_folders(&container.join("Profiles")) {
            Ok(folders) => {
                let names = profile_names(&container.join("SafariTabs.db"), &folders);
                for (folder, name) in folders.into_iter().zip(names) {
                    let path = container.join("Profiles").join(&folder);
                    let access = probe(&path.join(HISTORY_FILE));
                    if access == Access::Missing {
                        continue;
                    }
                    reliable &= access == Access::Readable;
                    found.push((folder, name, path, access));
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => reliable = false,
        }
    }

    let has_extra_profiles = found
        .iter()
        .any(|(folder, ..)| folder != DEFAULT_PROFILE_DIRECTORY);
    let mut unnamed = 1;
    let mut profiles: Vec<ChromeProfile> = found
        .into_iter()
        .map(|(folder, name, path, access)| {
            let name = if folder == DEFAULT_PROFILE_DIRECTORY {
                // Safari calls its default profile "Personal" once others
                // exist, and shows no profile name otherwise.
                if has_extra_profiles {
                    "Personal"
                } else {
                    "Safari"
                }
                .to_string()
            } else {
                name.unwrap_or_else(|| {
                    unnamed += 1;
                    format!("Safari profile {unnamed}")
                })
            };
            let id = browser.profile_id(&folder);
            let (support_level, note) = match access {
                Access::Readable => ("history", None),
                Access::Denied => ("unavailable", Some(FULL_DISK_ACCESS_NOTE.to_string())),
                _ => (
                    "unavailable",
                    Some(
                        "Safari's history could not be read; Memoprism will try again later."
                            .into(),
                    ),
                ),
            };
            ChromeProfile {
                selected: settings.selected_chrome_profiles.contains(&id),
                id,
                name,
                path: path.to_string_lossy().into_owned(),
                support_level: support_level.into(),
                avatar_url: None,
                account: None,
                color: None,
                browser: browser.key.into(),
                browser_name: browser.app_name.into(),
                note,
            }
        })
        .collect();
    profiles.sort_by(|a, b| a.id.cmp(&b.id));
    (profiles, reliable)
}

/// Folder names under Safari's `Profiles` folder, sorted.
fn extra_profile_folders(profiles_dir: &Path) -> std::io::Result<Vec<String>> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(profiles_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        // The default profile's id must stay unique.
        if name != DEFAULT_PROFILE_DIRECTORY {
            folders.push(name);
        }
    }
    folders.sort();
    Ok(folders)
}

/// The display name Safari shows for each profile folder, when its
/// `SafariTabs.db` can be read; `None` per folder otherwise.
fn profile_names(tabs_db: &Path, folders: &[String]) -> Vec<Option<String>> {
    let lookup = || -> rusqlite::Result<Vec<Option<String>>> {
        let connection = Connection::open_with_flags(tabs_db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(Duration::from_millis(250))?;
        let mut statement = connection.prepare(
            "SELECT title FROM bookmarks
             WHERE subtype=2 AND (server_id=?1 OR external_uuid=?1)
               AND title IS NOT NULL AND trim(title)<>''
             LIMIT 1",
        )?;
        folders
            .iter()
            .map(|folder| {
                let mut rows = statement.query([folder])?;
                Ok(match rows.next()? {
                    Some(row) => row.get::<_, String>(0).ok().and_then(nonempty),
                    None => None,
                })
            })
            .collect()
    };
    if probe(tabs_db) != Access::Readable {
        return vec![None; folders.len()];
    }
    lookup().unwrap_or_else(|_| vec![None; folders.len()])
}

/// Imports visits since `cutoff` (Unix seconds) from the profile folder.
pub fn import_history(
    db: &Database,
    exclusions: &Exclusions,
    app_name: &str,
    profile_id: &str,
    profile_path: &Path,
    cutoff: i64,
) -> AppResult<usize> {
    if exclusions.excludes_app(app_name) {
        return Ok(0);
    }
    let source = profile_path.join(HISTORY_FILE);
    match probe(&source) {
        Access::Missing => return Ok(0),
        Access::Denied => {
            return Err(AppError::InvalidInput(
                "Safari history needs Full Disk Access: allow Memoprism in System Settings → \
                 Privacy & Security → Full Disk Access, then reopen Memoprism."
                    .into(),
            ))
        }
        Access::Readable | Access::Failed => {}
    }
    let connection = open_history(&source)?;
    let column_exists = |name: &str| -> rusqlite::Result<bool> {
        connection.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM pragma_table_info('history_visits') WHERE name=?1
             )",
            [name],
            |row| row.get(0),
        )
    };
    let mut filters = String::new();
    if column_exists("load_successful")? {
        filters.push_str(" AND v.load_successful<>0");
    }
    // A visit that redirected elsewhere names its destination; only the
    // page the redirect chain landed on is kept.
    if column_exists("redirect_destination")? {
        filters.push_str(" AND v.redirect_destination IS NULL");
    }
    // `history_visits.origin` is deliberately not filtered: whether a
    // non-zero origin marks a visit synced from another device is
    // unconfirmed, so every visit is imported until that is settled.
    let mut statement = connection.prepare(&format!(
        "SELECT i.url,v.title,v.visit_time
             FROM history_visits v JOIN history_items i ON i.id=v.history_item
             WHERE v.visit_time>=?1{filters} ORDER BY v.visit_time"
    ))?;
    let safari_cutoff = cutoff.saturating_sub(SAFARI_EPOCH_OFFSET) as f64;
    // Text is read as bytes, so a title or URL that is not valid UTF-8 is
    // repaired instead of failing the import; a row whose values still
    // cannot be read is skipped. Only errors reading the database abort.
    let rows = statement.query_map([safari_cutoff], |row| {
        let text = |index: usize| -> Option<String> {
            match row.get_ref(index).ok()? {
                ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                    Some(String::from_utf8_lossy(bytes).into_owned())
                }
                _ => None,
            }
        };
        Ok(text(0).and_then(|url| {
            let safari_time = row.get::<_, f64>(2).ok()?;
            Some((url, text(1), safari_time))
        }))
    })?;
    let now = Utc::now().timestamp();
    let mut events = Vec::new();
    for row in rows {
        let Some((url, title, safari_time)) = row? else {
            continue;
        };
        let occurred_at = (safari_time.floor() as i64).saturating_add(SAFARI_EPOCH_OFFSET);
        let event = ActivityEvent {
            id: None,
            occurred_at,
            ended_at: None,
            duration_seconds: 0,
            app_name: app_name.into(),
            window_title: None,
            url: Some(url.clone()),
            page_title: title.and_then(nonempty),
            search_query: search_query_unless_excluded(&url, exclusions),
            browser_profile_id: Some(profile_id.into()),
            source: ActivitySource::ChromeHistory,
            is_bootstrap: occurred_at < now - 30 * 86_400,
        };
        let event_fingerprint = fingerprint(&event);
        if let Some(event) = exclusions.apply(&event) {
            events.push((event, event_fingerprint));
        }
    }
    db.insert_events(&events)
}

fn open_history(source: &Path) -> AppResult<Connection> {
    let opened = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY).and_then(
        |connection| {
            connection.busy_timeout(Duration::from_millis(250))?;
            connection.query_row("PRAGMA schema_version", [], |row| row.get::<_, i64>(0))?;
            Ok(connection)
        },
    );
    match opened {
        Ok(connection) => Ok(connection),
        Err(rusqlite::Error::SqliteFailure(error, _))
            if matches!(
                error.code,
                rusqlite::ErrorCode::DatabaseBusy
                    | rusqlite::ErrorCode::DatabaseLocked
                    | rusqlite::ErrorCode::CannotOpen
            ) =>
        {
            snapshot_history(source)
        }
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::PermissionDenied
                || error.code == rusqlite::ErrorCode::AuthorizationForStatementDenied =>
        {
            Err(AppError::InvalidInput(
                "Safari history needs Full Disk Access to be read.".into(),
            ))
        }
        Err(error) => Err(error.into()),
    }
}

/// Reads the main database file into memory when a normal read is blocked.
/// Only safe while `History.db-wal` is empty: otherwise committed visits
/// would be missing from the image, so the import waits for the next try.
fn snapshot_history(source: &Path) -> AppResult<Connection> {
    let unavailable =
        || AppError::InvalidInput("Safari history is currently busy; import will retry.".into());
    let wal = source.with_file_name("History.db-wal");
    let wal_empty = || file_signature(&wal).is_none_or(|sig| sig.0 == 0);
    let before = file_signature(source).ok_or_else(unavailable)?;
    if before.0 == 0 || before.0 > MAX_HISTORY_SNAPSHOT_BYTES || !wal_empty() {
        return Err(unavailable());
    }
    let mut bytes = Vec::new();
    fs::File::open(source)?
        .take(MAX_HISTORY_SNAPSHOT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if file_signature(source) != Some(before)
        || !wal_empty()
        || bytes.len() as u64 != before.0
        || bytes.get(..16) != Some(b"SQLite format 3\0")
        || !matches!(bytes.get(18..20), Some([1, 1]) | Some([2, 2]))
        || !size_matches_header(&bytes)
    {
        return Err(unavailable());
    }
    // The in-memory copy cannot use a WAL; with the WAL empty, the main file
    // is the whole database, so mark it as a rollback-journal database.
    bytes[18] = 1;
    bytes[19] = 1;
    let mut connection = Connection::open_in_memory()?;
    // SQLite's deserialize API owns memory allocated by sqlite3_malloc64.
    let pointer = std::ptr::NonNull::new(
        unsafe { rusqlite::ffi::sqlite3_malloc64(bytes.len() as u64) }.cast::<u8>(),
    )
    .ok_or_else(unavailable)?;
    let data = unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.as_ptr(), bytes.len());
        rusqlite::serialize::OwnedData::from_raw_nonnull(pointer, bytes.len())
    };
    connection.deserialize(rusqlite::DatabaseName::Main, data, true)?;
    connection.pragma_update(None, "temp_store", "MEMORY")?;
    let integrity: String = connection.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(unavailable());
    }
    Ok(connection)
}

/// Whether a database image is as long as its 100-byte header says, so a
/// truncated copy is rejected before SQLite reads it. The header's page
/// count is only trusted when its "version valid for" matches the change
/// counter, as SQLite does.
fn size_matches_header(bytes: &[u8]) -> bool {
    let field = |at: usize| -> Option<u32> {
        bytes
            .get(at..at + 4)
            .and_then(|field| field.try_into().ok())
            .map(u32::from_be_bytes)
    };
    let Some(page_size) =
        bytes
            .get(16..18)
            .map(|field| match u16::from_be_bytes([field[0], field[1]]) {
                1 => 65_536,
                size => u64::from(size),
            })
    else {
        return false;
    };
    let (Some(change_counter), Some(valid_for), Some(page_count)) =
        (field(24), field(92), field(28))
    else {
        return false;
    };
    if page_size < 512 || !page_size.is_power_of_two() {
        return false;
    }
    let length = bytes.len() as u64;
    if change_counter != valid_for || page_count == 0 {
        return length.is_multiple_of(page_size);
    }
    u64::from(page_count).checked_mul(page_size) == Some(length)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::BROWSERS;
    use std::os::unix::fs::PermissionsExt;

    fn safari() -> &'static Browser {
        BROWSERS
            .iter()
            .find(|browser| browser.key == "safari")
            .unwrap()
    }

    /// `Library/Safari` inside a temporary home, as discovery sees it.
    fn safari_root(home: &Path) -> PathBuf {
        let root = home.join("Library/Safari");
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// Unix seconds for a Safari timestamp.
    fn safari_time(unix: i64) -> f64 {
        (unix - SAFARI_EPOCH_OFFSET) as f64
    }

    /// A History.db with the current schema, or an older one without the
    /// optional `history_visits` columns.
    fn create_history(
        path: &Path,
        full_schema: bool,
        visits: &[(&str, Option<&str>, f64, bool, bool)],
    ) {
        let connection = Connection::open(path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE history_items (id INTEGER PRIMARY KEY AUTOINCREMENT,
                    url TEXT NOT NULL UNIQUE, visit_count INTEGER NOT NULL DEFAULT 0);",
            )
            .unwrap();
        if full_schema {
            connection
                .execute_batch(
                    "PRAGMA journal_mode=WAL;
                     CREATE TABLE history_visits (id INTEGER PRIMARY KEY AUTOINCREMENT,
                        history_item INTEGER NOT NULL, visit_time REAL NOT NULL,
                        title TEXT NULL, load_successful BOOLEAN NOT NULL DEFAULT 1,
                        redirect_source INTEGER NULL UNIQUE,
                        redirect_destination INTEGER NULL UNIQUE,
                        origin INTEGER NOT NULL DEFAULT 0);",
                )
                .unwrap();
        } else {
            connection
                .execute_batch(
                    "CREATE TABLE history_visits (id INTEGER PRIMARY KEY AUTOINCREMENT,
                        history_item INTEGER NOT NULL, visit_time REAL NOT NULL,
                        title TEXT NULL);",
                )
                .unwrap();
        }
        for (url, title, time, loaded, redirected) in visits {
            connection
                .execute(
                    "INSERT OR IGNORE INTO history_items (url) VALUES (?1)",
                    [url],
                )
                .unwrap();
            let item: i64 = connection
                .query_row("SELECT id FROM history_items WHERE url=?1", [url], |row| {
                    row.get(0)
                })
                .unwrap();
            if full_schema {
                connection
                    .execute(
                        "INSERT INTO history_visits
                            (history_item, visit_time, title, load_successful, redirect_destination)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        rusqlite::params![
                            item,
                            time,
                            title,
                            *loaded,
                            redirected.then_some(999_999)
                        ],
                    )
                    .unwrap();
            } else {
                connection
                    .execute(
                        "INSERT INTO history_visits (history_item, visit_time, title)
                         VALUES (?1, ?2, ?3)",
                        rusqlite::params![item, time, title],
                    )
                    .unwrap();
            }
        }
    }

    fn imported(db: &Database) -> Vec<ActivityEvent> {
        let mut events = db
            .history(&crate::models::HistoryRequest {
                start_at: 0,
                end_at: i64::MAX,
                search: None,
                source: Some(ActivitySource::ChromeHistory),
                limit: None,
                offset: None,
            })
            .unwrap();
        events.sort_by_key(|event| event.occurred_at);
        events
    }

    fn is_root() -> bool {
        // Root ignores file permissions, so chmod cannot simulate denial.
        std::process::Command::new("id")
            .arg("-u")
            .output()
            .is_ok_and(|output| output.stdout.trim_ascii() == b"0")
    }

    #[test]
    fn discovers_the_default_profile() {
        let home = tempfile::tempdir().unwrap();
        let root = safari_root(home.path());
        create_history(&root.join(HISTORY_FILE), true, &[]);
        let settings = Settings {
            selected_chrome_profiles: vec!["safari:Default".into()],
            ..Settings::default()
        };
        let (profiles, reliable) = discover_profiles(safari(), &root, &settings);
        assert!(reliable);
        assert_eq!(profiles.len(), 1);
        let profile = &profiles[0];
        assert_eq!(profile.id, "safari:Default");
        assert_eq!(profile.name, "Safari");
        assert_eq!(profile.path, root.to_string_lossy());
        assert_eq!(profile.support_level, "history");
        assert!(profile.note.is_none());
        assert!(profile.selected);
        assert_eq!(profile.browser, "safari");
        assert_eq!(profile.browser_name, "Safari");
    }

    /// An extra profile folder with its own History.db in Safari's container.
    fn create_extra_profile(root: &Path, folder: &str) {
        let dir = container_dir(root).unwrap().join("Profiles").join(folder);
        fs::create_dir_all(&dir).unwrap();
        create_history(&dir.join(HISTORY_FILE), true, &[]);
    }

    #[test]
    fn missing_history_lists_no_profiles_and_skips_the_container() {
        let home = tempfile::tempdir().unwrap();
        let root = safari_root(home.path());
        create_extra_profile(&root, "AAAA-WORK");
        let (profiles, reliable) = discover_profiles(safari(), &root, &Settings::default());
        // Without a readable default History.db the container is never
        // probed, so stored extra profiles must not be forgotten.
        assert!(profiles.is_empty());
        assert!(!reliable);
    }

    #[test]
    fn unreadable_default_history_does_not_probe_the_container() {
        if is_root() {
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let root = safari_root(home.path());
        let history = root.join(HISTORY_FILE);
        create_history(&history, true, &[]);
        create_extra_profile(&root, "AAAA-WORK");
        fs::set_permissions(&history, fs::Permissions::from_mode(0o000)).unwrap();
        let (profiles, reliable) = discover_profiles(safari(), &root, &Settings::default());
        fs::set_permissions(&history, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!reliable);
        let summary: Vec<_> = profiles
            .iter()
            .map(|profile| (profile.id.as_str(), profile.name.as_str()))
            .collect();
        assert_eq!(summary, [("safari:Default", "Safari")]);
        assert_eq!(profiles[0].support_level, "unavailable");
        assert!(profiles[0]
            .note
            .as_deref()
            .is_some_and(|note| note.contains("Full Disk Access")));
    }

    #[test]
    fn discovers_named_and_unnamed_extra_profiles() {
        let home = tempfile::tempdir().unwrap();
        let root = safari_root(home.path());
        create_history(&root.join(HISTORY_FILE), true, &[]);
        let container = container_dir(&root).unwrap();
        for folder in ["AAAA-WORK", "BBBB-OTHER", "CCCC-EMPTY"] {
            let dir = container.join("Profiles").join(folder);
            fs::create_dir_all(&dir).unwrap();
            if folder != "CCCC-EMPTY" {
                create_history(&dir.join(HISTORY_FILE), true, &[]);
            }
        }
        let tabs = Connection::open(container.join("SafariTabs.db")).unwrap();
        tabs.execute_batch(
            "CREATE TABLE bookmarks (id INTEGER PRIMARY KEY, title TEXT, subtype INTEGER,
                server_id TEXT, external_uuid TEXT);
             INSERT INTO bookmarks VALUES (1, '', 2, 'DefaultProfile', 'DefaultProfile');
             INSERT INTO bookmarks VALUES (2, 'Work', 2, 'AAAA-WORK', 'other-uuid');",
        )
        .unwrap();
        drop(tabs);
        let (profiles, reliable) = discover_profiles(safari(), &root, &Settings::default());
        assert!(reliable);
        let summary: Vec<_> = profiles
            .iter()
            .map(|profile| (profile.id.as_str(), profile.name.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                ("safari:AAAA-WORK", "Work"),
                ("safari:BBBB-OTHER", "Safari profile 2"),
                ("safari:Default", "Personal"),
            ]
        );
        assert!(profiles
            .iter()
            .all(|profile| profile.support_level == "history"));
    }

    #[test]
    fn unreadable_history_is_unavailable_with_a_note() {
        if is_root() {
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let root = safari_root(home.path());
        let history = root.join(HISTORY_FILE);
        create_history(&history, true, &[]);
        fs::set_permissions(&history, fs::Permissions::from_mode(0o000)).unwrap();
        let (profiles, reliable) = discover_profiles(safari(), &root, &Settings::default());
        let db = Database::in_memory().unwrap();
        let import = import_history(
            &db,
            &Exclusions::default(),
            "Safari",
            "safari:Default",
            &root,
            0,
        );
        fs::set_permissions(&history, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!reliable);
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].id, "safari:Default");
        assert_eq!(profiles[0].support_level, "unavailable");
        assert!(profiles[0]
            .note
            .as_deref()
            .is_some_and(|note| note.contains("Full Disk Access")));
        match import {
            Err(AppError::InvalidInput(message)) => assert!(message.contains("Full Disk Access")),
            other => panic!("expected a Full Disk Access error, got {other:?}"),
        }
    }

    #[test]
    fn imports_visits_since_cutoff_skipping_failures_and_redirects() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now().timestamp();
        let recent = now - 3_600;
        let old = now - 40 * 86_400;
        create_history(
            &dir.path().join(HISTORY_FILE),
            true,
            &[
                (
                    "https://example.com/too-old",
                    Some("Old"),
                    safari_time(now - 10 * 86_400),
                    true,
                    false,
                ),
                (
                    "https://example.com/bootstrap",
                    Some(" Boot "),
                    safari_time(old) + 0.75,
                    true,
                    false,
                ),
                (
                    "https://example.com/failed",
                    Some("Failed"),
                    safari_time(recent - 2),
                    false,
                    false,
                ),
                (
                    "http://example.com/redirect",
                    None,
                    safari_time(recent - 1),
                    true,
                    true,
                ),
                (
                    "https://www.google.com/search?q=memoprism",
                    Some(""),
                    safari_time(recent),
                    true,
                    false,
                ),
            ],
        );
        let db = Database::in_memory().unwrap();
        // Rows older than the cutoff are skipped even if older ones exist
        // inside it (the bootstrap row is kept by a wider cutoff below).
        let count = import_history(
            &db,
            &Exclusions::default(),
            "Safari",
            "safari:Default",
            dir.path(),
            now - 86_400,
        )
        .unwrap();
        assert_eq!(count, 1);
        let events = imported(&db);
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.occurred_at, recent);
        assert_eq!(
            event.url.as_deref(),
            Some("https://www.google.com/search?q=memoprism")
        );
        assert_eq!(event.page_title, None);
        assert_eq!(event.search_query.as_deref(), Some("memoprism"));
        assert_eq!(event.browser_profile_id.as_deref(), Some("safari:Default"));
        assert_eq!(event.app_name, "Safari");
        assert_eq!(event.source, ActivitySource::ChromeHistory);
        assert_eq!(event.duration_seconds, 0);
        assert_eq!(event.ended_at, None);
        assert!(!event.is_bootstrap);

        let db = Database::in_memory().unwrap();
        import_history(
            &db,
            &Exclusions::default(),
            "Safari",
            "safari:Default",
            dir.path(),
            old - 1,
        )
        .unwrap();
        let events = imported(&db);
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].occurred_at, old);
        assert_eq!(events[0].page_title.as_deref(), Some("Boot"));
        assert!(events[0].is_bootstrap);
    }

    #[test]
    fn imports_older_schema_without_optional_columns() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now().timestamp();
        create_history(
            &dir.path().join(HISTORY_FILE),
            false,
            &[
                (
                    "https://example.com/a",
                    Some("A"),
                    safari_time(now - 60),
                    false,
                    false,
                ),
                (
                    "https://example.com/b",
                    Some("B"),
                    safari_time(now - 30),
                    false,
                    true,
                ),
            ],
        );
        let db = Database::in_memory().unwrap();
        let count = import_history(
            &db,
            &Exclusions::default(),
            "Safari",
            "safari:Default",
            dir.path(),
            now - 3_600,
        )
        .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn exclusions_apply_to_safari_history() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now().timestamp();
        create_history(
            &dir.path().join(HISTORY_FILE),
            true,
            &[
                (
                    "https://secret.example/page",
                    Some("Secret"),
                    safari_time(now - 60),
                    true,
                    false,
                ),
                (
                    "https://public.example/page",
                    Some("Public"),
                    safari_time(now - 30),
                    true,
                    false,
                ),
            ],
        );
        let settings = Settings {
            excluded_apps: vec!["Safari".into()],
            ..Settings::default()
        };
        let db = Database::in_memory().unwrap();
        let count = import_history(
            &db,
            &Exclusions::from_settings(&settings),
            "Safari",
            "safari:Default",
            dir.path(),
            0,
        )
        .unwrap();
        assert_eq!(count, 0);
        assert!(imported(&db).is_empty());

        let settings = Settings {
            excluded_domains: vec!["secret.example".into()],
            ..Settings::default()
        };
        let db = Database::in_memory().unwrap();
        import_history(
            &db,
            &Exclusions::from_settings(&settings),
            "Safari",
            "safari:Default",
            dir.path(),
            0,
        )
        .unwrap();
        let urls: Vec<_> = imported(&db)
            .into_iter()
            .filter_map(|event| event.url)
            .collect();
        assert_eq!(urls, ["https://public.example/page"]);
    }

    #[test]
    fn invalid_utf8_text_is_repaired_instead_of_failing_the_import() {
        let dir = tempfile::tempdir().unwrap();
        let history = dir.path().join(HISTORY_FILE);
        let now = Utc::now().timestamp();
        create_history(
            &history,
            true,
            &[(
                "https://example.com/good",
                Some("Good"),
                safari_time(now - 30),
                true,
                false,
            )],
        );
        let connection = Connection::open(&history).unwrap();
        connection
            .execute_batch(&format!(
                "INSERT INTO history_items (id, url)
                    VALUES (100, CAST(X'68747470733A2F2F6578616D706C652E636F6D2F62FF' AS TEXT));
                 INSERT INTO history_visits (history_item, visit_time, title)
                    VALUES (100, {}, CAST(X'426164FE5469746C65' AS TEXT));",
                safari_time(now - 60)
            ))
            .unwrap();
        drop(connection);
        let db = Database::in_memory().unwrap();
        let count = import_history(
            &db,
            &Exclusions::default(),
            "Safari",
            "safari:Default",
            dir.path(),
            0,
        )
        .unwrap();
        assert_eq!(count, 2);
        let events = imported(&db);
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[0].url.as_deref(),
            Some("https://example.com/b\u{FFFD}")
        );
        assert_eq!(events[0].page_title.as_deref(), Some("Bad\u{FFFD}Title"));
        assert_eq!(events[1].page_title.as_deref(), Some("Good"));
    }

    #[test]
    fn truncated_history_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let history = dir.path().join(HISTORY_FILE);
        let now = Utc::now().timestamp();
        let visits: Vec<_> = (0..200)
            .map(|index| {
                (
                    format!("https://example.com/{index}"),
                    safari_time(now - 1_000 + index),
                )
            })
            .collect();
        let visits: Vec<_> = visits
            .iter()
            .map(|(url, time)| (url.as_str(), Some("A page title"), *time, true, false))
            .collect();
        create_history(&history, true, &visits);
        Connection::open(&history)
            .unwrap()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        let full = fs::read(&history).unwrap();
        assert!(full.len() > 8_192);
        for length in [
            1,
            15,
            16,
            19,
            20,
            99,
            100,
            101,
            511,
            512,
            4_095,
            4_096,
            4_097,
            full.len() / 2,
            full.len() - 4_096,
            full.len() - 1,
        ] {
            let case = tempfile::tempdir().unwrap();
            let path = case.path().join(HISTORY_FILE);
            fs::write(&path, &full[..length]).unwrap();
            assert!(
                snapshot_history(&path).is_err(),
                "a {length}-byte snapshot was accepted"
            );
            // A normal SQLite read may tolerate some truncations; it only
            // has to return rather than panic.
            let db = Database::in_memory().unwrap();
            let _ = import_history(
                &db,
                &Exclusions::default(),
                "Safari",
                "safari:Default",
                case.path(),
                0,
            );
        }
    }

    #[test]
    fn missing_history_imports_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::in_memory().unwrap();
        let count = import_history(
            &db,
            &Exclusions::default(),
            "Safari",
            "safari:Default",
            dir.path(),
            0,
        )
        .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn locked_history_is_read_from_memory_only_while_the_wal_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let history = dir.path().join(HISTORY_FILE);
        let now = Utc::now().timestamp();
        create_history(
            &history,
            true,
            &[(
                "https://example.com/a",
                Some("A"),
                safari_time(now - 60),
                true,
                false,
            )],
        );
        // Safari holding an exclusive lock, with every commit checkpointed.
        let holder = Connection::open(&history).unwrap();
        holder
            .execute_batch(
                "PRAGMA wal_checkpoint(TRUNCATE);
                 PRAGMA locking_mode=EXCLUSIVE;
                 SELECT count(*) FROM history_items;",
            )
            .unwrap();
        let import = |db: &Database| {
            import_history(
                db,
                &Exclusions::default(),
                "Safari",
                "safari:Default",
                dir.path(),
                0,
            )
        };
        let db = Database::in_memory().unwrap();
        assert_eq!(import(&db).unwrap(), 1);

        // A commit still in the WAL must not be dropped: wait instead.
        holder
            .execute(
                "INSERT INTO history_items (url) VALUES ('https://example.com/b')",
                [],
            )
            .unwrap();
        assert!(
            fs::metadata(dir.path().join("History.db-wal"))
                .unwrap()
                .len()
                > 0
        );
        let db = Database::in_memory().unwrap();
        match import(&db) {
            Err(AppError::InvalidInput(message)) => assert!(message.contains("busy")),
            other => panic!("expected a busy error, got {other:?}"),
        }
    }
}
