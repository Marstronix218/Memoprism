//! Screen context (prototype): detail close to a screen recording, without
//! recording the screen.
//!
//! While the foreground collector records an app (so after pauses, excluded
//! apps, excluded sites and excluded time windows have been applied), the
//! [`Sampler`] reads the visible text of that app's focused window through the
//! Accessibility API ([`ax_macos`]). The text is redacted line by line and
//! buffered as short-lived raw snapshots. Every few minutes the on-device
//! model turns one closed time window of snapshots into a structured segment
//! (title, summary, artifacts, actions), and the raw snapshots for that window
//! are deleted. Raw text that is never summarized is deleted after
//! [`RAW_RETENTION_SECONDS`] regardless.
//!
//! With the separate "all displays" opt-in, the topmost window on each other
//! display is read too (at most every [`VISIBLE_READ_INTERVAL_SECONDS`]) and
//! stored marked as visible but not focused, so a document open beside the
//! user's work counts as reference material rather than work.

#[cfg(target_os = "macos")]
mod ax_macos;

use std::collections::{HashMap, HashSet};

use chrono::{Local, TimeZone};
use rusqlite::{params, Connection};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{
    db::Database,
    error::AppResult,
    exclusions::Exclusions,
    model::{self, tasks, ModelProvider},
    models::{ActivityEvent, Settings},
    redaction,
};

/// Raw snapshot text never outlives this, summarized or not.
pub const RAW_RETENTION_SECONDS: i64 = 2 * 3600;
/// Summaries follow the activity timeline's retention.
pub const SEGMENT_RETENTION_SECONDS: i64 = 30 * 86_400;
/// One summary covers at most this much time.
pub const SUMMARY_WINDOW_SECONDS: i64 = 10 * 60;
/// Within one window, a new reading is taken at most this often (a change of
/// app or window title is read at once).
const MIN_READ_INTERVAL_SECONDS: i64 = 15;
/// A floor between reads even when the title changes, for apps whose titles
/// change by themselves (timers, counters, running commands).
const MIN_READ_GAP_SECONDS: i64 = 5;
/// A window whose summarizing fails this often is dropped unsummarized.
const MAX_ATTEMPTS: u32 = 3;
const SNAPSHOT_MAX_CHARS: usize = 4_000;
const LINE_MAX_CHARS: usize = 300;
/// Editable fields can hold a whole document; only the start is kept.
const FIELD_MAX_CHARS: usize = 1_500;
const DIGEST_MAX_CHARS: usize = 14_000;
const DIGEST_MIN_CHARS: usize = 1_000;
const WINDOWS_PER_TICK: usize = 3;
/// Windows visible on other displays change less often than the focused one
/// and cost an AX walk each, so they are read at most this often.
const VISIBLE_READ_INTERVAL_SECONDS: i64 = 30;
/// Smaller windows (palettes, popovers, notification banners) are not the
/// window a display is showing.
const VISIBLE_MIN_WIDTH: f64 = 240.0;
const VISIBLE_MIN_HEIGHT: f64 = 160.0;
/// The digest marks readings of unfocused windows with this.
const VISIBLE_MARK: &str = " (visible, not focused)";
/// All reads of other displays in one pass share this budget, so slow apps
/// cannot hold up the next foreground sample for long.
const VISIBLE_PASS_BUDGET: std::time::Duration = std::time::Duration::from_secs(1);
/// Bundle id prefixes of browsers. A browser window on another display is
/// read only when its page URL was found, so site exclusions can be checked.
const BROWSER_BUNDLE_PREFIXES: &[&str] = &[
    "com.apple.safari",
    "com.google.chrome",
    "org.chromium.",
    "org.mozilla.",
    "com.microsoft.edge",
    "com.brave.browser",
    "company.thebrowser.",
    "com.vivaldi.",
    "com.operasoftware.",
    "app.zen-browser.",
];

/// A rectangle in global display coordinates (origin at the top left of the
/// main display), laid out like `CGRect`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn near(&self, other: &Rect, tolerance: f64) -> bool {
        (self.x - other.x).abs() <= tolerance
            && (self.y - other.y).abs() <= tolerance
            && (self.width - other.width).abs() <= tolerance
            && (self.height - other.height).abs() <= tolerance
    }
}

/// One on-screen window as the window server lists it (no title, no pixels).
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenWindow {
    /// The window server's id for the window.
    pub window_id: u32,
    pub pid: i32,
    pub app_name: String,
    pub layer: i64,
    pub alpha: f64,
    pub bounds: Rect,
}

/// The window each display shows: the frontmost ordinary window (layer 0,
/// not transparent, not tiny) whose center lies on that display. `windows`
/// is in front-to-back order. A window is assigned to one display at most.
pub fn topmost_per_display<'a>(
    windows: &'a [ScreenWindow],
    displays: &[Rect],
) -> Vec<&'a ScreenWindow> {
    let mut shown: Vec<&ScreenWindow> = Vec::new();
    for display in displays {
        let front = windows.iter().find(|window| {
            let (x, y) = window.bounds.center();
            window.layer == 0
                && window.alpha > 0.05
                && window.bounds.width >= VISIBLE_MIN_WIDTH
                && window.bounds.height >= VISIBLE_MIN_HEIGHT
                && display.contains(x, y)
        });
        if let Some(front) = front {
            if !shown.iter().any(|seen| seen.window_id == front.window_id) {
                shown.push(front);
            }
        }
    }
    shown
}

/// What reading a visible window found.
pub enum VisibleRead {
    Read(Box<AxReading>),
    /// The window is the app's focused window, already read as such.
    Focused,
    /// No AX window could be tied to the window server's entry.
    Missing,
}

/// Whether an app identity (names and bundle ids) belongs to a browser.
fn is_browser(identity: &[String]) -> bool {
    identity.iter().any(|id| {
        let id = id.to_ascii_lowercase();
        BROWSER_BUNDLE_PREFIXES
            .iter()
            .any(|prefix| id.starts_with(prefix))
    })
}

/// One text-bearing AX element.
#[derive(Debug, Clone, PartialEq)]
pub struct AxNode {
    pub role: String,
    pub subrole: Option<String>,
    pub text: String,
    pub focused: bool,
}

/// What one read of a focused window returned.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AxReading {
    pub window_title: Option<String>,
    /// The page URL when the window shows web content.
    pub url: Option<String>,
    /// The URL of every web area read (split views, frames), first included.
    pub page_urls: Vec<String>,
    /// Some web area had no URL, so its site could not be checked.
    pub unaddressed_pages: bool,
    pub nodes: Vec<AxNode>,
    pub focused: Option<AxNode>,
    pub selected_text: Option<String>,
}

