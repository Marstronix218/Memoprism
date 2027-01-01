//! Context intelligence: evidence → work sessions → project memory.
//!
//! [`evidence`] is the one filtered read path, [`sessions`] rebuilds work
//! sessions deterministically, and [`summary`] states what each session's
//! evidence shows. [`refresh_sessions`] keeps the stored sessions current on
//! the scheduler tick without the model; [`reconcile`] removes derived rows
//! whose evidence was deleted and runs after every purge.

pub(crate) mod artifact;
pub(crate) mod asked;
pub(crate) mod dates;
pub(crate) mod evidence;
pub(crate) mod memory_store;
pub(crate) mod period;
pub(crate) mod personal_facts;
pub(crate) mod private_addresses;
pub(crate) mod relevance;
pub(crate) mod sessions;
pub(crate) mod summary;
pub(crate) mod understanding;

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    model::{
        is_ready,
        tasks::{session_summary_fits, summarize_session, SESSION_SUMMARY_PROMPT_VERSION},
        ModelProvider,
    },
    projects::Project,
};
use sessions::SESSION_GAP_SECONDS;

/// A full rebuild (first run, or after exclusions, projects or the algorithm
/// changed) covers all retained evidence, at most this far back.
const BACKFILL_SECONDS: i64 = 60 * 86_400;
/// Live rows (the focused window, open tabs) are updated in place; rows that
/// started this recently, or in a session still open, are checked for that.
const LIVE_LOOKBACK_SECONDS: i64 = 12 * 3_600;
/// …but never further back than this.
const LIVE_LOOKBACK_MAX_SECONDS: i64 = 2 * 86_400;
/// Recent rows are fingerprinted per hour, so a change is found to the hour.
const CHANGE_BUCKET_SECONDS: i64 = 3_600;
/// Bump when reconstruction changes so stored sessions are rebuilt once.
const SESSION_ALGORITHM_VERSION: u32 = 9;
const SESSIONS_WATERMARK_KEY: &str = "sessions_watermark";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RefreshStats {
    /// Nothing changed since the last refresh, so nothing was rebuilt.
    pub skipped: bool,
    /// Everything retained was rebuilt (first run, or settings changed).
    pub full: bool,
    /// Sessions starting at or after this were rebuilt; earlier ones are frozen.
    pub rebuilt_from: i64,
    pub sessions: usize,
    pub inserted: usize,
    pub updated: usize,
    pub deleted: usize,
}

/// What the last refresh saw, to find what changed since.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct RefreshState {
    version: u32,
    /// Exclusions and projects.
    fingerprint: String,
    max_event_id: i64,
    segments: (i64, i64),
    /// Start of the range whose rows `buckets` fingerprints.
    recent_from: i64,
    buckets: Vec<(i64, String)>,
}

/// Keeps the stored work sessions current. The first run (or one after
/// exclusions, projects or the algorithm changed) rebuilds all retained
/// evidence; later runs rebuild only from the earliest new or changed
/// evidence, less one session gap, widened to whole stored sessions.
/// Cheap no-op when nothing changed.
///
/// Limits: an in-place update of a row that started before the live
/// lookback (a re-imported old visit) is not noticed until the next full
/// rebuild; deletions are repaired by [`reconcile`].
pub(crate) fn refresh_sessions(db: &Database, now: i64) -> AppResult<RefreshStats> {
    let _refresh = db.session_refresh_guard();
    // Collection, a purge or a project edit may happen while reconstruction
    // is reading its inputs. Retry those inputs rather than committing stale
    // sessions or advancing the watermark past evidence we did not read.
    for _ in 0..3 {
        if let Some(stats) = refresh_sessions_once(db, now)? {
            return Ok(stats);
        }
    }
    Err(AppError::Conflict(
        "Activity changed while matching your projects. Try refreshing again.".into(),
    ))
}

fn refresh_revision(conn: &Connection) -> AppResult<(u64, i64)> {
    Ok((
        conn.total_changes(),
        conn.query_row("PRAGMA data_version", [], |row| row.get(0))?,
    ))
}

fn refresh_sessions_once(db: &Database, now: i64) -> AppResult<Option<RefreshStats>> {
    let revision = refresh_revision(&db.conn())?;
    let settings = db.settings()?;
    let rules = Exclusions::from_settings(&settings);
    let projects = crate::projects::attribution_projects(db)?;
    let corrections = crate::progress::project_corrections_in(&db.conn())?;
    let fingerprint = fingerprint(&rules, &projects, &corrections);
    let previous = state(&db.conn(), SESSIONS_WATERMARK_KEY)?
        .and_then(|value| serde_json::from_str::<RefreshState>(&value).ok())
        .filter(|state| {
            state.version == SESSION_ALGORITHM_VERSION && state.fingerprint == fingerprint
        });
    let start = match &previous {
        Some(previous) => {
            let changed = changed_since(&db.conn(), previous)?;
            match changed {
                Some(changed) => changed - SESSION_GAP_SECONDS,
                None => {
                    return Ok((revision == refresh_revision(&db.conn())?).then_some(
                        RefreshStats {
                            skipped: true,
                            ..Default::default()
                        },
                    ))
                }
            }
        }
        None => {
            let oldest: Option<i64> =
                db.conn()
                    .query_row("SELECT MIN(occurred_at) FROM activity_events", [], |row| {
                        row.get(0)
                    })?;
            oldest.unwrap_or(now).max(now - BACKFILL_SECONDS)
        }
    };
    let load_start = covering_start(&db.conn(), start.min(now))?;
    // Under the event ceiling `from` is `load_start`; above it, older
    // evidence stays in its frozen sessions.
    let (mut events, from) = evidence::load_events(db, load_start, now)?;
    let frozen = sessions::frozen_event_ids(&db.conn(), from)?;
    events.retain(|event| event.id.is_some_and(|id| !frozen.contains(&id)));
    let segments = crate::screen_context::segments_between(db, from, now)?;
    let mut evidence = evidence::EvidenceSet::from_parts(events, segments, &rules);
    evidence.corrected = corrections
        .iter()
        .filter_map(|(event, project)| match project {
            Some(id) => projects
                .iter()
                .position(|project| project.id == *id)
                .map(|index| (*event, Some(index))),
            None => Some((*event, None)),
        })
        .collect();
    let rebuilt = sessions::reconstruct(&evidence, &projects, now);
    #[cfg(test)]
    tests::BEFORE_SESSION_WRITE.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook(db);
        }
    });
    let mut conn = db.conn();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if refresh_revision(&tx)? != revision {
        return Ok(None);
    }
    let counts = sessions::store(&tx, &rebuilt, from, now)?;
    let snapshot = snapshot(&tx, fingerprint, now)?;
    set_state(
        &tx,
        SESSIONS_WATERMARK_KEY,
        &serde_json::to_string(&snapshot)?,
    )?;
    tx.commit()?;
    drop(conn);
    if counts.corrected {
        // Each time there is one move less, so this ends.
        return refresh_sessions_once(db, now);
    }
    Ok(Some(RefreshStats {
        skipped: false,
        full: previous.is_none(),
        rebuilt_from: from,
        sessions: rebuilt.len(),
        inserted: counts.inserted,
        updated: counts.updated,
        deleted: counts.deleted,
    }))
}

/// What reconstruction depends on besides stored evidence.
fn fingerprint(
    rules: &Exclusions,
    projects: &[Project],
    corrections: &HashMap<i64, Option<String>>,
) -> String {
    let mut digest = Sha256::new();
    // Nothing is added without corrections, so an upgrade rebuilds nothing.
    if !corrections.is_empty() {
        let mut corrections = corrections.iter().collect::<Vec<_>>();
        corrections.sort_unstable();
        digest.update(format!("{corrections:?}").as_bytes());
    }
    digest.update(format!("{SESSION_ALGORITHM_VERSION}|{rules:?}|{projects:?}").as_bytes());
    format!("{:x}", digest.finalize())
}

/// The earliest time whose evidence changed since `previous`, if any. Every
/// query here is a rowid or `occurred_at` index range.
fn changed_since(conn: &Connection, previous: &RefreshState) -> AppResult<Option<i64>> {
    let mut changed: Option<i64> = None;
    let mut mark = |at: i64| changed = Some(changed.map_or(at, |current| current.min(at)));
    let max_event_id = max_event_id(conn)?;
    if max_event_id > previous.max_event_id {
        let oldest_new: Option<i64> = conn.query_row(
            "SELECT MIN(occurred_at) FROM activity_events WHERE id > ?1",
            [previous.max_event_id],
            |row| row.get(0),
        )?;
        mark(oldest_new.unwrap_or(previous.recent_from));
    } else if max_event_id < previous.max_event_id {
        mark(previous.recent_from);
    }
    let segments = segment_marks(conn)?;
    if segments != previous.segments {
        let oldest_new: Option<i64> = conn.query_row(
            "SELECT MIN(started_at) FROM screen_segments WHERE id > ?1",
            [previous.segments.1],
            |row| row.get(0),
        )?;
        mark(oldest_new.unwrap_or(previous.recent_from));
    }
    let buckets = recent_buckets(conn, previous.recent_from)?;
    if buckets != previous.buckets {
        let old = previous.buckets.iter().cloned().collect::<HashMap<_, _>>();
        let new = buckets.iter().cloned().collect::<HashMap<_, _>>();
        let first = old
            .keys()
            .chain(new.keys())
            .filter(|bucket| old.get(*bucket) != new.get(*bucket))
            .min()
            .copied();
        mark(first.map_or(previous.recent_from, |bucket| {
            (bucket * CHANGE_BUCKET_SECONDS).max(previous.recent_from)
        }));
    }
    Ok(changed)
}

/// The state to compare the next refresh against.
fn snapshot(conn: &Connection, fingerprint: String, now: i64) -> AppResult<RefreshState> {
    let open: Option<i64> = conn.query_row(
        "SELECT MIN(started_at) FROM work_sessions WHERE ended_at >= ?1",
        [now - SESSION_GAP_SECONDS],
        |row| row.get(0),
    )?;
    let recent_from = open
        .map_or(now - LIVE_LOOKBACK_SECONDS, |open| {
            open.min(now - LIVE_LOOKBACK_SECONDS)
        })
        .max(now - LIVE_LOOKBACK_MAX_SECONDS);
    Ok(RefreshState {
        version: SESSION_ALGORITHM_VERSION,
        fingerprint,
        max_event_id: max_event_id(conn)?,
        segments: segment_marks(conn)?,
        recent_from,
        buckets: recent_buckets(conn, recent_from)?,
    })
}

fn max_event_id(conn: &Connection) -> AppResult<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(id),0) FROM activity_events",
        [],
        |row| row.get(0),
    )?)
}

