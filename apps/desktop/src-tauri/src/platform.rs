use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{Arc, RwLock},
    thread,
    time::{Duration, UNIX_EPOCH},
};

#[cfg(feature = "chrome-extension")]
use std::io::Write;

use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use chrono::Utc;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
#[cfg(feature = "chrome-extension")]
use tiny_http::{Header, Method, Response, Server, StatusCode};
use url::Url;
use uuid::Uuid;

#[cfg(feature = "e2e")]
use crate::e2e::{active_window, inactive_user_seconds};
use crate::{
    capture,
    db::Database,
    error::{AppError, AppResult},
    exclusions::{self, Exclusions},
    models::{ActivityEvent, ActivitySource, ChromeProfile, CollectionStatus, Settings},
    private_browsing::{self, WindowPrivacy},
    screen_context,
};

pub(crate) mod git_commits;

const CHROME_APP_NAME: &str = "Google Chrome";

/// The Memoprism companion's add-on ID in Firefox, fixed by its manifest's
/// `browser_specific_settings.gecko.id`.
pub const FIREFOX_EXTENSION_ID: &str = "companion@memoprism-extension";

pub(crate) const MAX_HISTORICAL_VISIT_SECONDS: i64 = 12 * 60 * 60;
const CONTINUOUS_HISTORY_LOOKBACK_DAYS: i64 = 2;
const EDITOR_HISTORY_LOOKBACK_DAYS: i64 = 7;
const LOCAL_CONTEXT_POLL_SECONDS: u64 = 30;
const MAX_EDITOR_EVENTS_PER_SCAN: usize = 500;
const MAX_ACTIVE_EDITOR_WORKSPACES: usize = 5;
pub(crate) const MAX_HISTORY_SNAPSHOT_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Default)]
pub struct RuntimeStatus {
    pub accessibility_available: bool,
    pub accessibility_message: Option<String>,
}

/// How a browser stores its profiles and history on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryFormat {
    /// Chrome's layout: a `Local State` file listing profiles under
    /// `profile.info_cache`, and one folder per profile holding `History`.
    Chromium,
    /// `profiles.ini` listing profile folders, each holding `places.sqlite`.
    Firefox,
    /// One `History.db` for the user, readable only with Full Disk Access.
    Safari,
}

/// A browser whose local history Memoprism can import.
#[derive(Debug, PartialEq, Eq)]
pub struct Browser {
    /// Stable key, used as the profile-id prefix and sent to the UI.
    pub key: &'static str,
    /// The macOS app name, as foreground capture and exclusions see it.
    pub app_name: &'static str,
    pub format: HistoryFormat,
    /// The browser's data folder, relative to the home folder.
    data_dir: &'static str,
    /// Whether the Memoprism companion extension is supported here, and so whether
    /// its native messaging host is registered in this browser.
    pub extension: bool,
}

/// Chrome comes first and keeps bare profile ids ("Default", "Profile 1"), so
/// selections saved before other browsers were supported stay valid. Every
/// other browser's ids are `<key>:<folder>`, e.g. `brave:Default`.
pub const BROWSERS: &[Browser] = &[
    Browser {
        key: "chrome",
        app_name: CHROME_APP_NAME,
        format: HistoryFormat::Chromium,
        data_dir: "Library/Application Support/Google/Chrome",
        extension: true,
    },
    Browser {
        key: "brave",
        app_name: "Brave Browser",
        format: HistoryFormat::Chromium,
        data_dir: "Library/Application Support/BraveSoftware/Brave-Browser",
        extension: true,
    },
    Browser {
        key: "edge",
        app_name: "Microsoft Edge",
        format: HistoryFormat::Chromium,
        data_dir: "Library/Application Support/Microsoft Edge",
        extension: true,
    },
    Browser {
        key: "arc",
        app_name: "Arc",
        format: HistoryFormat::Chromium,
        data_dir: "Library/Application Support/Arc/User Data",
        extension: false,
    },
    Browser {
        key: "vivaldi",
        app_name: "Vivaldi",
        format: HistoryFormat::Chromium,
        data_dir: "Library/Application Support/Vivaldi",
        extension: false,
    },
    Browser {
        key: "chromium",
        app_name: "Chromium",
        format: HistoryFormat::Chromium,
        data_dir: "Library/Application Support/Chromium",
        extension: false,
    },
    Browser {
        key: "firefox",
        app_name: "Firefox",
        format: HistoryFormat::Firefox,
        data_dir: "Library/Application Support/Firefox",
        extension: true,
    },
    Browser {
        key: "safari",
        app_name: "Safari",
        format: HistoryFormat::Safari,
        data_dir: "Library/Safari",
        extension: false,
    },
];

impl Browser {
    /// The browser's data folder, whether or not it exists.
    pub fn root(&self) -> Option<PathBuf> {
        dirs::home_dir().map(|home| home.join(self.data_dir))
    }

    /// Where this browser looks for native messaging host manifests.
    pub fn native_hosts_dir(&self) -> Option<PathBuf> {
        if !self.extension {
            return None;
        }
        match self.format {
            HistoryFormat::Chromium => self.root().map(|root| root.join("NativeMessagingHosts")),
            HistoryFormat::Firefox => dirs::home_dir()
                .map(|home| home.join("Library/Application Support/Mozilla/NativeMessagingHosts")),
            HistoryFormat::Safari => None,
        }
    }

    /// The files whose size and modification time change when a profile's
    /// history does; the continuous backfill polls them.
    pub fn history_files(&self, profile_path: &Path) -> Vec<PathBuf> {
        let names: &[&str] = match self.format {
            HistoryFormat::Chromium => &["History", "History-wal", "History-journal"],
            HistoryFormat::Firefox => &["places.sqlite", "places.sqlite-wal"],
            HistoryFormat::Safari => &["History.db", "History.db-wal"],
        };
        names.iter().map(|name| profile_path.join(name)).collect()
    }

    pub(crate) fn profile_id(&self, directory: &str) -> String {
        if self.key == "chrome" {
            directory.to_string()
        } else {
            format!("{}:{directory}", self.key)
        }
    }
}

/// Where each browser that runs the companion extension looks for native
/// messaging host manifests. Chrome is always listed first; the others only
/// when installed, so Memoprism does not create folders for absent browsers.
pub fn native_messaging_host_dirs() -> Vec<(&'static Browser, PathBuf)> {
    BROWSERS
        .iter()
        .enumerate()
        .filter(|(index, browser)| *index == 0 || browser.root().is_some_and(|root| root.is_dir()))
        .filter_map(|(_, browser)| browser.native_hosts_dir().map(|dir| (browser, dir)))
        .collect()
}

/// When the companion extension was last heard from, per browser key. Used
/// to avoid counting a browser's foreground time twice while its extension
/// is already timing the active tab.
static EXTENSION_SEEN: std::sync::Mutex<Option<HashMap<&'static str, i64>>> =
    std::sync::Mutex::new(None);

/// Records that the extension running in `reported_browser`, bound to
/// `profile_id`, is active. Coverage is recorded only when Memoprism keeps that
/// extension's events: the profile is selected, and the browser it runs in is
/// the profile's own. Otherwise the browser's foreground time stays counted.
#[cfg_attr(not(any(feature = "chrome-extension", test)), allow(dead_code))]
fn note_extension_profile(settings: &Settings, profile_id: &str, reported_browser: &str, at: i64) {
    if !settings
        .selected_chrome_profiles
        .iter()
        .any(|id| id == profile_id)
    {
        return;
    }
    let browser = browser_for_profile_id(profile_id);
    if !browser.extension || browser.key != reported_browser {
        return;
    }
    let mut seen = EXTENSION_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    seen.get_or_insert_with(HashMap::new)
        .insert(browser.key, at);
}

/// Whether the extension in the browser named `app_name` reported recently.
fn extension_covers(app_name: &str, now: i64) -> bool {
    let Some(browser) = BROWSERS
        .iter()
        .find(|browser| browser.app_name.eq_ignore_ascii_case(app_name))
    else {
        return false;
    };
    EXTENSION_SEEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|seen| seen.get(browser.key))
        .is_some_and(|seen| now - seen < 120)
}

/// The browser a stored profile id belongs to. Ids without a known prefix
/// are Chrome's, including every id saved before other browsers existed.
pub fn browser_for_profile_id(profile_id: &str) -> &'static Browser {
    profile_id
        .split_once(':')
        .and_then(|(key, _)| {
            BROWSERS
                .iter()
                .find(|browser| browser.key != "chrome" && browser.key == key)
        })
        .unwrap_or(&BROWSERS[0])
}

pub fn discover_chrome_profiles(db: &Database) -> AppResult<Vec<ChromeProfile>> {
    if dirs::home_dir().is_none() {
        return Err(AppError::InvalidInput(
            "Home directory is unavailable".into(),
        ));
    }
    let settings = db.settings()?;
    let mut persisted = Vec::new();
    let mut result = Vec::new();
    // Browsers whose profile list was read reliably: either it listed
    // profiles, or the browser is not installed at all.
    let mut listed = HashSet::new();
    for browser in BROWSERS {
        let Some(root) = browser.root().filter(|root| root.is_dir()) else {
            listed.insert(browser.key);
            continue;
        };
        let (profiles, read_list) = match browser.format {
            HistoryFormat::Chromium => discover_browser_profiles(browser, &root, &settings),
            HistoryFormat::Firefox => {
                crate::browser_history::firefox::discover_profiles(browser, &root, &settings)
            }
            HistoryFormat::Safari => {
                crate::browser_history::safari::discover_profiles(browser, &root, &settings)
            }
        };
        if read_list {
            listed.insert(browser.key);
        }
        for profile in profiles {
            persisted.push((
                profile.id.clone(),
                profile.name.clone(),
                profile.path.clone(),
            ));
            result.push(profile);
        }
    }
    // A browser's stale rows are pruned only when its profile list was read;
    // the Default-only fallback must not forget other profiles because of a
    // momentarily unreadable file.
    db.save_chrome_profiles(&persisted, |id| {
        listed.contains(browser_for_profile_id(id).key)
    })?;
    Ok(result)
}

