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
           text TEXT NOT NULL);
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
           created_at INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS screen_segments_time_idx ON screen_segments(started_at DESC);",
    )?;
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
            .as_deref()
            .is_some_and(|url| exclusions.excludes_url(url))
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
}

// ---------------------------------------------------------------- storage

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub id: i64,
    pub captured_at: i64,
    pub app_name: String,
    pub window_title: Option<String>,
    pub text: String,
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
    db.conn().execute(
        "INSERT INTO screen_snapshots(captured_at,app_name,window_title,content_hash,text)
         VALUES(?1,?2,?3,?4,?5)",
        params![at, app, title, hash, text],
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
        "SELECT id,captured_at,app_name,window_title,text FROM screen_snapshots
         WHERE captured_at >= ?1 AND captured_at < ?2 ORDER BY captured_at,id",
    )?;
    let rows = statement.query_map([start, end], |row| {
        Ok(Snapshot {
            id: row.get(0)?,
            captured_at: row.get(1)?,
            app_name: row.get(2)?,
            window_title: row.get(3)?,
            text: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn delete_snapshot_ids(conn: &Connection, ids: &[i64]) -> AppResult<()> {
    let mut statement = conn.prepare("DELETE FROM screen_snapshots WHERE id=?1")?;
    for id in ids {
        statement.execute([id])?;
    }
    Ok(())
}

fn delete_snapshots(db: &Database, ids: &[i64]) -> AppResult<()> {
    delete_snapshot_ids(&db.conn(), ids)
}

/// Stores the segment and deletes its raw snapshots in one transaction, so a
/// failure cannot leave the window to be summarized twice.
#[allow(clippy::too_many_arguments)]
fn finish_window(
    db: &Database,
    ids: &[i64],
    start: i64,
    end: i64,
    apps: &[String],
    summary: &tasks::ScreenSummary,
    model_id: &str,
    now: i64,
) -> AppResult<()> {
    let mut conn = db.conn();
    let tx = conn.transaction()?;
    insert_segment_into(&tx, start, end, apps, summary, model_id, now)?;
    delete_snapshot_ids(&tx, ids)?;
    tx.commit()?;
    Ok(())
}

/// Deletes every buffered raw snapshot (the feature was turned off).
pub fn clear_buffer(db: &Database) -> AppResult<()> {
    db.conn().execute("DELETE FROM screen_snapshots", [])?;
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
    insert_segment_into(&db.conn(), start, end, apps, summary, model_id, now)
}

fn insert_segment_into(
    conn: &Connection,
    start: i64,
    end: i64,
    apps: &[String],
    summary: &tasks::ScreenSummary,
    model_id: &str,
    now: i64,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO screen_segments(started_at,ended_at,apps,title,summary,artifacts,actions,model,created_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            start,
            end,
            serde_json::to_string(apps)?,
            summary.title,
            summary.summary,
            serde_json::to_string(&summary.artifacts)?,
            serde_json::to_string(&summary.actions)?,
            model_id,
            now
        ],
    )?;
    Ok(())
}

pub fn recent_segments(db: &Database, limit: usize) -> AppResult<Vec<Segment>> {
    let conn = db.conn();
    let mut statement = conn.prepare(
        "SELECT id,started_at,ended_at,apps,title,summary,artifacts,actions
         FROM screen_segments ORDER BY started_at DESC,id DESC LIMIT ?1",
    )?;
    let list = |raw: String| serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default();
    let rows = statement.query_map([limit.min(500) as i64], |row| {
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
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Deletes buffered text and summaries that involve an excluded app or
/// mention an excluded site. Called with the exclusion purge.
pub fn purge_excluded(conn: &Connection, exclusions: &Exclusions) -> AppResult<usize> {
    let mut doomed_snapshots = Vec::new();
    {
        let mut statement = conn
            .prepare("SELECT id,app_name,COALESCE(window_title,''),text FROM screen_snapshots")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (id, app, title, text) = row?;
            if exclusions.excludes_app(&app)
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
            conn.prepare("SELECT id,apps,title || ' ' || summary || ' ' || artifacts || ' ' || actions FROM screen_segments")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, apps, text) = row?;
            let apps: Vec<String> = serde_json::from_str(&apps).unwrap_or_default();
            if apps.iter().any(|app| exclusions.excludes_app(app))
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
/// Returns the digest and the apps it covers, in first-seen order.
pub fn digest(snapshots: &[Snapshot], budget: usize) -> (String, Vec<String>) {
    let mut seen = HashSet::new();
    let mut apps: Vec<String> = Vec::new();
    let mut out = String::new();
    'snapshots: for snapshot in snapshots {
        let fresh: Vec<&str> = snapshot
            .text
            .lines()
            .filter(|line| seen.insert(line.trim_start_matches("[focused] ").to_string()))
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
        let header = format!("## {time} {} — {title}\n", snapshot.app_name);
        if out.len() + header.len() > budget {
            break;
        }
        out.push_str(&header);
        if !apps.contains(&snapshot.app_name) {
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
    if settings.screen_context_enabled {
        // Rows dated in the future (the clock moved back) would never age out.
        conn.execute(
            "DELETE FROM screen_snapshots WHERE captured_at < ?1 OR captured_at > ?2",
            [now - RAW_RETENTION_SECONDS, now + 60],
        )?;
    } else {
        conn.execute("DELETE FROM screen_snapshots", [])?;
    }
    conn.execute(
        "DELETE FROM screen_segments WHERE started_at < ?1",
        [now - SEGMENT_RETENTION_SECONDS],
    )?;
    // Apps excluded after their text was buffered are dropped before the
    // model sees them.
    let exclusions = Exclusions::from_settings(settings);
    if !exclusions.is_empty() {
        purge_excluded(&conn, &exclusions)?;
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
        match tasks::summarize_screen_context(model, &text) {
            Ok(Some(summary)) => {
                finish_window(db, &ids, start, ended_at, &apps, &summary, model.id(), now)?;
                attempts().remove(&start);
                stored += 1;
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

    /// Opt-in check against a real app: `KNOV_AX_PID=<pid> cargo test --lib
    /// ax_smoke -- --ignored --nocapture`. The test runner needs the
    /// Accessibility permission.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn ax_smoke() {
        let pid: i32 = std::env::var("KNOV_AX_PID").unwrap().parse().unwrap();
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