fn segment_marks(conn: &Connection) -> AppResult<(i64, i64)> {
    Ok(conn.query_row(
        "SELECT COUNT(*),COALESCE(MAX(id),0) FROM screen_segments",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

/// Per-hour fingerprints of the rows that started at or after `from`: they
/// change when a row is added, deleted or updated in place.
fn recent_buckets(conn: &Connection, from: i64) -> AppResult<Vec<(i64, String)>> {
    let mut statement = conn.prepare(&format!(
        "SELECT occurred_at / {CHANGE_BUCKET_SECONDS}, COUNT(*), COALESCE(SUM(id),0),
                COALESCE(SUM(duration_seconds),0), COALESCE(MAX(ended_at),0),
                COALESCE(SUM(ended_at),0), COUNT(page_title), COUNT(search_query)
         FROM activity_events WHERE occurred_at >= ?1
         GROUP BY 1 ORDER BY 1"
    ))?;
    let rows = statement.query_map([from], |row| {
        let mut parts = Vec::with_capacity(7);
        for column in 1..8 {
            parts.push(row.get::<_, i64>(column)?.to_string());
        }
        Ok((row.get::<_, i64>(0)?, parts.join("|")))
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// `start`, moved back until no stored session runs across it, so a
/// rebuild from there replaces whole sessions and never splits one.
fn covering_start(conn: &Connection, mut start: i64) -> AppResult<i64> {
    loop {
        let earlier: Option<i64> = conn.query_row(
            "SELECT MIN(started_at) FROM work_sessions WHERE started_at < ?1 AND ended_at >= ?1",
            [start],
            |row| row.get(0),
        )?;
        match earlier {
            Some(earlier) if earlier < start => start = earlier,
            _ => return Ok(start),
        }
    }
}

fn state(conn: &Connection, key: &str) -> AppResult<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM intelligence_state WHERE key=?1",
            [key],
            |row| row.get(0),
        )
        .optional()?)
}

fn set_state(conn: &Connection, key: &str, value: &str) -> AppResult<()> {
    conn.execute(
        "INSERT INTO intelligence_state(key,value) VALUES(?1,?2)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [key, value],
    )?;
    Ok(())
}

/// Repairs derived rows whose evidence no longer exists: each session that
/// linked a deleted event is rebuilt from its remaining events (or removed
/// when none of its own evidence remains), then project memory through
/// [`memory_store::reconcile_memory`] (evidence links to deleted rows, items
/// left without the evidence their provenance needs, and resolutions or
/// supersessions by items that are gone). User-confirmed items survive. A
/// suggested personal fact survives while its remaining evidence still
/// covers two days ([`personal_facts::reconcile_facts`]).
/// Deletes are explicit because not every connection enables foreign keys.
pub(crate) fn reconcile(conn: &Connection) -> AppResult<()> {
    let rules = rules_in(conn)?;
    sessions::repair_after_deletion(conn, &rules, chrono::Utc::now().timestamp())?;
    memory_store::reconcile_memory(conn)?;
    personal_facts::reconcile_facts(conn)?;
    crate::progress::reconcile_in(conn)?;
    Ok(())
}

/// Derived text after a purge of `exclusions`, inside the purge's
/// transaction, once `events` and `segments` are deleted: nothing written
/// from the purged material survives to reappear when the exclusion is
/// later removed.
///
/// - Sessions that linked a purged event or attached a purged segment lose
///   their model summary; they are then repaired from their remaining
///   events ([`reconcile`]).
/// - Memory citing a purged event or segment is deleted, whatever its
///   provenance (agent support attached to an inferred item does not save
///   it) and even when other evidence remains; only what the user
///   confirmed stays.
/// - Memory items of any source (agent-reported and user-confirmed too)
///   whose text or reasoning names the excluded app or site are deleted;
///   user-confirmed ones only when they name the site (an app name is an
///   ordinary word in the user's own wording).
/// - Agent report payloads keep only entries that do not name it.
/// - A suggested personal fact citing a purged event is deleted even when
///   other evidence remains; a confirmed one only when it names the site.
/// - Remaining sessions whose facts still name it (frozen ones beyond the
///   rebuild range) are deleted; summaries naming it are cleared.
pub(crate) fn purge_derived(
    conn: &Connection,
    exclusions: &Exclusions,
    events: &[i64],
    segments: &[i64],
) -> AppResult<()> {
    crate::progress::review::keeping_doubts(conn, || {
        purge_derived_rows(conn, exclusions, events, segments)
    })
}

fn purge_derived_rows(
    conn: &Connection,
    exclusions: &Exclusions,
    events: &[i64],
    segments: &[i64],
) -> AppResult<()> {
    let events_json = serde_json::to_string(events)?;
    let segments_json = serde_json::to_string(segments)?;
    conn.execute(
        "UPDATE work_sessions SET summary_json=NULL,summary_input_hash=NULL,summary_status='pending'
         WHERE id IN (SELECT session_id FROM work_session_events
                      WHERE event_id IN (SELECT value FROM json_each(?1)))
            OR EXISTS (SELECT 1 FROM json_each(work_sessions.facts_json,'$.segmentIds') f
                       WHERE f.value IN (SELECT value FROM json_each(?2)))",
        params![events_json, segments_json],
    )?;
    conn.execute(
        "DELETE FROM project_memory_items
         WHERE provenance<>'user_confirmed' AND id IN (
           SELECT item_id FROM project_memory_evidence
           WHERE (ref_kind='event' AND CAST(ref_id AS INTEGER) IN (SELECT value FROM json_each(?1)))
              OR (ref_kind='segment' AND CAST(ref_id AS INTEGER) IN (SELECT value FROM json_each(?2))))",
        params![events_json, segments_json],
    )?;
    personal_facts::purge(conn, exclusions, events)?;
    if !exclusions.is_empty() {
        let named = {
            let mut statement = conn.prepare(
                "SELECT id,text || ' ' || COALESCE(reasoning,'') || ' ' || COALESCE((
                   SELECT COALESCE(d.reason,'') || ' ' || COALESCE(d.ruled_out,'')
                   FROM project_decision_details d WHERE d.item_id=project_memory_items.id),''),
                   provenance='user_confirmed'
                 FROM project_memory_items",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
                .into_iter()
                // The user's own wording names an excluded app as an
                // ordinary word ("the terminal"): only a site purges it.
                .filter(|(_, text, user)| {
                    if *user {
                        exclusions.mentions_excluded_site(text)
                    } else {
                        exclusions.mentions_excluded(text)
                    }
                })
                .map(|(id, _, _)| id)
                .collect::<Vec<_>>()
        };
        conn.execute(
            "DELETE FROM project_memory_items WHERE id IN (SELECT value FROM json_each(?1))",
            [serde_json::to_string(&named)?],
        )?;
        crate::project_registry::about_suggestions::purge(conn, exclusions)?;
        let reports = {
            let mut statement =
                conn.prepare("SELECT id,payload_json FROM agent_project_reports")?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for (id, payload) in reports {
            if !exclusions.mentions_excluded(&payload) {
                continue;
            }
            let mut report: memory_store::AgentReport =
                serde_json::from_str(&payload).unwrap_or_default();
            for list in [
                &mut report.completed,
                &mut report.decisions,
                &mut report.open_items,
                &mut report.resolved,
                &mut report.constraints,
            ] {
                list.retain(|entry| !exclusions.mentions_excluded(entry));
            }
            if report
                .summary
                .as_deref()
                .is_some_and(|summary| exclusions.mentions_excluded(summary))
            {
                report.summary = None;
            }
            conn.execute(
                "UPDATE agent_project_reports SET payload_json=?2 WHERE id=?1",
                params![id, serde_json::to_string(&report)?],
            )?;
        }
    }
    conn.execute(
        "DELETE FROM project_memory_evidence WHERE NOT EXISTS (
           SELECT 1 FROM project_memory_items i WHERE i.id=project_memory_evidence.item_id)",
        [],
    )?;
    reconcile(conn)?;
    if !exclusions.is_empty() {
        let stored = {
            let mut statement = conn.prepare(
                "SELECT id,project_name,facts_json,COALESCE(summary_json,'') FROM work_sessions",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for (id, project, facts, summary) in stored {
            let facts: summary::SessionFacts = serde_json::from_str(&facts).unwrap_or_default();
            if !sessions::session_allowed(project.as_deref(), &facts, exclusions) {
                conn.execute("DELETE FROM work_session_events WHERE session_id=?1", [&id])?;
                conn.execute("DELETE FROM work_sessions WHERE id=?1", [&id])?;
            } else if exclusions.mentions_excluded(&summary) {
                conn.execute(
                    "UPDATE work_sessions SET summary_json=NULL,summary_input_hash=NULL,
                       summary_status='pending' WHERE id=?1",
                    [&id],
                )?;
            }
        }
        memory_store::reconcile_memory(conn)?;
    }
    Ok(())
}

/// The current exclusions, read through `conn` (inside its transaction).
pub(crate) fn rules_in(conn: &Connection) -> AppResult<Exclusions> {
    let settings = conn
        .query_row(
            "SELECT value FROM settings WHERE key='settings'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .and_then(|value| serde_json::from_str::<crate::models::Settings>(&value).ok())
        .unwrap_or_default();
    Ok(Exclusions::from_settings(&settings))
}

// ------------------------------------------------------------ summarizing

/// Model calls per scheduler tick, so summarizing never holds the model long.
pub(crate) const SESSION_SUMMARIES_PER_TICK: usize = 2;
/// A session is summarized once nothing was added to it for this long.
const SUMMARY_SETTLE_SECONDS: i64 = 20 * 60;
const SUMMARY_MIN_ACTIVE_SECONDS: i64 = 5 * 60;
const SUMMARY_MIN_EVENTS: i64 = 4;
const SUMMARY_BACKOFF_KEY: &str = "summary_backoff";
/// The session-summary prompt version the stored rejections were made with.
const SUMMARY_PROMPT_VERSION_KEY: &str = "summary_prompt_version";
const SUMMARY_BACKOFF_BASE_SECONDS: i64 = 60;
const SUMMARY_BACKOFF_MAX_SECONDS: i64 = 3_600;
/// `summary_json` of a session a remote provider was not allowed to see.
const SUMMARY_REFUSED_MARKER: &str = "{\"refused\":\"remote_provider\"}";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SummaryStats {
    /// Summaries stored with at least one validated claim or narrative.
    pub summarized: usize,
    /// Model answers that were unusable or left nothing after validation.
    pub rejected: usize,
    /// Sessions with nothing to send (excluded, or no observed lines).
    pub skipped: usize,
    /// Open items that became stale.
    pub stale: usize,
    /// A recent provider failure postponed this tick.
    pub backing_off: bool,
}

/// Summarizes up to `max_per_tick` settled project sessions with the model
/// and stores the validated claims in project memory; marks stale items
/// first. Without a ready model (or before setup finished) only the
/// deterministic upkeep runs. Each session is sent once per input hash and
/// prompt version (a new version retries rejected sessions once); a provider
/// failure leaves it pending and backs off exponentially.
pub(crate) fn summarize_tick(
    db: &Database,
    model: &dyn ModelProvider,
    now: i64,
    max_per_tick: usize,
) -> AppResult<SummaryStats> {
    let mut stats = SummaryStats {
        stale: memory_store::mark_stale(&db.conn(), now)?,
        ..Default::default()
    };
    if max_per_tick == 0 || !is_ready(model) {
        return Ok(stats);
    }
    let settings = db.settings()?;
    if !settings.initial_profile_completed {
        return Ok(stats);
    }
    let backoff = state(&db.conn(), SUMMARY_BACKOFF_KEY)?.and_then(|value| {
        let (until, failures) = value.split_once('|')?;
        Some((until.parse::<i64>().ok()?, failures.parse::<u32>().ok()?))
    });
    if backoff.is_some_and(|(until, _)| now < until) {
        stats.backing_off = true;
        return Ok(stats);
    }
    let rules = Exclusions::from_settings(&settings);
    let version = SESSION_SUMMARY_PROMPT_VERSION.to_string();
    if state(&db.conn(), SUMMARY_PROMPT_VERSION_KEY)?.as_deref() != Some(version.as_str()) {
        // A new prompt gets one more try at sessions the old one left empty.
        let mut conn = db.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE work_sessions SET summary_status='pending',summary_input_hash=NULL,
               summary_json=NULL WHERE summary_status='rejected'",
            [],
        )?;
        set_state(&tx, SUMMARY_PROMPT_VERSION_KEY, &version)?;
        tx.commit()?;
    }
    if model.locality() == crate::model::Locality::OnDevice {
        // Sessions a remote provider refused get another chance on-device.
        db.conn().execute(
            "UPDATE work_sessions SET summary_status='pending',summary_input_hash=NULL,
               summary_json=NULL WHERE summary_status='skipped' AND summary_json=?1",
            [SUMMARY_REFUSED_MARKER],
        )?;
    }
    let due = {
        let conn = db.conn();
        let mut statement = conn.prepare(
            "SELECT id,input_hash FROM work_sessions
             WHERE project_key IS NOT NULL AND summary_status='pending'
               AND (summary_input_hash IS NULL OR summary_input_hash<>input_hash)
               AND ended_at <= ?1 AND (active_seconds >= ?2 OR event_count >= ?3)
             ORDER BY ended_at, id LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![
                now - SUMMARY_SETTLE_SECONDS,
                SUMMARY_MIN_ACTIVE_SECONDS,
                SUMMARY_MIN_EVENTS,
                (max_per_tick * 4) as i64
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (id, input_hash) in due {
        if stats.summarized + stats.rejected == max_per_tick {
            break;
        }
        // Filtered by the current exclusions: an excluded session is never sent.
        let Some(session) = sessions::session_by_id(db, &id)? else {
            finish_summary(db, &id, &input_hash, "skipped", None)?;
            stats.skipped += 1;
            continue;
        };
        let (Some(project_key), Some(project_name)) =
            (session.project_key.clone(), session.project_name.clone())
        else {
            continue;
        };
        let lines = session_lines(db, &session, &project_key, &rules)?;
        if !lines
            .iter()
            .any(|line| matches!(line.source, summary::LineSource::Observed { .. }))
        {
            finish_summary(db, &id, &input_hash, "skipped", None)?;
            stats.skipped += 1;
            continue;
        }
        let (input, lines) = fitted_input(model, &project_name, lines);
        let generated = match summarize_session(model, &input) {
            Ok(generated) => generated,
            // A remote provider is refused personal context: skipped until
            // an on-device model can take it.
            Err(AppError::InvalidInput(_))
                if model.locality() == crate::model::Locality::Remote =>
            {
                finish_summary(
                    db,
                    &id,
                    &input_hash,
                    "skipped",
                    Some(SUMMARY_REFUSED_MARKER),
                )?;
                stats.skipped += 1;
                continue;
            }
            // The gate refuses this input for good (too large for the model).
            Err(AppError::InvalidInput(_)) => None,
            Err(error) => {
                let failures = backoff
                    .map_or(0, |(_, failures)| failures)
                    .saturating_add(1);
                let delay = (SUMMARY_BACKOFF_BASE_SECONDS << failures.min(10).saturating_sub(1))
                    .min(SUMMARY_BACKOFF_MAX_SECONDS);
                set_state(
                    &db.conn(),
                    SUMMARY_BACKOFF_KEY,
                    &format!("{}|{failures}", now + delay),
                )?;
                return Err(error);
            }
        };
        db.conn().execute(
            "DELETE FROM intelligence_state WHERE key=?1",
            [SUMMARY_BACKOFF_KEY],
        )?;
        let Some(generated) = generated else {
            finish_summary(db, &id, &input_hash, "rejected", None)?;
            stats.rejected += 1;
            continue;
        };
        let validated = summary::validate_summary(&generated, &lines, &project_name, &rules);
        let status = if validated.is_empty() {
            "rejected"
        } else {
            "done"
        };
        let keys = memory_store::project_keys(db, &project_key)?;
        #[cfg(test)]
        if let Some(hook) = tests::BEFORE_SUMMARY_WRITE.with(|hook| hook.borrow_mut().take()) {
            hook(db);
        }
        let mut conn = db.conn();
        let tx = conn.transaction()?;
        // The model ran outside any transaction: the session may have been
        // rebuilt, or its evidence purged or newly excluded, meanwhile. The
        // summary is kept only when the session still has this input and
        // every event the prompt showed still exists under current rules.
        let stored = store_summary(
            &tx,
            &id,
            &input_hash,
            status,
            Some(&serde_json::to_string(&validated)?),
        )?;
        if stored != 1 || !lines_still_allowed(&tx, &lines)? {
            drop(tx);
            stats.skipped += 1;
            continue;
        }
        if !validated.is_empty() {
            memory_store::apply_session_summary(&tx, &session, &validated, &keys, now)?;
        }
        tx.commit()?;
        if validated.is_empty() {
            stats.rejected += 1;
        } else {
            stats.summarized += 1;
        }
    }
    Ok(stats)
}

/// Whether every event and screen segment behind the prompt's lines still
/// exists and passes the current exclusions (read inside `conn`'s transaction).
fn lines_still_allowed(conn: &Connection, lines: &[summary::EvidenceLine]) -> AppResult<bool> {
    let rules = rules_in(conn)?;
    let mut events: Vec<i64> = Vec::new();
    let mut segments: Vec<i64> = Vec::new();
    for line in lines {
        match &line.source {
            summary::LineSource::Observed { event_ids, .. } => events.extend(event_ids.iter()),
            summary::LineSource::Screen { segment_id } => segments.push(*segment_id),
            summary::LineSource::Known { .. } => {}
        }
    }
    events.sort_unstable();
    events.dedup();
    let stored = {
        let mut statement = conn.prepare(
            "SELECT id,occurred_at,ended_at,duration_seconds,app_name,window_title,url,page_title,
                    search_query,browser_profile_id,source,is_bootstrap
             FROM activity_events WHERE id IN (SELECT value FROM json_each(?1))",
        )?;
        let rows =
            statement.query_map([serde_json::to_string(&events)?], crate::db::map_activity)?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if stored.len() != events.len() || stored.iter().any(|event| rules.matches_event(event)) {
        return Ok(false);
    }
    segments.sort_unstable();
    segments.dedup();
    let kept = crate::screen_context::segments_by_id(conn, &segments)?;
    Ok(kept.len() == segments.len()
        && kept
            .iter()
            .all(|segment| evidence::segment_allowed(segment, &rules)))
}

/// The labelled lines for one stored session: its own (direct and
/// contextual) evidence, overlapping screen summaries and what project memory
/// already holds.
fn session_lines(
    db: &Database,
    session: &sessions::StoredSession,
    project_key: &str,
    rules: &Exclusions,
) -> AppResult<Vec<summary::EvidenceLine>> {
    let member_ids = sessions::session_members(db, &session.id)?
        .into_iter()
        .filter(|member| member.attribution != sessions::Attribution::Interruption)
        .map(|member| member.event_id)
        .collect::<std::collections::HashSet<_>>();
    let evidence = evidence::load(db, session.started_at, session.ended_at)?;
    let members = evidence
        .items
        .iter()
        .filter(|item| member_ids.contains(&item.event_id))
        .collect::<Vec<_>>();
    let segments = evidence
        .segments
        .iter()
        .filter(|segment| session.facts.segment_ids.contains(&segment.id))
        .collect::<Vec<_>>();
    let known = memory_store::known_lines(&db.conn(), project_key, rules)?;
    Ok(summary::evidence_lines(
        &session.facts,
        &members,
        &segments,
        &known,
        rules,
    ))
}

/// Drops screen, then known, then the last observed lines until the request
/// fits the model's context window; returns the input and the lines it kept,
/// so validation only accepts ids the model saw.
fn fitted_input(
    model: &dyn ModelProvider,
    project: &str,
    mut lines: Vec<summary::EvidenceLine>,
) -> (
    crate::model::tasks::SessionSummaryInput,
    Vec<summary::EvidenceLine>,
) {
    loop {
        let input = summary::prompt_input(project, &lines);
        if session_summary_fits(model, &input) || input.observed.len() <= 1 {
            return (input, lines);
        }
        let drop = [
            input.screen.last(),
            input.known.last(),
            input.observed.last(),
        ]
        .into_iter()
        .flatten()
        .next()
        .map(|line| line.id.clone());
        lines.retain(|line| Some(&line.id) != drop.as_ref());
    }
}

/// Stores the outcome only if the session was not rebuilt meanwhile;
/// returns how many rows changed (1 or 0).
fn store_summary(
    conn: &Connection,
    id: &str,
    input_hash: &str,
    status: &str,
    summary_json: Option<&str>,
) -> AppResult<usize> {
    Ok(conn.execute(
        "UPDATE work_sessions SET summary_json=?3,summary_input_hash=?2,summary_status=?4
         WHERE id=?1 AND input_hash=?2",
        params![id, input_hash, summary_json, status],
    )?)
}

fn finish_summary(
    db: &Database,
    id: &str,
    input_hash: &str,
    status: &str,
    summary_json: Option<&str>,
) -> AppResult<()> {
    store_summary(&db.conn(), id, input_hash, status, summary_json)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ActivityEvent, ActivitySource, ProfileDocument};

    const NOW: i64 = 1_798_538_400;
    const MIN: i64 = 60;

    type WriteHook = Box<dyn FnOnce(&Database)>;
    thread_local! {
        /// Changes a rebuild input after reconstruction, before its commit.
        pub(super) static BEFORE_SESSION_WRITE: std::cell::RefCell<Option<WriteHook>> =
            std::cell::RefCell::new(None);
        /// Runs once in `summarize_tick` after the model answered and before
        /// the summary is written: a purge or rule change racing the model.
        pub(super) static BEFORE_SUMMARY_WRITE: std::cell::RefCell<Option<WriteHook>> =
            std::cell::RefCell::new(None);
    }

    fn before_summary_write(hook: impl FnOnce(&Database) + 'static) {
        BEFORE_SUMMARY_WRITE.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    }

    fn before_session_write(hook: impl FnOnce(&Database) + 'static) {
        BEFORE_SESSION_WRITE.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    }

    fn focus(at: i64, app: &str, title: &str) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at + 5 * MIN),
            duration_seconds: 5 * MIN,
            app_name: app.into(),
            window_title: Some(title.into()),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        }
    }

    fn database(projects: &[&str]) -> Database {
        let db = Database::in_memory().unwrap();
        let profile = ProfileDocument {
            active_projects: projects.iter().map(|name| name.to_string()).collect(),
            ..Default::default()
        };
        db.commit_profile_refresh(&profile, &[], "2026-12-21", "manual", None)
            .unwrap();
        db
    }

    fn insert(db: &Database, events: &[ActivityEvent]) {
        for (index, event) in events.iter().enumerate() {
            db.insert_event(event, &format!("{}-{index}", event.occurred_at))
                .unwrap();
        }
    }

    fn count(db: &Database, sql: &str) -> i64 {
        db.conn().query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn morning() -> Vec<ActivityEvent> {
        vec![
            focus(NOW - 3 * 3_600, "Code", "main.rs — memoprism"),
            focus(
                NOW - 3 * 3_600 + 5 * MIN,
                "Slack",
                "memoprism standup — Slack",
            ),
            focus(NOW - 3 * 3_600 + 10 * MIN, "Code", "lib.rs — memoprism"),
        ]
    }

    #[test]
    fn refresh_stores_sessions_and_is_a_no_op_until_evidence_changes() {
        let db = database(&["Memoprism"]);
        insert(&db, &morning());
        let first = refresh_sessions(&db, NOW).unwrap();
        assert!(!first.skipped);
        assert_eq!((first.sessions, first.inserted), (1, 1));
        let stored = sessions::sessions_between(&db, NOW - 86_400, NOW).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].summary_status, "pending");
        assert_eq!(stored[0].event_count, 3);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM work_session_events"), 3);

        // Nothing new: no rebuild, and a done summary stays done.
        db.conn()
            .execute(
                "UPDATE work_sessions SET summary_status='done',summary_json='{}'",
                [],
            )
            .unwrap();
        assert!(refresh_sessions(&db, NOW + MIN).unwrap().skipped);

        // New evidence in the same session: same id, summary pending again.
        insert(
            &db,
            &[focus(
                NOW - 3 * 3_600 + 15 * MIN,
                "Code",
                "db.rs — memoprism",
            )],
        );
        let second = refresh_sessions(&db, NOW + 2 * MIN).unwrap();
        assert_eq!((second.updated, second.inserted, second.deleted), (1, 0, 0));
        let again = sessions::session_by_id(&db, &stored[0].id)
            .unwrap()
            .unwrap();
        assert_eq!(again.summary_status, "pending");
        assert_eq!(again.event_count, 4);
        assert_eq!(
            sessions::sessions_for_projects(&db, &["memoprism".into()], NOW - 86_400, 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            sessions::session_members(&db, &stored[0].id).unwrap().len(),
            4
        );
    }

    #[test]
    fn refresh_retries_when_a_project_is_created_during_reconstruction() {
        let db = database(&[]);
        insert(&db, &morning());
        before_session_write(|db| {
            crate::project_registry::create_project(db, "Memoprism", None).unwrap();
        });

        refresh_sessions(&db, NOW).unwrap();

        let sessions = sessions::sessions_for_projects(&db, &["memoprism".into()], 0, 10).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].event_count, 3);
        assert!(refresh_sessions(&db, NOW).unwrap().skipped);
    }

    #[test]
    fn refresh_retries_when_exclusions_change_during_reconstruction() {
        let db = database(&["Memoprism"]);
        insert(&db, &morning());
        before_session_write(|db| {
            db.update_settings(|settings| {
                settings.excluded_apps = vec!["Slack".into()];
                Ok(())
            })
            .unwrap();
        });

        refresh_sessions(&db, NOW).unwrap();

        let sessions = sessions::sessions_for_projects(&db, &["memoprism".into()], 0, 10).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].event_count, 2);
        let slack_id = count(&db, "SELECT id FROM activity_events WHERE app_name='Slack'");
        assert!(sessions::session_members(&db, &sessions[0].id)
            .unwrap()
            .iter()
            .all(|member| member.event_id != slack_id));
        assert!(refresh_sessions(&db, NOW).unwrap().skipped);
    }

    #[test]
    fn refresh_never_advances_the_watermark_past_unread_activity() {
        let db = database(&["Memoprism"]);
        insert(&db, &morning());
        before_session_write(|db| {
            insert(
                db,
                &[focus(
                    NOW - 3 * 3_600 + 15 * MIN,
                    "Code",
                    "db.rs — memoprism",
                )],
            );
        });

        refresh_sessions(&db, NOW).unwrap();

        let sessions = sessions::sessions_for_projects(&db, &["memoprism".into()], 0, 10).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].event_count, 4);
        assert!(refresh_sessions(&db, NOW).unwrap().skipped);
    }

    #[test]
    fn exclusions_and_purge_reconcile_sessions_and_memory() {
        let db = database(&["Memoprism"]);
        insert(&db, &morning());
        refresh_sessions(&db, NOW).unwrap();
        let session = sessions::sessions_between(&db, 0, NOW).unwrap().remove(0);
        let slack_id: i64 = count(&db, "SELECT id FROM activity_events WHERE app_name='Slack'");
        let code_id: i64 = count(
            &db,
            "SELECT MIN(id) FROM activity_events WHERE app_name='Code'",
        );
        {
            let conn = db.conn();
            conn.execute_batch(&format!(
                "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                   status,certainty,created_at,last_supported_at,updated_at)
                 VALUES('observed','memoprism','fact','Standup notes','standup','observed','recorded','medium',1,1,1),
                       ('backed','memoprism','fact','Edits main.rs','main','observed','recorded','medium',1,1,1),
                       ('model-only','memoprism','finding','Screen says X','x','inferred','recorded','low',1,1,1),
                       ('confirmed','memoprism','decision','Ship Friday','ship','user_confirmed','current','high',1,1,1),
                       ('session-backed','memoprism','fact','Worked on memoprism','worked','observed','recorded','medium',1,1,1);
                 INSERT INTO project_memory_evidence(item_id,ref_kind,ref_id,model_derived)
                 VALUES('observed','event','{slack_id}',0),
                       ('backed','event','{code_id}',0),
                       ('model-only','segment','999',1),
                       ('confirmed','event','{slack_id}',0),
                       ('session-backed','session','{session}',0);",
                session = session.id
            ))
            .unwrap();
        }

        // Excluding Slack afterwards hides it from a rebuild before any purge…
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Slack".into()];
            Ok(())
        })
        .unwrap();
        let rebuilt = refresh_sessions(&db, NOW).unwrap();
        assert!(!rebuilt.skipped);
        let members = sessions::session_members(&db, &session.id).unwrap();
        assert!(members.iter().all(|member| member.event_id != slack_id));
        assert_eq!(members.len(), 2);

        // …and purging it removes every link to it.
        let rules = Exclusions::new(&["Slack".into()], &[], &[]);
        db.purge_excluded_data(&rules).unwrap();
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_items WHERE id='observed'"
            ),
            0
        );
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_items WHERE id='model-only'"
            ),
            0
        );
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM project_memory_items WHERE id IN ('backed','confirmed','session-backed')"),
            3
        );
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) FROM project_memory_evidence WHERE ref_id='{slack_id}'")
            ),
            0
        );
        // The purged event's session was repaired in place, and the next
        // refresh sees the deletion in the recent rows.
        assert_eq!(
            sessions::session_members(&db, &session.id).unwrap().len(),
            2
        );
        assert!(!refresh_sessions(&db, NOW + MIN).unwrap().skipped);

        // Retention removes the Code events: their session goes too.
        db.purge_expired(NOW + 40 * 86_400, true).unwrap();
        assert_eq!(count(&db, "SELECT COUNT(*) FROM work_sessions"), 0);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM work_session_events"), 0);
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_items WHERE id IN ('backed','session-backed')"
            ),
            0
        );
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_items WHERE id='confirmed'"
            ),
            1
        );
    }

    fn commit(at: i64, workspace: &str, subject: &str) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: None,
            duration_seconds: 0,
            app_name: "Code".into(),
            window_title: Some(crate::platform::git_commits::commit_window_title(
                workspace,
                subject,
                "main",
                &["src/main.rs".into()],
            )),
            url: None,
            page_title: Some(subject.into()),
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::GitCommit,
            is_bootstrap: false,
        }
    }

    #[test]
    fn commits_join_their_project_session_and_follow_purges() {
        let db = database(&["Memoprism", "Atlas"]);
        let start = NOW - 3 * 3_600;
        insert(
            &db,
            &[
                focus(start, "Code", "main.rs — memoprism"),
                commit(start + 6 * MIN, "memoprism", "Switch to passkeys"),
                focus(start + 60 * MIN, "Code", "atlas.rs — atlas"),
                commit(start + 64 * MIN, "atlas", "Tune index"),
            ],
        );
        refresh_sessions(&db, NOW).unwrap();
        let stored = sessions::sessions_between(&db, 0, NOW).unwrap();
        let memoprism = stored
            .iter()
            .find(|session| session.project_key.as_deref() == Some("memoprism"))
            .expect("memoprism session");
        assert_eq!(memoprism.facts.commits.len(), 1, "{:#?}", memoprism.facts);
        assert_eq!(memoprism.facts.commits[0].subject, "Switch to passkeys");
        assert_eq!(memoprism.facts.commits[0].branch.as_deref(), Some("main"));
        assert_eq!(memoprism.facts.commits[0].files, ["src/main.rs"]);
        let commit_id = count(
            &db,
            "SELECT id FROM activity_events WHERE source='git_commit' AND page_title='Switch to passkeys'",
        );
        assert!(sessions::session_members(&db, &memoprism.id)
            .unwrap()
            .iter()
            .any(|member| member.event_id == commit_id));
        let atlas = stored
            .iter()
            .find(|session| session.project_key.as_deref() == Some("atlas"))
            .expect("atlas session");
        assert_eq!(atlas.facts.commits[0].subject, "Tune index");

        // Excluding a site the subject names purges that commit…
        db.purge_excluded_data(&Exclusions::new(&[], &["passkeys.dev".into()], &[]))
            .unwrap();
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM activity_events WHERE source='git_commit'"
            ),
            1
        );
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) FROM work_session_events WHERE event_id={commit_id}")
            ),
            0
        );
        // …retention removes the rest, and their sessions.
        db.purge_expired(NOW + 40 * 86_400, true).unwrap();
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM activity_events WHERE source='git_commit'"
            ),
            0
        );
        assert_eq!(count(&db, "SELECT COUNT(*) FROM work_sessions"), 0);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM work_session_events"), 0);
    }

    fn links_are_unique(db: &Database) {
        assert_eq!(
            count(db, "SELECT COUNT(*) FROM work_session_events"),
            count(
                db,
                "SELECT COUNT(DISTINCT event_id) FROM work_session_events"
            ),
            "an event is a member of one session only"
        );
    }

    #[test]
    fn interleaved_sessions_at_the_rebuild_edge_are_never_duplicated() {
        let db = database(&["Memoprism", "Orion"]);
        let nine = NOW - 5 * 3_600;
        // Memoprism 9:00–10:55 and Orion 9:35–11:35, interleaved.
        let mut events = (0..12)
            .map(|step| focus(nine + step * 10 * MIN, "Code", "main.rs — memoprism"))
            .collect::<Vec<_>>();
        events.extend(
            (0..13).map(|step| focus(nine + 35 * MIN + step * 10 * MIN, "Code", "app.ts — orion")),
        );
        insert(&db, &events);
        let first = refresh_sessions(&db, nine + 3 * 3_600).unwrap();
        assert!(first.full);
        let memoprism = |db: &Database| {
            sessions::sessions_between(db, 0, NOW)
                .unwrap()
                .into_iter()
                .filter(|session| session.project_key.as_deref() == Some("memoprism"))
                .collect::<Vec<_>>()
        };
        let before = memoprism(&db);
        assert_eq!(before.len(), 1);
        // Orion's 11:50 evidence reaches back into Orion's session, which
        // reaches back into Memoprism's: both are rebuilt whole.
        insert(&db, &[focus(nine + 170 * MIN, "Code", "app.ts — orion")]);
        let second = refresh_sessions(&db, nine + 3 * 3_600 + MIN).unwrap();
        assert!(!second.full && !second.skipped);
        assert_eq!(second.rebuilt_from, nine);
        let after = memoprism(&db);
        assert_eq!(after.len(), 1, "{after:#?}");
        assert_eq!(after[0].id, before[0].id);
        assert_eq!(after[0].event_count, 12);
        links_are_unique(&db);
        // What a rebuild from 9:35 would have to leave alone.
        let frozen = sessions::frozen_event_ids(&db.conn(), nine + 35 * MIN).unwrap();
        assert_eq!(frozen.len(), 12);
    }

    #[test]
    fn the_event_ceiling_freezes_older_sessions_instead_of_deleting_them() {
        let db = database(&["Memoprism"]);
        let start = NOW - 3 * 86_400;
        insert(
            &db,
            &(0..30)
                .map(|step| focus(start + step * 2 * MIN, "Code", "main.rs — memoprism"))
                .collect::<Vec<_>>(),
        );
        refresh_sessions(&db, NOW).unwrap();
        let old = sessions::sessions_between(&db, 0, NOW).unwrap();
        assert_eq!(old.len(), 1);
        // More new evidence than one load reads, starting right after it.
        let busy = start + 70 * MIN;
        let events = (0..evidence::EVIDENCE_EVENT_CEILING as i64 + 10)
            .map(|step| {
                let mut event = focus(busy + step * 8, "Code", "lib.rs — memoprism");
                event.ended_at = Some(busy + step * 8 + 5);
                event.duration_seconds = 5;
                (event, format!("busy-{step}"))
            })
            .collect::<Vec<_>>();
        db.insert_events(&events).unwrap();
        let stats = refresh_sessions(&db, NOW).unwrap();
        assert!(stats.rebuilt_from > old[0].started_at);
        let kept = sessions::session_by_id(&db, &old[0].id).unwrap().unwrap();
        assert_eq!(kept.event_count, 30);
        links_are_unique(&db);
    }

    #[test]
    fn an_active_minute_rebuilds_only_the_current_session() {
        let db = database(&["Memoprism", "Orion"]);
        let day_start = NOW - 14 * 86_400;
        let mut events = Vec::new();
        for day in 0..14 {
            for step in 0..715_i64 {
                let at = day_start + day * 86_400 + 8 * 3_600 + step * 40;
                let (app, title) = match step % 4 {
                    0 => ("Code", "main.rs — memoprism".to_string()),
                    1 => ("Code", "app.ts — orion".to_string()),
                    2 => ("Figma", format!("Brand refresh {}", step % 7)),
                    _ => ("Terminal", "cargo test".to_string()),
                };
                let mut event = focus(at, app, &title);
                event.ended_at = Some(at + 35);
                event.duration_seconds = 35;
                events.push((event, format!("busy-{day}-{step}")));
            }
        }
        // Today: the user is working right now.
        let live_at = NOW - 20 * MIN;
        let mut live = focus(live_at, "Code", "main.rs — memoprism");
        live.ended_at = Some(NOW - MIN);
        live.duration_seconds = 19 * MIN;
        events.push((live.clone(), "live".into()));
        assert!(events.len() >= 10_000);
        db.insert_events(&events).unwrap();
        assert!(refresh_sessions(&db, NOW).unwrap().full);
        let stored = count(&db, "SELECT COUNT(*) FROM work_sessions");
        assert!(stored > 20, "{stored}");

        // A minute later the live row grew in place and nothing else changed.
        live.ended_at = Some(NOW);
        live.duration_seconds = 20 * MIN;
        db.insert_events(&[(live, "live".into())]).unwrap();
        let started = std::time::Instant::now();
        let tick = refresh_sessions(&db, NOW + MIN).unwrap();
        let elapsed = started.elapsed();
        assert!(!tick.full && !tick.skipped);
        // The live row's hour, less one session gap.
        assert!(tick.rebuilt_from >= live_at - 2 * 3_600, "{tick:?}");
        assert_eq!(tick.sessions, 1, "{tick:?}");
        assert_eq!(
            count(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM work_sessions WHERE updated_at={}",
                    NOW + MIN
                )
            ),
            1
        );
        assert!(elapsed < std::time::Duration::from_secs(5), "{elapsed:?}");
        assert_eq!(count(&db, "SELECT COUNT(*) FROM work_sessions"), stored);
        assert!(refresh_sessions(&db, NOW + 2 * MIN).unwrap().skipped);
    }

    #[test]
    fn the_first_refresh_covers_evidence_older_than_two_weeks() {
        let db = database(&["Garden Planner"]);
        insert(
            &db,
            &[
                focus(NOW - 16 * 86_400, "Code", "companions.ts — garden-planner"),
                focus(
                    NOW - 16 * 86_400 + 6 * MIN,
                    "Figma",
                    "Garden Planner — bed layout",
                ),
            ],
        );
        let stats = refresh_sessions(&db, NOW).unwrap();
        assert!(stats.full);
        let stored = sessions::sessions_between(&db, 0, NOW).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].project_key.as_deref(), Some("garden planner"));
    }

    #[test]
    fn deleting_one_event_repairs_its_session_with_foreign_keys_on() {
        let db = database(&["Memoprism"]);
        db.conn().pragma_update(None, "foreign_keys", "ON").unwrap();
        insert(&db, &morning());
        refresh_sessions(&db, NOW).unwrap();
        let session = sessions::sessions_between(&db, 0, NOW).unwrap().remove(0);
        let ids = sessions::session_members(&db, &session.id)
            .unwrap()
            .into_iter()
            .map(|member| member.event_id)
            .collect::<Vec<_>>();
        {
            let conn = db.conn();
            conn.execute(
                "UPDATE work_sessions SET summary_status='done',summary_json='{}'",
                [],
            )
            .unwrap();
            conn.execute_batch(&format!(
                "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                   status,certainty,created_at,last_supported_at,updated_at)
                 VALUES('worked','memoprism','fact','Worked on memoprism','worked','observed','recorded','medium',1,1,1);
                 INSERT INTO project_memory_evidence(item_id,ref_kind,ref_id,model_derived)
                 VALUES('worked','session','{}',0);",
                session.id
            ))
            .unwrap();
        }

        // The middle event goes: same session, two members, summary pending.
        db.conn()
            .execute("DELETE FROM activity_events WHERE id=?1", [ids[1]])
            .unwrap();
        reconcile(&db.conn()).unwrap();
        let repaired = sessions::session_by_id(&db, &session.id).unwrap().unwrap();
        assert_eq!(repaired.event_count, 2);
        assert_eq!(repaired.summary_status, "pending");
        assert_ne!(repaired.input_hash, session.input_hash);

        // The anchor goes: the session is re-keyed, and memory and the user's
        // word on where it belongs follow it.
        db.conn()
            .execute(
                "INSERT INTO work_session_overrides(session_id,project_id,created_at)
                 VALUES(?1,NULL,1)",
                [&session.id],
            )
            .unwrap();
        db.conn()
            .execute("DELETE FROM activity_events WHERE id=?1", [ids[0]])
            .unwrap();
        reconcile(&db.conn()).unwrap();
        assert!(sessions::session_by_id(&db, &session.id).unwrap().is_none());
        let rekeyed = sessions::sessions_between(&db, 0, NOW).unwrap();
        assert_eq!(rekeyed.len(), 1);
        assert_eq!(rekeyed[0].event_count, 1);
        assert_eq!(rekeyed[0].id, sessions::session_id(ids[2]));
        assert_eq!(
            count(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM project_memory_evidence WHERE ref_id='{}'",
                    rekeyed[0].id
                )
            ),
            1
        );
        assert_eq!(
            count(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM work_session_overrides WHERE session_id='{}'",
                    rekeyed[0].id
                )
            ),
            1
        );
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_items WHERE id='worked'"
            ),
            1
        );

        // Exclusion purge, refresh and retention all run clean under foreign keys.
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Code".into()];
            Ok(())
        })
        .unwrap();
        db.purge_excluded_data(&Exclusions::new(&["Code".into()], &[], &[]))
            .unwrap();
        refresh_sessions(&db, NOW + MIN).unwrap();
        db.purge_expired(NOW + 40 * 86_400, true).unwrap();
        assert_eq!(count(&db, "SELECT COUNT(*) FROM work_sessions"), 0);
        let violations = db
            .conn()
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .count();
        assert_eq!(violations, 0);
        assert_eq!(
            db.conn()
                .query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn delete_everything_clears_intelligence_tables() {
        let db = database(&["Memoprism"]);
        insert(&db, &morning());
        refresh_sessions(&db, NOW).unwrap();
        db.delete_all_local_data().unwrap();
        for table in ["work_sessions", "work_session_events", "intelligence_state"] {
            assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM {table}")), 0);
        }
    }

    // ------------------------------------------------------------ summarizing

    use std::sync::Mutex;

    use crate::model::{Completion, CompletionRequest, Locality, ModelAccess, ModelStatus};

    type Reply = Box<dyn Fn(&str) -> AppResult<String> + Send + Sync>;

    /// Answers from the prompt it is given, and records every prompt.
    struct FakeModel {
        status: ModelStatus,
        reply: Reply,
        prompts: Mutex<Vec<String>>,
    }

    impl FakeModel {
        fn new(reply: impl Fn(&str) -> AppResult<String> + Send + Sync + 'static) -> Self {
            Self {
                status: ModelStatus::Ready,
                reply: Box::new(reply),
                prompts: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> usize {
            self.prompts.lock().unwrap().len()
        }
    }

    impl ModelProvider for FakeModel {
        fn id(&self) -> &str {
            "fake"
        }
        fn status(&self) -> ModelStatus {
            self.status.clone()
        }
        fn locality(&self) -> Locality {
            Locality::OnDevice
        }
        fn context_window(&self) -> u32 {
            8_192
        }
        fn complete(&self, req: CompletionRequest, _access: ModelAccess) -> AppResult<Completion> {
            let prompt = req.messages[0].content.clone();
            self.prompts.lock().unwrap().push(prompt.clone());
            Ok(Completion {
                text: (self.reply)(&prompt)?,
                input_tokens: None,
                output_tokens: None,
                model: "fake".into(),
            })
        }
    }

    /// The id of the first observed line containing `needle`.
    fn line_id(prompt: &str, needle: &str) -> String {
        prompt
            .lines()
            .find(|line| line.starts_with('E') && line.contains(needle))
            .and_then(|line| line.split_whitespace().next())
            .unwrap_or("E99")
            .to_string()
    }

    fn save(at: i64, path: &str) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at),
            duration_seconds: 0,
            app_name: "Code".into(),
            window_title: Some(format!("memoprism — {path}")),
            url: None,
            page_title: Some(path.into()),
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::EditorHistory,
            is_bootstrap: false,
        }
    }

    /// Monday morning: login.rs edits and a failing test run.
    fn monday() -> Vec<ActivityEvent> {
        let start = NOW - 3 * 3_600;
        vec![
            focus(start, "Code", "login.rs — memoprism"),
            save(start + 2 * MIN, "src/auth/login.rs"),
            save(start + 4 * MIN, "src/auth/login.rs"),
            focus(
                start + 5 * MIN,
                "Terminal",
                "memoprism — cargo test: login redirect loop failed",
            ),
            focus(start + 10 * MIN, "Code", "login.rs — memoprism"),
        ]
    }

    fn failure_reply(prompt: &str) -> AppResult<String> {
        let failed = line_id(prompt, "failed");
        let edit = line_id(prompt, "Edited src/auth/login.rs");
        Ok(serde_json::json!({
            "narrative": "Worked on the login redirect in the auth code.",
            "objective": null,
            "claims": [
                {"kind":"blocker","text":"Login redirect loop fails in the auth tests",
                 "evidence":[failed, edit],"relates_to":[]},
                {"kind":"completed","text":"Fixed the login redirect loop",
                 "evidence":[edit],"relates_to":[]},
                {"kind":"finding","text":"Login redirect handled by a new router",
                 "evidence":["E42"],"relates_to":[]}
            ]
        })
        .to_string())
    }

    fn session_row(db: &Database) -> (String, Option<String>, Option<String>, String) {
        db.conn()
            .query_row(
                "SELECT summary_status,summary_json,summary_input_hash,input_hash
                 FROM work_sessions WHERE project_key='memoprism'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap()
    }

    #[test]
    fn summarize_tick_stores_only_validated_claims_once_per_input() {
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        let model = FakeModel::new(failure_reply);

        let stats = summarize_tick(&db, &model, NOW, SESSION_SUMMARIES_PER_TICK).unwrap();
        assert_eq!((stats.summarized, stats.rejected), (1, 0));
        let prompt = model.prompts.lock().unwrap()[0].clone();
        assert!(prompt.contains("PROJECT: Memoprism"), "{prompt}");
        assert!(
            prompt.contains("Edited src/auth/login.rs (2 saves)"),
            "{prompt}"
        );
        assert!(!prompt.contains("/Users/"));
        let (status, summary, summary_hash, input_hash) = session_row(&db);
        assert_eq!(status, "done");
        assert_eq!(summary_hash.as_deref(), Some(input_hash.as_str()));
        let summary: summary::ValidatedSummary = serde_json::from_str(&summary.unwrap()).unwrap();
        assert_eq!(summary.claims.len(), 1, "{summary:?}");
        assert_eq!(summary.dropped, 2);
        assert!(summary.narrative.is_some());

        let items = memory_store::items_for_projects(&db, &["memoprism".into()], true).unwrap();
        assert_eq!(items.len(), 1);
        // The test was seen to fail: a finding, not something in the way.
        assert_eq!(items[0].kind, memory_store::MemoryKind::Finding);
        assert_eq!(items[0].status, "recorded");
        assert_eq!(items[0].text, "Login redirect loop fails in the auth tests");
        assert!(items[0]
            .evidence
            .iter()
            .any(|evidence| evidence.ref_kind == "event" && evidence.label.is_some()));

        // Same input: never sent again.
        summarize_tick(&db, &model, NOW + MIN, SESSION_SUMMARIES_PER_TICK).unwrap();
        assert_eq!(model.calls(), 1);

        // Wednesday an agent reports the fix: nothing was open, so nothing
        // is closed or disputed.
        let outcome = memory_store::apply_agent_report(
            &db,
            &memory_store::AgentIdentity {
                client_id: "c1".into(),
                client_name: "Claude Code".into(),
            },
            "Memoprism",
            &memory_store::AgentReport {
                completed: vec!["Fixed the login redirect loop; auth tests pass".into()],
                ..Default::default()
            },
            "req-1",
            NOW + 2 * 86_400,
        )
        .unwrap();
        assert_eq!(outcome.changes.resolved, 0);
        summarize_tick(&db, &model, NOW + 3 * 86_400, SESSION_SUMMARIES_PER_TICK).unwrap();
        let mut current = memory_store::items_for_projects(&db, &["memoprism".into()], true)
            .unwrap()
            .into_iter()
            .map(|item| (item.kind, item.status, item.conflicts_with))
            .collect::<Vec<_>>();
        current.sort_by_key(|(kind, ..)| kind.as_str());
        assert_eq!(
            current,
            [
                (memory_store::MemoryKind::Completed, "recorded".into(), None),
                (memory_store::MemoryKind::Finding, "recorded".into(), None),
            ]
        );
        assert_eq!(model.calls(), 1);
    }

    #[test]
    fn summarize_tick_waits_for_settled_sessions_and_a_ready_model() {
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        let mut model = FakeModel::new(failure_reply);
        model.status = ModelStatus::NotInstalled;
        assert_eq!(
            summarize_tick(&db, &model, NOW, 2).unwrap(),
            SummaryStats::default()
        );
        // Still in progress: its last evidence is under 20 minutes old.
        model.status = ModelStatus::Ready;
        let just_ended = NOW - 3 * 3_600 + 15 * MIN + 10 * MIN;
        summarize_tick(&db, &model, just_ended, 2).unwrap();
        assert_eq!(model.calls(), 0);
        assert_eq!(session_row(&db).0, "pending");
        // Without a model the session keeps its deterministic facts.
        assert!(sessions::sessions_between(&db, 0, NOW).unwrap()[0]
            .facts
            .headline
            .starts_with("Edited login.rs"));
    }

    #[test]
    fn a_purge_leaves_no_derived_text_to_reappear() {
        use summary::{ClaimKind, ValidatedClaim, ValidatedSummary};
        let db = database(&["Memoprism"]);
        let start = NOW - 3 * 3_600;
        let mut page = focus(start + 6 * MIN, "Google Chrome", "Memoprism payroll run");
        page.source = ActivitySource::ChromeHistory;
        page.url = Some("https://payroll.example/run".into());
        page.page_title = Some("Memoprism payroll run".into());
        insert(
            &db,
            &[
                focus(start, "Code", "collector.rs — memoprism"),
                save(start + 2 * MIN, "src/collector.rs"),
                page,
                save(start + 10 * MIN, "src/collector.rs"),
            ],
        );
        refresh_sessions(&db, NOW).unwrap();
        let session = sessions::sessions_between(&db, 0, NOW).unwrap().remove(0);
        let page_id = count(&db, "SELECT id FROM activity_events WHERE url IS NOT NULL");
        let save_id = count(
            &db,
            "SELECT MIN(id) FROM activity_events WHERE source='editor_history'",
        );
        let claim = |text: &str, event: i64| ValidatedClaim {
            kind: ClaimKind::Finding,
            text: text.into(),
            certainty: summary::Certainty::Medium,
            evidence: vec!["E1".into()],
            event_ids: vec![event],
            segment_ids: vec![],
            relates_to: vec![],
            reasoning: None,
        };
        memory_store::apply_session_summary(
            &db.conn(),
            &session,
            &ValidatedSummary {
                claims: vec![
                    claim("Memoprism payroll run exports totals", page_id),
                    claim("Collector compares totals from payroll.example", save_id),
                    claim("Collector reads totals in batches", save_id),
                ],
                ..Default::default()
            },
            &[],
            NOW,
        )
        .unwrap();
        db.conn()
            .execute(
                "UPDATE work_sessions SET summary_status='done',summary_input_hash=input_hash,
                   summary_json='{\"narrative\":{\"text\":\"Ran the payroll export\",\"provenance\":\"inferred\"},\"claims\":[],\"dropped\":0,\"version\":1}'",
                [],
            )
            .unwrap();
        memory_store::apply_agent_report(
            &db,
            &memory_store::AgentIdentity {
                client_id: "c1".into(),
                client_name: "Claude Code".into(),
            },
            "Memoprism",
            &memory_store::AgentReport {
                summary: Some("Checked payroll.example and collector".into()),
                completed: vec![
                    "Checked the payroll.example export".into(),
                    "Wrote collector tests".into(),
                ],
                ..Default::default()
            },
            "req-1",
            NOW,
        )
        .unwrap();
        memory_store::add_user_item(
            &db,
            "Memoprism",
            memory_store::MemoryKind::Fact,
            "payroll.example caps exports at 500 rows",
            NOW,
        )
        .unwrap();

        db.update_settings(|settings| {
            settings.excluded_domains = vec!["payroll.example".into()];
            Ok(())
        })
        .unwrap();
        db.purge_excluded_data(&Exclusions::new(&[], &["payroll.example".into()], &[]))
            .unwrap();
        // The exclusion is removed again: nothing purged may come back.
        db.update_settings(|settings| {
            settings.excluded_domains.clear();
            Ok(())
        })
        .unwrap();
        refresh_sessions(&db, NOW + MIN).unwrap();
        let stored = {
            let conn = db.conn();
            let mut texts = Vec::new();
            for sql in [
                "SELECT COALESCE(window_title,'') || COALESCE(url,'') || COALESCE(page_title,'') FROM activity_events",
                "SELECT text || COALESCE(reasoning,'') FROM project_memory_items",
                "SELECT payload_json FROM agent_project_reports",
                "SELECT facts_json || COALESCE(summary_json,'') FROM work_sessions",
                "SELECT dedupe_key FROM project_memory_tombstones",
            ] {
                let mut statement = conn.prepare(sql).unwrap();
                texts.extend(
                    statement
                        .query_map([], |row| row.get::<_, String>(0))
                        .unwrap()
                        .map(Result::unwrap),
                );
            }
            texts.join("\n").to_lowercase()
        };
        assert!(!stored.contains("payroll"), "{stored}");
        assert!(stored.contains("collector reads totals"), "{stored}");
        assert!(stored.contains("wrote collector tests"), "{stored}");
        let rules = Exclusions::default();
        let shown = serde_json::to_string(
            &understanding::project_understanding(
                &db,
                &rules,
                "Memoprism",
                NOW + MIN,
                understanding::Purpose::Ui,
            )
            .unwrap(),
        )
        .unwrap()
        .to_lowercase();
        assert!(!shown.contains("payroll"), "{shown}");
        let reports = serde_json::to_string(&understanding::agent_reports(&db, &rules).unwrap())
            .unwrap()
            .to_lowercase();
        assert!(!reports.contains("payroll"), "{reports}");
    }

    #[test]
    fn an_excluded_app_name_in_the_users_own_words_neither_hides_nor_purges_it() {
        use summary::{ClaimKind, ValidatedClaim, ValidatedSummary};
        let db = database(&["Memoprism"]);
        let start = NOW - 3 * 3_600;
        insert(
            &db,
            &[
                focus(start, "Code", "collector.rs — memoprism"),
                save(start + 2 * MIN, "src/collector.rs"),
                save(start + 10 * MIN, "src/collector.rs"),
            ],
        );
        refresh_sessions(&db, NOW).unwrap();
        let session = sessions::sessions_between(&db, 0, NOW).unwrap().remove(0);
        let save_id = count(
            &db,
            "SELECT MIN(id) FROM activity_events WHERE source='editor_history'",
        );
        memory_store::apply_session_summary(
            &db.conn(),
            &session,
            &ValidatedSummary {
                claims: vec![ValidatedClaim {
                    kind: ClaimKind::Finding,
                    text: "Collector migrations run in the Terminal app".into(),
                    certainty: summary::Certainty::Medium,
                    evidence: vec!["E1".into()],
                    event_ids: vec![save_id],
                    segment_ids: vec![],
                    relates_to: vec![],
                    reasoning: None,
                }],
                ..Default::default()
            },
            &[],
            NOW,
        )
        .unwrap();
        for text in [
            "Run migrations from the terminal before deploys",
            "Fee limits are on moneyhouse.com",
        ] {
            memory_store::add_user_item(
                &db,
                "Memoprism",
                memory_store::MemoryKind::Constraint,
                text,
                NOW,
            )
            .unwrap();
        }
        let shown = |db: &Database| {
            let rules = Exclusions::from_settings(&db.settings().unwrap());
            let understanding = understanding::project_understanding(
                db,
                &rules,
                "Memoprism",
                NOW,
                understanding::Purpose::Ui,
            )
            .unwrap();
            let items =
                memory_store::items_for_projects(db, &["memoprism".to_string()], true).unwrap();
            format!(
                "{}\n{}",
                serde_json::to_string(&understanding).unwrap(),
                serde_json::to_string(&items).unwrap()
            )
            .to_lowercase()
        };
        let unexcluded = shown(&db);
        assert!(unexcluded.contains("terminal app"), "{unexcluded}");
        assert!(unexcluded.contains("moneyhouse"), "{unexcluded}");
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Terminal".into()];
            settings.excluded_domains = vec!["moneyhouse.com".into()];
            Ok(())
        })
        .unwrap();
        // Read time: the user's wording stays; inferred text and sites go.
        let before = shown(&db);
        assert!(before.contains("from the terminal"), "{before}");
        assert!(!before.contains("terminal app"), "{before}");
        assert!(!before.contains("moneyhouse"), "{before}");
        // The user may still write it.
        assert!(memory_store::add_user_item(
            &db,
            "Memoprism",
            memory_store::MemoryKind::Constraint,
            "Never deploy from the terminal on Fridays",
            NOW,
        )
        .is_ok());
        let texts = |db: &Database| {
            let conn = db.conn();
            let mut statement = conn
                .prepare("SELECT text FROM project_memory_items")
                .unwrap();
            let rows = statement
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap)
                .collect::<Vec<_>>();
            rows.join("\n").to_lowercase()
        };
        db.purge_excluded_data(&Exclusions::new(
            &["Terminal".into()],
            &["moneyhouse.com".into()],
            &[],
        ))
        .unwrap();
        let stored = texts(&db);
        assert!(
            stored.contains("from the terminal before deploys"),
            "{stored}"
        );
        assert!(stored.contains("from the terminal on fridays"), "{stored}");
        assert!(!stored.contains("terminal app"), "{stored}");
        assert!(!stored.contains("moneyhouse"), "{stored}");
    }

    #[test]
    fn a_rule_matching_only_an_interruption_does_not_hide_the_session() {
        let db = database(&["Memoprism"]);
        let start = NOW - 3 * 3_600;
        insert(
            &db,
            &[
                focus(start, "Code", "collector.rs — memoprism"),
                save(start + 2 * MIN, "src/collector.rs"),
                focus(start + 6 * MIN, "Spotify", "Lofi beats"),
                focus(start + 12 * MIN, "Code", "collector.rs — memoprism"),
                save(start + 14 * MIN, "src/collector.rs"),
            ],
        );
        refresh_sessions(&db, NOW).unwrap();
        let stored = sessions::sessions_between(&db, 0, NOW).unwrap();
        let memoprism = stored
            .iter()
            .find(|session| session.project_name.as_deref() == Some("Memoprism"))
            .expect("a Memoprism session");
        assert!(sessions::session_members(&db, &memoprism.id)
            .unwrap()
            .iter()
            .any(|member| member.attribution == sessions::Attribution::Interruption));
        // The interruption's own data is not in the facts.
        let facts = serde_json::to_string(&memoprism.facts).unwrap();
        assert!(
            !facts.contains("Spotify") && !facts.contains("Lofi"),
            "{facts}"
        );
        let hidden = |apps: &[&str]| {
            let rules = Exclusions::new(
                &apps.iter().map(|app| app.to_string()).collect::<Vec<_>>(),
                &[],
                &[],
            );
            sessions::sessions_touching_exclusions(
                &db.conn(),
                std::slice::from_ref(memoprism),
                &rules,
            )
            .unwrap()
            .contains(&memoprism.id)
        };
        assert!(!hidden(&["Spotify"]));
        assert!(hidden(&["Code"]));
    }

    #[test]
    fn evidence_removed_while_the_model_runs_never_reaches_memory() {
        let memory_rows = |db: &Database| count(db, "SELECT COUNT(*) FROM project_memory_items");
        // An event deleted (no reconcile yet): the session row is unchanged,
        // but the prompt's evidence is gone.
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        before_summary_write(|db| {
            db.conn()
                .execute(
                    "DELETE FROM activity_events WHERE window_title LIKE '%failed%'",
                    [],
                )
                .unwrap();
        });
        let model = FakeModel::new(failure_reply);
        let stats = summarize_tick(&db, &model, NOW, 2).unwrap();
        assert_eq!(model.calls(), 1);
        assert_eq!((stats.summarized, stats.skipped), (0, 1));
        assert_eq!(memory_rows(&db), 0);
        assert_eq!(session_row(&db).1, None, "no summary text stored");

        // An exclusion added without a purge.
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        before_summary_write(|db| {
            db.update_settings(|settings| {
                settings.excluded_apps = vec!["Terminal".into()];
                Ok(())
            })
            .unwrap();
        });
        let stats = summarize_tick(&db, &FakeModel::new(failure_reply), NOW, 2).unwrap();
        assert_eq!(stats.summarized, 0);
        assert_eq!(memory_rows(&db), 0);
        assert_eq!(session_row(&db).1, None);

        // A purge: the session is repaired, so its input changed.
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        before_summary_write(|db| {
            let rules = Exclusions::new(&["Terminal".into()], &[], &[]);
            db.purge_excluded_data(&rules).unwrap();
        });
        let stats = summarize_tick(&db, &FakeModel::new(failure_reply), NOW, 2).unwrap();
        assert_eq!(stats.summarized, 0);
        assert_eq!(memory_rows(&db), 0);
        assert_eq!(session_row(&db).1, None);

        // Nothing raced: stored as before.
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        let stats = summarize_tick(&db, &FakeModel::new(failure_reply), NOW, 2).unwrap();
        assert_eq!(stats.summarized, 1);
        assert_eq!(memory_rows(&db), 1);
    }

    #[test]
    fn provider_failures_leave_the_session_pending_and_back_off() {
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        let failing = FakeModel::new(|_| Err(AppError::Model("crashed".into())));
        assert!(summarize_tick(&db, &failing, NOW, 2).is_err());
        assert_eq!(session_row(&db).0, "pending");
        let stats = summarize_tick(&db, &failing, NOW + 30, 2).unwrap();
        assert!(stats.backing_off);
        assert_eq!(failing.calls(), 1, "no hot loop");
        assert!(summarize_tick(&db, &failing, NOW + 61, 2).is_err());
        assert_eq!(failing.calls(), 2);
        // The second failure waits longer.
        assert!(
            summarize_tick(&db, &failing, NOW + 61 + 90, 2)
                .unwrap()
                .backing_off
        );

        let working = FakeModel::new(failure_reply);
        summarize_tick(&db, &working, NOW + 61 + 121, 2).unwrap();
        assert_eq!(session_row(&db).0, "done");
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM intelligence_state WHERE key='summary_backoff'"
            ),
            0
        );

        // Unusable output is rejected once, not retried.
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        let garbage = FakeModel::new(|_| Ok("no json here".into()));
        assert_eq!(summarize_tick(&db, &garbage, NOW, 2).unwrap().rejected, 1);
        summarize_tick(&db, &garbage, NOW + MIN, 2).unwrap();
        assert_eq!(garbage.calls(), 1);
        assert_eq!(session_row(&db).0, "rejected");
    }

    #[test]
    fn a_new_prompt_version_retries_rejected_sessions_once() {
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        let empty = FakeModel::new(|_| Ok(r#"{"narrative":"","claims":[]}"#.into()));
        assert_eq!(summarize_tick(&db, &empty, NOW, 2).unwrap().rejected, 1);
        assert_eq!(session_row(&db).0, "rejected");
        // Rejected under an older prompt (as stored before the upgrade).
        set_state(&db.conn(), SUMMARY_PROMPT_VERSION_KEY, "1").unwrap();
        let working = FakeModel::new(failure_reply);
        let stats = summarize_tick(&db, &working, NOW + MIN, 2).unwrap();
        assert_eq!((working.calls(), stats.summarized), (1, 1));
        assert_eq!(session_row(&db).0, "done");
        assert_eq!(
            state(&db.conn(), SUMMARY_PROMPT_VERSION_KEY)
                .unwrap()
                .as_deref(),
            Some(SESSION_SUMMARY_PROMPT_VERSION.to_string().as_str())
        );

        // Rejected again under the new version: no further retries.
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        set_state(&db.conn(), SUMMARY_PROMPT_VERSION_KEY, "1").unwrap();
        db.conn()
            .execute(
                "UPDATE work_sessions SET summary_status='rejected',summary_input_hash=input_hash",
                [],
            )
            .unwrap();
        let still_empty = FakeModel::new(|_| Ok(r#"{"narrative":"","claims":[]}"#.into()));
        assert_eq!(
            summarize_tick(&db, &still_empty, NOW, 2).unwrap().rejected,
            1
        );
        for minute in 1..4 {
            summarize_tick(&db, &still_empty, NOW + minute * MIN, 2).unwrap();
        }
        assert_eq!(still_empty.calls(), 1);
        assert_eq!(session_row(&db).0, "rejected");
    }

    #[test]
    fn excluded_sessions_never_reach_the_model() {
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Terminal".into()];
            Ok(())
        })
        .unwrap();
        let model = FakeModel::new(failure_reply);
        summarize_tick(&db, &model, NOW, 2).unwrap();
        assert_eq!(model.calls(), 0);
        assert_eq!(session_row(&db).0, "skipped");
    }

    /// A ready remote provider; the gate refuses it personal context.
    struct RemoteModel;

    impl ModelProvider for RemoteModel {
        fn id(&self) -> &str {
            "remote"
        }
        fn status(&self) -> ModelStatus {
            ModelStatus::Ready
        }
        fn locality(&self) -> Locality {
            Locality::Remote
        }
        fn context_window(&self) -> u32 {
            8_192
        }
        fn complete(&self, _req: CompletionRequest, _access: ModelAccess) -> AppResult<Completion> {
            panic!("personal context must never reach a remote provider");
        }
    }

    #[test]
    fn a_remote_refusal_skips_the_session_until_an_on_device_model_is_ready() {
        let db = database(&["Memoprism"]);
        insert(&db, &monday());
        refresh_sessions(&db, NOW).unwrap();
        let stats = summarize_tick(&db, &RemoteModel, NOW, 2).unwrap();
        assert_eq!((stats.skipped, stats.rejected), (1, 0));
        assert_eq!(session_row(&db).0, "skipped");
        // Still skipped while the provider stays remote…
        summarize_tick(&db, &RemoteModel, NOW + MIN, 2).unwrap();
        assert_eq!(session_row(&db).0, "skipped");
        // …and summarized once an on-device model is ready.
        let local = FakeModel::new(failure_reply);
        summarize_tick(&db, &local, NOW + 2 * MIN, 2).unwrap();
        assert_eq!(local.calls(), 1);
        assert_eq!(session_row(&db).0, "done");
    }

    /// Seeds a heavy 14-day history (≈1.5k events/day across four projects
    /// and unassigned browsing), then simulates five active minutes (the
    /// live focus row grows in place, a few new events arrive) and an idle
    /// minute, printing per-tick timings and a digest of the stored sessions.
    /// Run: `cargo test --release refresh_benchmark -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn refresh_benchmark() {
        // ≈10.5k events (≈750/day), then a heavier ≈21k (≈1.5k/day).
        refresh_benchmark_run(64, 21, false);
        refresh_benchmark_run(40, 8, false);
        // The current project is touched all day, so its open session spans it.
        refresh_benchmark_run(40, 8, true);
    }

    fn refresh_benchmark_run(step_bound: u64, step_min: i64, all_day: bool) {
        use std::time::Instant;

        struct Rng(u64);
        impl Rng {
            fn next(&mut self, bound: u64) -> i64 {
                self.0 = self
                    .0
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                ((self.0 >> 33) % bound) as i64
            }
        }
        fn page(
            at: i64,
            seconds: i64,
            title: &str,
            url: &str,
            query: Option<&str>,
        ) -> ActivityEvent {
            let mut event = focus(at, "Google Chrome", title);
            event.ended_at = Some(at + seconds);
            event.duration_seconds = seconds;
            event.page_title = Some(title.into());
            event.url = Some(url.into());
            event.search_query = query.map(Into::into);
            event.source = ActivitySource::ChromeHistory;
            event
        }
        fn save(at: i64, workspace: &str, path: &str) -> ActivityEvent {
            let mut event = focus(at, "Code", &format!("{workspace} — {path}"));
            event.ended_at = Some(at);
            event.duration_seconds = 0;
            event.page_title = Some(path.into());
            event.source = ActivitySource::EditorHistory;
            event
        }
        let projects: [(&str, &str, &[&str], &str); 4] = [
            (
                "Memoprism",
                "memoprism",
                &["src/db.rs", "src/intelligence/mod.rs", "src/App.tsx"],
                "tauri sqlite",
            ),
            (
                "Orion",
                "orion",
                &["app/routes.ts", "app/billing/invoice.ts"],
                "stripe invoices",
            ),
            (
                "Garden Planner",
                "garden-planner",
                &["src/beds.ts", "src/companions.ts"],
                "companion planting",
            ),
            (
                "Ledger API",
                "ledger-api",
                &["handlers/ledger.go", "handlers/accounts.go"],
                "double entry ledger",
            ),
        ];
        let browsing: [(&str, &str); 6] = [
            ("Hacker News", "https://news.ycombinator.com/"),
            (
                "YouTube — lofi beats",
                "https://www.youtube.com/watch?v=abc",
            ),
            ("BBC News — World", "https://www.bbc.co.uk/news/world"),
            ("Weather forecast", "https://weather.example.com/today"),
            (
                "Amazon.com — headphones",
                "https://www.amazon.com/headphones",
            ),
            ("Recipes — pasta", "https://cooking.example.com/pasta"),
        ];
        let db = database(&["Memoprism", "Orion", "Garden Planner", "Ledger API"]);
        let mut rng = Rng(7);
        let mut events = Vec::new();
        // Each day's 11 active hours; the last one ends now, mid-session.
        let first_day = NOW - 13 * 86_400 - 11 * 3_600;
        let live_at = NOW - 20 * MIN;
        for day in 0..14_i64 {
            let mut at = first_day + day * 86_400;
            let end = (at + 11 * 3_600).min(live_at);
            while at < end {
                let block = ((at - first_day) / 5_400) as usize;
                let step = rng.next(step_bound) + step_min;
                let roll = rng.next(100);
                let event = if block % 5 == 4 || roll < 12 {
                    let (title, url) = browsing[rng.next(6) as usize];
                    page(at, step, title, url, None)
                } else {
                    let (name, slug, files, topic) = projects[block % 4];
                    match roll {
                        12..=44 => {
                            let file = files[rng.next(files.len() as u64) as usize];
                            let mut event = focus(
                                at,
                                "Code",
                                &format!("{} — {slug}", file.rsplit('/').next().unwrap()),
                            );
                            event.ended_at = Some(at + step);
                            event.duration_seconds = step;
                            event
                        }
                        45..=59 => save(at, slug, files[rng.next(files.len() as u64) as usize]),
                        60..=69 => {
                            let mut event = focus(at, "Terminal", &format!("{slug} — cargo test"));
                            event.ended_at = Some(at + step);
                            event.duration_seconds = step;
                            event
                        }
                        70..=79 => page(
                            at,
                            step,
                            &format!("{topic} - Google Search"),
                            &format!(
                                "https://www.google.com/search?q={}",
                                topic.replace(' ', "+")
                            ),
                            Some(topic),
                        ),
                        80..=89 => page(
                            at,
                            step,
                            &format!("{name} docs — {topic}"),
                            &format!("https://docs.example.com/{slug}/{}", rng.next(20)),
                            None,
                        ),
                        _ => {
                            let mut event = focus(at, "Slack", &format!("{slug} — Slack"));
                            event.ended_at = Some(at + step);
                            event.duration_seconds = step;
                            event
                        }
                    }
                };
                events.push((event, format!("bench-{}", events.len())));
                at += step;
            }
        }
        // Right now: the user is in the editor on the current block's project.
        let (_, live_slug, live_files, _) = projects[((live_at - first_day) / 5_400) as usize % 4];
        if all_day {
            let mut at = live_at - 11 * 3_600;
            while at < live_at {
                events.push((
                    focus(at, "Slack", &format!("{live_slug} — Slack")),
                    format!("ping-{at}"),
                ));
                at += 20 * MIN;
            }
        }
        let mut live = focus(live_at, "Code", &format!("main — {live_slug}"));
        live.ended_at = Some(NOW);
        live.duration_seconds = 20 * MIN;
        events.push((live.clone(), "live".into()));
        let seeded = events.len();
        db.insert_events(&events).unwrap();

        let started = Instant::now();
        let initial = refresh_sessions(&db, NOW).unwrap();
        println!(
            "seeded {seeded} events; initial refresh {:?} ({} sessions)",
            started.elapsed(),
            initial.sessions
        );
        assert!(initial.full);
        let mut active = Vec::new();
        for minute in 1..=5_i64 {
            let now = NOW + minute * MIN;
            live.ended_at = Some(now);
            live.duration_seconds = now - live_at;
            let mut batch = vec![(live.clone(), "live".to_string())];
            for extra in 0..minute % 3 {
                let at = now - 30 + extra * 10;
                batch.push((
                    save(at, live_slug, live_files[0]),
                    format!("tick-{minute}-{extra}"),
                ));
            }
            db.insert_events(&batch).unwrap();
            let started = Instant::now();
            let tick = refresh_sessions(&db, now).unwrap();
            let elapsed = started.elapsed();
            println!(
                "active tick {minute}: {elapsed:?} (rebuilt from -{}s, {} sessions, +{} ~{} -{})",
                now - tick.rebuilt_from,
                tick.sessions,
                tick.inserted,
                tick.updated,
                tick.deleted
            );
            assert!(!tick.skipped && !tick.full);
            active.push(elapsed);
        }
        let started = Instant::now();
        assert!(refresh_sessions(&db, NOW + 6 * MIN).unwrap().skipped);
        println!("idle tick: {:?}", started.elapsed());
        active.sort();
        println!("active median {:?}, max {:?}", active[2], active[4]);

        // A digest of everything stored, to compare runs for identical output.
        let mut digest = Sha256::new();
        let conn = db.conn();
        let mut statement = conn
            .prepare(
                "SELECT id,COALESCE(project_key,''),started_at,ended_at,active_seconds,
                        event_count,facts_json,input_hash
                 FROM work_sessions ORDER BY id",
            )
            .unwrap();
        let rows = statement
            .query_map([], |row| {
                Ok(format!(
                    "{}|{}|{}|{}|{}|{}|{}|{}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?
                ))
            })
            .unwrap();
        for row in rows {
            digest.update(row.unwrap().as_bytes());
        }
        let mut statement = conn
            .prepare(
                "SELECT session_id,event_id,attribution FROM work_session_events
                 ORDER BY session_id,event_id",
            )
            .unwrap();
        let rows = statement
            .query_map([], |row| {
                Ok(format!(
                    "{}|{}|{}",
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?
                ))
            })
            .unwrap();
        for row in rows {
            digest.update(row.unwrap().as_bytes());
        }
        println!("sessions digest {:x}", digest.finalize());
    }
}