/// One browser's profiles, and whether its `Local State` profile list was
/// read (rather than falling back to `Default`).
fn discover_browser_profiles(
    browser: &Browser,
    root: &Path,
    settings: &Settings,
) -> (Vec<ChromeProfile>, bool) {
    let local_state = fs::read_to_string(root.join("Local State")).unwrap_or_default();
    let parsed: serde_json::Value = serde_json::from_str(&local_state).unwrap_or_default();
    let info = parsed
        .pointer("/profile/info_cache")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let read_list = !info.is_empty();
    let profile = |directory: &str, name: String, metadata: &serde_json::Value| {
        let path = root.join(directory);
        let id = browser.profile_id(directory);
        ChromeProfile {
            selected: settings.selected_chrome_profiles.contains(&id),
            avatar_url: chrome_profile_avatar(&path, metadata),
            account: metadata
                .get("user_name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|account| !account.is_empty())
                .map(str::to_string),
            color: chrome_profile_color(metadata),
            id,
            name,
            path: path.to_string_lossy().into_owned(),
            support_level: "history_and_live_tab".into(),
            browser: browser.key.into(),
            browser_name: browser.app_name.into(),
            note: None,
        }
    };
    let mut result = Vec::new();
    for (directory, metadata) in &info {
        // Local State is the browser's file, not ours: a profile folder is
        // one path component inside the user-data folder.
        if Path::new(directory).components().count() != 1
            || !root.join(directory).join("History").exists()
        {
            continue;
        }
        let name = metadata
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(directory)
            .to_string();
        result.push(profile(directory, name, metadata));
    }
    // Local State occasionally omits info_cache; Default still exists.
    if result.is_empty() && root.join("Default").join("History").exists() {
        result.push(profile(
            "Default",
            "Default".into(),
            &serde_json::Value::Null,
        ));
    }
    result.sort_by(|left, right| left.id.cmp(&right.id));
    (result, read_list)
}

const MAX_PROFILE_PICTURE_BYTES: u64 = 512 * 1024;

/// The Google account photo Chrome keeps in the profile folder, unless the
/// person picked one of Chrome's built-in avatars instead. Those live inside
/// Chrome's resources, so the UI falls back to a coloured initial.
fn chrome_profile_avatar(profile_dir: &Path, metadata: &serde_json::Value) -> Option<String> {
    let flag = |key: &str| metadata.get(key).and_then(|v| v.as_bool());
    if flag("is_using_default_avatar") == Some(false) && flag("use_gaia_picture") != Some(true) {
        return None;
    }
    let file_name = metadata
        .get("gaia_picture_file_name")
        .and_then(|v| v.as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("Google Profile Picture.png");
    // Local State is Chrome's file, not ours: never follow it out of the folder.
    if Path::new(file_name).components().count() != 1 {
        return None;
    }
    let picture = profile_dir.join(file_name);
    let meta = fs::metadata(&picture).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_PROFILE_PICTURE_BYTES {
        return None;
    }
    let bytes = fs::read(&picture).ok()?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

/// Chrome stores the profile colour as a signed 32-bit ARGB integer.
fn chrome_profile_color(metadata: &serde_json::Value) -> Option<String> {
    let value = ["profile_highlight_color", "default_avatar_fill_color"]
        .iter()
        .find_map(|key| metadata.get(*key).and_then(|v| v.as_i64()))?;
    Some(format!("#{:06x}", (value as u32) & 0x00ff_ffff))
}

/// Imports selected browser history (bootstrap, manual re-import and the
/// continuous backfill). Nothing is imported while capture is paused or when
/// the browser itself is an excluded app; excluded sites, titles and times
/// (including past pauses) are skipped visit by visit.
///
/// One unreadable profile (a busy database, Safari without Full Disk Access)
/// does not stop the others. The call fails only when nothing could be
/// imported and a failure came from a browser other than Safari: Safari's
/// permission state is shown in the profile picker instead, so it must never
/// block onboarding or a re-import.
pub fn import_selected_chrome_history(db: &Database, lookback_days: i64) -> AppResult<usize> {
    let outcome = import_selected_profiles(db, lookback_days, None)?;
    match outcome.first_blocking_error {
        Some(error) if !outcome.any_ok => Err(error),
        _ => Ok(outcome.imported),
    }
}

struct ImportOutcome {
    imported: usize,
    any_ok: bool,
    /// Profiles whose import failed, so the backfill retries them.
    failed: HashSet<String>,
    first_blocking_error: Option<AppError>,
}

fn import_selected_profiles(
    db: &Database,
    lookback_days: i64,
    only: Option<&HashSet<String>>,
) -> AppResult<ImportOutcome> {
    let mut outcome = ImportOutcome {
        imported: 0,
        any_ok: false,
        failed: HashSet::new(),
        first_blocking_error: None,
    };
    let now = Utc::now().timestamp();
    let settings = db.settings()?;
    if capture::is_paused(&settings, now) {
        outcome.any_ok = true;
        return Ok(outcome);
    }
    let exclusions = Exclusions::from_settings(&settings);
    let cutoff = now - lookback_days.max(0) * 86_400;
    for (profile_id, profile_path) in db.selected_profile_paths()? {
        if only.is_some_and(|only| !only.contains(&profile_id)) {
            continue;
        }
        let browser = browser_for_profile_id(&profile_id);
        let result = match browser.format {
            HistoryFormat::Chromium => import_chrome_history(
                db,
                &exclusions,
                browser.app_name,
                &profile_id,
                &profile_path.join("History"),
                cutoff,
            ),
            HistoryFormat::Firefox => crate::browser_history::firefox::import_history(
                db,
                &exclusions,
                browser.app_name,
                &profile_id,
                &profile_path,
                cutoff,
            ),
            HistoryFormat::Safari => crate::browser_history::safari::import_history(
                db,
                &exclusions,
                browser.app_name,
                &profile_id,
                &profile_path,
                cutoff,
            ),
        };
        match result {
            Ok(count) => {
                outcome.imported += count;
                outcome.any_ok = true;
            }
            Err(error) => {
                eprintln!("history import for {profile_id} failed: {error}");
                outcome.failed.insert(profile_id);
                if browser.format != HistoryFormat::Safari {
                    outcome.first_blocking_error.get_or_insert(error);
                }
            }
        }
    }
    Ok(outcome)
}

fn import_chrome_history(
    db: &Database,
    exclusions: &Exclusions,
    app_name: &str,
    profile_id: &str,
    source: &Path,
    cutoff: i64,
) -> AppResult<usize> {
    if !source.exists() || exclusions.excludes_app(app_name) {
        return Ok(0);
    }
    let connection = open_chrome_history(source)?;
    let chrome_cutoff = (cutoff + 11_644_473_600) * 1_000_000;
    let has_visit_duration = connection.query_row(
        "SELECT EXISTS(
                SELECT 1 FROM pragma_table_info('visits') WHERE name='visit_duration'
             )",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    let visit_duration = if has_visit_duration {
        "v.visit_duration"
    } else {
        "0"
    };
    let mut statement = connection.prepare(&format!(
        "SELECT u.url,u.title,v.visit_time,{visit_duration}
             FROM visits v JOIN urls u ON u.id=v.url
             WHERE v.visit_time>=?1 ORDER BY v.visit_time"
    ))?;
    let rows = statement.query_map([chrome_cutoff], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    let now = Utc::now().timestamp();
    let mut events = Vec::new();
    for row in rows {
        let (url, title, chrome_time, chrome_duration) = row?;
        let occurred_at = chrome_time / 1_000_000 - 11_644_473_600;
        let reported_duration = chrome_duration.max(0) / 1_000_000;
        let duration_seconds = if reported_duration <= MAX_HISTORICAL_VISIT_SECONDS
            && reported_duration <= now.saturating_sub(occurred_at)
        {
            reported_duration
        } else {
            0
        };
        let search_query = search_query_unless_excluded(&url, exclusions);
        let event = ActivityEvent {
            id: None,
            occurred_at,
            ended_at: (duration_seconds > 0).then(|| occurred_at.saturating_add(duration_seconds)),
            duration_seconds,
            app_name: app_name.into(),
            window_title: None,
            url: Some(url.clone()),
            page_title: nonempty(title),
            search_query,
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

fn open_chrome_history(source: &Path) -> AppResult<Connection> {
    let connection =
        Connection::open_with_flags(source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_millis(250))?;
    match connection.query_row("PRAGMA schema_version", [], |row| row.get::<_, i64>(0)) {
        Ok(_) => Ok(connection),
        Err(rusqlite::Error::SqliteFailure(error, _))
            if matches!(
                error.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            // Chrome can retain an exclusive lock even between commits. Its
            // rollback-journal database can still be read as a stable image
            // without copying unfiltered history to a temporary disk file.
            snapshot_chrome_history(source)
        }
        Err(error) => Err(error.into()),
    }
}

fn snapshot_chrome_history(source: &Path) -> AppResult<Connection> {
    let unavailable =
        || AppError::InvalidInput("Browser history is currently busy; import will retry.".into());
    let journal = source.with_file_name("History-journal");
    let wal = source.with_file_name("History-wal");
    let journal_idle = || -> AppResult<bool> {
        match fs::File::open(&journal) {
            Ok(file) => {
                let mut header = Vec::new();
                file.take(8).read_to_end(&mut header)?;
                Ok(header.iter().all(|byte| *byte == 0))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error.into()),
        }
    };
    let before = file_signature(source).ok_or_else(unavailable)?;
    let journal_before = file_signature(&journal);
    // A locked WAL database cannot be safely reconstructed from the main file.
    // Wait for a normal SQLite read rather than dropping committed WAL rows.
    if before.0 == 0
        || before.0 > MAX_HISTORY_SNAPSHOT_BYTES
        || file_signature(&wal).is_some_and(|sig| sig.0 > 0)
        || !journal_idle()?
    {
        return Err(unavailable());
    }
    let mut bytes = Vec::new();
    fs::File::open(source)?
        .take(MAX_HISTORY_SNAPSHOT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if file_signature(source) != Some(before)
        || file_signature(&journal) != journal_before
        || file_signature(&wal).is_some_and(|sig| sig.0 > 0)
        || !journal_idle()?
        || bytes.len() as u64 != before.0
        || bytes.get(..16) != Some(b"SQLite format 3\0")
        || bytes.get(18..20) != Some(&[1, 1])
    {
        return Err(unavailable());
    }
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

/// Keeps the local timeline fresh without requiring the Chrome extension or an
/// editor-specific extension. Chrome is backfilled from its selected local
/// History databases, while supported editors contribute metadata from their
/// own Local History indexes. File contents and Local History snapshots are
/// never opened.
pub fn start_local_metadata_collectors(db: Arc<Database>) {
    start_continuous_chrome_history(db.clone());
    start_editor_history_collector(db);
}

type HistorySignature = Vec<(PathBuf, u64, u128)>;

/// Polls each selected profile's history files and re-imports only the
/// profiles whose files changed. A profile whose import failed keeps its old
/// signature, so it is retried on the next poll even if its files are idle.
fn start_continuous_chrome_history(db: Arc<Database>) {
    thread::spawn(move || {
        let mut imported: HashMap<String, HistorySignature> = HashMap::new();
        loop {
            if !crate::license::active() {
                return;
            }
            let capture_allowed = db
                .settings()
                .map(|settings| capture::capture_allowed(&settings, Utc::now().timestamp()))
                .unwrap_or(false);
            if capture_allowed {
                if let Ok(current) = selected_history_signatures(&db) {
                    imported.retain(|id, _| current.contains_key(id));
                    let changed = changed_profiles(&current, &imported);
                    if !changed.is_empty() {
                        match import_selected_profiles(
                            &db,
                            CONTINUOUS_HISTORY_LOOKBACK_DAYS,
                            Some(&changed),
                        ) {
                            Ok(outcome) => {
                                for id in changed.difference(&outcome.failed) {
                                    imported.insert(id.clone(), current[id].clone());
                                }
                            }
                            Err(error) => {
                                eprintln!("continuous browser history backfill failed: {error}")
                            }
                        }
                    }
                }
            }
            thread::sleep(Duration::from_secs(LOCAL_CONTEXT_POLL_SECONDS));
        }
    });
}

/// Selected profiles whose history files exist and differ from what was
/// last imported successfully.
fn changed_profiles(
    current: &HashMap<String, HistorySignature>,
    imported: &HashMap<String, HistorySignature>,
) -> HashSet<String> {
    current
        .iter()
        .filter(|(id, signature)| !signature.is_empty() && imported.get(*id) != Some(*signature))
        .map(|(id, _)| id.clone())
        .collect()
}

fn selected_history_signatures(db: &Database) -> AppResult<HashMap<String, HistorySignature>> {
    let mut signatures = HashMap::new();
    for (profile_id, profile_path) in db.selected_profile_paths()? {
        let mut signature = HistorySignature::new();
        for path in browser_for_profile_id(&profile_id).history_files(&profile_path) {
            if let Some((len, modified)) = file_signature(&path) {
                signature.push((path, len, modified));
            }
        }
        signatures.insert(profile_id, signature);
    }
    Ok(signatures)
}

fn start_editor_history_collector(db: Arc<Database>) {
    thread::spawn(move || {
        let mut observed_indexes = HashMap::new();
        let mut last_git_scan: Option<std::time::Instant> = None;
        loop {
            if !crate::license::active() {
                return;
            }
            let settings = db.settings().unwrap_or_default();
            if capture::capture_allowed(&settings, Utc::now().timestamp()) {
                if let Err(error) = import_editor_history(
                    &db,
                    &Exclusions::from_settings(&settings),
                    &mut observed_indexes,
                ) {
                    eprintln!("local editor activity import failed: {error}");
                }
                if settings.git_context_enabled
                    && last_git_scan.is_none_or(|at| at.elapsed() >= git_commits::SCAN_INTERVAL)
                {
                    last_git_scan = Some(std::time::Instant::now());
                    if let Err(error) = git_commits::import(&db, &settings) {
                        eprintln!("git commit metadata import failed: {error}");
                    }
                }
            }
            if !settings.git_context_enabled {
                last_git_scan = None;
            }
            thread::sleep(Duration::from_secs(LOCAL_CONTEXT_POLL_SECONDS));
        }
    });
}

#[derive(Debug, Clone)]
struct EditorInstallation {
    app_name: &'static str,
    user_data: PathBuf,
}

#[derive(Debug, Clone)]
struct EditorWorkspace {
    name: String,
    path: PathBuf,
}

#[derive(serde::Deserialize)]
struct EditorWorkspaceIndex {
    folder: Option<String>,
}

#[derive(serde::Deserialize)]
struct EditorHistoryIndex {
    resource: String,
    #[serde(default)]
    entries: Vec<EditorHistoryEntry>,
}

#[derive(serde::Deserialize)]
struct EditorHistoryEntry {
    timestamp: i64,
}

pub(crate) type FileSignature = (u64, u128);

fn editor_installations() -> Vec<EditorInstallation> {
    let Some(application_support) =
        dirs::home_dir().map(|home| home.join("Library/Application Support"))
    else {
        return Vec::new();
    };
    [
        ("Visual Studio Code", "Code"),
        ("Cursor", "Cursor"),
        ("Cortex Code", "Cortex Code"),
    ]
    .into_iter()
    .map(|(app_name, directory)| EditorInstallation {
        app_name,
        user_data: application_support.join(directory).join("User"),
    })
    .filter(|installation| installation.user_data.is_dir())
    .collect()
}

fn import_editor_history(
    db: &Database,
    exclusions: &Exclusions,
    observed_indexes: &mut HashMap<PathBuf, FileSignature>,
) -> AppResult<usize> {
    let cutoff_ms = (Utc::now().timestamp() - EDITOR_HISTORY_LOOKBACK_DAYS * 86_400) * 1_000;
    let mut candidates = Vec::new();

    for installation in editor_installations() {
        if exclusions.excludes_app(installation.app_name) {
            continue;
        }
        let workspaces = discover_editor_workspaces(&installation.user_data);
        if workspaces.is_empty() {
            continue;
        }
        let history_root = installation.user_data.join("History");
        let Ok(history_directories) = fs::read_dir(history_root) else {
            continue;
        };
        for directory in history_directories.flatten() {
            let index_path = directory.path().join("entries.json");
            let Some(signature) = file_signature(&index_path) else {
                continue;
            };
            if observed_indexes.get(&index_path) == Some(&signature) {
                continue;
            }
            if let Ok(events) =
                parse_editor_history(&index_path, installation.app_name, &workspaces, cutoff_ms)
            {
                candidates.extend(events);
            }
            observed_indexes.insert(index_path, signature);
        }
    }

    ingest_editor_events(db, exclusions, candidates)
}

/// Stores the newest editor signals that no exclusion (app, title or time)
/// matches.
fn ingest_editor_events(
    db: &Database,
    exclusions: &Exclusions,
    mut candidates: Vec<ActivityEvent>,
) -> AppResult<usize> {
    candidates.retain(|event| !exclusions.matches_event(event));
    candidates.sort_by_key(|event| std::cmp::Reverse(event.occurred_at));
    candidates.truncate(MAX_EDITOR_EVENTS_PER_SCAN);
    let mut imported = 0;
    for event in candidates {
        if db.insert_event(&event, &fingerprint(&event))? {
            imported += 1;
        }
    }
    Ok(imported)
}

fn discover_editor_workspaces(user_data: &Path) -> Vec<EditorWorkspace> {
    let workspace_storage = user_data.join("workspaceStorage");
    let Ok(entries) = fs::read_dir(workspace_storage) else {
        return Vec::new();
    };
    let home = dirs::home_dir();
    let mut workspaces = entries
        .flatten()
        .filter_map(|entry| fs::read(entry.path().join("workspace.json")).ok())
        .filter_map(|bytes| serde_json::from_slice::<EditorWorkspaceIndex>(&bytes).ok())
        .filter_map(|index| index.folder)
        .filter_map(|value| Url::parse(&value).ok())
        .filter_map(|url| url.to_file_path().ok())
        .filter(|path| path.is_dir() && is_project_root(path, home.as_deref()))
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().trim().to_string();
            (!name.is_empty()).then_some(EditorWorkspace { name, path })
        })
        .collect::<Vec<_>>();
    workspaces.sort_by(|left, right| {
        right
            .path
            .as_os_str()
            .len()
            .cmp(&left.path.as_os_str().len())
    });
    workspaces.dedup_by(|left, right| left.path == right.path);
    workspaces
}

/// Whether an editor workspace folder can stand for a project. The home folder
/// and its ancestors cannot: opened as a workspace, they would turn every file
/// under them, editor settings and app data included, into project work.
fn is_project_root(path: &Path, home: Option<&Path>) -> bool {
    path.parent().is_some() && !home.is_some_and(|home| home.starts_with(path))
}

/// Returns recent Git working-tree paths from the editor's most recently active
/// local workspace. This reads only workspace and Git metadata; file contents
/// are never opened. The result lets foreground editor activity remain useful
/// when Accessibility window titles or editor Local History are unavailable.
pub fn recent_editor_workspace_changes(
    settings: &Settings,
    app_name: &str,
    since: i64,
    limit: usize,
) -> Vec<String> {
    recent_editor_workspace(settings, app_name, since, limit)
        .map(|(_, changes)| changes.into_iter().map(|(_, path)| path).collect())
        .unwrap_or_default()
}

/// The most recently active editor workspace with changes since `since`: its
/// folder name (as editor window titles show it) and its changed files with
/// their modification times, newest first.
pub fn recent_editor_workspace(
    settings: &Settings,
    app_name: &str,
    since: i64,
    limit: usize,
) -> Option<(String, Vec<(i64, String)>)> {
    let rules = Exclusions::from_settings(settings);
    if limit == 0
        || !capture::capture_allowed(settings, Utc::now().timestamp())
        || rules.excludes_app(app_name)
    {
        return None;
    }
    let installation = editor_installations()
        .into_iter()
        .find(|installation| exclusions::same_app(app_name, installation.app_name))?;
    active_editor_workspaces(&installation.user_data, since, &rules)
        .into_iter()
        .find_map(|workspace| {
            let name = workspace.file_name()?.to_string_lossy().into_owned();
            let changes = git_workspace_changes(&workspace, since, limit, &rules);
            (!changes.is_empty()).then_some((name, changes))
        })
}

/// Local folders of the editor's workspaces active since `since` outside
/// excluded times, most recently active first, at most
/// [`MAX_ACTIVE_EDITOR_WORKSPACES`]. The only repositories Memoprism reads Git
/// metadata from.
fn active_editor_workspaces(user_data: &Path, since: i64, rules: &Exclusions) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(user_data.join("workspaceStorage")) else {
        return Vec::new();
    };
    let home = dirs::home_dir();
    let since_nanos = (since.max(0) as u128).saturating_mul(1_000_000_000);
    let mut workspaces = entries
        .flatten()
        .filter_map(|entry| {
            let activity = file_signature(&entry.path().join("state.vscdb"))
                .or_else(|| file_signature(&entry.path().join("workspace.json")))?
                .1;
            if activity < since_nanos || rules.excludes_timestamp((activity / 1_000_000_000) as i64)
            {
                return None;
            }
            let index = fs::read(entry.path().join("workspace.json")).ok()?;
            let folder = serde_json::from_slice::<EditorWorkspaceIndex>(&index)
                .ok()?
                .folder?;
            let path = Url::parse(&folder).ok()?.to_file_path().ok()?;
            (path.is_dir() && is_project_root(&path, home.as_deref())).then_some((activity, path))
        })
        .collect::<Vec<_>>();
    workspaces.sort_by_key(|(activity, _)| std::cmp::Reverse(*activity));
    workspaces
        .into_iter()
        .take(MAX_ACTIVE_EDITOR_WORKSPACES)
        .map(|(_, path)| path)
        .collect()
}

/// Memoprism's own windows (bundled app or dev binary). Looking at Memoprism is not
/// working on a project, so they are neither recorded nor used for threads.
pub(crate) fn is_memoprism_app(app_name: &str, bundle_id: Option<&str>) -> bool {
    let name = app_name.trim();
    name.eq_ignore_ascii_case("Memoprism")
        || name.eq_ignore_ascii_case("memoprism-desktop")
        || bundle_id.is_some_and(|id| id.trim().eq_ignore_ascii_case("com.memoprism.desktop"))
}

pub(crate) fn reopenable_web_url(value: &str) -> AppResult<Url> {
    let parsed = Url::parse(value.trim())
        .map_err(|_| AppError::InvalidInput("The resource URL is invalid.".into()))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(AppError::InvalidInput(
            "Only HTTP and HTTPS resources without credentials can be reopened.".into(),
        ));
    }
    Ok(parsed)
}

pub(crate) fn normalized_application_name(value: &str) -> AppResult<String> {
    let app_name = value.trim();
    if app_name.is_empty()
        || app_name.chars().count() > 128
        || value.chars().any(char::is_control)
        || app_name.contains(['/', '\\'])
        || app_name.starts_with('-')
        || matches!(app_name, "." | "..")
    {
        return Err(AppError::InvalidInput(
            "The application name is invalid.".into(),
        ));
    }
    Ok(match app_name {
        "Code" => "Visual Studio Code".into(),
        _ => app_name.into(),
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn open_native_application(app_name: &str) -> AppResult<std::process::ExitStatus> {
    Ok(Command::new("/usr/bin/open")
        .args(["-a", app_name])
        .status()?)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn open_native_application(_app_name: &str) -> AppResult<std::process::ExitStatus> {
    Err(AppError::InvalidInput(
        "Opening native applications is currently supported only on macOS.".into(),
    ))
}

/// Shows the Mac's own window for choosing a file or folder. `None` when the
/// user cancels. The path is only returned: nothing here opens it.
#[cfg(target_os = "macos")]
pub(crate) fn choose_path(folder: bool) -> AppResult<Option<String>> {
    let choose = if folder {
        "POSIX path of (choose folder with prompt \"Choose a folder for this project\")"
    } else {
        "POSIX path of (choose file with prompt \"Choose a file to add to this project\")"
    };
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", "tell current application to activate", "-e", choose])
        .output()?;
    chosen_path(output.status.success(), &output.stdout, &output.stderr)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn choose_path(_folder: bool) -> AppResult<Option<String>> {
    Err(AppError::InvalidInput(
        "Type the path instead. Choosing a file is available only on macOS.".into(),
    ))
}

/// Reads what the chooser printed: a path, or AppleScript error -128, which
/// is the user pressing Cancel.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn chosen_path(success: bool, stdout: &[u8], stderr: &[u8]) -> AppResult<Option<String>> {
    if !success {
        return if String::from_utf8_lossy(stderr).contains("-128") {
            Ok(None)
        } else {
            Err(AppError::InvalidInput(
                "The window for choosing didn't open. Type the path instead.".into(),
            ))
        };
    }
    let printed = String::from_utf8_lossy(stdout);
    let path = printed.strip_suffix('\n').unwrap_or(&printed);
    // A folder comes back with a slash at the end.
    let path = match path.trim_end_matches('/') {
        "" => path,
        trimmed => trimmed,
    };
    Ok((!path.is_empty()).then(|| path.to_string()))
}

#[cfg(target_os = "macos")]
pub(crate) fn open_external_url(url: &str) -> std::io::Result<std::process::ExitStatus> {
    Command::new("/usr/bin/open").arg(url).status()
}

#[cfg(target_os = "windows")]
pub(crate) fn open_external_url(url: &str) -> std::io::Result<std::process::ExitStatus> {
    Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .status()
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn open_external_url(url: &str) -> std::io::Result<std::process::ExitStatus> {
    Command::new("xdg-open").arg(url).status()
}

fn git_workspace_changes(
    workspace: &Path,
    since: i64,
    limit: usize,
    rules: &Exclusions,
) -> Vec<(i64, String)> {
    let root_output = Command::new("git")
        .args(["-C"])
        .arg(workspace)
        .args(["rev-parse", "--show-toplevel"])
        .output();
    let Ok(root_output) = root_output else {
        return Vec::new();
    };
    if !root_output.status.success() {
        return Vec::new();
    }
    let root = PathBuf::from(String::from_utf8_lossy(&root_output.stdout).trim());
    if !root.is_dir() {
        return Vec::new();
    }

    let commands: [&[&str]; 3] = [
        &["diff", "--name-only", "-z", "--"],
        &["diff", "--cached", "--name-only", "-z", "--"],
        &["ls-files", "--others", "--exclude-standard", "-z", "--"],
    ];
    let mut seen = HashSet::new();
    let mut changes = Vec::new();
    for arguments in commands {
        let output = Command::new("git")
            .args(["-C"])
            .arg(&root)
            .args(arguments)
            .output();
        let Ok(output) = output else { continue };
        if !output.status.success() {
            continue;
        }
        for raw_path in output.stdout.split(|byte| *byte == 0) {
            if raw_path.is_empty() {
                continue;
            }
            let path = String::from_utf8_lossy(raw_path);
            let Some(relative) = safe_editor_relative_path(Path::new(path.as_ref())) else {
                continue;
            };
            if !seen.insert(relative.clone()) {
                continue;
            }
            let modified = fs::metadata(root.join(&relative))
                .ok()
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
                .map(|value| value.as_secs() as i64)
                .unwrap_or_default();
            if modified >= since && !rules.excludes_timestamp(modified) {
                changes.push((modified, relative));
            }
        }
    }
    changes.sort_by_key(|(modified, path)| (std::cmp::Reverse(*modified), path.clone()));
    changes.truncate(limit);
    changes
}

fn parse_editor_history(
    index_path: &Path,
    app_name: &str,
    workspaces: &[EditorWorkspace],
    cutoff_ms: i64,
) -> AppResult<Vec<ActivityEvent>> {
    let index: EditorHistoryIndex = serde_json::from_slice(&fs::read(index_path)?)?;
    let resource = Url::parse(&index.resource)
        .ok()
        .and_then(|url| url.to_file_path().ok())
        .ok_or_else(|| {
            AppError::InvalidInput("Editor history resource is not a local file.".into())
        })?;
    let workspace = workspaces
        .iter()
        .find(|workspace| resource.starts_with(&workspace.path))
        .ok_or_else(|| {
            AppError::InvalidInput("Editor history is outside a known workspace.".into())
        })?;
    let relative = resource
        .strip_prefix(&workspace.path)
        .ok()
        .and_then(safe_editor_relative_path)
        .ok_or_else(|| AppError::InvalidInput("Editor history path is excluded.".into()))?;
    let title = format!("{} — {relative}", workspace.name);
    let now_ms = Utc::now().timestamp_millis();

    Ok(index
        .entries
        .into_iter()
        .filter(|entry| entry.timestamp >= cutoff_ms && entry.timestamp <= now_ms + 300_000)
        .map(|entry| ActivityEvent {
            id: None,
            occurred_at: entry.timestamp / 1_000,
            ended_at: None,
            duration_seconds: 0,
            app_name: app_name.into(),
            window_title: Some(title.clone()),
            url: None,
            page_title: Some(relative.clone()),
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::EditorHistory,
            is_bootstrap: false,
        })
        .collect())
}

fn safe_editor_relative_path(path: &Path) -> Option<String> {
    let blocked_directories = ["node_modules", "target", "dist", "build", "vendor"];
    let mut parts = Vec::new();
    for component in path.components() {
        let Component::Normal(value) = component else {
            return None;
        };
        let value = value.to_string_lossy();
        if value.starts_with('.')
            || blocked_directories
                .iter()
                .any(|blocked| value.eq_ignore_ascii_case(blocked))
        {
            return None;
        }
        parts.push(value.into_owned());
    }
    let file_name = parts.last()?.to_ascii_lowercase();
    let file_path = Path::new(&file_name);
    let extension = file_path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let stem = file_path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let allowed_extensions = [
        "c", "cc", "cpp", "css", "go", "h", "hpp", "html", "java", "js", "json", "jsx", "kt",
        "kts", "md", "py", "rb", "rs", "sh", "sql", "swift", "toml", "ts", "tsx", "vue", "yaml",
        "yml",
    ];
    let blocked_names = ["credentials", "secrets", "id_rsa", "id_ed25519"];
    if !allowed_extensions.contains(&extension)
        || blocked_names.contains(&stem)
        || matches!(extension, "key" | "pem" | "p12" | "pfx")
    {
        return None;
    }
    let value = parts.join("/");
    Some(value.chars().take(180).collect())
}

pub(crate) fn file_signature(path: &Path) -> Option<FileSignature> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((metadata.len(), modified))
}

pub fn start_collector(db: Arc<Database>, runtime: Arc<RwLock<RuntimeStatus>>) {
    thread::spawn(move || {
        let mut current: Option<ActivityEvent> = None;
        let mut screen = screen_context::Sampler::default();
        loop {
            let settings = db.settings().unwrap_or_default();
            let now = Utc::now().timestamp();
            if !crate::license::active() {
                let observed_until = current
                    .as_ref()
                    .and_then(|event| event.ended_at)
                    .unwrap_or(now);
                close_open_event(&db, &mut current, observed_until);
                return;
            }
            let _ = db.purge_expired(now, false);
            close_after_gap(&db, &settings, &mut current, now);
            if !capture::capture_allowed(&settings, now) {
                foreground_stopped_tick(&db, &settings, &mut current, now);
                thread::sleep(Duration::from_secs(2));
                continue;
            }
            if let Some(idle_seconds) = inactive_user_seconds() {
                if idle_seconds >= 300 {
                    close_open_event(&db, &mut current, now.saturating_sub(idle_seconds as i64));
                    thread::sleep(Duration::from_secs(2));
                    continue;
                }
            }
            match active_window() {
                Ok(mut sample) => {
                    let titled = sample.title.is_some();
                    let browser_is_covered = extension_covers(&sample.app_name, now);
                    // A covered browser is not recorded at all, so it is not asked.
                    let (privacy, own_title) = if browser_is_covered {
                        (WindowPrivacy::Normal, None)
                    } else {
                        private_browsing::front_window(
                            sample.bundle_id.as_deref(),
                            sample.title.as_deref(),
                        )
                    };
                    // A browser that gives its title only itself says nothing
                    // about the permission to read the others.
                    if titled || own_title.is_none() {
                        if let Ok(mut state) = runtime.write() {
                            state.accessibility_available = titled;
                            state.accessibility_message = (!titled).then(|| {
                                "Foreground apps are available, but window titles require Accessibility permission.".into()
                            });
                        }
                    }
                    sample.title = sample.title.or(own_title);
                    // A browser that cannot say whether its window is private
                    // keeps its time but not the window's title or text.
                    if privacy == WindowPrivacy::Unknown {
                        sample.title = None;
                    }
                    let pid = sample.pid;
                    foreground_tick(
                        &db,
                        &settings,
                        &mut current,
                        now,
                        sample,
                        browser_is_covered || privacy == WindowPrivacy::Private,
                    );
                    // Only an app this tick recorded is read: excluded apps,
                    // excluded sites, private windows and extension-covered
                    // browsers leave `current` empty.
                    if let Some(active) = current.as_ref() {
                        if privacy == WindowPrivacy::Normal {
                            screen.observe(&db, &settings, active, pid, now);
                        }
                        screen.observe_visible(&db, &settings, active, pid, now, |app| {
                            is_memoprism_app(app, None)
                                || extension_covers(app, now)
                                || private_browsing::may_have_private_window(app)
                        });
                    }
                }
                Err(message) => {
                    if let Ok(mut state) = runtime.write() {
                        state.accessibility_available = false;
                        state.accessibility_message = Some(message);
                    }
                }
            }
            thread::sleep(Duration::from_secs(
                settings.sampling_interval_seconds.clamp(2, 300),
            ));
        }
    });
}

/// What the foreground collector observed on one tick.
pub(crate) struct ForegroundSample {
    pub app_name: String,
    pub bundle_id: Option<String>,
    pub title: Option<String>,
    /// The process id, used to read the window's text for screen context.
    pub pid: Option<i32>,
}

/// Ends the open event at `at` and stores it.
fn close_open_event(db: &Database, current: &mut Option<ActivityEvent>, at: i64) {
    if let Some(mut completed) = current.take() {
        let ended_at = at.max(completed.occurred_at);
        completed.ended_at = Some(ended_at);
        completed.duration_seconds = ended_at - completed.occurred_at;
        let _ = db.insert_event(&completed, &fingerprint(&completed));
    }
}

/// Closes the open event where it was last seen when no tick came for longer
/// than sampling explains: the Mac slept, or no window could be read. That
/// time was not observed, so it never counts as work.
fn close_after_gap(
    db: &Database,
    settings: &Settings,
    current: &mut Option<ActivityEvent>,
    now: i64,
) {
    let longest = (settings.sampling_interval_seconds.clamp(2, 300) as i64 * 3).max(60);
    let seen = current
        .as_ref()
        .map(|event| event.ended_at.unwrap_or(event.occurred_at));
    if let Some(seen) = seen.filter(|seen| now - seen > longest) {
        close_open_event(db, current, seen);
    }
}

/// A tick while collection is off or paused: nothing new is recorded. A pause
/// closes the open event at the moment the pause began instead of letting it
/// run on; switching collection off keeps the event as last stored.
fn foreground_stopped_tick(
    db: &Database,
    settings: &Settings,
    current: &mut Option<ActivityEvent>,
    now: i64,
) {
    if settings.collection_enabled && capture::is_paused(settings, now) {
        let paused_at = settings.capture_paused_at.unwrap_or(now).min(now);
        close_open_event(db, current, paused_at);
    } else {
        *current = None;
    }
}

/// One collector tick while capture is allowed. Excluded apps (by name or
/// bundle id), browser titles naming an excluded site, and excluded time
/// windows are never recorded; entering an excluded window closes the open
/// event (the write path clips it at the window start).
pub(crate) fn foreground_tick(
    db: &Database,
    settings: &Settings,
    current: &mut Option<ActivityEvent>,
    now: i64,
    sample: ForegroundSample,
    skip_window: bool,
) {
    let exclusions = Exclusions::from_settings(settings);
    // A pause or excluded window may begin and end between samples. Close the
    // old segment before starting a new one so later ticks can record again.
    if let Some(active) = current.as_ref() {
        let mut interval = active.clone();
        interval.ended_at = Some(now);
        interval.duration_seconds = now.saturating_sub(interval.occurred_at);
        let interrupted = exclusions.apply(&interval).is_none_or(|kept| {
            kept.occurred_at != interval.occurred_at || kept.ended_at != interval.ended_at
        });
        if interrupted {
            close_open_event(db, current, now);
        }
    }
    if exclusions.excludes_timestamp(now) {
        close_open_event(db, current, now);
        return;
    }
    let observed = ActivityEvent {
        id: None,
        occurred_at: now,
        ended_at: None,
        duration_seconds: 0,
        app_name: sample.app_name,
        window_title: sample.title,
        url: None,
        page_title: None,
        search_query: None,
        browser_profile_id: None,
        source: ActivitySource::AppFocus,
        is_bootstrap: false,
    };
    let excluded = exclusions.matches_content(&observed)
        || is_memoprism_app(&observed.app_name, sample.bundle_id.as_deref())
        || sample
            .bundle_id
            .as_deref()
            .is_some_and(|bundle_id| exclusions.excludes_app(bundle_id));
    if excluded || skip_window {
        close_open_event(db, current, now);
        return;
    }
    let changed = current
        .as_ref()
        .map(|event| {
            event.app_name != observed.app_name || event.window_title != observed.window_title
        })
        .unwrap_or(true);
    if changed {
        close_open_event(db, current, now);
        *current = Some(observed);
    }
    if let Some(active) = current.as_mut() {
        active.ended_at = Some(now);
        active.duration_seconds = now.saturating_sub(active.occurred_at);
        let _ = db.insert_event(active, &fingerprint(active));
    }
}

#[cfg(all(target_os = "macos", not(feature = "e2e")))]
fn active_window() -> Result<ForegroundSample, String> {
    let script = r#"tell application "System Events"
set p to first application process whose frontmost is true
set appName to name of p
set bundleId to ""
try
set bundleId to bundle identifier of p
end try
try
set windowName to name of front window of p
on error
set windowName to ""
end try
set pidText to ""
try
set pidText to (unix id of p) as text
end try
return appName & linefeed & bundleId & linefeed & windowName & linefeed & pidText
end tell"#;
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(if message.trim().is_empty() {
            "Accessibility permission is unavailable.".into()
        } else {
            format!(
                "Accessibility permission is unavailable: {}",
                message.trim()
            )
        });
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let app_name = lines.next().unwrap_or("").trim().to_string();
    if app_name.is_empty() {
        return Err("No foreground application was reported.".into());
    }
    let bundle_id = lines.next().and_then(|v| nonempty(v.to_string()));
    let title = lines.next().and_then(|v| nonempty(v.to_string()));
    let pid = lines.next().and_then(|v| v.trim().parse::<i32>().ok());
    Ok(ForegroundSample {
        app_name,
        bundle_id,
        title,
        pid,
    })
}

#[cfg(all(target_os = "macos", not(feature = "e2e")))]
fn inactive_user_seconds() -> Option<u64> {
    let output = Command::new("/usr/sbin/ioreg")
        .args(["-c", "IOHIDSystem"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    if text.contains("CGSSessionScreenIsLocked") && text.contains("Yes") {
        return Some(300);
    }
    let line = text.lines().find(|line| line.contains("\"HIDIdleTime\""))?;
    let nanoseconds = line.split('=').nth(1)?.trim().parse::<u64>().ok()?;
    Some(nanoseconds / 1_000_000_000)
}

#[cfg(all(not(target_os = "macos"), not(feature = "e2e")))]
fn active_window() -> Result<ForegroundSample, String> {
    Err("Foreground collection is supported on macOS only.".into())
}

#[cfg(all(not(target_os = "macos"), not(feature = "e2e")))]
fn inactive_user_seconds() -> Option<u64> {
    None
}

pub fn ensure_pairing_token(db: &Database) -> AppResult<String> {
    if let Some((token, _)) = db.extension_state()? {
        return Ok(token);
    }
    let token = URL_SAFE_NO_PAD.encode(Uuid::new_v4().as_bytes());
    db.set_pairing_token(&token)?;
    Ok(token)
}

#[cfg(feature = "chrome-extension")]
pub fn start_ingestion_server(db: Arc<Database>) -> AppResult<()> {
    ensure_pairing_token(&db)?;
    start_native_socket(db.clone())?;
    let server = Server::http("127.0.0.1:48321")
        .map_err(|e| AppError::Io(std::io::Error::other(e.to_string())))?;
    thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let cors =
                Header::from_bytes("Access-Control-Allow-Origin", "chrome-extension://*").ok();
            if request.method() == &Method::Options {
                let mut response = Response::empty(204);
                if let Some(header) = cors.clone() {
                    response.add_header(header);
                }
                let _ = request.respond(response);
                continue;
            }
            let response = handle_ingestion_request(&db, &mut request);
            let mut response = match response {
                Ok(value) => Response::from_string(value).with_status_code(StatusCode(200)),
                Err((code, message)) => {
                    Response::from_string(message).with_status_code(StatusCode(code))
                }
            };
            if let Some(header) = cors.clone() {
                response.add_header(header);
            }
            let _ = request.respond(response);
        }
    });
    Ok(())
}

#[cfg(all(feature = "chrome-extension", unix))]
fn start_native_socket(db: Arc<Database>) -> AppResult<()> {
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};

    let directory = crate::data_dir::app_data_dir()
        .ok_or_else(|| AppError::InvalidInput("Application data directory unavailable".into()))?;
    fs::create_dir_all(&directory)?;
    let socket_path = directory.join("native-messaging.sock");
    if socket_path.exists() {
        fs::remove_file(&socket_path)?;
    }
    let listener = UnixListener::bind(&socket_path)?;
    fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600))?;
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut payload = Vec::new();
            let response = match Read::by_ref(&mut stream)
                .take(256 * 1024)
                .read_to_end(&mut payload)
            {
                Ok(_) => serde_json::from_slice::<NativeEnvelope>(&payload)
                    .map(|envelope| handle_native_envelope(&db, envelope))
                    .unwrap_or_else(|_| {
                        serde_json::json!({
                            "protocolVersion":1,"requestId":"","ok":false,
                            "errorCode":"protocol","message":"Invalid request."
                        })
                    }),
                Err(_) => serde_json::json!({
                    "protocolVersion":1,"requestId":"","ok":false,
                    "errorCode":"protocol","message":"Could not read request."
                }),
            };
            let _ = stream.write_all(&serde_json::to_vec(&response).unwrap_or_default());
        }
    });
    Ok(())
}

#[cfg(all(feature = "chrome-extension", not(unix)))]
fn start_native_socket(_db: Arc<Database>) -> AppResult<()> {
    Ok(())
}

#[cfg(feature = "chrome-extension")]
fn handle_ingestion_request(
    db: &Database,
    request: &mut tiny_http::Request,
) -> Result<String, (u16, String)> {
    if request.method() == &Method::Post && request.url() == "/v1/extension/native" {
        let mut body = String::new();
        request
            .as_reader()
            .take(256 * 1024)
            .read_to_string(&mut body)
            .map_err(|_| (400, "invalid body".into()))?;
        let envelope: NativeEnvelope =
            serde_json::from_str(&body).map_err(|_| (400, "invalid request".into()))?;
        let response = handle_native_envelope(db, envelope);
        return Ok(response.to_string());
    }
    let is_status = request.method() == &Method::Get && request.url() == "/v1/extension/status";
    let is_events = request.method() == &Method::Post && request.url() == "/v1/extension/events";
    if !is_status && !is_events {
        return Err((404, "not found".into()));
    }
    let authorization = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .map(|h| h.value.as_str())
        .unwrap_or("");
    let token = authorization.strip_prefix("Bearer ").unwrap_or("");
    if !db
        .mark_extension_seen(token, Utc::now().timestamp())
        .map_err(|_| (500, "storage error".into()))?
    {
        return Err((401, "invalid pairing token".into()));
    }
    let header = |name: &'static str| {
        request
            .headers()
            .iter()
            .find(|h| h.field.equiv(name))
            .map(|h| h.value.as_str().to_string())
    };
    if let (Some(profile_id), Some(browser)) = (
        header("X-Memoprism-Browser-Profile"),
        header("X-Memoprism-Browser"),
    ) {
        if let Ok(settings) = db.settings() {
            note_extension_profile(&settings, &profile_id, &browser, Utc::now().timestamp());
        }
    }
    if is_status {
        let settings = db.settings().map_err(|_| (500, "storage error".into()))?;
        let mut response = extension_policy(&settings);
        response["protocolVersion"] = 1.into();
        response["ok"] = true.into();
        return Ok(response.to_string());
    }
    let mut body = String::new();
    request
        .as_reader()
        .take(256 * 1024)
        .read_to_string(&mut body)
        .map_err(|_| (400, "invalid body".into()))?;
    let batch: ExtensionEventBatch =
        serde_json::from_str(&body).map_err(|_| (400, "invalid event payload".into()))?;
    let settings = db.settings().map_err(|_| (500, "storage error".into()))?;
    if !capture::capture_allowed(&settings, Utc::now().timestamp()) {
        return Err((409, "collection paused".into()));
    }
    let accepted = ingest_extension_batch(db, &settings, batch)?;
    Ok(serde_json::json!({
        "protocolVersion":1,
        "ok":true,
        "acceptedEventIds":accepted,
        "collectionEnabled":true
    })
    .to_string())
}