pub fn initialize_schema(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS screen_snapshots(
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           captured_at INTEGER NOT NULL,
           app_name TEXT NOT NULL,
           window_title TEXT,
           content_hash TEXT NOT NULL,
           text TEXT NOT NULL,
           focused INTEGER NOT NULL DEFAULT 1,
           app_ids TEXT NOT NULL DEFAULT '[]');
         CREATE INDEX IF NOT EXISTS screen_snapshots_time_idx ON screen_snapshots(captured_at);
         CREATE TABLE IF NOT EXISTS screen_segments(
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           started_at INTEGER NOT NULL,
           ended_at INTEGER NOT NULL,
           apps TEXT NOT NULL,
           title TEXT NOT NULL,
           summary TEXT NOT NULL,
           artifacts TEXT NOT NULL,
           actions TEXT NOT NULL,
           model TEXT NOT NULL,
           created_at INTEGER NOT NULL,
           visible_apps TEXT NOT NULL DEFAULT '[]');
         CREATE INDEX IF NOT EXISTS screen_segments_time_idx ON screen_segments(started_at DESC);",
    )?;
    // Tables created before the all-displays option lack these columns.
    add_column(
        conn,
        "screen_snapshots",
        "focused",
        "INTEGER NOT NULL DEFAULT 1",
    )?;
    add_column(
        conn,
        "screen_snapshots",
        "app_ids",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;
    add_column(
        conn,
        "screen_segments",
        "visible_apps",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;
    Ok(())
}

fn add_column(conn: &Connection, table: &str, column: &str, declaration: &str) -> AppResult<()> {
    let exists = conn
        .prepare(&format!(
            "SELECT 1 FROM pragma_table_info('{table}') WHERE name='{column}'"
        ))?
        .exists([])?;
    if !exists {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {declaration}"),
            [],
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------- reading

/// Whether this process may read other apps' AX trees.
pub fn accessibility_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        ax_macos::trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[cfg(target_os = "macos")]
fn read_window(pid: i32, first_read_of_process: bool) -> Option<AxReading> {
    ax_macos::read_focused_window(pid, first_read_of_process)
}

#[cfg(not(target_os = "macos"))]
fn read_window(_pid: i32, _first_read_of_process: bool) -> Option<AxReading> {
    None
}

/// The window each display shows, front to back per display.
#[cfg(target_os = "macos")]
fn visible_windows() -> Vec<ScreenWindow> {
    let windows = ax_macos::on_screen_windows();
    topmost_per_display(&windows, &ax_macos::displays())
        .into_iter()
        .cloned()
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn visible_windows() -> Vec<ScreenWindow> {
    vec![]
}

#[cfg(target_os = "macos")]
fn read_visible_window(window: &ScreenWindow, skip_focused: bool) -> VisibleRead {
    ax_macos::read_window_at(window, skip_focused)
}

#[cfg(not(target_os = "macos"))]
fn read_visible_window(_: &ScreenWindow, _: bool) -> VisibleRead {
    VisibleRead::Missing
}

#[cfg(target_os = "macos")]
fn app_identity(pid: i32) -> Option<Vec<String>> {
    ax_macos::app_identity(pid)
}

#[cfg(not(target_os = "macos"))]
fn app_identity(_: i32) -> Option<Vec<String>> {
    None
}

/// Collapses whitespace and drops lines that carry no information.
fn clean_line(line: &str) -> Option<String> {
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let informative = line.chars().filter(|c| c.is_alphanumeric()).count() >= 2;
    informative.then_some(line)
}

/// Turns one reading into the text stored for it: the focused field and the
/// selection first (marked), then the window's text in reading order. Lines
/// are deduplicated, redacted one at a time (a line that looks like it holds
/// a secret is dropped whole), and lines mentioning an excluded site are
/// dropped.
pub fn assemble(reading: &AxReading, exclusions: &Exclusions) -> String {
    let mut seen = HashSet::new();
    if let Some(title) = reading.window_title.as_deref().and_then(clean_line) {
        seen.insert(title);
    }
    let mut out = String::new();
    let mut push = |prefix: &str, raw: &str, out: &mut String| -> bool {
        for line in raw.lines() {
            let Some(line) = clean_line(line) else {
                continue;
            };
            if !seen.insert(line.clone()) || exclusions.mentions_excluded(&line) {
                continue;
            }
            let safe = redaction::external_text(&line, LINE_MAX_CHARS);
            if safe == "[redacted]" || clean_line(&safe).is_none() {
                continue;
            }
            if out.len() + safe.len() + prefix.len() + 1 > SNAPSHOT_MAX_CHARS {
                return false;
            }
            out.push_str(prefix);
            out.push_str(&safe);
            out.push('\n');
        }
        true
    };
    let truncated = |text: &str| text.chars().take(FIELD_MAX_CHARS).collect::<String>();
    if let Some(focused) = reading.focused.as_ref() {
        push("[focused] ", &truncated(&focused.text), &mut out);
    }
    if let Some(selected) = reading.selected_text.as_deref() {
        push("[selected] ", &truncated(selected), &mut out);
    }
    for node in &reading.nodes {
        if node.focused {
            continue;
        }
        if !push("", &truncated(&node.text), &mut out) {
            break;
        }
    }
    out.trim_end().to_string()
}

/// The collector checked exclusions against the title it sampled; the AX read
/// comes a moment later and may show another window or browser tab. The
/// reading is kept only when its own title and URL pass the same checks and
/// its title still matches the recorded one.
fn reading_allowed(reading: &AxReading, event: &ActivityEvent, exclusions: &Exclusions) -> bool {
    if let (Some(recorded), Some(read)) = (&event.window_title, &reading.window_title) {
        if recorded != read {
            return false;
        }
    }
    let mut seen = event.clone();
    seen.window_title = reading
        .window_title
        .clone()
        .or_else(|| event.window_title.clone());
    seen.url = reading.url.clone();
    !exclusions.matches_content(&seen)
        && !reading
            .url
            .iter()
            .chain(&reading.page_urls)
            .any(|url| exclusions.excludes_url(url))
}

fn content_hash(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().take(12).map(|b| format!("{b:02x}")).collect()
}

/// Per-collector state: when the current window was last read and what it
/// held, and which processes have already been asked to expose their tree.
#[derive(Default)]
pub struct Sampler {
    last_key: Option<(String, Option<String>)>,
    last_read_at: i64,
    last_hash: Option<String>,
    prepared_pids: HashSet<i32>,
    last_visible_read_at: i64,
    /// Last stored text per visible window, keyed by window server id.
    visible_hashes: HashMap<u32, String>,
    visible_rotation: usize,
}

impl Sampler {
    /// Whether the open event should be read now.
    fn due(&self, key: &(String, Option<String>), now: i64) -> bool {
        let elapsed = now.saturating_sub(self.last_read_at);
        if self.last_key.is_none() {
            true
        } else if self.last_key.as_ref() != Some(key) {
            elapsed >= MIN_READ_GAP_SECONDS
        } else {
            elapsed >= MIN_READ_INTERVAL_SECONDS
        }
    }

    /// Called by the foreground collector after an event for `pid` was
    /// recorded (never for an excluded or paused app). Stores a snapshot when
    /// the window's text changed since the last one.
    pub fn observe(
        &mut self,
        db: &Database,
        settings: &Settings,
        event: &ActivityEvent,
        pid: Option<i32>,
        now: i64,
    ) {
        if !settings.screen_context_enabled {
            return;
        }
        let Some(pid) = pid else {
            return;
        };
        let key = (event.app_name.clone(), event.window_title.clone());
        if !self.due(&key, now) {
            return;
        }
        let first_read = self.prepared_pids.insert(pid);
        self.last_key = Some(key);
        self.last_read_at = now;
        let Some(reading) = read_window(pid, first_read) else {
            return;
        };
        let exclusions = Exclusions::from_settings(settings);
        if !reading_allowed(&reading, event, &exclusions) {
            return;
        }
        let text = assemble(&reading, &exclusions);
        if text.is_empty() {
            return;
        }
        let hash = content_hash(&text);
        if self.last_hash.as_deref() == Some(hash.as_str()) {
            return;
        }
        self.last_hash = Some(hash.clone());
        let title = event
            .window_title
            .as_deref()
            .or(reading.window_title.as_deref());
        if let Err(error) = insert_snapshot(db, now, &event.app_name, title, &hash, &text) {
            eprintln!("screen context snapshot was not stored: {error}");
        }
    }

    fn visible_due(&self, settings: &Settings, now: i64) -> bool {
        settings.screen_context_enabled
            && settings.screen_context_all_displays
            && (self.last_visible_read_at == 0
                || now.saturating_sub(self.last_visible_read_at) >= VISIBLE_READ_INTERVAL_SECONDS)
    }

    /// With the all-displays option, reads the window each display shows
    /// besides the focused one. Called only after the focused app was
    /// recorded, so pauses and excluded times already stop it. `skip_app`
    /// names apps that must not be read (Memoprism itself, browsers the extension
    /// covers); excluded apps and sites are checked here.
    pub fn observe_visible(
        &mut self,
        db: &Database,
        settings: &Settings,
        focused_event: &ActivityEvent,
        focused_pid: Option<i32>,
        now: i64,
        skip_app: impl Fn(&str) -> bool,
    ) {
        if !self.visible_due(settings, now) {
            return;
        }
        self.last_visible_read_at = now;
        // Without the focused app's pid the focused window cannot be told
        // apart, and would be stored as merely visible.
        let Some(focused_pid) = focused_pid else {
            return;
        };
        let started = std::time::Instant::now();
        let windows = visible_windows();
        let exclusions = Exclusions::from_settings(settings);
        let own_pid = std::process::id() as i32;
        let mut current = HashMap::new();
        // Start each pass at a different display, so one slow app cannot
        // keep the displays after it from ever being read.
        let offset = self.visible_rotation % windows.len().max(1);
        self.visible_rotation = self.visible_rotation.wrapping_add(1);
        let mut unreached = Vec::new();
        for window in windows[offset..].iter().chain(&windows[..offset]) {
            if started.elapsed() > VISIBLE_PASS_BUDGET {
                unreached.push(window.window_id);
                continue;
            }
            if window.pid == own_pid {
                continue;
            }
            // Fail closed: an app whose bundle cannot be identified cannot be
            // checked against exclusions by bundle id.
            let Some(identity) = app_identity(window.pid) else {
                continue;
            };
            if std::iter::once(&window.app_name)
                .chain(identity.iter())
                .filter(|name| !name.is_empty())
                .any(|name| skip_app(name) || exclusions.excludes_app(name))
            {
                continue;
            }
            let reading = match read_visible_window(window, window.pid == focused_pid) {
                VisibleRead::Read(reading) => reading,
                VisibleRead::Focused => {
                    // Still shown; keep its hash so it is not stored again
                    // when focus moves away unchanged.
                    if let Some(hash) = self.visible_hashes.get(&window.window_id) {
                        current.insert(window.window_id, hash.clone());
                    }
                    continue;
                }
                VisibleRead::Missing => continue,
            };
            // A page whose site is unknown cannot be checked against site
            // exclusions; neither can a browser window with no page found.
            if reading.unaddressed_pages || (reading.url.is_none() && is_browser(&identity)) {
                continue;
            }
            // Private Firefox and Safari windows are known only by their
            // title, so a browser window without one is not read either.
            if is_browser(&identity)
                && reading
                    .window_title
                    .as_deref()
                    .is_none_or(|title| crate::private_browsing::is_private_title(&identity, title))
            {
                continue;
            }
            let Some((hash, text)) = visible_snapshot(window, &reading, focused_event, &exclusions)
            else {
                continue;
            };
            // The option may have been turned off while this pass ran.
            let still_on = db.settings().is_ok_and(|latest| {
                latest.screen_context_enabled && latest.screen_context_all_displays
            });
            if !still_on {
                return;
            }
            if self.visible_hashes.get(&window.window_id) != Some(&hash) {
                let stored = store_snapshot(
                    db,
                    &NewSnapshot {
                        at: now,
                        app: &window.app_name,
                        title: reading.window_title.as_deref(),
                        hash: &hash,
                        text: &text,
                        focused: false,
                        app_ids: &identity,
                    },
                );
                if let Err(error) = stored {
                    eprintln!("screen context snapshot was not stored: {error}");
                }
            }
            current.insert(window.window_id, hash);
        }
        // Windows this pass did not reach keep their last text, so they are
        // not stored again unchanged.
        for id in unreached {
            if let Some(hash) = self.visible_hashes.get(&id) {
                current.insert(id, hash.clone());
            }
        }
        // Windows no longer shown are forgotten, so the map stays small.
        self.visible_hashes = current;
    }
}

/// The text to store for one visible window and its hash, or `None` when the
/// window is excluded or has no informative text.
fn visible_snapshot(
    window: &ScreenWindow,
    reading: &AxReading,
    focused_event: &ActivityEvent,
    exclusions: &Exclusions,
) -> Option<(String, String)> {
    let event = ActivityEvent {
        app_name: window.app_name.clone(),
        window_title: None,
        url: None,
        page_title: None,
        search_query: None,
        browser_profile_id: None,
        ..focused_event.clone()
    };
    if !reading_allowed(reading, &event, exclusions) {
        return None;
    }
    let text = assemble(reading, exclusions);
    if text.is_empty() {
        return None;
    }
    let hash = content_hash(&text);
    Some((hash, text))
}

// ---------------------------------------------------------------- storage

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub id: i64,
    pub captured_at: i64,
    pub app_name: String,
    pub window_title: Option<String>,
    pub text: String,
    /// False for a window visible on another display without focus.
    pub focused: bool,
    /// Bundle ids and names of an unfocused window's app.
    pub app_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub id: i64,
    pub started_at: i64,
    pub ended_at: i64,
    pub apps: Vec<String>,
    pub title: String,
    pub summary: String,
    pub artifacts: Vec<String>,
    pub actions: Vec<String>,
}

fn insert_snapshot(
    db: &Database,
    at: i64,
    app: &str,
    title: Option<&str>,
    hash: &str,
    text: &str,
) -> AppResult<()> {
    store_snapshot(
        db,
        &NewSnapshot {
            at,
            app,
            title,
            hash,
            text,
            focused: true,
            app_ids: &[],
        },
    )
}

struct NewSnapshot<'a> {
    at: i64,
    app: &'a str,
    title: Option<&'a str>,
    hash: &'a str,
    text: &'a str,
    focused: bool,
    app_ids: &'a [String],
}

fn store_snapshot(db: &Database, snapshot: &NewSnapshot) -> AppResult<()> {
    db.conn().execute(
        "INSERT INTO screen_snapshots(captured_at,app_name,window_title,content_hash,text,focused,app_ids)
         VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            snapshot.at,
            snapshot.app,
            snapshot.title,
            snapshot.hash,
            snapshot.text,
            snapshot.focused,
            serde_json::to_string(snapshot.app_ids)?
        ],
    )?;
    Ok(())
}

fn oldest_snapshot_at(db: &Database) -> AppResult<Option<i64>> {
    Ok(db
        .conn()
        .query_row("SELECT MIN(captured_at) FROM screen_snapshots", [], |row| {
            row.get(0)
        })?)
}

fn snapshots_between(db: &Database, start: i64, end: i64) -> AppResult<Vec<Snapshot>> {
    let conn = db.conn();
    let mut statement = conn.prepare(
        "SELECT id,captured_at,app_name,window_title,text,focused,app_ids FROM screen_snapshots
         WHERE captured_at >= ?1 AND captured_at < ?2 ORDER BY captured_at,id",
    )?;
    let rows = statement.query_map([start, end], |row| {
        Ok(Snapshot {
            id: row.get(0)?,
            captured_at: row.get(1)?,
            app_name: row.get(2)?,
            window_title: row.get(3)?,
            text: row.get(4)?,
            focused: row.get(5)?,
            app_ids: serde_json::from_str(&row.get::<_, String>(6)?).unwrap_or_default(),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Returns how many of the rows still existed.
fn delete_snapshot_ids(conn: &Connection, ids: &[i64]) -> AppResult<usize> {
    let mut statement = conn.prepare("DELETE FROM screen_snapshots WHERE id=?1")?;
    let mut deleted = 0;
    for id in ids {
        deleted += statement.execute([id])?;
    }
    Ok(deleted)
}

fn delete_snapshots(db: &Database, ids: &[i64]) -> AppResult<()> {
    delete_snapshot_ids(&db.conn(), ids)?;
    Ok(())
}

/// The apps one summary window covers.
struct WindowApps {
    /// Apps the user worked in (focused windows), shown with the summary.
    worked: Vec<String>,
    /// Names and bundle ids of apps only visible on another display, kept so
    /// a later exclusion of one of them also removes the summary.
    visible: Vec<String>,
}

/// Deletes the window's raw snapshots and stores its segment in one
/// transaction. When some snapshots are already gone (the feature or the
/// all-displays option was turned off, or an exclusion purged them while the
/// model ran), nothing is stored: the summary may draw on deleted text.
#[allow(clippy::too_many_arguments)]
fn finish_window(
    db: &Database,
    ids: &[i64],
    start: i64,
    end: i64,
    apps: &WindowApps,
    summary: &tasks::ScreenSummary,
    model_id: &str,
    now: i64,
) -> AppResult<bool> {
    let mut conn = db.conn();
    let tx = conn.transaction()?;
    let deleted = delete_snapshot_ids(&tx, ids)?;
    if deleted < ids.len() {
        tx.commit()?;
        return Ok(false);
    }
    insert_segment_into(&tx, start, end, apps, summary, model_id, now)?;
    tx.commit()?;
    Ok(true)
}

/// Deletes every buffered raw snapshot (the feature was turned off).
pub fn clear_buffer(db: &Database) -> AppResult<()> {
    db.conn().execute("DELETE FROM screen_snapshots", [])?;
    Ok(())
}

/// Deletes buffered text of unfocused windows (the all-displays option was
/// turned off).
pub fn clear_visible(db: &Database) -> AppResult<()> {
    db.conn()
        .execute("DELETE FROM screen_snapshots WHERE focused=0", [])?;
    Ok(())
}

#[cfg(test)]
fn insert_segment(
    db: &Database,
    start: i64,
    end: i64,
    apps: &[String],
    summary: &tasks::ScreenSummary,
    model_id: &str,
    now: i64,
) -> AppResult<()> {
    let apps = WindowApps {
        worked: apps.to_vec(),
        visible: vec![],
    };
    insert_segment_into(&db.conn(), start, end, &apps, summary, model_id, now)
}

fn insert_segment_into(
    conn: &Connection,
    start: i64,
    end: i64,
    apps: &WindowApps,
    summary: &tasks::ScreenSummary,
    model_id: &str,
    now: i64,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO screen_segments(started_at,ended_at,apps,title,summary,artifacts,actions,model,created_at,visible_apps)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            start,
            end,
            serde_json::to_string(&apps.worked)?,
            summary.title,
            summary.summary,
            serde_json::to_string(&summary.artifacts)?,
            serde_json::to_string(&summary.actions)?,
            model_id,
            now,
            serde_json::to_string(&apps.visible)?
        ],
    )?;
    Ok(())
}

/// Most segments one range query returns: 30 days of 10-minute windows fit.
pub const RANGE_SEGMENT_LIMIT: usize = 5_000;

pub fn recent_segments(db: &Database, limit: usize) -> AppResult<Vec<Segment>> {
    query_segments(
        db,
        "SELECT id,started_at,ended_at,apps,title,summary,artifacts,actions
         FROM screen_segments ORDER BY started_at DESC,id DESC LIMIT ?1",
        params![limit.min(500) as i64],
    )
}

/// Segments whose window overlaps `[start_at, end_at]`, newest first.
pub fn segments_between(db: &Database, start_at: i64, end_at: i64) -> AppResult<Vec<Segment>> {
    query_segments(
        db,
        "SELECT id,started_at,ended_at,apps,title,summary,artifacts,actions
         FROM screen_segments WHERE ended_at>=?1 AND started_at<=?2
         ORDER BY started_at DESC,id DESC LIMIT ?3",
        params![start_at, end_at, RANGE_SEGMENT_LIMIT as i64],
    )
}

/// Stored segments with these ids (any exclusion state).
pub(crate) fn segments_by_id(conn: &Connection, ids: &[i64]) -> AppResult<Vec<Segment>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare(
        "SELECT id,started_at,ended_at,apps,title,summary,artifacts,actions
         FROM screen_segments WHERE id IN (SELECT value FROM json_each(?1))",
    )?;
    let rows = statement.query_map([serde_json::to_string(ids)?], map_segment)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn map_segment(row: &rusqlite::Row<'_>) -> rusqlite::Result<Segment> {
    let list = |raw: String| serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default();
    Ok(Segment {
        id: row.get(0)?,
        started_at: row.get(1)?,
        ended_at: row.get(2)?,
        apps: list(row.get(3)?),
        title: row.get(4)?,
        summary: row.get(5)?,
        artifacts: list(row.get(6)?),
        actions: list(row.get(7)?),
    })
}

fn query_segments(
    db: &Database,
    sql: &str,
    values: impl rusqlite::Params,
) -> AppResult<Vec<Segment>> {
    let conn = db.conn();
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map(values, map_segment)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Deletes buffered text and summaries that involve an excluded app or
/// mention an excluded site. Called with the exclusion purge.
pub fn purge_excluded(conn: &Connection, exclusions: &Exclusions) -> AppResult<usize> {
    let mut doomed_snapshots = Vec::new();
    {
        let mut statement = conn.prepare(
            "SELECT id,app_name,COALESCE(window_title,''),text,app_ids FROM screen_snapshots",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        for row in rows {
            let (id, app, title, text, app_ids) = row?;
            let app_ids: Vec<String> = serde_json::from_str(&app_ids).unwrap_or_default();
            if exclusions.excludes_app(&app)
                || app_ids.iter().any(|id| exclusions.excludes_app(id))
                || exclusions.mentions_excluded(&title)
                || exclusions.mentions_excluded(&text)
            {
                doomed_snapshots.push(id);
            }
        }
    }
    let mut doomed_segments = Vec::new();
    {
        let mut statement =
            conn.prepare("SELECT id,apps,title || ' ' || summary || ' ' || artifacts || ' ' || actions,visible_apps FROM screen_segments")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (id, apps, text, visible_apps) = row?;
            let list = |raw: &str| serde_json::from_str::<Vec<String>>(raw).unwrap_or_default();
            if list(&apps)
                .iter()
                .chain(list(&visible_apps).iter())
                .any(|app| exclusions.excludes_app(app))
                || exclusions.mentions_excluded(&text)
            {
                doomed_segments.push(id);
            }
        }
    }
    for id in &doomed_snapshots {
        conn.execute("DELETE FROM screen_snapshots WHERE id=?1", [id])?;
    }
    for id in &doomed_segments {
        conn.execute("DELETE FROM screen_segments WHERE id=?1", [id])?;
    }
    Ok(doomed_snapshots.len() + doomed_segments.len())
}

// ----------------------------------------------------------- summarizing

/// The model input for one window: a header per snapshot, then only the
/// lines not already shown earlier in the window, within `budget` chars.
/// Returns the digest and the apps the user worked in (focused windows), in
/// first-seen order. Focused and merely visible text are deduplicated
/// separately, so text first seen on another display still appears under a
/// focused header once the user works in it.
pub fn digest(snapshots: &[Snapshot], budget: usize) -> (String, Vec<String>) {
    let mut seen_focused = HashSet::new();
    let mut seen_visible = HashSet::new();
    let mut apps: Vec<String> = Vec::new();
    let mut out = String::new();
    'snapshots: for snapshot in snapshots {
        let fresh: Vec<&str> = snapshot
            .text
            .lines()
            .filter(|line| {
                let line = line.trim_start_matches("[focused] ").to_string();
                if snapshot.focused {
                    seen_focused.insert(line)
                } else {
                    !seen_focused.contains(&line) && seen_visible.insert(line)
                }
            })
            .collect();
        if fresh.is_empty() {
            continue;
        }
        let time = Local
            .timestamp_opt(snapshot.captured_at, 0)
            .single()
            .map(|at| at.format("%H:%M").to_string())
            .unwrap_or_default();
        let title = snapshot
            .window_title
            .as_deref()
            .map(|title| redaction::external_text(title, 160))
            .unwrap_or_default();
        let mark = if snapshot.focused { "" } else { VISIBLE_MARK };
        let header = format!("## {time} {} — {title}{mark}\n", snapshot.app_name);
        if out.len() + header.len() > budget {
            break;
        }
        out.push_str(&header);
        if snapshot.focused && !apps.contains(&snapshot.app_name) {
            apps.push(snapshot.app_name.clone());
        }
        for line in fresh {
            if out.len() + line.len() + 1 > budget {
                break 'snapshots;
            }
            out.push_str(line);
            out.push('\n');
        }
    }
    (out.trim_end().to_string(), apps)
}

/// Retention and exclusion upkeep that runs whether or not the model is
/// available. Turning the feature off deletes the raw buffer at once.
fn upkeep(db: &Database, settings: &Settings, now: i64) -> AppResult<()> {
    let conn = db.conn();
    if settings.screen_context_enabled && !settings.screen_context_all_displays {
        conn.execute("DELETE FROM screen_snapshots WHERE focused=0", [])?;
    }
    if settings.screen_context_enabled {
        // Rows dated in the future (the clock moved back) would never age out.
        conn.execute(
            "DELETE FROM screen_snapshots WHERE captured_at < ?1 OR captured_at > ?2",
            [now - RAW_RETENTION_SECONDS, now + 60],
        )?;
    } else {
        conn.execute("DELETE FROM screen_snapshots", [])?;
    }
    let mut purged = conn.execute(
        "DELETE FROM screen_segments WHERE started_at < ?1",
        [now - SEGMENT_RETENTION_SECONDS],
    )?;
    // Apps excluded after their text was buffered are dropped before the
    // model sees them.
    let exclusions = Exclusions::from_settings(settings);
    if !exclusions.is_empty() {
        purged += purge_excluded(&conn, &exclusions)?;
    }
    // Project memory backed by a deleted segment loses that evidence.
    if purged > 0 {
        crate::intelligence::reconcile(&conn)?;
    }
    Ok(())
}

/// Failed attempts per window start, kept for the life of the process.
fn attempts() -> std::sync::MutexGuard<'static, HashMap<i64, u32>> {
    static ATTEMPTS: std::sync::OnceLock<std::sync::Mutex<HashMap<i64, u32>>> =
        std::sync::OnceLock::new();
    ATTEMPTS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Summarizes closed windows of buffered text (up to [`WINDOWS_PER_TICK`]).
/// With `force`, the current, still-open window is summarized too. Settings
/// are read again before every window, so turning the feature off or adding
/// an exclusion takes effect even while a tick is running. Returns the number
/// of segments stored.
pub fn summarize_tick(
    db: &Database,
    model: &dyn ModelProvider,
    now: i64,
    force: bool,
) -> AppResult<usize> {
    // The scheduler and "Summarize now" must not summarize one window twice.
    static SUMMARIZING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SUMMARIZING.lock().unwrap_or_else(|e| e.into_inner());
    let mut stored = 0;
    for _ in 0..WINDOWS_PER_TICK {
        let settings = db.settings()?;
        upkeep(db, &settings, now)?;
        if !settings.screen_context_enabled || !model::is_ready(model) {
            break;
        }
        let Some(start) = oldest_snapshot_at(db)? else {
            break;
        };
        let end = start + SUMMARY_WINDOW_SECONDS;
        if end > now && !force {
            break;
        }
        let snapshots = snapshots_between(db, start, end.min(now + 1))?;
        if snapshots.is_empty() {
            break;
        }
        let ids: Vec<i64> = snapshots.iter().map(|s| s.id).collect();
        let mut budget = DIGEST_MAX_CHARS;
        let (text, apps, fits) = loop {
            let (text, apps) = digest(&snapshots, budget);
            let fits = tasks::screen_summary_fits(model, &text);
            if fits || budget <= DIGEST_MIN_CHARS {
                break (text, apps, fits);
            }
            budget /= 2;
        };
        // Nothing to say, or too large for the model at any budget: the raw
        // text goes unsummarized rather than blocking later windows.
        if text.is_empty() || !fits {
            delete_snapshots(db, &ids)?;
            continue;
        }
        let ended_at = snapshots.last().map_or(start, |s| s.captured_at);
        let mut visible: Vec<String> = Vec::new();
        for snapshot in snapshots.iter().filter(|s| !s.focused) {
            for name in std::iter::once(&snapshot.app_name).chain(&snapshot.app_ids) {
                if !apps.contains(name) && !visible.contains(name) {
                    visible.push(name.clone());
                }
            }
        }
        let apps = WindowApps {
            worked: apps,
            visible,
        };
        match tasks::summarize_screen_context(model, &text) {
            Ok(Some(summary)) => {
                if finish_window(db, &ids, start, ended_at, &apps, &summary, model.id(), now)? {
                    stored += 1;
                }
                attempts().remove(&start);
            }
            // Output that failed the checks is not retried: the raw text goes.
            Ok(None) => {
                delete_snapshots(db, &ids)?;
                attempts().remove(&start);
            }
            Err(error) => {
                let failures = {
                    let mut attempts = attempts();
                    let count = attempts.entry(start).or_insert(0);
                    *count += 1;
                    *count
                };
                if failures < MAX_ATTEMPTS {
                    // Retried on a later tick.
                    return Err(error);
                }
                eprintln!("screen context window dropped after {failures} failures: {error}");
                delete_snapshots(db, &ids)?;
                attempts().remove(&start);
            }
        }
    }
    Ok(stored)
}

/// When the oldest buffered window closes and becomes due for summarizing
/// (the scheduler checks once a minute), or `None` with nothing buffered.
pub fn next_summary_at(db: &Database) -> AppResult<Option<i64>> {
    Ok(oldest_snapshot_at(db)?.map(|start| start + SUMMARY_WINDOW_SECONDS))
}

/// Pending raw snapshots, for the UI's status line.
pub fn pending_count(db: &Database) -> AppResult<i64> {
    Ok(db
        .conn()
        .query_row("SELECT COUNT(*) FROM screen_snapshots", [], |row| {
            row.get(0)
        })?)
}

/// Counts per app of buffered snapshots (diagnostics and tests).
#[cfg_attr(not(test), allow(dead_code))]
fn pending_by_app(db: &Database) -> AppResult<HashMap<String, i64>> {
    let conn = db.conn();
    let mut statement =
        conn.prepare("SELECT app_name,COUNT(*) FROM screen_snapshots GROUP BY app_name")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Completion, CompletionRequest, Locality, ModelAccess, ModelStatus};
    use std::sync::Mutex;

    fn node(role: &str, text: &str) -> AxNode {
        AxNode {
            role: role.into(),
            subrole: None,
            text: text.into(),
            focused: false,
        }
    }

    fn no_exclusions() -> Exclusions {
        Exclusions::new(&[], &[], &[])
    }

    #[test]
    fn assemble_puts_focus_first_dedupes_and_drops_noise() {
        let reading = AxReading {
            window_title: Some("#design — Slack".into()),
            url: None,
            nodes: vec![
                node("AXStaticText", "#design — Slack"),
                node("AXStaticText", "Mika: can you check the pricing table?"),
                node("AXStaticText", "Mika: can you check the pricing table?"),
                node("AXStaticText", "·"),
                node("AXStaticText", "  Pricing   v2   draft "),
            ],
            focused: Some(node("AXTextArea", "On it, looking now")),
            selected_text: Some("pricing table".into()),
            ..AxReading::default()
        };
        let text = assemble(&reading, &no_exclusions());
        assert_eq!(
            text,
            "[focused] On it, looking now\n[selected] pricing table\nMika: can you check the pricing table?\nPricing v2 draft"
        );
    }

    #[test]
    fn assemble_drops_secret_lines_emails_and_excluded_sites() {
        let reading = AxReading {
            nodes: vec![
                node("AXStaticText", "api_key = sk-proj-abc123"),
                node("AXStaticText", "Mail from mika@example.com about launch"),
                node("AXStaticText", "Opened bank.example.org statement"),
                node("AXStaticText", "Launch checklist"),
            ],
            ..AxReading::default()
        };
        let exclusions = Exclusions::new(&[], &["bank.example.org".into()], &[]);
        let text = assemble(&reading, &exclusions);
        assert!(!text.contains("sk-proj"));
        assert!(!text.contains("mika@example.com"));
        assert!(!text.contains("bank.example.org"));
        assert!(text.contains("Launch checklist"));
        assert!(text.contains("Mail from [redacted] about launch"));
    }

    #[test]
    fn assemble_caps_size_and_field_length() {
        let reading = AxReading {
            focused: Some(node("AXTextArea", &"word ".repeat(2_000))),
            nodes: (0..500)
                .map(|i| node("AXStaticText", &format!("line number {i} of the document")))
                .collect(),
            ..AxReading::default()
        };
        let text = assemble(&reading, &no_exclusions());
        assert!(text.len() <= SNAPSHOT_MAX_CHARS);
        let focused = text.lines().next().unwrap();
        assert!(focused.chars().count() <= LINE_MAX_CHARS + "[focused] ".len());
    }

    fn snapshot(id: i64, at: i64, app: &str, text: &str) -> Snapshot {
        Snapshot {
            id,
            captured_at: at,
            app_name: app.into(),
            window_title: Some(format!("{app} window")),
            text: text.into(),
            focused: true,
            app_ids: vec![],
        }
    }

    fn summary() -> tasks::ScreenSummary {
        tasks::ScreenSummary {
            title: "Work".into(),
            summary: "Worked.".into(),
            artifacts: vec![],
            actions: vec![],
        }
    }

    fn visible_row(db: &Database, at: i64, app: &str, app_ids: &[String], text: &str) {
        store_snapshot(
            db,
            &NewSnapshot {
                at,
                app,
                title: None,
                hash: "h",
                text,
                focused: false,
                app_ids,
            },
        )
        .unwrap();
    }

    fn screen_window(
        pid: i32,
        app: &str,
        layer: i64,
        bounds: (f64, f64, f64, f64),
    ) -> ScreenWindow {
        ScreenWindow {
            window_id: pid as u32 * 10,
            pid,
            app_name: app.into(),
            layer,
            alpha: 1.0,
            bounds: Rect {
                x: bounds.0,
                y: bounds.1,
                width: bounds.2,
                height: bounds.3,
            },
        }
    }

    #[test]
    fn each_display_gets_its_frontmost_ordinary_window() {
        let main = Rect {
            x: 0.0,
            y: 0.0,
            width: 1440.0,
            height: 900.0,
        };
        // A second display to the left, with negative coordinates.
        let side = Rect {
            x: -1920.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };
        let windows = vec![
            // Menu bar extras and panels sit on higher layers.
            screen_window(1, "Control Center", 25, (1200.0, 0.0, 300.0, 400.0)),
            // A small popover in front is not what the display shows.
            screen_window(2, "Raycast", 0, (500.0, 300.0, 200.0, 100.0)),
            screen_window(3, "Code", 0, (0.0, 25.0, 1440.0, 875.0)),
            screen_window(4, "Safari", 0, (-1900.0, 30.0, 1200.0, 1000.0)),
            screen_window(5, "Slack", 0, (-1000.0, 30.0, 900.0, 800.0)),
        ];
        let shown = topmost_per_display(&windows, &[main, side]);
        let apps: Vec<&str> = shown.iter().map(|w| w.app_name.as_str()).collect();
        assert_eq!(apps, ["Code", "Safari"]);
        // A display with nothing on it shows nothing.
        let empty = Rect {
            x: 5000.0,
            y: 0.0,
            width: 1000.0,
            height: 800.0,
        };
        assert!(topmost_per_display(&windows, &[empty]).is_empty());
    }

    #[test]
    fn visible_windows_skip_excluded_apps_and_sites() {
        let exclusions = Exclusions::new(&["Messages".into()], &["bank.example.org".into()], &[]);
        let focused = browser_event("Editor");
        let reading = |title: &str, url: Option<&str>| AxReading {
            window_title: Some(title.into()),
            url: url.map(Into::into),
            nodes: vec![node("AXStaticText", "Quarterly plan draft")],
            ..AxReading::default()
        };
        let docs = screen_window(7, "Safari", 0, (0.0, 0.0, 800.0, 600.0));
        let (_, text) = visible_snapshot(
            &docs,
            &reading("Plan", Some("https://docs.example.com")),
            &focused,
            &exclusions,
        )
        .expect("an allowed window is kept");
        assert_eq!(text, "Quarterly plan draft");
        assert!(visible_snapshot(
            &docs,
            &reading("Statement", Some("https://bank.example.org/s")),
            &focused,
            &exclusions
        )
        .is_none());
        let chat = screen_window(8, "Messages", 0, (0.0, 0.0, 800.0, 600.0));
        assert!(visible_snapshot(&chat, &reading("Mika", None), &focused, &exclusions).is_none());
    }

    #[test]
    fn every_page_in_a_split_view_is_checked_against_site_exclusions() {
        let exclusions = Exclusions::new(&[], &["bank.example.org".into()], &[]);
        let event = browser_event("Docs");
        let split = AxReading {
            window_title: Some("Docs".into()),
            url: Some("https://docs.example.com/a".into()),
            page_urls: vec![
                "https://docs.example.com/a".into(),
                "https://bank.example.org/statement".into(),
            ],
            ..AxReading::default()
        };
        assert!(!reading_allowed(&split, &event, &exclusions));
    }

    #[test]
    fn digest_marks_unfocused_windows() {
        let mut side = snapshot(2, 60, "Safari", "API reference");
        side.focused = false;
        let (text, apps) = digest(&[snapshot(1, 0, "Code", "fn main"), side], 10_000);
        assert!(text.contains("Code — Code window\n"));
        assert!(text.contains("Safari — Safari window (visible, not focused)\nAPI reference"));
        // Only apps the user worked in are listed with the summary.
        assert_eq!(apps, ["Code"]);
    }

    #[test]
    fn text_seen_on_another_display_appears_again_once_focused() {
        let mut side = snapshot(1, 0, "Pages", "Launch plan\nBudget");
        side.focused = false;
        let mut again = snapshot(3, 60, "Pages", "Launch plan");
        again.focused = false;
        let worked = snapshot(2, 30, "Pages", "Launch plan\nBudget\nNew section");
        let (text, _) = digest(&[side, worked, again], 10_000);
        let focused_part = text.split("## ").nth(2).unwrap();
        assert!(focused_part.contains("Launch plan\nBudget\nNew section"));
        // Already shown as focused work, so not repeated as merely visible.
        assert_eq!(text.matches("## ").count(), 2);
    }

    #[test]
    fn mirrored_displays_read_a_window_once_and_browsers_are_recognized() {
        let screen = Rect {
            x: 0.0,
            y: 0.0,
            width: 1440.0,
            height: 900.0,
        };
        let windows = vec![screen_window(3, "Code", 0, (0.0, 25.0, 1440.0, 875.0))];
        assert_eq!(topmost_per_display(&windows, &[screen, screen]).len(), 1);
        assert!(is_browser(&["Safari".into(), "com.apple.Safari".into()]));
        assert!(is_browser(&["com.google.Chrome.canary".into()]));
        assert!(!is_browser(&[
            "Slack".into(),
            "com.tinyspeck.slackmacgap".into()
        ]));
    }

    #[test]
    fn segments_between_returns_windows_overlapping_the_range_newest_first() {
        let db = Database::in_memory().unwrap();
        let apps = vec!["Code".to_string()];
        for (start, end) in [(0, 600), (600, 1200), (1200, 1800), (1800, 2400)] {
            insert_segment(&db, start, end, &apps, &summary(), "m", end).unwrap();
        }
        let starts = |list: Vec<Segment>| list.iter().map(|s| s.started_at).collect::<Vec<_>>();
        // Windows that only partly overlap the range are included.
        assert_eq!(
            starts(segments_between(&db, 900, 1500).unwrap()),
            vec![1200, 600]
        );
        assert_eq!(
            starts(segments_between(&db, 2400, 9999).unwrap()),
            vec![1800]
        );
        assert!(segments_between(&db, 3000, 9999).unwrap().is_empty());
    }

    #[test]
    fn apps_excluded_by_bundle_id_are_purged_from_visible_text_and_summaries() {
        let db = Database::in_memory().unwrap();
        let ids = vec!["Slack".to_string(), "com.tinyspeck.slackmacgap".to_string()];
        visible_row(&db, 10, "Slack", &ids, "channel text");
        insert_snapshot(&db, 11, "Code", None, "h2", "code").unwrap();
        let apps = WindowApps {
            worked: vec!["Code".into()],
            visible: ids.clone(),
        };
        insert_segment_into(&db.conn(), 0, 10, &apps, &summary(), "m", 10).unwrap();
        let exclusions = Exclusions::new(&["com.tinyspeck.slackmacgap".into()], &[], &[]);
        purge_excluded(&db.conn(), &exclusions).unwrap();
        assert_eq!(pending_by_app(&db).unwrap().get("Slack"), None);
        assert_eq!(pending_by_app(&db).unwrap().get("Code"), Some(&1));
        assert!(recent_segments(&db, 10).unwrap().is_empty());
    }

    #[test]
    fn a_summary_is_not_stored_when_its_raw_text_was_deleted_meanwhile() {
        let db = Database::in_memory().unwrap();
        visible_row(&db, 10, "Safari", &[], "side");
        insert_snapshot(&db, 11, "Code", None, "h2", "main").unwrap();
        let ids: Vec<i64> = snapshots_between(&db, 0, 100)
            .unwrap()
            .iter()
            .map(|s| s.id)
            .collect();
        // The option is turned off while the model runs.
        clear_visible(&db).unwrap();
        let apps = WindowApps {
            worked: vec!["Code".into()],
            visible: vec![],
        };
        let stored = finish_window(&db, &ids, 0, 11, &apps, &summary(), "m", 20).unwrap();
        assert!(!stored);
        assert!(recent_segments(&db, 10).unwrap().is_empty());
        assert_eq!(pending_count(&db).unwrap(), 0);
    }

    #[test]
    fn visible_snapshots_round_trip_and_old_buffers_gain_the_column() {
        let db = Database::in_memory().unwrap();
        visible_row(&db, 10, "Safari", &["com.apple.Safari".into()], "text");
        insert_snapshot(&db, 11, "Code", None, "h2", "code").unwrap();
        let rows = snapshots_between(&db, 0, 100).unwrap();
        assert_eq!(
            rows.iter().map(|r| r.focused).collect::<Vec<_>>(),
            [false, true]
        );
        assert_eq!(rows[0].app_ids, ["com.apple.Safari"]);

        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE screen_snapshots(id INTEGER PRIMARY KEY AUTOINCREMENT,
               captured_at INTEGER NOT NULL, app_name TEXT NOT NULL, window_title TEXT,
               content_hash TEXT NOT NULL, text TEXT NOT NULL);
             INSERT INTO screen_snapshots(captured_at,app_name,content_hash,text)
               VALUES(1,'Notes','h','old');",
        )
        .unwrap();
        initialize_schema(&conn).unwrap();
        initialize_schema(&conn).unwrap();
        let focused: bool = conn
            .query_row("SELECT focused FROM screen_snapshots", [], |row| row.get(0))
            .unwrap();
        assert!(focused);
    }

    #[test]
    fn visible_reads_need_both_settings_and_are_rate_limited() {
        let mut sampler = Sampler::default();
        assert!(!sampler.visible_due(&enabled(), 1_000));
        let both = Settings {
            screen_context_all_displays: true,
            ..enabled()
        };
        let only_displays = Settings {
            screen_context_all_displays: true,
            ..Settings::default()
        };
        assert!(!sampler.visible_due(&only_displays, 1_000));
        assert!(sampler.visible_due(&both, 1_000));
        sampler.last_visible_read_at = 1_000;
        assert!(!sampler.visible_due(&both, 1_010));
        assert!(sampler.visible_due(&both, 1_030));
    }

    #[test]
    fn turning_all_displays_off_drops_unfocused_text() {
        let db = Database::in_memory().unwrap();
        let now = 100_000;
        visible_row(&db, now - 10, "Safari", &[], "side");
        insert_snapshot(&db, now - 10, "Code", None, "h2", "main").unwrap();
        upkeep(&db, &enabled(), now).unwrap();
        assert_eq!(pending_by_app(&db).unwrap().get("Safari"), None);
        assert_eq!(pending_by_app(&db).unwrap().get("Code"), Some(&1));
    }

    /// Lists what each display shows and reads it, printing counts only.
    /// `cargo test --lib visible_smoke -- --ignored --nocapture`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn visible_smoke() {
        let displays = ax_macos::displays();
        let windows = ax_macos::on_screen_windows();
        println!(
            "displays: {}, on-screen windows: {}",
            displays.len(),
            windows.len()
        );
        for (index, window) in topmost_per_display(&windows, &displays).iter().enumerate() {
            let started = std::time::Instant::now();
            let identified = ax_macos::app_identity(window.pid).is_some();
            let (state, nodes, url) = match ax_macos::read_window_at(window, false) {
                VisibleRead::Read(r) => ("read", r.nodes.len(), r.url.is_some()),
                VisibleRead::Focused => ("focused", 0, false),
                VisibleRead::Missing => ("missing", 0, false),
            };
            println!(
                "shown window {index}: identified={identified} {state} nodes={nodes} url={url} in {:?}",
                started.elapsed()
            );
        }
    }

    #[test]
    fn digest_shows_only_new_lines_and_skips_unchanged_snapshots() {
        let snapshots = vec![
            snapshot(1, 0, "Slack", "a message\nanother"),
            snapshot(2, 15, "Slack", "a message\nanother"),
            snapshot(3, 30, "Slack", "a message\nanother\na reply"),
            snapshot(4, 45, "Notes", "Agenda"),
        ];
        let (text, apps) = digest(&snapshots, 10_000);
        assert_eq!(apps, vec!["Slack".to_string(), "Notes".to_string()]);
        assert_eq!(text.matches("a message").count(), 1);
        assert_eq!(text.matches("## ").count(), 3);
        assert!(text.contains("a reply"));
    }

    #[test]
    fn digest_respects_budget() {
        let snapshots: Vec<Snapshot> = (0..50)
            .map(|i| {
                snapshot(
                    i,
                    i * 15,
                    "Docs",
                    &format!("paragraph {i} with some words in it"),
                )
            })
            .collect();
        let (text, _) = digest(&snapshots, 500);
        assert!(text.len() <= 500);
    }

    struct ScriptedModel {
        reply: String,
        prompts: Mutex<Vec<String>>,
    }

    impl ModelProvider for ScriptedModel {
        fn id(&self) -> &str {
            "scripted"
        }
        fn status(&self) -> ModelStatus {
            ModelStatus::Ready
        }
        fn locality(&self) -> Locality {
            Locality::OnDevice
        }
        fn context_window(&self) -> u32 {
            8_192
        }
        fn complete(&self, req: CompletionRequest, _: ModelAccess) -> AppResult<Completion> {
            self.prompts
                .lock()
                .unwrap()
                .push(req.messages[0].content.clone());
            Ok(Completion {
                text: self.reply.clone(),
                input_tokens: None,
                output_tokens: None,
                model: "scripted".into(),
            })
        }
    }

    fn enabled() -> Settings {
        Settings {
            screen_context_enabled: true,
            ..Settings::default()
        }
    }

    #[test]
    fn closed_window_is_summarized_and_raw_text_deleted() {
        let db = Database::in_memory().unwrap();
        let now = 100_000;
        insert_snapshot(
            &db,
            now - 900,
            "Slack",
            Some("#design"),
            "h1",
            "Pricing table review",
        )
        .unwrap();
        insert_snapshot(
            &db,
            now - 800,
            "Notion",
            Some("Pricing v2"),
            "h2",
            "Tier names\nAnnual discount",
        )
        .unwrap();
        // Still in an open window: kept for later.
        insert_snapshot(&db, now - 60, "Notes", None, "h3", "Groceries").unwrap();
        let model = ScriptedModel {
            reply: r##"{"title":"Reviewing pricing v2","summary":"Discussed the pricing table in Slack and edited the Pricing v2 page.","artifacts":["Pricing v2","#design"],"actions":["Edited tier names"]}"##.into(),
            prompts: Mutex::new(vec![]),
        };
        let stored = {
            db.save_settings(&enabled()).unwrap();
            summarize_tick(&db, &model, now, false)
        }
        .unwrap();
        assert_eq!(stored, 1);
        let prompt = model.prompts.lock().unwrap()[0].clone();
        assert!(prompt.contains("Annual discount"));
        assert!(!prompt.contains("Groceries"));
        let segments = recent_segments(&db, 10).unwrap();
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].title, "Reviewing pricing v2");
        assert_eq!(segments[0].apps, vec!["Slack", "Notion"]);
        assert_eq!(
            pending_by_app(&db).unwrap(),
            HashMap::from([("Notes".into(), 1)])
        );
    }

    #[test]
    fn force_summarizes_the_open_window() {
        let db = Database::in_memory().unwrap();
        let now = 100_000;
        insert_snapshot(&db, now - 60, "Notes", None, "h3", "Launch plan").unwrap();
        let model = ScriptedModel {
            reply: r#"{"title":"Planning the launch","summary":"Wrote launch plan notes.","artifacts":[],"actions":[]}"#.into(),
            prompts: Mutex::new(vec![]),
        };
        assert_eq!(
            {
                db.save_settings(&enabled()).unwrap();
                summarize_tick(&db, &model, now, true)
            }
            .unwrap(),
            1
        );
        assert_eq!(pending_count(&db).unwrap(), 0);
    }

    #[test]
    fn invalid_output_still_deletes_raw_text() {
        let db = Database::in_memory().unwrap();
        let now = 100_000;
        insert_snapshot(&db, now - 900, "Slack", None, "h1", "Some text").unwrap();
        let model = ScriptedModel {
            reply: "not json".into(),
            prompts: Mutex::new(vec![]),
        };
        assert_eq!(
            {
                db.save_settings(&enabled()).unwrap();
                summarize_tick(&db, &model, now, false)
            }
            .unwrap(),
            0
        );
        assert_eq!(pending_count(&db).unwrap(), 0);
        assert!(recent_segments(&db, 10).unwrap().is_empty());
    }

    #[test]
    fn disabling_deletes_the_buffer_and_retention_applies() {
        let db = Database::in_memory().unwrap();
        let now = 100_000;
        insert_snapshot(
            &db,
            now - RAW_RETENTION_SECONDS - 1,
            "Slack",
            None,
            "h",
            "old",
        )
        .unwrap();
        insert_snapshot(&db, now - 10, "Slack", None, "h2", "new").unwrap();
        upkeep(&db, &enabled(), now).unwrap();
        assert_eq!(pending_count(&db).unwrap(), 1);
        upkeep(&db, &Settings::default(), now).unwrap();
        assert_eq!(pending_count(&db).unwrap(), 0);
    }

    #[test]
    fn excluded_apps_are_purged_from_buffer_and_segments() {
        let db = Database::in_memory().unwrap();
        let now = 100_000;
        insert_snapshot(&db, now - 10, "Messages", None, "h", "private").unwrap();
        insert_snapshot(&db, now - 10, "Notes", None, "h2", "fine").unwrap();
        let summary = tasks::ScreenSummary {
            title: "Chat".into(),
            summary: "Chatted.".into(),
            artifacts: vec![],
            actions: vec![],
        };
        insert_segment(
            &db,
            now - 900,
            now - 800,
            &["Messages".into()],
            &summary,
            "m",
            now,
        )
        .unwrap();
        let settings = Settings {
            excluded_apps: vec!["Messages".into()],
            ..enabled()
        };
        upkeep(&db, &settings, now).unwrap();
        assert_eq!(
            pending_by_app(&db).unwrap(),
            HashMap::from([("Notes".into(), 1)])
        );
        assert!(recent_segments(&db, 10).unwrap().is_empty());
    }

    /// Opt-in check against a real app: `MEMOPRISM_AX_PID=<pid> cargo test --lib
    /// ax_smoke -- --ignored --nocapture`. The test runner needs the
    /// Accessibility permission.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn ax_smoke() {
        let pid: i32 = std::env::var("MEMOPRISM_AX_PID").unwrap().parse().unwrap();
        assert!(
            accessibility_trusted(),
            "grant Accessibility to the test runner"
        );
        let started = std::time::Instant::now();
        // Chromium-based apps build their tree asynchronously after the
        // first request, so read again after a moment, as the sampler would.
        let _ = read_window(pid, true);
        std::thread::sleep(std::time::Duration::from_millis(1_500));
        let reading = read_window(pid, false).expect("no focused window");
        let text = assemble(&reading, &no_exclusions());
        println!(
            "window: {:?}\nnodes: {}\nelapsed: {:?}\n---\n{text}",
            reading.window_title,
            reading.nodes.len(),
            started.elapsed()
        );
        assert!(!text.is_empty());
    }

    #[test]
    fn delete_all_local_data_removes_screen_context() {
        let db = Database::in_memory().unwrap();
        insert_snapshot(&db, 10, "Notes", None, "h", "text").unwrap();
        let summary = tasks::ScreenSummary {
            title: "Notes".into(),
            summary: "Wrote notes.".into(),
            artifacts: vec![],
            actions: vec![],
        };
        insert_segment(&db, 0, 10, &["Notes".into()], &summary, "m", 10).unwrap();
        db.delete_all_local_data().unwrap();
        assert_eq!(pending_count(&db).unwrap(), 0);
        assert!(recent_segments(&db, 10).unwrap().is_empty());
    }

    fn browser_event(title: &str) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: 0,
            ended_at: None,
            duration_seconds: 0,
            app_name: "Safari".into(),
            window_title: Some(title.into()),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: crate::models::ActivitySource::AppFocus,
            is_bootstrap: false,
        }
    }

    #[test]
    fn reading_must_match_the_recorded_window_and_pass_site_exclusions() {
        let exclusions = Exclusions::new(&[], &["bank.example.org".into()], &[]);
        let event = browser_event("Docs");
        let reading = |title: &str, url: Option<&str>| AxReading {
            window_title: Some(title.into()),
            url: url.map(Into::into),
            ..AxReading::default()
        };
        assert!(reading_allowed(
            &reading("Docs", Some("https://docs.example.com/a")),
            &event,
            &exclusions
        ));
        // The tab changed between sampling and reading.
        assert!(!reading_allowed(
            &reading("Statement", None),
            &event,
            &exclusions
        ));
        // Same title, but the page is an excluded site.
        assert!(!reading_allowed(
            &reading("Docs", Some("https://bank.example.org/statement")),
            &event,
            &exclusions
        ));
    }

    struct FailingModel;

    impl ModelProvider for FailingModel {
        fn id(&self) -> &str {
            "failing"
        }
        fn status(&self) -> ModelStatus {
            ModelStatus::Ready
        }
        fn locality(&self) -> Locality {
            Locality::OnDevice
        }
        fn context_window(&self) -> u32 {
            8_192
        }
        fn complete(&self, _: CompletionRequest, _: ModelAccess) -> AppResult<Completion> {
            Err(crate::error::AppError::InvalidInput("llama failed".into()))
        }
    }

    #[test]
    fn a_window_that_keeps_failing_is_dropped_so_later_windows_proceed() {
        let db = Database::in_memory().unwrap();
        db.save_settings(&enabled()).unwrap();
        // A start no other test uses: attempts are process-wide.
        let now = 7_000_000;
        insert_snapshot(&db, now - 900, "Slack", None, "h", "stuck text").unwrap();
        for _ in 1..MAX_ATTEMPTS {
            assert!(summarize_tick(&db, &FailingModel, now, false).is_err());
            assert_eq!(pending_count(&db).unwrap(), 1);
        }
        assert_eq!(summarize_tick(&db, &FailingModel, now, false).unwrap(), 0);
        assert_eq!(pending_count(&db).unwrap(), 0);
    }

    #[test]
    fn future_dated_snapshots_are_removed() {
        let db = Database::in_memory().unwrap();
        let now = 100_000;
        insert_snapshot(&db, now + 3_600, "Notes", None, "h", "later").unwrap();
        upkeep(&db, &enabled(), now).unwrap();
        assert_eq!(pending_count(&db).unwrap(), 0);
    }

    #[test]
    fn changing_titles_are_rate_limited() {
        let sampler = Sampler {
            last_key: Some(("Terminal".into(), Some("make — 1".into()))),
            last_read_at: 100,
            ..Sampler::default()
        };
        let next = ("Terminal".to_string(), Some("make — 2".to_string()));
        assert!(!sampler.due(&next, 102));
        assert!(sampler.due(&next, 100 + MIN_READ_GAP_SECONDS));
    }

    #[test]
    fn sampler_reads_on_window_change_and_throttles_within_a_window() {
        let mut sampler = Sampler::default();
        let a = ("Slack".to_string(), Some("#design".to_string()));
        let b = ("Slack".to_string(), Some("#eng".to_string()));
        assert!(sampler.due(&a, 0));
        sampler.last_key = Some(a.clone());
        sampler.last_read_at = 0;
        assert!(!sampler.due(&a, 5));
        assert!(sampler.due(&a, MIN_READ_INTERVAL_SECONDS));
        assert!(sampler.due(&b, 5));
    }
}