/// The browser an extension event says it came from. Builds before
/// multi-browser support always ran in Chrome.
#[cfg(any(feature = "chrome-extension", test))]
fn reported(event: &ExtensionBrowserEvent) -> &str {
    event.browser.as_deref().unwrap_or("chrome")
}

#[cfg(any(feature = "chrome-extension", test))]
fn ingest_extension_batch(
    db: &Database,
    settings: &crate::models::Settings,
    batch: ExtensionEventBatch,
) -> Result<Vec<String>, (u16, String)> {
    if batch.protocol_version != 1 || batch.source != "chrome_extension" {
        return Err((400, "unsupported protocol".into()));
    }
    let selected = |profile_id: &str| {
        settings
            .selected_chrome_profiles
            .iter()
            .any(|profile| profile == profile_id)
    };
    // An extension bound to another browser's profile (an older build in
    // Brave bound to `brave:Default` still says `chrome`) is refused out
    // loud, so the extension shows why, rather than having its time vanish.
    if let Some(event) = batch.events.iter().find(|event| {
        !event.incognito
            && selected(&event.browser_profile_id)
            && reported(event) != browser_for_profile_id(&event.browser_profile_id).key
    }) {
        let owner = browser_for_profile_id(&event.browser_profile_id);
        let running = BROWSERS
            .iter()
            .find(|browser| browser.key == reported(event))
            .map_or(reported(event), |browser| browser.app_name);
        return Err((
            409,
            format!(
                "This extension runs in {running} but is bound to the {} profile \"{}\". Update the Memoprism extension and enter a {running} profile ID from Memoprism Settings.",
                owner.app_name, event.browser_profile_id
            ),
        ));
    }
    let exclusions = Exclusions::from_settings(settings);
    let mut accepted = Vec::new();
    let now = Utc::now().timestamp();
    for incoming in batch.events {
        let incoming_id = incoming.id.clone();
        if incoming.incognito || !selected(&incoming.browser_profile_id) {
            accepted.push(incoming_id);
            continue;
        }
        let browser = browser_for_profile_id(&incoming.browser_profile_id);
        note_extension_profile(settings, &incoming.browser_profile_id, browser.key, now);
        let started_at = chrono::DateTime::parse_from_rfc3339(&incoming.started_at)
            .map_err(|_| (400, "invalid event timestamp".into()))?
            .timestamp();
        let ended_at = chrono::DateTime::parse_from_rfc3339(&incoming.ended_at)
            .map_err(|_| (400, "invalid event timestamp".into()))?
            .timestamp();
        let event = ActivityEvent {
            id: None,
            occurred_at: started_at,
            ended_at: Some(ended_at),
            duration_seconds: (incoming.duration_ms / 1000).max(0),
            app_name: browser.app_name.into(),
            window_title: Some(incoming.title.clone()),
            url: Some(incoming.url.clone()),
            page_title: Some(incoming.title),
            search_query: search_query_unless_excluded(&incoming.url, &exclusions),
            browser_profile_id: Some(incoming.browser_profile_id),
            source: ActivitySource::ChromeExtension,
            is_bootstrap: false,
        };
        if let Some(kept) = exclusions.apply(&event) {
            db.insert_event(&kept, &fingerprint(&event))
                .map_err(|_| (500, "storage error".into()))?;
        }
        // Both stored/deduplicated events and policy-dropped events are terminal.
        accepted.push(incoming_id);
    }
    Ok(accepted)
}

/// The privacy policy the browser extension follows. `collectionEnabled` is
/// false while capture is off, paused, or inside an excluded time window, so
/// the extension stops tracking; `excludedDomains` is the desktop's full,
/// normalized site list, which the extension merges with its own.
#[cfg(any(feature = "chrome-extension", test))]
pub(crate) fn extension_policy(settings: &Settings) -> serde_json::Value {
    let state = capture::capture_state(settings, chrono::Local::now());
    serde_json::json!({
        "collectionEnabled": state.recording(),
        "captureState": state.state,
        "pausedUntil": state.paused_until,
        "inExcludedWindow": state.in_excluded_window,
        "excludedDomains": Exclusions::from_settings(settings).domains(),
    })
}

#[cfg(any(feature = "chrome-extension", test))]
fn handle_native_envelope(db: &Database, envelope: NativeEnvelope) -> serde_json::Value {
    let error = |code: &str, message: &str| {
        serde_json::json!({
            "protocolVersion":1,"requestId":envelope.request_id,
            "ok":false,"errorCode":code,"message":message
        })
    };
    if envelope.protocol_version != 1 {
        return error("protocol", "The extension protocol version is unsupported.");
    }
    if !db
        .authenticate_native_extension(
            &envelope.pairing_token,
            &envelope.extension_id,
            Utc::now().timestamp(),
        )
        .unwrap_or(false)
    {
        return error("authentication", "The pairing token was rejected.");
    }
    let settings = match db.settings() {
        Ok(value) => value,
        Err(_) => return error("internal", "Local settings are unavailable."),
    };
    // Status heartbeats from current extensions name their browser; event
    // batches record coverage as their events are accepted.
    if let (Some(profile_id), Some(browser)) = (&envelope.browser_profile_id, &envelope.browser) {
        note_extension_profile(&settings, profile_id, browser, Utc::now().timestamp());
    }
    match envelope.kind.as_str() {
        "status" => {
            let mut response = extension_policy(&settings);
            response["protocolVersion"] = 1.into();
            response["requestId"] = envelope.request_id.clone().into();
            response["ok"] = true.into();
            response
        }
        "events" => {
            if !capture::capture_allowed(&settings, Utc::now().timestamp()) {
                return error("unavailable", "Collection is paused in the Mac app.");
            }
            let Some(batch) = envelope.payload else {
                return error("protocol", "The event batch is missing.");
            };
            match ingest_extension_batch(db, &settings, batch) {
                Ok(ids) => serde_json::json!({
                    "protocolVersion":1,"requestId":envelope.request_id,
                    "ok":true,"acceptedEventIds":ids
                }),
                Err((_, message)) => error("protocol", &message),
            }
        }
        _ => error("protocol", "Unknown request type."),
    }
}

#[cfg(any(feature = "chrome-extension", test))]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeEnvelope {
    protocol_version: u8,
    request_id: String,
    extension_id: String,
    pairing_token: String,
    #[allow(dead_code)]
    sent_at: String,
    #[serde(rename = "type")]
    kind: String,
    /// The profile the extension is bound to; absent from older extensions.
    #[serde(default)]
    browser_profile_id: Option<String>,
    /// The browser the extension runs in; absent from older extensions.
    #[serde(default)]
    browser: Option<String>,
    payload: Option<ExtensionEventBatch>,
}

#[cfg(any(feature = "chrome-extension", test))]
#[derive(serde::Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "camelCase")]
struct ExtensionEventBatch {
    protocol_version: u8,
    source: String,
    #[allow(dead_code)]
    extension_id: String,
    #[allow(dead_code)]
    sent_at: String,
    events: Vec<ExtensionBrowserEvent>,
}

#[cfg(any(feature = "chrome-extension", test))]
#[derive(serde::Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
#[serde(rename_all = "camelCase")]
struct ExtensionBrowserEvent {
    id: String,
    browser_profile_id: String,
    /// `chrome`, `brave` or `edge`. Builds before multi-browser support
    /// always sent `chrome`; a missing value is read the same way.
    #[serde(default)]
    browser: Option<String>,
    url: String,
    title: String,
    started_at: String,
    ended_at: String,
    duration_ms: i64,
    incognito: bool,
}

pub fn collection_status(
    db: &Database,
    runtime: &RwLock<RuntimeStatus>,
) -> AppResult<CollectionStatus> {
    let settings = db.settings()?;
    let (_, last_seen_at) = db.extension_state()?.unwrap_or_default();
    let runtime = runtime.read().unwrap_or_else(|e| e.into_inner());
    let now = Utc::now().timestamp();
    Ok(CollectionStatus {
        enabled: settings.collection_enabled,
        accessibility_available: runtime.accessibility_available,
        accessibility_message: runtime.accessibility_message.clone(),
        extension_connected: last_seen_at.map(|v| now - v < 120).unwrap_or(false),
        extension_last_seen_at: last_seen_at,
        data_path: db.path().to_string_lossy().into_owned(),
    })
}

pub fn fingerprint(event: &ActivityEvent) -> String {
    let mut digest = Sha256::new();
    for value in [
        event.occurred_at.to_string(),
        event.app_name.clone(),
        event.window_title.clone().unwrap_or_default(),
        event.url.clone().unwrap_or_default(),
        event.browser_profile_id.clone().unwrap_or_default(),
        event.source.as_str().to_string(),
    ] {
        digest.update(value.as_bytes());
        digest.update([0]);
    }
    format!("{:x}", digest.finalize())
}

/// A search query is kept only for URLs that no site exclusion matches.
pub(crate) fn search_query_unless_excluded(url: &str, exclusions: &Exclusions) -> Option<String> {
    if exclusions.excludes_url(url) {
        return None;
    }
    extract_search_query(url)
}

fn extract_search_query(value: &str) -> Option<String> {
    let parsed = Url::parse(value).ok()?;
    let known: HashMap<&str, &str> = [
        ("google.com", "q"),
        ("www.google.com", "q"),
        ("bing.com", "q"),
        ("www.bing.com", "q"),
        ("duckduckgo.com", "q"),
        ("www.youtube.com", "search_query"),
    ]
    .into_iter()
    .collect();
    let key = known.get(parsed.host_str()?)?;
    parsed
        .query_pairs()
        .find(|(name, _)| name == *key)
        .map(|(_, value)| value.into_owned())
}

pub(crate) fn nonempty(value: String) -> Option<String> {
    (!value.trim().is_empty()).then(|| value.trim().to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_chosen_path_is_read_as_printed_and_cancel_is_nothing() {
        let path = |out: &str| chosen_path(true, out.as_bytes(), b"").unwrap();
        assert_eq!(
            path("/Users/me/My notes.md\n").as_deref(),
            Some("/Users/me/My notes.md")
        );
        assert_eq!(path("/Users/me/code/\n").as_deref(), Some("/Users/me/code"));
        assert_eq!(path("/\n").as_deref(), Some("/"));
        assert_eq!(path("\n"), None);
        let cancelled = b"execution error: User canceled. (-128)";
        assert_eq!(chosen_path(false, b"", cancelled).unwrap(), None);
        assert!(chosen_path(false, b"", b"no window server").is_err());
    }

    #[test]
    fn every_browser_has_its_own_history_files_and_host_folder() {
        use super::{browser_for_profile_id, HistoryFormat};
        let profile = Path::new("/profile");
        let firefox = browser_for_profile_id("firefox:abcd.default-release");
        assert_eq!(firefox.format, HistoryFormat::Firefox);
        assert_eq!(firefox.app_name, "Firefox");
        assert_eq!(
            firefox.history_files(profile)[0],
            profile.join("places.sqlite")
        );
        assert!(firefox
            .native_hosts_dir()
            .unwrap()
            .ends_with("Library/Application Support/Mozilla/NativeMessagingHosts"));

        let safari = browser_for_profile_id("safari:Default");
        assert_eq!(safari.format, HistoryFormat::Safari);
        assert_eq!(safari.history_files(profile)[0], profile.join("History.db"));
        assert_eq!(safari.native_hosts_dir(), None);

        let brave = browser_for_profile_id("brave:Default");
        assert!(brave
            .native_hosts_dir()
            .unwrap()
            .ends_with("BraveSoftware/Brave-Browser/NativeMessagingHosts"));
        assert_eq!(
            browser_for_profile_id("arc:Default").native_hosts_dir(),
            None
        );
        // Chrome is always first, so its host registration is never skipped.
        assert_eq!(super::native_messaging_host_dirs()[0].0.key, "chrome");
    }

    #[test]
    fn chromium_profile_ids_keep_chrome_bare_and_prefix_other_browsers() {
        use super::{browser_for_profile_id, BROWSERS};
        let brave = BROWSERS.iter().find(|b| b.key == "brave").unwrap();
        assert_eq!(BROWSERS[0].profile_id("Profile 1"), "Profile 1");
        assert_eq!(brave.profile_id("Default"), "brave:Default");
        assert_eq!(
            browser_for_profile_id("brave:Default").app_name,
            "Brave Browser"
        );
        assert_eq!(
            browser_for_profile_id("edge:Profile 2").app_name,
            "Microsoft Edge"
        );
        assert_eq!(browser_for_profile_id("Default").key, "chrome");
        // Unknown or spoofed prefixes fall back to Chrome rather than failing.
        assert_eq!(browser_for_profile_id("chrome:Default").key, "chrome");
        assert_eq!(browser_for_profile_id("other:Default").key, "chrome");
    }

    #[test]
    fn discovers_profiles_from_a_chromium_browsers_local_state() {
        let root = tempfile::tempdir().unwrap();
        for directory in ["Default", "Profile 3", "No History"] {
            std::fs::create_dir_all(root.path().join(directory)).unwrap();
        }
        std::fs::write(root.path().join("Default/History"), b"").unwrap();
        std::fs::write(root.path().join("Profile 3/History"), b"").unwrap();
        std::fs::write(
            root.path().join("Local State"),
            serde_json::json!({"profile":{"info_cache":{
                "Default":{"name":"Personal","user_name":""},
                "Profile 3":{"name":"Work","user_name":"me@work.example"},
                "No History":{"name":"Empty"},
                "../escape":{"name":"Outside"}
            }}})
            .to_string(),
        )
        .unwrap();
        let brave = super::BROWSERS.iter().find(|b| b.key == "brave").unwrap();
        let settings = crate::models::Settings {
            selected_chrome_profiles: vec!["brave:Profile 3".into(), "Profile 3".into()],
            ..Default::default()
        };

        let (profiles, read_list) = super::discover_browser_profiles(brave, root.path(), &settings);

        assert!(read_list);
        let summary = profiles
            .iter()
            .map(|p| {
                (
                    p.id.as_str(),
                    p.name.as_str(),
                    p.selected,
                    p.browser_name.as_str(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            vec![
                ("brave:Default", "Personal", false, "Brave Browser"),
                ("brave:Profile 3", "Work", true, "Brave Browser"),
            ]
        );
        let accounts = profiles.iter().map(|p| p.account.as_deref());
        assert_eq!(
            accounts.collect::<Vec<_>>(),
            [None, Some("me@work.example")]
        );
    }

    #[test]
    fn falls_back_to_default_without_a_profile_list() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("Default")).unwrap();
        std::fs::write(root.path().join("Default/History"), b"").unwrap();
        let edge = super::BROWSERS.iter().find(|b| b.key == "edge").unwrap();

        let (profiles, read_list) =
            super::discover_browser_profiles(edge, root.path(), &Default::default());

        assert!(!read_list);
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].id, "edge:Default");
    }

    #[test]
    fn history_from_another_browser_is_labelled_and_excluded_by_its_app() {
        let history = create_chrome_history(true, 5_000_000);
        let db = Database::in_memory().unwrap();
        let source = history.path().join("History");

        let excluded = Exclusions::from_settings(&crate::models::Settings {
            excluded_apps: vec!["Brave Browser".into()],
            ..Default::default()
        });
        assert_eq!(
            import_chrome_history(&db, &excluded, "Brave Browser", "brave:Default", &source, 0)
                .unwrap(),
            0
        );

        import_chrome_history(
            &db,
            &Exclusions::default(),
            "Brave Browser",
            "brave:Default",
            &source,
            0,
        )
        .unwrap();
        let events = imported_history(&db);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].app_name, "Brave Browser");
        assert_eq!(
            events[0].browser_profile_id.as_deref(),
            Some("brave:Default")
        );
    }

    #[test]
    fn chrome_profile_color_converts_signed_argb() {
        let meta = serde_json::json!({"profile_highlight_color": -13625058});
        assert_eq!(
            super::chrome_profile_color(&meta).as_deref(),
            Some("#30191e")
        );
        assert_eq!(super::chrome_profile_color(&serde_json::json!({})), None);
    }

    #[test]
    fn chrome_profile_avatar_reads_png_and_respects_chosen_avatar() {
        let dir = std::env::temp_dir().join(format!("memoprism-avatar-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Google Profile Picture.png"),
            b"\x89PNG\r\n\x1a\nrest",
        )
        .unwrap();
        let default = serde_json::json!({"is_using_default_avatar": true});
        let url = super::chrome_profile_avatar(&dir, &default).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        let chosen =
            serde_json::json!({"is_using_default_avatar": false, "use_gaia_picture": false});
        assert_eq!(super::chrome_profile_avatar(&dir, &chosen), None);
        let escape = serde_json::json!({"gaia_picture_file_name": "../x.png"});
        assert_eq!(super::chrome_profile_avatar(&dir, &escape), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    use super::*;
    use crate::db::Database;
    use crate::models::HistoryRequest;

    const CHROME_EPOCH_OFFSET_SECONDS: i64 = 11_644_473_600;

    fn create_chrome_history(
        include_duration: bool,
        duration_microseconds: i64,
    ) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        let history_path = directory.path().join("History");
        let connection = Connection::open(history_path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE urls(
                    id INTEGER PRIMARY KEY,
                    url TEXT NOT NULL,
                    title TEXT NOT NULL
                 );",
            )
            .unwrap();
        if include_duration {
            connection
                .execute_batch(
                    "CREATE TABLE visits(
                        url INTEGER NOT NULL,
                        visit_time INTEGER NOT NULL,
                        visit_duration INTEGER DEFAULT 0 NOT NULL
                     );",
                )
                .unwrap();
        } else {
            connection
                .execute_batch(
                    "CREATE TABLE visits(
                        url INTEGER NOT NULL,
                        visit_time INTEGER NOT NULL
                     );",
                )
                .unwrap();
        }
        connection
            .execute(
                "INSERT INTO urls(id,url,title) VALUES(1,?1,?2)",
                ["https://example.com/work", "Example"],
            )
            .unwrap();
        let visit_time = (1_700_000_000 + CHROME_EPOCH_OFFSET_SECONDS) * 1_000_000;
        if include_duration {
            connection
                .execute(
                    "INSERT INTO visits(url,visit_time,visit_duration) VALUES(1,?1,?2)",
                    rusqlite::params![visit_time, duration_microseconds],
                )
                .unwrap();
        } else {
            connection
                .execute(
                    "INSERT INTO visits(url,visit_time) VALUES(1,?1)",
                    [visit_time],
                )
                .unwrap();
        }
        directory
    }

    fn imported_history(db: &Database) -> Vec<ActivityEvent> {
        db.history(&HistoryRequest {
            start_at: 0,
            end_at: i64::MAX,
            search: None,
            source: Some(ActivitySource::ChromeHistory),
            limit: None,
            offset: None,
        })
        .unwrap()
    }

    #[test]
    fn extracts_only_known_search_parameters() {
        assert_eq!(
            extract_search_query("https://www.google.com/search?q=local+ai"),
            Some("local ai".into())
        );
        assert_eq!(extract_search_query("https://example.com/?q=private"), None);
    }

    #[test]
    fn fingerprints_are_stable_and_field_sensitive() {
        let mut event = ActivityEvent {
            id: None,
            occurred_at: 1,
            ended_at: None,
            duration_seconds: 3,
            app_name: "Code".into(),
            window_title: None,
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        };
        let first = fingerprint(&event);
        assert_eq!(first, fingerprint(&event));
        event.window_title = Some("Different document".into());
        assert_ne!(first, fingerprint(&event));
    }

    #[test]
    fn editor_history_imports_only_local_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let workspace_path = directory.path().join("Memoprism");
        fs::create_dir_all(workspace_path.join("src")).unwrap();
        let resource = Url::from_file_path(workspace_path.join("src/platform.rs"))
            .unwrap()
            .to_string();
        let index_path = directory.path().join("entries.json");
        let timestamp = Utc::now().timestamp_millis();
        fs::write(
            &index_path,
            serde_json::json!({
                "version":1,
                "resource":resource,
                "entries":[{"id":"snapshot-id","timestamp":timestamp,"source":"File Saved"}]
            })
            .to_string(),
        )
        .unwrap();
        let workspaces = vec![EditorWorkspace {
            name: "Memoprism".into(),
            path: workspace_path,
        }];

        let events = parse_editor_history(
            &index_path,
            "Visual Studio Code",
            &workspaces,
            timestamp - 1_000,
        )
        .unwrap();

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].source, ActivitySource::EditorHistory);
        assert_eq!(events[0].page_title.as_deref(), Some("src/platform.rs"));
        assert_eq!(
            events[0].window_title.as_deref(),
            Some("Memoprism — src/platform.rs")
        );
        assert_eq!(events[0].duration_seconds, 0);
        assert!(events[0].url.is_none());
        assert!(events[0].search_query.is_none());
    }

    #[test]
    fn home_folder_and_its_ancestors_are_not_project_roots() {
        let home = Path::new("/Users/someone");
        assert!(is_project_root(
            Path::new("/Users/someone/Desktop/app"),
            Some(home)
        ));
        assert!(is_project_root(Path::new("/Users/other"), Some(home)));
        assert!(!is_project_root(home, Some(home)));
        assert!(!is_project_root(Path::new("/Users"), Some(home)));
        assert!(!is_project_root(Path::new("/"), Some(home)));
        assert!(!is_project_root(Path::new("/"), None));
    }

    #[test]
    fn editor_history_excludes_secrets_hidden_files_and_generated_trees() {
        assert!(safe_editor_relative_path(Path::new("src/main.rs")).is_some());
        assert!(safe_editor_relative_path(Path::new(".env")).is_none());
        assert!(safe_editor_relative_path(Path::new(".github/workflows/ci.yml")).is_none());
        assert!(safe_editor_relative_path(Path::new("node_modules/pkg/index.js")).is_none());
        assert!(safe_editor_relative_path(Path::new("target/debug/build.rs")).is_none());
        assert!(safe_editor_relative_path(Path::new("certificates/client.pem")).is_none());
        assert!(safe_editor_relative_path(Path::new("config/credentials.json")).is_none());
        assert!(safe_editor_relative_path(Path::new("config/secrets.toml")).is_none());
    }

    #[test]
    fn git_workspace_changes_return_recent_safe_paths_without_reading_contents() {
        let directory = tempfile::tempdir().unwrap();
        let initialized = Command::new("git")
            .args(["init", "--quiet"])
            .arg(directory.path())
            .status()
            .unwrap();
        assert!(initialized.success());
        fs::create_dir_all(directory.path().join("src")).unwrap();
        fs::create_dir_all(directory.path().join("node_modules/pkg")).unwrap();
        fs::write(directory.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(directory.path().join(".env"), "SECRET=value\n").unwrap();
        fs::write(
            directory.path().join("node_modules/pkg/index.js"),
            "ignored\n",
        )
        .unwrap();

        let changes = git_workspace_changes(
            directory.path(),
            Utc::now().timestamp().saturating_sub(60),
            10,
            &Exclusions::default(),
        );

        let paths = changes
            .iter()
            .map(|(_, path)| path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(paths, ["src/main.rs"]);
        let modified = fs::metadata(directory.path().join("src/main.rs"))
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let settings = Settings {
            capture_pause_history: vec![crate::exclusions::PauseSpan {
                start: modified,
                end: modified + 1,
            }],
            ..Default::default()
        };
        assert!(git_workspace_changes(
            directory.path(),
            0,
            10,
            &Exclusions::from_settings(&settings)
        )
        .is_empty());
    }

    #[test]
    fn imports_chrome_visit_duration_as_seconds() {
        let history = create_chrome_history(true, 125_900_000);
        let db = Database::in_memory().unwrap();

        let imported = import_chrome_history(
            &db,
            &Exclusions::default(),
            CHROME_APP_NAME,
            "Default",
            &history.path().join("History"),
            0,
        )
        .unwrap();

        assert_eq!(imported, 1);
        let events = imported_history(&db);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].duration_seconds, 125);
        assert_eq!(events[0].ended_at, Some(events[0].occurred_at + 125));
    }

    #[test]
    fn discards_implausibly_long_chrome_visit_durations() {
        let history = create_chrome_history(true, (MAX_HISTORICAL_VISIT_SECONDS + 1) * 1_000_000);
        let db = Database::in_memory().unwrap();

        import_chrome_history(
            &db,
            &Exclusions::default(),
            CHROME_APP_NAME,
            "Default",
            &history.path().join("History"),
            0,
        )
        .unwrap();

        let events = imported_history(&db);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].duration_seconds, 0);
        assert_eq!(events[0].ended_at, None);
    }

    #[test]
    fn imports_legacy_chrome_history_without_duration_as_zero() {
        let history = create_chrome_history(false, 0);
        let db = Database::in_memory().unwrap();

        let imported = import_chrome_history(
            &db,
            &Exclusions::default(),
            CHROME_APP_NAME,
            "Default",
            &history.path().join("History"),
            0,
        )
        .unwrap();

        assert_eq!(imported, 1);
        let events = imported_history(&db);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].duration_seconds, 0);
        assert_eq!(events[0].ended_at, None);
    }

    #[test]
    fn native_envelope_authenticates_and_ingests_extension_event() {
        let db = Database::in_memory().unwrap();
        db.set_pairing_token("token").unwrap();
        let mut settings = db.settings().unwrap();
        settings.collection_enabled = true;
        settings.selected_chrome_profiles = vec!["Default".into()];
        db.save_settings(&settings).unwrap();
        let id = Uuid::new_v4().to_string();
        let response = handle_native_envelope(
            &db,
            NativeEnvelope {
                protocol_version: 1,
                request_id: "request".into(),
                extension_id: "abcdefghijklmnopabcdefghijklmnop".into(),
                pairing_token: "token".into(),
                sent_at: "2026-01-01T00:00:30Z".into(),
                kind: "events".into(),
                browser_profile_id: None,
                browser: None,
                payload: Some(ExtensionEventBatch {
                    protocol_version: 1,
                    source: "chrome_extension".into(),
                    extension_id: "abcdefghijklmnopabcdefghijklmnop".into(),
                    sent_at: "2026-01-01T00:00:30Z".into(),
                    events: vec![ExtensionBrowserEvent {
                        id: id.clone(),
                        browser_profile_id: "Default".into(),
                        browser: None,
                        url: "https://example.com/page".into(),
                        title: "Example".into(),
                        started_at: "2026-01-01T00:00:00Z".into(),
                        ended_at: "2026-01-01T00:00:30Z".into(),
                        duration_ms: 30_000,
                        incognito: false,
                    }],
                }),
            },
        );
        assert_eq!(response["ok"], true);
        assert_eq!(response["acceptedEventIds"][0], id);
        let stored = db
            .history(&crate::models::HistoryRequest {
                start_at: 0,
                end_at: i64::MAX,
                search: None,
                source: Some(ActivitySource::ChromeExtension),
                limit: None,
                offset: None,
            })
            .unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].browser_profile_id.as_deref(), Some("Default"));
    }

    #[test]
    fn native_status_includes_desktop_domain_exclusions() {
        let db = Database::in_memory().unwrap();
        db.set_pairing_token("token").unwrap();
        let mut settings = db.settings().unwrap();
        settings.excluded_domains = vec!["private.example".into(), "bank.example".into()];
        db.save_settings(&settings).unwrap();

        let response = handle_native_envelope(
            &db,
            NativeEnvelope {
                protocol_version: 1,
                request_id: "request".into(),
                extension_id: "abcdefghijklmnopabcdefghijklmnop".into(),
                pairing_token: "token".into(),
                sent_at: "2026-01-01T00:00:30Z".into(),
                kind: "status".into(),
                browser_profile_id: None,
                browser: None,
                payload: None,
            },
        );

        assert_eq!(
            response["excludedDomains"],
            serde_json::json!(["bank.example", "private.example"])
        );
    }

    use crate::{
        capture::PAUSE_UNTIL_RESUMED,
        exclusions::{PauseSpan, TimeWindow},
    };
    use chrono::{Local, TimeZone, Timelike};

    fn local(day: u32, hour: u32, minute: u32) -> i64 {
        Local
            .with_ymd_and_hms(2026, 1, day, hour, minute, 0)
            .earliest()
            .unwrap()
            .timestamp()
    }

    /// Friday 2026-01-09 22:00 until Saturday 07:00.
    fn friday_night() -> TimeWindow {
        TimeWindow {
            days: vec![5],
            start_minute: 22 * 60,
            end_minute: 7 * 60,
        }
    }

    fn all_events(db: &Database) -> Vec<ActivityEvent> {
        db.history(&HistoryRequest {
            start_at: i64::MIN,
            end_at: i64::MAX,
            search: None,
            source: None,
            limit: Some(1000),
            offset: None,
        })
        .unwrap()
    }

    fn assert_nothing_excluded_stored(db: &Database) {
        let rules = Exclusions::from_settings(&db.settings().unwrap());
        for event in all_events(db) {
            assert!(
                !rules.matches_event(&event),
                "excluded event stored: {event:?}"
            );
        }
    }

    /// A Chrome History database with `(url, title, unix seconds, duration seconds)` visits.
    fn chrome_history_fixture(visits: &[(&str, &str, i64, i64)]) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        let connection = Connection::open(directory.path().join("History")).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE urls(id INTEGER PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL);
                 CREATE TABLE visits(url INTEGER NOT NULL, visit_time INTEGER NOT NULL,
                                     visit_duration INTEGER DEFAULT 0 NOT NULL);",
            )
            .unwrap();
        for (index, (url, title, at, seconds)) in visits.iter().enumerate() {
            connection
                .execute(
                    "INSERT INTO urls(id,url,title) VALUES(?1,?2,?3)",
                    rusqlite::params![index as i64 + 1, url, title],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO visits(url,visit_time,visit_duration) VALUES(?1,?2,?3)",
                    rusqlite::params![
                        index as i64 + 1,
                        (at + CHROME_EPOCH_OFFSET_SECONDS) * 1_000_000,
                        seconds * 1_000_000
                    ],
                )
                .unwrap();
        }
        directory
    }

    fn db_with(change: impl FnOnce(&mut crate::models::Settings)) -> Database {
        let db = Database::in_memory().unwrap();
        db.update_settings(|settings| {
            settings.collection_enabled = true;
            change(settings);
            Ok(())
        })
        .unwrap();
        db
    }

    #[test]
    fn chrome_history_reads_committed_wal_without_copying_history() {
        let at = Utc::now().timestamp() - 3_600;
        let history = chrome_history_fixture(&[("https://example.com/first", "First", at, 30)]);
        let source = history.path().join("History");
        let writer = Connection::open(&source).unwrap();
        writer.execute_batch("PRAGMA journal_mode=WAL; INSERT INTO urls(id,url,title) VALUES(2,'https://bank.example/private','Private');").unwrap();
        writer
            .execute(
                "INSERT INTO visits(url,visit_time,visit_duration) VALUES(2,?1,0)",
                [(at + CHROME_EPOCH_OFFSET_SECONDS) * 1_000_000],
            )
            .unwrap();
        writer.execute_batch("INSERT INTO urls(id,url,title) VALUES(3,'https://example.com/wal','Wal'); INSERT INTO visits(url,visit_time,visit_duration) SELECT 3,visit_time,0 FROM visits WHERE url=2;").unwrap();
        let db = db_with(|settings| settings.excluded_domains = vec!["bank.example".into()]);
        let rules = Exclusions::from_settings(&db.settings().unwrap());
        assert_eq!(
            import_chrome_history(&db, &rules, CHROME_APP_NAME, "Default", &source, 0).unwrap(),
            2
        );
        assert_eq!(all_events(&db).len(), 2);
        assert_nothing_excluded_stored(&db);
        // The live source remains intact, including the excluded row in WAL.
        assert_eq!(
            writer
                .query_row("SELECT COUNT(*) FROM urls", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            3
        );
    }

    #[test]
    fn chrome_history_imports_stable_exclusively_locked_database_in_memory() {
        let at = Utc::now().timestamp() - 3_600;
        let history = chrome_history_fixture(&[
            ("https://example.com/allowed", "Allowed", at, 30),
            ("https://bank.example/private", "Private", at, 30),
        ]);
        let source = history.path().join("History");
        let writer = Connection::open(&source).unwrap();
        writer.execute_batch("PRAGMA locking_mode=EXCLUSIVE; PRAGMA journal_mode=PERSIST; CREATE TABLE lock_probe(value INTEGER);").unwrap();
        let reader =
            Connection::open_with_flags(&source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        reader.busy_timeout(Duration::ZERO).unwrap();
        assert!(reader
            .query_row("SELECT count(*) FROM urls", [], |row| row.get::<_, i64>(0))
            .is_err());
        let db = db_with(|settings| settings.excluded_domains = vec!["bank.example".into()]);
        let rules = Exclusions::from_settings(&db.settings().unwrap());
        assert_eq!(
            import_chrome_history(&db, &rules, CHROME_APP_NAME, "Default", &source, 0).unwrap(),
            1
        );
        assert_nothing_excluded_stored(&db);
        assert_eq!(all_events(&db).len(), 1);
        assert_eq!(
            writer
                .query_row("SELECT COUNT(*) FROM urls", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            2
        );
    }

    #[test]
    fn chrome_history_snapshot_refuses_active_rollback_journal() {
        let history = chrome_history_fixture(&[]);
        let source = history.path().join("History");
        fs::write(history.path().join("History-journal"), b"active!!").unwrap();
        assert!(snapshot_chrome_history(&source).is_err());
    }

    #[test]
    fn chrome_history_import_never_stores_excluded_sites_titles_or_times() {
        let db = db_with(|settings| {
            settings.excluded_domains = vec!["bank.example".into(), "google.com".into()];
            settings.excluded_time_windows = vec![friday_night()];
        });
        let history = chrome_history_fixture(&[
            ("https://example.com/work", "Work", local(9, 10, 0), 60),
            (
                "https://login.bank.example/",
                "Sign in",
                local(9, 11, 0),
                60,
            ),
            (
                "https://www.google.com/search?q=private",
                "private - Google",
                local(9, 12, 0),
                5,
            ),
            (
                "https://news.example/",
                "Visit bank.example today",
                local(9, 13, 0),
                5,
            ),
            ("https://example.com/late", "Late", local(9, 23, 0), 60),
            (
                "https://example.com/straddle",
                "Straddle",
                local(9, 21, 59),
                120,
            ),
        ]);
        let rules = Exclusions::from_settings(&db.settings().unwrap());

        import_chrome_history(
            &db,
            &rules,
            CHROME_APP_NAME,
            "Default",
            &history.path().join("History"),
            0,
        )
        .unwrap();

        let mut stored = all_events(&db)
            .into_iter()
            .map(|event| {
                (
                    event.url.unwrap(),
                    event.duration_seconds,
                    event.search_query,
                )
            })
            .collect::<Vec<_>>();
        stored.sort();
        assert_eq!(
            stored,
            [
                ("https://example.com/straddle".to_string(), 60, None),
                ("https://example.com/work".to_string(), 60, None),
            ]
        );
        assert_nothing_excluded_stored(&db);
    }

    #[test]
    fn backfill_reimports_only_changed_or_failed_profiles() {
        let sig = |len: u64| vec![(PathBuf::from("/h"), len, 1u128)];
        let current: HashMap<String, HistorySignature> = [
            ("Default".to_string(), sig(1)),
            ("brave:Default".to_string(), sig(2)),
            ("firefox:x".to_string(), sig(3)),
            ("edge:Empty".to_string(), Vec::new()),
        ]
        .into();
        // Firefox's last import failed, so it was never recorded.
        let imported: HashMap<String, HistorySignature> = [
            ("Default".to_string(), sig(1)),
            ("brave:Default".to_string(), sig(9)),
        ]
        .into();

        let mut changed = changed_profiles(&current, &imported)
            .into_iter()
            .collect::<Vec<_>>();
        changed.sort();
        assert_eq!(changed, vec!["brave:Default", "firefox:x"]);
    }

    #[test]
    fn safari_without_permission_never_blocks_but_other_failures_do() {
        let good = chrome_history_fixture(&[(
            "https://example.com/work",
            "Work",
            Utc::now().timestamp() - 3_600,
            60,
        )]);
        let broken = tempfile::tempdir().unwrap();
        std::fs::write(broken.path().join("History"), b"not a database at all").unwrap();
        // Safari's History.db is a file Memoprism cannot read at all.
        let safari = tempfile::tempdir().unwrap();
        std::fs::create_dir(safari.path().join("History.db")).unwrap();
        let path = |dir: &tempfile::TempDir| dir.path().to_string_lossy().into_owned();
        let register = |db: &Database| {
            db.save_chrome_profiles(
                &[
                    ("Default".into(), "Default".into(), path(&good)),
                    ("Profile 2".into(), "Broken".into(), path(&broken)),
                    ("safari:Default".into(), "Safari".into(), path(&safari)),
                ],
                |_| false,
            )
            .unwrap();
        };

        let only_safari = db_with(|settings| {
            settings.selected_chrome_profiles = vec!["safari:Default".into()];
        });
        register(&only_safari);
        assert_eq!(import_selected_chrome_history(&only_safari, 2).unwrap(), 0);

        let only_broken = db_with(|settings| {
            settings.selected_chrome_profiles = vec!["Profile 2".into()];
        });
        register(&only_broken);
        assert!(import_selected_chrome_history(&only_broken, 2).is_err());

        let mixed = db_with(|settings| {
            settings.selected_chrome_profiles = vec!["Default".into(), "Profile 2".into()];
        });
        register(&mixed);
        assert_eq!(import_selected_chrome_history(&mixed, 2).unwrap(), 1);
        let outcome = import_selected_profiles(&mixed, 2, None).unwrap();
        assert!(outcome.failed.contains("Profile 2"));
        assert!(!outcome.failed.contains("Default"));
    }

    #[test]
    fn chrome_history_import_skips_an_excluded_browser_and_paused_capture() {
        let history = chrome_history_fixture(&[(
            "https://example.com/work",
            "Work",
            Utc::now().timestamp() - 3_600,
            60,
        )]);
        let register = |db: &Database| {
            db.save_chrome_profiles(
                &[(
                    "Default".into(),
                    "Default".into(),
                    history.path().to_string_lossy().into_owned(),
                )],
                |_| false,
            )
            .unwrap();
        };

        let excluded_app = db_with(|settings| {
            settings.selected_chrome_profiles = vec!["Default".into()];
            settings.excluded_apps = vec!["google chrome".into()];
        });
        register(&excluded_app);
        assert_eq!(import_selected_chrome_history(&excluded_app, 2).unwrap(), 0);
        assert!(all_events(&excluded_app).is_empty());

        let paused = db_with(|settings| {
            settings.selected_chrome_profiles = vec!["Default".into()];
            settings.capture_paused_at = Some(Utc::now().timestamp() - 60);
            settings.capture_paused_until = Some(PAUSE_UNTIL_RESUMED);
        });
        register(&paused);
        assert_eq!(import_selected_chrome_history(&paused, 2).unwrap(), 0);
        assert!(all_events(&paused).is_empty());

        // After resuming, visits made during the pause are still never imported.
        let resumed = db_with(|settings| {
            settings.selected_chrome_profiles = vec!["Default".into()];
            settings.capture_pause_history = vec![PauseSpan {
                start: Utc::now().timestamp() - 7_200,
                end: Utc::now().timestamp() - 1_800,
            }];
        });
        register(&resumed);
        assert_eq!(import_selected_chrome_history(&resumed, 2).unwrap(), 0);
        assert!(all_events(&resumed).is_empty());

        let allowed =
            db_with(|settings| settings.selected_chrome_profiles = vec!["Default".into()]);
        register(&allowed);
        assert_eq!(import_selected_chrome_history(&allowed, 2).unwrap(), 1);
    }

    fn sample(app: &str, title: Option<&str>) -> ForegroundSample {
        ForegroundSample {
            app_name: app.into(),
            bundle_id: None,
            title: title.map(Into::into),
            pid: None,
        }
    }

    #[test]
    fn foreground_ticks_never_store_memoprism_itself() {
        let db = db_with(|_| {});
        let settings = db.settings().unwrap();
        let mut current = None;
        let start = local(9, 10, 0);
        foreground_tick(
            &db,
            &settings,
            &mut current,
            start,
            sample("Memoprism", Some("Now")),
            false,
        );
        foreground_tick(
            &db,
            &settings,
            &mut current,
            start + 5,
            sample("Memoprism", Some("Now")),
            false,
        );
        let mut bundled = sample("Memoprism Beta", Some("Threads"));
        bundled.bundle_id = Some("com.memoprism.desktop".into());
        foreground_tick(&db, &settings, &mut current, start + 10, bundled, false);
        assert!(current.is_none());
        assert!(all_events(&db).is_empty());
        assert!(is_memoprism_app("memoprism-desktop", None));
        assert!(!is_memoprism_app("Memoprisms", None));
    }

    #[test]
    fn foreground_ticks_never_store_excluded_apps_titles_or_times() {
        let db = db_with(|settings| {
            settings.excluded_apps = vec!["1Password".into(), "com.tinyspeck.slackmacgap".into()];
            settings.excluded_domains = vec!["bank.example".into()];
            settings.excluded_time_windows = vec![friday_night()];
        });
        let settings = db.settings().unwrap();
        let mut current = None;
        let start = local(9, 21, 50);

        foreground_tick(
            &db,
            &settings,
            &mut current,
            start,
            sample("Notes", Some("Plan")),
            false,
        );
        foreground_tick(
            &db,
            &settings,
            &mut current,
            start + 5,
            sample(" 1password ", Some("Vault")),
            false,
        );
        assert!(current.is_none());
        let mut slack = sample("Slack", Some("general"));
        slack.bundle_id = Some("com.tinyspeck.slackmacgap".into());
        foreground_tick(&db, &settings, &mut current, start + 10, slack, false);
        foreground_tick(
            &db,
            &settings,
            &mut current,
            start + 15,
            sample("Google Chrome", Some("bank.example – Accounts")),
            false,
        );
        foreground_tick(
            &db,
            &settings,
            &mut current,
            start + 20,
            sample("Notes", Some("Plan")),
            false,
        );
        // Notes is still in front when the excluded window starts at 22:00.
        foreground_tick(
            &db,
            &settings,
            &mut current,
            local(9, 21, 59),
            sample("Notes", Some("Plan")),
            false,
        );
        foreground_tick(
            &db,
            &settings,
            &mut current,
            local(9, 22, 5),
            sample("Notes", Some("Plan")),
            false,
        );
        assert!(current.is_none());
        foreground_tick(
            &db,
            &settings,
            &mut current,
            local(9, 23, 0),
            sample("Terminal", None),
            false,
        );
        assert!(current.is_none());

        let stored = all_events(&db);
        assert!(
            stored.iter().all(|event| event.app_name == "Notes"),
            "{stored:?}"
        );
        let last = stored.iter().max_by_key(|event| event.occurred_at).unwrap();
        assert_eq!(last.ended_at, Some(local(9, 22, 0)));
        assert_nothing_excluded_stored(&db);
    }

    #[test]
    fn foreground_pause_closes_the_open_event_and_writes_nothing() {
        let db = db_with(|_| {});
        let mut current = None;
        let start = Utc::now().timestamp() - 600;
        let settings = db.settings().unwrap();
        foreground_tick(
            &db,
            &settings,
            &mut current,
            start,
            sample("Notes", Some("Plan")),
            false,
        );
        foreground_tick(
            &db,
            &settings,
            &mut current,
            start + 100,
            sample("Notes", Some("Plan")),
            false,
        );

        let paused_at = start + 120;
        db.update_settings(|settings| {
            settings.capture_paused_at = Some(paused_at);
            settings.capture_paused_until = Some(PAUSE_UNTIL_RESUMED);
            Ok(())
        })
        .unwrap();
        let settings = db.settings().unwrap();
        assert!(!capture::capture_allowed(&settings, start + 200));
        foreground_stopped_tick(&db, &settings, &mut current, start + 200);
        assert!(current.is_none());
        // Any write attempted during the pause is refused by the database too.
        let mut late = sample_event("Terminal", start + 300);
        assert!(!db.insert_event(&late, &fingerprint(&late)).unwrap());
        late.occurred_at = start + 110;
        late.ended_at = Some(start + 300);
        late.duration_seconds = 190;
        assert!(!db.insert_event(&late, &fingerprint(&late)).unwrap());

        let stored = all_events(&db);
        let notes = stored
            .iter()
            .find(|event| event.app_name == "Notes")
            .unwrap();
        assert_eq!(notes.ended_at, Some(paused_at));
        assert_eq!(notes.duration_seconds, 120);
        assert!(stored
            .iter()
            .all(|event| event.ended_at.unwrap() <= paused_at));
    }

    #[test]
    fn foreground_splits_when_pause_or_excluded_window_ends_between_samples() {
        for timed_window in [false, true] {
            let start = local(9, 21, 59);
            let db = db_with(|_| {});
            let mut current = None;
            foreground_tick(
                &db,
                &db.settings().unwrap(),
                &mut current,
                start,
                sample("Notes", Some("Plan")),
                false,
            );
            db.update_settings(|settings| {
                if timed_window {
                    settings.excluded_time_windows = vec![TimeWindow {
                        days: vec![5],
                        start_minute: 22 * 60,
                        end_minute: 22 * 60 + 1,
                    }];
                } else {
                    settings.capture_pause_history = vec![PauseSpan {
                        start: start + 60,
                        end: start + 120,
                    }];
                }
                Ok(())
            })
            .unwrap();
            let settings = db.settings().unwrap();
            foreground_tick(
                &db,
                &settings,
                &mut current,
                start + 180,
                sample("Notes", Some("Plan")),
                false,
            );
            foreground_tick(
                &db,
                &settings,
                &mut current,
                start + 240,
                sample("Notes", Some("Plan")),
                false,
            );
            let mut stored = all_events(&db);
            stored.sort_by_key(|event| event.occurred_at);
            assert_eq!(stored.len(), 2);
            assert_eq!(
                (stored[0].occurred_at, stored[0].ended_at),
                (start, Some(start + 60))
            );
            assert_eq!(
                (stored[1].occurred_at, stored[1].ended_at),
                (start + 180, Some(start + 240))
            );
            assert_nothing_excluded_stored(&db);
        }
    }

    #[test]
    fn time_nobody_sampled_is_not_recorded_as_work() {
        let start = local(9, 9, 0);
        let db = db_with(|_| {});
        let settings = db.settings().unwrap();
        let mut current = None;
        for at in [start, start + 60] {
            close_after_gap(&db, &settings, &mut current, at);
            foreground_tick(
                &db,
                &settings,
                &mut current,
                at,
                sample("Notes", Some("Plan")),
                false,
            );
        }
        // The Mac slept for two hours; the same window is in front afterwards.
        let woke = start + 60 + 7_200;
        close_after_gap(&db, &settings, &mut current, woke);
        assert!(current.is_none());
        for at in [woke, woke + 30] {
            close_after_gap(&db, &settings, &mut current, at);
            foreground_tick(
                &db,
                &settings,
                &mut current,
                at,
                sample("Notes", Some("Plan")),
                false,
            );
        }
        let mut stored = all_events(&db);
        stored.sort_by_key(|event| event.occurred_at);
        assert_eq!(
            stored
                .iter()
                .map(|event| (event.occurred_at, event.ended_at.unwrap()))
                .collect::<Vec<_>>(),
            [(start, start + 60), (woke, woke + 30)]
        );
    }

    #[test]
    fn capture_resumes_automatically_when_a_timed_pause_expires() {
        let now = Utc::now().timestamp();
        let db = db_with(|settings| {
            settings.capture_paused_at = Some(now - 3_600);
            settings.capture_paused_until = Some(now - 1);
        });
        let settings = db.settings().unwrap();
        assert!(capture::capture_allowed(&settings, now));
        let mut current = None;
        foreground_tick(
            &db,
            &settings,
            &mut current,
            now,
            sample("Notes", None),
            false,
        );
        assert_eq!(all_events(&db).len(), 1);
        // The expired span still excludes what happened during the pause.
        let during = sample_event("Notes", now - 1_800);
        assert!(!db.insert_event(&during, &fingerprint(&during)).unwrap());
    }

    fn sample_event(app: &str, at: i64) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at + 10),
            duration_seconds: 10,
            app_name: app.into(),
            window_title: None,
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        }
    }

    #[test]
    fn editor_ingest_never_stores_excluded_apps_titles_or_times() {
        let db = db_with(|settings| {
            settings.excluded_apps = vec!["Code".into()];
            settings.excluded_time_windows = vec![friday_night()];
        });
        let rules = Exclusions::from_settings(&db.settings().unwrap());
        assert!(rules.excludes_app("Visual Studio Code"));
        let editor = |app: &str, at: i64, file: &str| ActivityEvent {
            source: ActivitySource::EditorHistory,
            window_title: Some(format!("Memoprism — {file}")),
            page_title: Some(file.into()),
            ended_at: None,
            duration_seconds: 0,
            ..sample_event(app, at)
        };
        let imported = ingest_editor_events(
            &db,
            &rules,
            vec![
                editor("Visual Studio Code", local(9, 10, 0), "src/a.rs"),
                editor("Cursor", local(9, 10, 0), "src/b.rs"),
                editor("Cursor", local(9, 23, 0), "src/c.rs"),
            ],
        )
        .unwrap();
        assert_eq!(imported, 1);
        let stored = all_events(&db);
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].page_title.as_deref(), Some("src/b.rs"));
        assert_nothing_excluded_stored(&db);
    }

    fn native_events(events: Vec<ExtensionBrowserEvent>) -> NativeEnvelope {
        NativeEnvelope {
            protocol_version: 1,
            request_id: "request".into(),
            extension_id: "abcdefghijklmnopabcdefghijklmnop".into(),
            pairing_token: "token".into(),
            sent_at: "2026-01-10T00:00:00Z".into(),
            kind: "events".into(),
            browser_profile_id: None,
            browser: None,
            payload: Some(ExtensionEventBatch {
                protocol_version: 1,
                source: "chrome_extension".into(),
                extension_id: "abcdefghijklmnopabcdefghijklmnop".into(),
                sent_at: "2026-01-10T00:00:00Z".into(),
                events,
            }),
        }
    }

    fn browser_event(url: &str, title: &str, start: i64, seconds: i64) -> ExtensionBrowserEvent {
        let iso = |at: i64| {
            chrono::DateTime::from_timestamp(at, 0)
                .unwrap()
                .to_rfc3339()
        };
        ExtensionBrowserEvent {
            id: Uuid::new_v4().to_string(),
            browser_profile_id: "Default".into(),
            browser: None,
            url: url.into(),
            title: title.into(),
            started_at: iso(start),
            ended_at: iso(start + seconds),
            duration_ms: seconds * 1_000,
            incognito: false,
        }
    }

    // EXTENSION_SEEN is process-wide: only these tests may record Brave or
    // Edge coverage, and each owns one browser so they can run in parallel.
    #[test]
    fn extension_events_are_labelled_with_the_bound_profiles_browser() {
        let db = db_with(|settings| {
            settings.collection_enabled = true;
            settings.selected_chrome_profiles = vec!["brave:Default".into()];
        });
        let start = Utc::now().timestamp() - 60;
        let mut brave = browser_event("https://example.com/brave", "Brave page", start, 30);
        brave.browser_profile_id = "brave:Default".into();
        brave.browser = Some("brave".into());

        let accepted = ingest_extension_batch(
            &db,
            &db.settings().unwrap(),
            native_events(vec![brave]).payload.unwrap(),
        )
        .unwrap();

        assert_eq!(accepted.len(), 1);
        let stored = all_events(&db);
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].app_name, "Brave Browser");
        assert_eq!(
            stored[0].browser_profile_id.as_deref(),
            Some("brave:Default")
        );
        // An accepted event means the extension is timing Brave.
        assert!(extension_covers("Brave Browser", Utc::now().timestamp()));
    }

    #[test]
    fn extension_bound_to_another_browsers_profile_is_refused_out_loud() {
        let db = db_with(|settings| {
            settings.collection_enabled = true;
            settings.selected_chrome_profiles = vec!["edge:Default".into()];
        });
        let start = Utc::now().timestamp() - 60;
        // An older build always says "chrome", even when it runs in Edge.
        for reported in [Some("chrome"), None] {
            let mut event = browser_event("https://example.com/edge", "Edge page", start, 30);
            event.browser_profile_id = "edge:Default".into();
            event.browser = reported.map(Into::into);
            let error = ingest_extension_batch(
                &db,
                &db.settings().unwrap(),
                native_events(vec![event]).payload.unwrap(),
            )
            .unwrap_err();
            assert_eq!(error.0, 409);
            assert!(error.1.contains("runs in Google Chrome"), "{}", error.1);
            assert!(error.1.contains("Microsoft Edge profile"), "{}", error.1);
        }
        assert!(all_events(&db).is_empty());
    }

    #[test]
    fn foreground_time_is_covered_only_for_the_browser_whose_extension_reports() {
        let now = Utc::now().timestamp();
        let settings = crate::models::Settings {
            selected_chrome_profiles: vec!["edge:Work".into(), "arc:Default".into()],
            ..Default::default()
        };
        // Unselected profiles send nothing Memoprism keeps: no coverage.
        note_extension_profile(&settings, "edge:Home", "edge", now);
        assert!(!extension_covers("Microsoft Edge", now));
        // An extension in Chrome bound to an Edge profile is not timing Edge.
        note_extension_profile(&settings, "edge:Work", "chrome", now);
        assert!(!extension_covers("Microsoft Edge", now));
        // Arc has no companion support.
        note_extension_profile(&settings, "arc:Default", "arc", now);
        assert!(!extension_covers("Arc", now));

        note_extension_profile(&settings, "edge:Work", "edge", now);
        assert!(extension_covers("microsoft edge", now));
        assert!(!extension_covers("Microsoft Edge", now + 120));
    }

    #[test]
    fn native_envelope_never_stores_excluded_sites_titles_or_times() {
        let db = db_with(|settings| {
            settings.selected_chrome_profiles = vec!["Default".into()];
            settings.excluded_domains = vec!["bank.example".into(), "www.google.com".into()];
            settings.excluded_time_windows = vec![friday_night()];
        });
        db.set_pairing_token("token").unwrap();
        let events = vec![
            browser_event("https://example.com/a", "Allowed", local(9, 10, 0), 30),
            browser_event("https://www.bank.example/", "Bank", local(9, 10, 1), 30),
            browser_event(
                "https://google.com/search?q=secret",
                "secret - Google Search",
                local(9, 10, 2),
                30,
            ),
            browser_event(
                "https://example.com/b",
                "Paying bank.example bill",
                local(9, 10, 3),
                30,
            ),
            browser_event("https://example.com/c", "Night", local(9, 23, 0), 30),
        ];
        let ids = events
            .iter()
            .map(|event| event.id.clone())
            .collect::<Vec<_>>();

        let response = handle_native_envelope(&db, native_events(events));

        // Dropped events are still acknowledged so the extension does not resend.
        assert_eq!(response["ok"], true);
        assert_eq!(response["acceptedEventIds"], serde_json::json!(ids));
        let stored = all_events(&db);
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].url.as_deref(), Some("https://example.com/a"));
        assert_nothing_excluded_stored(&db);
    }

    #[cfg(feature = "chrome-extension")]
    #[test]
    fn http_ingestion_never_stores_excluded_data_and_refuses_paused_capture() {
        let db = db_with(|settings| {
            settings.selected_chrome_profiles = vec!["Default".into()];
            settings.excluded_domains = vec!["bank.example".into()];
            settings.excluded_apps = vec!["Slack".into()];
        });
        db.set_pairing_token("token").unwrap();
        let send = |events: Vec<ExtensionBrowserEvent>| {
            let server = Server::http("127.0.0.1:0").unwrap();
            let address = server.server_addr().to_ip().unwrap();
            let batch = native_events(events).payload.unwrap();
            let body = serde_json::to_string(&batch).unwrap();
            let client = thread::spawn(move || {
                let mut stream = std::net::TcpStream::connect(address).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                write!(stream,
                    "POST /v1/extension/events HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(), body).unwrap();
                let mut response = String::new();
                stream.read_to_string(&mut response).unwrap();
            });
            let mut request = server.recv().unwrap();
            let result = handle_ingestion_request(&db, &mut request);
            request.respond(Response::from_string("handled")).unwrap();
            client.join().unwrap();
            result
        };
        let now = Utc::now().timestamp() - 60;
        let response = send(vec![
            browser_event("https://example.com/work", "Work", now, 10),
            browser_event("https://bank.example/", "Private", now, 10),
            browser_event(
                "https://example.com/private",
                "bank.example account",
                now,
                10,
            ),
        ])
        .unwrap();
        let response: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(response["acceptedEventIds"].as_array().unwrap().len(), 3);
        assert_eq!(all_events(&db).len(), 1);
        assert_nothing_excluded_stored(&db);

        db.update_settings(|settings| {
            settings.capture_paused_at = Some(now - 10);
            settings.capture_paused_until = Some(PAUSE_UNTIL_RESUMED);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            send(vec![browser_event(
                "https://example.com/new",
                "New",
                now,
                10
            )]),
            Err((409, "collection paused".into()))
        );
        assert_eq!(all_events(&db).len(), 1);
    }

    #[test]
    fn bootstrap_history_applies_exclusions_before_storage() {
        let db = db_with(|settings| {
            settings.selected_chrome_profiles = vec!["Default".into()];
            settings.excluded_domains = vec!["bank.example".into()];
        });
        let at = Utc::now().timestamp() - 40 * 86_400;
        let history = chrome_history_fixture(&[
            ("https://bank.example/private", "Private", at, 30),
            ("https://example.com/work", "Work", at, 30),
        ]);
        db.save_chrome_profiles(
            &[(
                "Default".into(),
                "Default".into(),
                history.path().to_string_lossy().into_owned(),
            )],
            |_| false,
        )
        .unwrap();
        assert_eq!(import_selected_chrome_history(&db, 60).unwrap(), 1);
        let stored = all_events(&db);
        assert_eq!(stored.len(), 1);
        assert!(stored[0].is_bootstrap);
        assert_eq!(stored[0].url.as_deref(), Some("https://example.com/work"));
        assert_nothing_excluded_stored(&db);
    }

    #[test]
    fn native_envelope_refuses_events_while_paused_and_reports_the_pause() {
        let db = db_with(|settings| {
            settings.selected_chrome_profiles = vec!["Default".into()];
            settings.capture_paused_at = Some(Utc::now().timestamp() - 60);
            settings.capture_paused_until = Some(Utc::now().timestamp() + 3_600);
        });
        db.set_pairing_token("token").unwrap();
        let now = Utc::now().timestamp();
        let response = handle_native_envelope(
            &db,
            native_events(vec![browser_event(
                "https://example.com/",
                "Example",
                now - 30,
                20,
            )]),
        );
        assert_eq!(response["ok"], false);
        assert_eq!(response["errorCode"], "unavailable");
        assert!(all_events(&db).is_empty());

        let mut status = native_events(vec![]);
        status.kind = "status".into();
        status.payload = None;
        let response = handle_native_envelope(&db, status);
        assert_eq!(response["collectionEnabled"], false);
        assert_eq!(response["captureState"], "paused");
        assert!(response["pausedUntil"].is_i64());
    }

    #[test]
    fn extension_policy_reports_excluded_windows_as_not_collecting() {
        let mut settings = crate::models::Settings {
            collection_enabled: true,
            excluded_domains: vec!["https://www.Bank.example/login".into()],
            ..Default::default()
        };
        let policy = extension_policy(&settings);
        assert_eq!(policy["collectionEnabled"], true);
        assert_eq!(
            policy["excludedDomains"],
            serde_json::json!(["bank.example"])
        );
        let now = Local::now();
        let minute = (now.hour() * 60 + now.minute()) as u16;
        settings.excluded_time_windows = vec![TimeWindow {
            days: vec![0, 1, 2, 3, 4, 5, 6],
            start_minute: minute,
            end_minute: (minute + 2) % 1440,
        }];
        let policy = extension_policy(&settings);
        assert_eq!(policy["collectionEnabled"], false);
        assert_eq!(policy["inExcludedWindow"], true);
    }

    #[test]
    fn excluded_urls_yield_no_search_query() {
        let rules = Exclusions::new(&[], &["google.com".into()], &[]);
        assert_eq!(
            search_query_unless_excluded("https://www.google.com/search?q=secret", &rules),
            None
        );
        assert_eq!(
            search_query_unless_excluded("https://www.bing.com/search?q=rust", &rules),
            Some("rust".into())
        );
    }
}
