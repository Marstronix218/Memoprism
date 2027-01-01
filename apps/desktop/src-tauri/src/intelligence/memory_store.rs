//! Persistent project memory: what is known about each project, where it
//! came from and how it changes.
//!
//! Items come from validated session summaries (`inferred`), agent reports
//! (`agent_reported`) and the user (`user_confirmed`). Each kind has its own
//! lifecycle (see the plan): decisions are superseded by later ones on the
//! same subject, objectives become historical, blockers and open questions
//! are resolved by completions and go stale (never "abandoned") when nothing
//! supports them for [`STALE_AFTER_SECONDS`]. A weaker source never
//! overwrites what the user confirmed; it is stored beside it with
//! `conflicts_with` instead. Disputed and forgotten items leave tombstones so
//! inference never re-creates them.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    private_addresses,
    sessions::StoredSession,
    summary::{
        display_headline, has_failure_marker, significant_tokens, subject_tokens, Certainty,
        ClaimKind, KnownLine, SessionFacts, ValidatedClaim, ValidatedSummary, PROMPT_KNOWN,
    },
};
use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    progress::review,
    project_registry::about_suggestions,
    projects::project_key,
    redaction::external_text,
    work_threads::normalized_words,
};

/// Open items nothing has supported for this long become `stale`.
pub(crate) const STALE_AFTER_SECONDS: i64 = 21 * 86_400;
/// Two items of one kind this similar (Jaccard of subject words) are one item.
const DUPLICATE_SIMILARITY: f64 = 0.6;
/// A decision this similar to a current one is about the same subject.
const SAME_SUBJECT_SIMILARITY: f64 = 0.35;
/// A completion this similar to an open item resolves it.
const RESOLVES_SIMILARITY: f64 = 0.3;
pub(crate) const REPORT_SUMMARY_MAX_CHARS: usize = 500;
pub(crate) const REPORT_MAX_ITEMS: usize = 10;
pub(crate) const REPORT_ITEM_MAX_CHARS: usize = 200;
pub(crate) const REPORT_ABOUT_MAX_CHARS: usize = 2000;
pub(crate) const USER_ITEM_MAX_CHARS: usize = 300;
const REQUEST_ID_MAX_CHARS: usize = 120;
/// Reports one agent may store about one project in 24 hours.
pub(crate) const MAX_REPORTS_PER_AGENT_PER_DAY: i64 = 50;
const DAILY_REPORT_LIMIT: &str = "daily_report_limit";
/// Active `agent_reported` items one project may hold.
pub(crate) const MAX_ACTIVE_AGENT_ITEMS: i64 = 200;
/// Items one agent may create in one project in 24 hours, whatever became
/// of them (superseded and resolved ones count), so churn stays bounded.
pub(crate) const MAX_AGENT_ITEMS_PER_DAY: i64 = 200;
/// The one error an agent gets for a report Memoprism will not store, whether the
/// project is unknown or the report is malformed.
const INVALID_REPORT: &str = "Memoprism could not accept this report.";
/// `intelligence_state` key of the secret tombstone words are hashed with.
const TOMBSTONE_SECRET_KEY: &str = "tombstone_secret";
/// Marks a tombstone key made of hashed words.
const HASHED_KEY_PREFIX: &str = "h:";
const LABEL_MAX_CHARS: usize = 120;
/// Evidence links read per item, newest first.
const MAX_EVIDENCE_PER_ITEM: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MemoryKind {
    Objective,
    Decision,
    Blocker,
    OpenQuestion,
    Completed,
    Finding,
    Constraint,
    Preference,
    Fact,
}

impl MemoryKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Objective => "objective",
            Self::Decision => "decision",
            Self::Blocker => "blocker",
            Self::OpenQuestion => "open_question",
            Self::Completed => "completed",
            Self::Finding => "finding",
            Self::Constraint => "constraint",
            Self::Preference => "preference",
            Self::Fact => "fact",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "objective" => Self::Objective,
            "decision" => Self::Decision,
            "blocker" => Self::Blocker,
            "open_question" => Self::OpenQuestion,
            "completed" => Self::Completed,
            "finding" => Self::Finding,
            "constraint" => Self::Constraint,
            "preference" => Self::Preference,
            "fact" => Self::Fact,
            _ => return None,
        })
    }

    /// The status a new (or reopened) item of this kind starts in.
    pub(crate) fn default_status(self) -> &'static str {
        match self {
            Self::Objective | Self::Decision | Self::Constraint | Self::Preference => "current",
            Self::Blocker | Self::OpenQuestion => "open",
            Self::Completed | Self::Finding | Self::Fact => "recorded",
        }
    }

    fn is_open_kind(self) -> bool {
        matches!(self, Self::Blocker | Self::OpenQuestion)
    }

    fn order(self) -> u8 {
        match self {
            Self::Objective => 0,
            Self::Blocker => 1,
            Self::OpenQuestion => 2,
            Self::Decision => 3,
            Self::Constraint => 4,
            Self::Completed => 5,
            Self::Finding => 6,
            Self::Preference => 7,
            Self::Fact => 8,
        }
    }
}

impl From<ClaimKind> for MemoryKind {
    fn from(kind: ClaimKind) -> Self {
        match kind {
            ClaimKind::Finding => Self::Finding,
            ClaimKind::Decision => Self::Decision,
            ClaimKind::Completed => Self::Completed,
            ClaimKind::Blocker => Self::Blocker,
            ClaimKind::OpenQuestion => Self::OpenQuestion,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Provenance {
    Observed,
    Inferred,
    UserConfirmed,
    AgentReported,
}

impl Provenance {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Observed => "observed",
            Self::Inferred => "inferred",
            Self::UserConfirmed => "user_confirmed",
            Self::AgentReported => "agent_reported",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "observed" => Self::Observed,
            "user_confirmed" => Self::UserConfirmed,
            "agent_reported" => Self::AgentReported,
            _ => Self::Inferred,
        }
    }

    /// Which source may replace which: inferred < observed < agent < user.
    pub(crate) fn rank(self) -> u8 {
        match self {
            Self::Inferred => 1,
            Self::Observed => 2,
            Self::AgentReported => 3,
            Self::UserConfirmed => 4,
        }
    }
}

/// A link from an item to what supports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EvidenceRef {
    /// `event`, `segment`, `session`, `agent_report` or `correction`.
    pub ref_kind: String,
    pub ref_id: String,
    pub model_derived: bool,
    /// A short display label (app and title, report source), when cheap and allowed.
    pub label: Option<String>,
    /// When the activity behind it happened, so the app can open it in
    /// Activity. Only for events and screen segments the current rules allow.
    pub at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MemoryItem {
    pub id: String,
    pub project_key: String,
    pub kind: MemoryKind,
    pub text: String,
    pub provenance: Provenance,
    /// objective: current|historical; decision, constraint, preference:
    /// current|superseded|disputed; blocker, open_question:
    /// open|resolved|stale|disputed; completed, finding, fact: recorded|disputed.
    pub status: String,
    pub certainty: Certainty,
    pub reasoning: Option<String>,
    pub source_agent: Option<String>,
    pub source_agent_name: Option<String>,
    pub superseded_by: Option<String>,
    pub resolved_by: Option<String>,
    pub conflicts_with: Option<String>,
    pub created_at: i64,
    pub last_supported_at: i64,
    pub updated_at: i64,
    pub user_edited: bool,
    /// Why the user decided it, and what they ruled out: only their words.
    pub reason: Option<String>,
    pub ruled_out: Option<String>,
    /// When the user changed their mind about it. Kept as history in the app;
    /// agents never get it.
    pub changed_at: Option<i64>,
    pub evidence: Vec<EvidenceRef>,
    /// An agent report that still stands supports it, whoever wrote it first.
    #[serde(skip)]
    pub agent_backed: bool,
    #[serde(skip)]
    dedupe_key: String,
}

impl MemoryItem {
    /// An objective, blocker or question that only activity or the model
    /// suggested. Activity shows what happened, not what someone wants or
    /// owes, so no view, count, draft, prompt or agent gets one as a fact. It
    /// stays stored: the user can still delete it, and it can still hold back
    /// a completion.
    pub(crate) fn is_retired_guess(&self) -> bool {
        match self.kind {
            MemoryKind::Objective => self.provenance != Provenance::UserConfirmed,
            MemoryKind::Blocker | MemoryKind::OpenQuestion => {
                !matches!(
                    self.provenance,
                    Provenance::UserConfirmed | Provenance::AgentReported
                ) && !self.agent_backed
            }
            _ => false,
        }
    }

    /// Whether a view may state it. A completion only the model read out of
    /// activity is no more an outcome than a guessed blocker is a blocker.
    pub(crate) fn may_be_stated(&self) -> bool {
        !self.is_retired_guess()
            && (self.kind != MemoryKind::Completed
                || self.provenance != Provenance::Inferred
                || self.agent_backed)
    }

    /// An objective, blocker or question nobody has put in their own words
    /// yet: whoever does so first takes it over.
    fn is_unclaimed(&self) -> bool {
        (self.kind == MemoryKind::Objective || self.kind.is_open_kind())
            && matches!(self.provenance, Provenance::Observed | Provenance::Inferred)
    }

    fn tokens(&self) -> Vec<String> {
        self.dedupe_key.split(' ').map(str::to_string).collect()
    }
}

/// What one write changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MemoryChanges {
    pub created: usize,
    pub merged: usize,
    /// Tombstoned, or touching an item the source may not change.
    pub skipped: usize,
    pub resolved: usize,
    pub superseded: usize,
    pub reopened: usize,
    /// Agent entries not stored because an item limit was reached
    /// ([`MAX_ACTIVE_AGENT_ITEMS`], [`MAX_AGENT_ITEMS_PER_DAY`]).
    pub limited: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentIdentity {
    pub client_id: String,
    pub client_name: String,
}

/// What an agent reports about a project (MCP `report_project_update`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AgentReport {
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub completed: Vec<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default, alias = "openItems")]
    pub open_items: Vec<String>,
    #[serde(default)]
    pub resolved: Vec<String>,
    #[serde(default)]
    pub constraints: Vec<String>,
}

impl AgentReport {
    pub(crate) fn is_empty(&self) -> bool {
        self.summary
            .iter()
            .chain(
                [
                    &self.completed,
                    &self.decisions,
                    &self.open_items,
                    &self.resolved,
                    &self.constraints,
                ]
                .into_iter()
                .flatten(),
            )
            .all(|text| text.trim().is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReportOutcome {
    pub report_id: String,
    pub project_key: String,
    /// The request id was seen before; nothing was written again.
    pub duplicate: bool,
    /// Entries dropped for naming an excluded app or site or being all secret.
    pub rejected: usize,
    pub changes: MemoryChanges,
    /// Why nothing was stored although the report was valid: a limit
    /// (`daily_report_limit`, `project_item_limit`, `daily_item_limit`).
    pub refused: Option<&'static str>,
    /// The limit that kept `changes.limited` entries from being stored
    /// (`project_item_limit` or `daily_item_limit`), when any were.
    pub truncated_by: Option<&'static str>,
    /// Whether the suggested `about` waits for the user's review; `None` when
    /// the update had none.
    pub about_waiting: Option<bool>,
}

#[allow(dead_code)] // Constructed by the Tauri command in a later wave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UserAction {
    Confirm,
    Edit(String),
    Dispute,
    Forget,
    Resolve,
    Reopen,
}

// ------------------------------------------------------------------ writing

/// Something a source states about a project, before dedupe and lifecycle.
struct Candidate<'a> {
    /// Every key the project's items may be stored under (current name
    /// first, then earlier names); new items use the first.
    keys: &'a [String],
    kind: MemoryKind,
    text: &'a str,
    provenance: Provenance,
    certainty: Certainty,
    reasoning: Option<&'a str>,
    agent: Option<&'a AgentIdentity>,
    /// When the evidence behind it happened (not when it was processed).
    support_at: i64,
    evidence: Vec<(&'static str, String, bool)>,
    /// Item ids the source names explicitly.
    relates_to: &'a [String],
    /// Whether a new item may be created (false once an agent's item limit
    /// is reached; the candidate may still support its own existing items).
    may_create: bool,
}

/// Subject words of `text`, sorted; the dedupe key joins them.
fn key_tokens(text: &str) -> Vec<String> {
    let mut tokens = subject_tokens(text);
    if tokens.is_empty() {
        tokens = significant_tokens(text);
    }
    if tokens.is_empty() {
        tokens = normalized_words(text)
            .split(' ')
            .filter(|word| !word.is_empty())
            .map(str::to_string)
            .collect();
    }
    tokens.sort();
    tokens.dedup();
    tokens
}

pub(crate) fn dedupe_key(text: &str) -> String {
    key_tokens(text).join(" ")
}

pub(super) fn jaccard(left: &[String], right: &[String]) -> f64 {
    let left = left.iter().collect::<HashSet<_>>();
    let right = right.iter().collect::<HashSet<_>>();
    let union = left.union(&right).count();
    if union == 0 {
        return 0.0;
    }
    left.intersection(&right).count() as f64 / union as f64
}

/// Whether two items of `kind` say the same thing. Decisions that each name
/// something the other does not ("SQLite" vs "Postgres") are a change of
/// mind, not a duplicate.
fn duplicates(kind: MemoryKind, left: &[String], right: &[String]) -> bool {
    if jaccard(left, right) < DUPLICATE_SIMILARITY {
        return false;
    }
    if kind == MemoryKind::Decision {
        let left_only = left.iter().any(|word| !right.contains(word));
        let right_only = right.iter().any(|word| !left.contains(word));
        return !(left_only && right_only);
    }
    true
}

const ITEM_COLUMNS: &str = "id,project_key,kind,text,dedupe_key,provenance,status,certainty,
    reasoning,source_agent,source_agent_name,superseded_by,resolved_by,conflicts_with,
    created_at,last_supported_at,updated_at,user_edited,
    (SELECT d.reason FROM project_decision_details d WHERE d.item_id=project_memory_items.id),
    (SELECT d.ruled_out FROM project_decision_details d WHERE d.item_id=project_memory_items.id),
    (SELECT d.changed_at FROM project_decision_details d WHERE d.item_id=project_memory_items.id),
    EXISTS(SELECT 1 FROM project_memory_evidence e JOIN agent_project_reports r ON r.id=e.ref_id
        WHERE e.item_id=project_memory_items.id AND e.ref_kind='agent_report' AND r.status='active')";
/// The last of [`ITEM_COLUMNS`] as a condition.
const AGENT_BACKED: &str = "EXISTS(SELECT 1 FROM project_memory_evidence e
    JOIN agent_project_reports r ON r.id=e.ref_id
    WHERE e.item_id=project_memory_items.id AND e.ref_kind='agent_report' AND r.status='active')";

fn map_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryItem> {
    let kind: String = row.get(2)?;
    let provenance: String = row.get(5)?;
    let certainty: String = row.get(7)?;
    Ok(MemoryItem {
        id: row.get(0)?,
        project_key: row.get(1)?,
        kind: MemoryKind::parse(&kind).unwrap_or(MemoryKind::Fact),
        text: row.get(3)?,
        dedupe_key: row.get(4)?,
        provenance: Provenance::parse(&provenance),
        status: row.get(6)?,
        certainty: Certainty::parse(&certainty),
        reasoning: row.get(8)?,
        source_agent: row.get(9)?,
        source_agent_name: row
            .get::<_, Option<String>>(10)?
            .map(|name| agent_display_name(&name)),
        superseded_by: row.get(11)?,
        resolved_by: row.get(12)?,
        conflicts_with: row.get(13)?,
        created_at: row.get(14)?,
        last_supported_at: row.get(15)?,
        updated_at: row.get(16)?,
        user_edited: row.get::<_, i64>(17)? != 0,
        reason: row.get(18)?,
        ruled_out: row.get(19)?,
        changed_at: row.get(20)?,
        agent_backed: row.get(21)?,
        evidence: Vec::new(),
    })
}

fn load(conn: &Connection, id: &str) -> AppResult<Option<MemoryItem>> {
    Ok(conn
        .query_row(
            &format!("SELECT {ITEM_COLUMNS} FROM project_memory_items WHERE id=?1"),
            [id],
            map_item,
        )
        .optional()?)
}

fn query_items(
    conn: &Connection,
    sql: &str,
    values: impl rusqlite::Params,
) -> AppResult<Vec<MemoryItem>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map(values, map_item)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Items of `kind` stored under any of the project's `keys`.
fn items_of_kind(
    conn: &Connection,
    keys: &[String],
    kind: MemoryKind,
) -> AppResult<Vec<MemoryItem>> {
    query_items(
        conn,
        &format!(
            "SELECT {ITEM_COLUMNS} FROM project_memory_items
             WHERE project_key IN (SELECT value FROM json_each(?1)) AND kind=?2
             ORDER BY created_at, id"
        ),
        params![serde_json::to_string(keys)?, kind.as_str()],
    )
}

/// The local secret tombstone words are hashed with, created on first use.
pub(crate) fn tombstone_secret(conn: &Connection) -> AppResult<String> {
    let read = |conn: &Connection| -> AppResult<Option<String>> {
        Ok(conn
            .query_row(
                "SELECT value FROM intelligence_state WHERE key=?1",
                [TOMBSTONE_SECRET_KEY],
                |row| row.get(0),
            )
            .optional()?)
    };
    if let Some(secret) = read(conn)? {
        return Ok(secret);
    }
    let secret = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    conn.execute(
        "INSERT OR IGNORE INTO intelligence_state(key,value) VALUES(?1,?2)",
        params![TOMBSTONE_SECRET_KEY, secret],
    )?;
    Ok(read(conn)?.unwrap_or(secret))
}

/// Keyed hashes of `tokens`, sorted: a tombstone keeps no forgotten words,
/// yet the same words (and fuzzy overlaps of them) still match.
pub(super) fn hashed_tokens(secret: &str, tokens: &[String]) -> Vec<String> {
    let mut hashed = tokens
        .iter()
        .map(|token| {
            let mut digest = Sha256::new();
            digest.update(b"memoprism-tombstone\0");
            digest.update(secret.as_bytes());
            digest.update([0]);
            digest.update(token.as_bytes());
            format!("{:x}", digest.finalize())[..16].to_string()
        })
        .collect::<Vec<_>>();
    hashed.sort();
    hashed.dedup();
    hashed
}

/// The stored form of a dedupe key: `h:` and its hashed words.
pub(crate) fn hashed_key(secret: &str, key: &str) -> String {
    let tokens = key
        .split(' ')
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    format!(
        "{HASHED_KEY_PREFIX}{}",
        hashed_tokens(secret, &tokens).join(" ")
    )
}

/// Rewrites tombstones stored with plaintext words (before hashing) in the
/// hashed form. Cheap once done: the scan then finds nothing.
fn hash_legacy_tombstones(conn: &Connection, secret: &str) -> AppResult<()> {
    let legacy = {
        let mut statement = conn.prepare(
            "SELECT project_key,kind,dedupe_key,created_at FROM project_memory_tombstones
             WHERE substr(dedupe_key,1,2)<>?1",
        )?;
        let rows = statement.query_map([HASHED_KEY_PREFIX], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (project, kind, key, created_at) in legacy {
        conn.execute(
            "INSERT OR IGNORE INTO project_memory_tombstones(project_key,kind,dedupe_key,created_at)
             VALUES(?1,?2,?3,?4)",
            params![project, kind, hashed_key(secret, &key), created_at],
        )?;
        conn.execute(
            "DELETE FROM project_memory_tombstones WHERE project_key=?1 AND kind=?2 AND dedupe_key=?3",
            params![project, kind, key],
        )?;
    }
    Ok(())
}

fn tombstoned(
    conn: &Connection,
    keys: &[String],
    kind: MemoryKind,
    tokens: &[String],
) -> AppResult<bool> {
    let secret = tombstone_secret(conn)?;
    hash_legacy_tombstones(conn, &secret)?;
    let tokens = hashed_tokens(&secret, tokens);
    let mut statement = conn.prepare(
        "SELECT dedupe_key FROM project_memory_tombstones
         WHERE project_key IN (SELECT value FROM json_each(?1)) AND kind=?2",
    )?;
    let keys = statement
        .query_map(
            params![serde_json::to_string(keys)?, kind.as_str()],
            |row| row.get::<_, String>(0),
        )?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(keys.iter().any(|key| {
        let stored = key
            .trim_start_matches(HASHED_KEY_PREFIX)
            .split(' ')
            .filter(|token| !token.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        stored == tokens || duplicates(kind, &stored, &tokens)
    }))
}

fn tombstone(conn: &Connection, item: &MemoryItem, now: i64) -> AppResult<()> {
    let secret = tombstone_secret(conn)?;
    conn.execute(
        "INSERT OR IGNORE INTO project_memory_tombstones(project_key,kind,dedupe_key,created_at)
         VALUES(?1,?2,?3,?4)",
        params![
            item.project_key,
            item.kind.as_str(),
            hashed_key(&secret, &item.dedupe_key),
            now
        ],
    )?;
    Ok(())
}

fn untombstone(conn: &Connection, project: &str, kind: MemoryKind, key: &str) -> AppResult<()> {
    let secret = tombstone_secret(conn)?;
    conn.execute(
        "DELETE FROM project_memory_tombstones
         WHERE project_key=?1 AND kind=?2 AND dedupe_key IN (?3,?4)",
        params![project, kind.as_str(), hashed_key(&secret, key), key],
    )?;
    Ok(())
}

fn add_evidence(
    conn: &Connection,
    item_id: &str,
    evidence: &[(&'static str, String, bool)],
) -> AppResult<()> {
    let mut insert = conn.prepare(
        "INSERT OR IGNORE INTO project_memory_evidence(item_id,ref_kind,ref_id,model_derived)
         VALUES(?1,?2,?3,?4)",
    )?;
    for (kind, id, model_derived) in evidence {
        insert.execute(params![item_id, kind, id, model_derived])?;
    }
    Ok(())
}

fn set_status(conn: &Connection, id: &str, status: &str, now: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE project_memory_items SET status=?2,updated_at=?3 WHERE id=?1",
        params![id, status, now],
    )?;
    Ok(())
}

fn set_conflict(conn: &Connection, id: &str, with: &str, now: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE project_memory_items SET conflicts_with=?2,updated_at=?3 WHERE id=?1",
        params![id, with, now],
    )?;
    Ok(())
}

/// Whether `item` was reported by `agent` itself.
fn owned_by(item: &MemoryItem, agent: Option<&AgentIdentity>) -> bool {
    item.provenance == Provenance::AgentReported
        && agent.is_some_and(|agent| item.source_agent.as_deref() == Some(&agent.client_id))
}

/// Whether `actor` may resolve or supersede `target`. An agent's item may
/// only change that agent's own items: replacing or resolving what was
/// observed, inferred or reported by another agent needs the user, so the
/// change is recorded as a conflict instead (as for what the user confirmed).
fn may_change(actor: &MemoryItem, target: &MemoryItem) -> bool {
    actor.provenance != Provenance::AgentReported
        || (target.provenance == Provenance::AgentReported
            && target.source_agent.is_some()
            && target.source_agent == actor.source_agent)
}

/// Whether the completion `done` may close `open`. What the model read out of
/// activity closes nothing an agent or the user opened.
fn may_resolve(done: &MemoryItem, open: &MemoryItem) -> bool {
    let guessed = matches!(done.provenance, Provenance::Observed | Provenance::Inferred);
    (done.provenance == Provenance::UserConfirmed || open.provenance != Provenance::UserConfirmed)
        && may_change(done, open)
        && !(guessed && (open.provenance == Provenance::AgentReported || open.agent_backed))
}

/// The user or an agent says what was only guessed: the row becomes their
/// statement, made now. The activity behind the guess no longer supports it,
/// so deleting that activity does not delete what they said.
fn take_over(
    conn: &Connection,
    item: &MemoryItem,
    candidate: &Candidate,
    key: &str,
    now: i64,
) -> AppResult<()> {
    drop_guess(conn, &item.id)?;
    add_evidence(conn, &item.id, &candidate.evidence)?;
    conn.execute(
        "UPDATE project_memory_items SET text=?2,dedupe_key=?3,provenance=?4,status=?5,
           certainty=?6,source_agent=?7,source_agent_name=?8,superseded_by=NULL,resolved_by=NULL,
           conflicts_with=NULL,created_at=?9,last_supported_at=?10,updated_at=?9 WHERE id=?1",
        params![
            item.id,
            candidate.text,
            key,
            candidate.provenance.as_str(),
            candidate.kind.default_status(),
            candidate.certainty.as_str(),
            candidate.agent.map(|agent| &agent.client_id),
            candidate.agent.map(|agent| &agent.client_name),
            now,
            candidate.support_at,
        ],
    )?;
    review::forget_wording(conn, &item.id)
}

/// Removes why a guess was made, and the activity it was made from.
fn drop_guess(conn: &Connection, id: &str) -> AppResult<()> {
    conn.execute(
        "DELETE FROM project_memory_evidence WHERE item_id=?1 AND ref_kind<>'agent_report'",
        [id],
    )?;
    conn.execute(
        "UPDATE project_memory_items SET reasoning=NULL WHERE id=?1",
        [id],
    )?;
    Ok(())
}

/// Stores `candidate`: merged into a duplicate (exact or fuzzy key, same
/// project and kind) or inserted. Returns the item to run the lifecycle
/// rules for, or `None` when nothing (more) may change.
fn record(
    conn: &Connection,
    candidate: &Candidate,
    now: i64,
    changes: &mut MemoryChanges,
) -> AppResult<Option<String>> {
    let tokens = key_tokens(candidate.text);
    let key = tokens.join(" ");
    if key.is_empty() {
        changes.skipped += 1;
        return Ok(None);
    }
    let user = candidate.provenance == Provenance::UserConfirmed;
    let Some(project_key) = candidate.keys.first() else {
        changes.skipped += 1;
        return Ok(None);
    };
    if !user && tombstoned(conn, candidate.keys, candidate.kind, &tokens)? {
        changes.skipped += 1;
        return Ok(None);
    }
    let existing = items_of_kind(conn, candidate.keys, candidate.kind)?;
    // What someone said comes before a guess that reads the same.
    let found = existing
        .iter()
        .filter(|item| item.dedupe_key == key)
        .min_by_key(|item| item.is_unclaimed())
        .or_else(|| {
            existing
                .iter()
                .filter(|item| duplicates(candidate.kind, &item.tokens(), &tokens))
                .max_by(|left, right| {
                    right.is_unclaimed().cmp(&left.is_unclaimed()).then(
                        jaccard(&left.tokens(), &tokens)
                            .total_cmp(&jaccard(&right.tokens(), &tokens)),
                    )
                })
        });
    let Some(item) = found else {
        if !candidate.may_create {
            changes.limited += 1;
            return Ok(None);
        }
        let id = format!("mem-{}", Uuid::new_v4());
        let (agent_id, agent_name) = candidate
            .agent
            .map(|agent| {
                (
                    Some(agent.client_id.as_str()),
                    Some(agent.client_name.as_str()),
                )
            })
            .unwrap_or((None, None));
        conn.execute(
            "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
               status,certainty,reasoning,source_agent,source_agent_name,created_at,
               last_supported_at,updated_at,user_edited)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?12,0)",
            params![
                id,
                project_key,
                candidate.kind.as_str(),
                candidate.text,
                key,
                candidate.provenance.as_str(),
                candidate.kind.default_status(),
                candidate.certainty.as_str(),
                candidate.reasoning,
                agent_id,
                agent_name,
                now,
                candidate.support_at,
            ],
        )?;
        add_evidence(conn, &id, &candidate.evidence)?;
        changes.created += 1;
        return Ok(Some(id));
    };
    if item.status == "disputed" && !user {
        changes.skipped += 1;
        return Ok(None);
    }
    if item.provenance == Provenance::UserConfirmed && !user {
        // Inference may add support to what the user confirmed; agents leave it alone.
        if candidate.provenance == Provenance::AgentReported {
            changes.skipped += 1;
        } else {
            add_evidence(conn, &item.id, &candidate.evidence)?;
            conn.execute(
                "UPDATE project_memory_items SET last_supported_at=MAX(last_supported_at,?2)
                 WHERE id=?1",
                params![item.id, candidate.support_at],
            )?;
            changes.merged += 1;
        }
        return Ok(None);
    }
    if item.is_unclaimed() && (user || candidate.provenance == Provenance::AgentReported) {
        // It counts as new, so it needs the room of a new item.
        if !candidate.may_create {
            changes.limited += 1;
            return Ok(None);
        }
        if user {
            untombstone(conn, &item.project_key, candidate.kind, &item.dedupe_key)?;
        }
        take_over(conn, item, candidate, &key, now)?;
        changes.created += 1;
        return Ok(Some(item.id.clone()));
    }
    add_evidence(conn, &item.id, &candidate.evidence)?;
    changes.merged += 1;
    if user {
        // The user's words and judgment replace whatever was there.
        conn.execute(
            "UPDATE project_memory_items SET text=?2,dedupe_key=?3,provenance='user_confirmed',
               certainty='high',status=?4,resolved_by=NULL,superseded_by=NULL,
               source_agent=NULL,source_agent_name=NULL,
               last_supported_at=MAX(last_supported_at,?5),updated_at=?6
             WHERE id=?1",
            params![
                item.id,
                candidate.text,
                key,
                candidate.kind.default_status(),
                candidate.support_at,
                now
            ],
        )?;
        untombstone(conn, &item.project_key, candidate.kind, &item.dedupe_key)?;
        keep_current(conn, &item.id)?;
        return Ok(Some(item.id.clone()));
    }
    if candidate.provenance == Provenance::AgentReported && !owned_by(item, candidate.agent) {
        // An agent's report supports what was observed, inferred or reported
        // by another agent as evidence only: it never relabels the item, takes
        // it over, renews it or brings it back. The item keeps the
        // provenance, source and lifetime of its own evidence. What the
        // agent reports finished still closes what it opened itself.
        if item.kind == MemoryKind::Completed && item.status == "recorded" {
            let reported = MemoryItem {
                provenance: Provenance::AgentReported,
                source_agent: candidate.agent.map(|agent| agent.client_id.clone()),
                last_supported_at: candidate.support_at,
                ..item.clone()
            };
            resolve_own(conn, &reported, candidate.keys, now, changes)?;
        }
        return Ok(None);
    }
    let certainty = item.certainty.max(candidate.certainty);
    conn.execute(
        "UPDATE project_memory_items SET certainty=?2,
           last_supported_at=MAX(last_supported_at,?3),updated_at=?4 WHERE id=?1",
        params![item.id, certainty.as_str(), candidate.support_at, now],
    )?;
    // Only observation upgrades an inferred item; agents never get here
    // with a weaker item (see above).
    if candidate.provenance.rank() > item.provenance.rank()
        && candidate.provenance != Provenance::AgentReported
    {
        conn.execute(
            "UPDATE project_memory_items SET provenance=?2 WHERE id=?1",
            params![item.id, candidate.provenance.as_str()],
        )?;
    }
    revive(conn, item, candidate, now, changes)?;
    Ok(Some(item.id.clone()))
}

/// New support for an item that was replaced, resolved or stale brings it
/// back when the support is newer than what replaced it: a resolved blocker
/// reopens on any newer evidence (unless the user stated the resolution); a
/// superseded decision or historical objective only for an equal or
/// stronger source.
fn revive(
    conn: &Connection,
    item: &MemoryItem,
    candidate: &Candidate,
    now: i64,
    changes: &mut MemoryChanges,
) -> AppResult<()> {
    // What the user changed their mind about comes back only on their word.
    if item.changed_at.is_some() {
        return Ok(());
    }
    let newer_than = |other: Option<&String>, any_source: bool| -> AppResult<bool> {
        let Some(other) = other else {
            return Ok(true);
        };
        Ok(match load(conn, other)? {
            Some(other) => {
                let user = other.provenance == Provenance::UserConfirmed;
                candidate.support_at > other.last_supported_at
                    && if any_source {
                        !user || candidate.provenance == Provenance::UserConfirmed
                    } else {
                        candidate.provenance.rank() >= other.provenance.rank()
                    }
            }
            None => true,
        })
    };
    match item.status.as_str() {
        "stale" => set_status(conn, &item.id, "open", now)?,
        "resolved" if item.kind.is_open_kind() && newer_than(item.resolved_by.as_ref(), true)? => {
            conn.execute(
                "UPDATE project_memory_items SET status='open',resolved_by=NULL,updated_at=?2
                 WHERE id=?1",
                params![item.id, now],
            )?;
            changes.reopened += 1;
        }
        "superseded" | "historical" if newer_than(item.superseded_by.as_ref(), false)? => {
            conn.execute(
                "UPDATE project_memory_items SET status='current',superseded_by=NULL,updated_at=?2
                 WHERE id=?1",
                params![item.id, now],
            )?;
        }
        _ => {}
    }
    Ok(())
}

/// Lifecycle rules for an item just recorded: decisions supersede earlier
/// ones on the same subject, objectives replace earlier objectives,
/// completions resolve matching open items.
fn apply_lifecycle(
    conn: &Connection,
    id: &str,
    keys: &[String],
    relates_to: &[String],
    now: i64,
    changes: &mut MemoryChanges,
) -> AppResult<()> {
    let Some(item) = load(conn, id)? else {
        return Ok(());
    };
    match item.kind {
        MemoryKind::Decision if item.status == "current" => replace_older(
            conn,
            &item,
            keys,
            relates_to,
            Some(SAME_SUBJECT_SIMILARITY),
            "superseded",
            now,
            changes,
        ),
        MemoryKind::Objective if item.status == "current" => replace_older(
            conn,
            &item,
            keys,
            relates_to,
            None,
            "historical",
            now,
            changes,
        ),
        MemoryKind::Completed if item.status == "recorded" => {
            resolve_matching(conn, &item, keys, relates_to, now, changes)
        }
        MemoryKind::Blocker | MemoryKind::OpenQuestion
            if matches!(item.status.as_str(), "open" | "stale") =>
        {
            resolve_by_existing(conn, &item, keys, relates_to, now, changes)
        }
        _ => Ok(()),
    }
}

/// `item` against the other current items of its kind (on the same subject
/// when `similarity` is set): the newer of equal or stronger provenance
/// wins; nothing weaker replaces what the user confirmed (the newcomer is
/// marked as conflicting instead).
#[allow(clippy::too_many_arguments)]
fn replace_older(
    conn: &Connection,
    item: &MemoryItem,
    keys: &[String],
    relates_to: &[String],
    similarity: Option<f64>,
    replaced: &str,
    now: i64,
    changes: &mut MemoryChanges,
) -> AppResult<()> {
    let tokens = item.tokens();
    for other in items_of_kind(conn, keys, item.kind)? {
        if other.id == item.id || other.status != "current" {
            continue;
        }
        if let Some(minimum) = similarity {
            if jaccard(&tokens, &other.tokens()) < minimum && !relates_to.contains(&other.id) {
                continue;
            }
        }
        let (rank, other_rank) = (item.provenance.rank(), other.provenance.rank());
        if (other.provenance == Provenance::UserConfirmed
            && item.provenance != Provenance::UserConfirmed)
            || !may_change(item, &other)
        {
            set_conflict(conn, &item.id, &other.id, now)?;
        } else if !may_change(&other, item) {
            set_conflict(conn, &other.id, &item.id, now)?;
        } else if rank >= other_rank && item.last_supported_at >= other.last_supported_at {
            conn.execute(
                "UPDATE project_memory_items SET status=?2,superseded_by=?3,updated_at=?4 WHERE id=?1",
                params![other.id, replaced, item.id, now],
            )?;
            changes.superseded += 1;
        } else if item.last_supported_at < other.last_supported_at && other_rank >= rank {
            conn.execute(
                "UPDATE project_memory_items SET status=?2,superseded_by=?3,updated_at=?4 WHERE id=?1",
                params![item.id, replaced, other.id, now],
            )?;
            changes.superseded += 1;
            return Ok(());
        } else {
            set_conflict(conn, &item.id, &other.id, now)?;
        }
    }
    Ok(())
}

/// A completion resolves the open (or stale) blockers and questions it
/// matches, unless they were last supported after it. One the user
/// confirmed open is left open by weaker sources and marked as conflicting.
fn resolve_matching(
    conn: &Connection,
    item: &MemoryItem,
    keys: &[String],
    relates_to: &[String],
    now: i64,
    changes: &mut MemoryChanges,
) -> AppResult<()> {
    let tokens = item.tokens();
    let mut targets = items_of_kind(conn, keys, MemoryKind::Blocker)?;
    targets.extend(items_of_kind(conn, keys, MemoryKind::OpenQuestion)?);
    for target in targets {
        if !matches!(target.status.as_str(), "open" | "stale") {
            continue;
        }
        if jaccard(&tokens, &target.tokens()) < RESOLVES_SIMILARITY
            && !relates_to.contains(&target.id)
        {
            continue;
        }
        if item.last_supported_at < target.last_supported_at {
            continue;
        }
        if !may_resolve(item, &target) {
            set_conflict(conn, &item.id, &target.id, now)?;
            continue;
        }
        conn.execute(
            "UPDATE project_memory_items SET status='resolved',resolved_by=?2,updated_at=?3 WHERE id=?1",
            params![target.id, item.id, now],
        )?;
        changes.resolved += 1;
    }
    Ok(())
}

/// Closes the open items the reporting agent opened and `done` answers,
/// without touching what others opened.
fn resolve_own(
    conn: &Connection,
    done: &MemoryItem,
    keys: &[String],
    now: i64,
    changes: &mut MemoryChanges,
) -> AppResult<()> {
    for kind in [MemoryKind::Blocker, MemoryKind::OpenQuestion] {
        for open in items_of_kind(conn, keys, kind)? {
            if matches!(open.status.as_str(), "open" | "stale")
                && may_resolve(done, &open)
                && jaccard(&done.tokens(), &open.tokens()) >= RESOLVES_SIMILARITY
                && done.last_supported_at >= open.last_supported_at
            {
                set_resolution(
                    conn,
                    &open.id,
                    &("resolved".into(), Some(done.id.clone())),
                    now,
                )?;
                changes.resolved += 1;
            }
        }
    }
    Ok(())
}

/// The other direction of [`resolve_matching`]: an open blocker or question
/// recorded after (or in the same summary as) a completion that already
/// answers it is resolved by that completion, when the completion is at
/// least as recent as the item's support. Which arrives first does not
/// matter.
fn resolve_by_existing(
    conn: &Connection,
    item: &MemoryItem,
    keys: &[String],
    relates_to: &[String],
    now: i64,
    changes: &mut MemoryChanges,
) -> AppResult<()> {
    let tokens = item.tokens();
    // An outcome confirmed in a review closed what the user ticked: a client's
    // approval seen later stays open however similar it reads.
    let reviewed = review::confirmed_items(conn)?;
    let resolver = items_of_kind(conn, keys, MemoryKind::Completed)?
        .into_iter()
        .filter(|done| done.status == "recorded")
        .filter(|done| {
            jaccard(&tokens, &done.tokens()) >= RESOLVES_SIMILARITY || relates_to.contains(&done.id)
        })
        .filter(|done| done.last_supported_at >= item.last_supported_at)
        .filter(|done| !reviewed.contains(&done.id) || review::same_words(&done.text, &item.text))
        .max_by_key(|done| (done.last_supported_at, done.id.clone()));
    let Some(done) = resolver else {
        return Ok(());
    };
    if !may_resolve(&done, item) {
        return set_conflict(conn, &done.id, &item.id, now);
    }
    conn.execute(
        "UPDATE project_memory_items SET status='resolved',resolved_by=?2,updated_at=?3 WHERE id=?1",
        params![item.id, done.id, now],
    )?;
    changes.resolved += 1;
    Ok(())
}

fn record_and_apply(
    conn: &Connection,
    candidate: &Candidate,
    now: i64,
    changes: &mut MemoryChanges,
) -> AppResult<Option<String>> {
    let id = record(conn, candidate, now, changes)?;
    if let Some(id) = &id {
        apply_lifecycle(conn, id, candidate.keys, candidate.relates_to, now, changes)?;
    }
    Ok(id)
}

/// When the cited events happened (the newest one), or `fallback` when none
/// is stored.
fn evidence_time(conn: &Connection, event_ids: &[i64], fallback: i64) -> AppResult<i64> {
    if event_ids.is_empty() {
        return Ok(fallback);
    }
    let latest: Option<i64> = conn.query_row(
        "SELECT MAX(occurred_at) FROM activity_events
         WHERE id IN (SELECT value FROM json_each(?1))",
        [serde_json::to_string(event_ids)?],
        |row| row.get(0),
    )?;
    Ok(latest.unwrap_or(fallback))
}

/// Stores a session's validated summary as `inferred` items supported by the
/// session's events (primary), the session itself and its screen segments
/// (model-derived). Each item's support time is when the newest event it
/// cites happened, not when the session ended: a failure seen at 10:05 is
/// not newer than a fix reported at 11:00 because the session ran until
/// noon. `keys` are every key of the session's project (current name
/// first, see [`project_keys`]); without them only the session's own key
/// is searched.
pub(crate) fn apply_session_summary(
    conn: &Connection,
    session: &StoredSession,
    validated: &ValidatedSummary,
    keys: &[String],
    now: i64,
) -> AppResult<MemoryChanges> {
    // Whether something is blocked or still open is not in the activity.
    let claims = validated
        .claims
        .iter()
        .filter(|claim| !matches!(claim.kind, ClaimKind::Blocker | ClaimKind::OpenQuestion));
    apply_claims(conn, session, claims, keys, now)
}

fn apply_claims<'a>(
    conn: &Connection,
    session: &StoredSession,
    claims: impl IntoIterator<Item = &'a ValidatedClaim>,
    keys: &[String],
    now: i64,
) -> AppResult<MemoryChanges> {
    let mut changes = MemoryChanges::default();
    let Some(project) = session.project_key.as_deref() else {
        return Ok(changes);
    };
    let own = [project.to_string()];
    let keys = if keys.is_empty() { &own[..] } else { keys };
    let evidence = |event_ids: &[i64], segment_ids: &[i64]| {
        let mut refs = event_ids
            .iter()
            .map(|id| ("event", id.to_string(), false))
            .collect::<Vec<_>>();
        refs.push(("session", session.id.clone(), false));
        refs.extend(
            segment_ids
                .iter()
                .map(|id| ("segment", id.to_string(), true)),
        );
        refs
    };
    for claim in claims {
        record_and_apply(
            conn,
            &Candidate {
                keys,
                kind: claim.kind.into(),
                text: &claim.text,
                provenance: Provenance::Inferred,
                certainty: claim.certainty,
                reasoning: claim.reasoning.as_deref(),
                agent: None,
                support_at: evidence_time(conn, &claim.event_ids, session.ended_at)?,
                evidence: evidence(&claim.event_ids, &claim.segment_ids),
                relates_to: &claim.relates_to,
                may_create: true,
            },
            now,
            &mut changes,
        )?;
    }
    Ok(changes)
}

/// Open blockers and questions nothing has supported for 21 days become
/// `stale`. What the user confirmed is left as is. Returns how many changed.
pub(crate) fn mark_stale(conn: &Connection, now: i64) -> AppResult<usize> {
    Ok(conn.execute(
        "UPDATE project_memory_items SET status='stale',updated_at=?1
         WHERE kind IN ('blocker','open_question') AND status='open'
           AND provenance<>'user_confirmed' AND last_supported_at < ?2",
        params![now, now - STALE_AFTER_SECONDS],
    )?)
}

/// What the summarizer is told is already known about a project (K lines):
/// current decisions, constraints, and the blockers and questions an agent or
/// the user reported, most recently supported first. Never a guess of its own,
/// nor the objective, which it would only repeat as the reason for the work.
pub(crate) fn known_lines(
    conn: &Connection,
    project: &str,
    rules: &Exclusions,
) -> AppResult<Vec<KnownLine>> {
    let items = query_items(
        conn,
        &format!(
            "SELECT {ITEM_COLUMNS} FROM project_memory_items
             WHERE project_key=?1 AND status IN ('current','open')
               AND (kind IN ('decision','constraint') OR (kind IN ('blocker','open_question')
                 AND (provenance IN ('user_confirmed','agent_reported') OR {AGENT_BACKED})))
             ORDER BY last_supported_at DESC, id LIMIT ?2"
        ),
        params![project, (PROMPT_KNOWN * 2) as i64],
    )?;
    let hidden = hidden_by_rules(conn, &items, rules)?;
    Ok(items
        .into_iter()
        .filter(|item| !text_excluded(rules, item) && !hidden.contains(&item.id))
        .take(PROMPT_KNOWN)
        .map(|item| KnownLine {
            label: match item.kind {
                MemoryKind::Decision => "current decision",
                MemoryKind::Blocker => "open blocker",
                MemoryKind::OpenQuestion => "open question",
                _ => "constraint",
            }
            .to_string(),
            item_id: item.id,
            text: item.text,
        })
        .collect())
}

// ------------------------------------------------------------ agent reports

/// Keys of a project's name and earlier names, current name first.
fn keys_of(project: &crate::projects::Project) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for name in std::iter::once(&project.name).chain(&project.aliases) {
        let key = project_key(name);
        if !key.is_empty() && !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// The effective project whose name or earlier name has key `wanted`.
fn find_project(db: &Database, wanted: &str) -> AppResult<Option<crate::projects::Project>> {
    Ok(crate::projects::resolved(db)?
        .active
        .into_iter()
        .find(|project| keys_of(project).iter().any(|key| key == wanted)))
}

/// Every key items of the project stored under `key` may use: the current
/// name's key first, then earlier names. Just `key` when no effective
/// project has it.
pub(crate) fn project_keys(db: &Database, key: &str) -> AppResult<Vec<String>> {
    Ok(find_project(db, key)?
        .map(|project| keys_of(&project))
        .filter(|keys| !keys.is_empty())
        .unwrap_or_else(|| vec![key.to_string()]))
}

/// Whether `name` (or an earlier name) is an effective project that the
/// agent's project allowlist (`None` = every project) covers. A project
/// outside the allowlist is refused exactly like an unknown one.
pub(crate) fn project_open_to(db: &Database, name: &str, allowlist: Option<&[String]>) -> bool {
    let wanted = project_key(name);
    !wanted.is_empty()
        && find_project(db, &wanted)
            .ok()
            .flatten()
            .is_some_and(|project| {
                !keys_of(&project).is_empty()
                    && crate::projects::allowlist_covers(allowlist, &project)
            })
}

/// The effective project `name` refers to (by name or alias), as its keys
/// (current name first).
fn resolve_project(db: &Database, name: &str) -> AppResult<Vec<String>> {
    let wanted = project_key(name);
    if wanted.is_empty() {
        return Err(AppError::InvalidInput("A project name is required.".into()));
    }
    find_project(db, &wanted)?
        .map(|project| keys_of(&project))
        .filter(|keys| !keys.is_empty())
        .ok_or_else(|| {
            AppError::InvalidInput(format!(
                "Memoprism does not know a project named \"{name}\"."
            ))
        })
}

/// Whether a bracketed phrase reads like a provenance marker Memoprism renders
/// ("confirmed", "inferred", "observed", "reported by …").
fn is_provenance_label(inner: &str) -> bool {
    // Fullwidth letters ("ＣＯＮＦＩＲＭＥＤ") read the same.
    let inner = inner
        .chars()
        .map(|c| match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            '\u{3000}' => ' ',
            _ => c,
        })
        .collect::<String>();
    let inner = inner
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
        .replace(['_', '-'], " ");
    let inner = inner.split_whitespace().collect::<Vec<_>>().join(" ");
    [
        "confirmed",
        "inferred",
        "observed",
        "reported by",
        "user confirmed",
        "agent reported",
        "verified",
    ]
    .iter()
    .any(|label| {
        inner == *label
            || inner
                .strip_prefix(label)
                .is_some_and(|rest| rest.starts_with(' '))
    })
}

/// `text` without anything shaped like a provenance marker in brackets or
/// parentheses ("(confirmed)", "[inferred]", "(Reported by Codex)", also
/// unclosed at the end): an agent's words cannot pass themselves off as
/// confirmed by the user or as coming from someone else.
pub(crate) fn without_provenance_labels(text: &str) -> String {
    const OPENERS: [char; 4] = ['(', '[', '\u{ff08}', '\u{ff3b}'];
    const CLOSERS: [char; 4] = [')', ']', '\u{ff09}', '\u{ff3d}'];
    let chars = text.chars().collect::<Vec<_>>();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        if OPENERS.contains(&chars[index]) {
            let close = chars[index + 1..]
                .iter()
                .position(|c| CLOSERS.contains(c) || OPENERS.contains(c))
                .map(|offset| index + 1 + offset)
                .filter(|end| CLOSERS.contains(&chars[*end]));
            let end = close.unwrap_or(chars.len());
            let inner = chars[index + 1..end].iter().collect::<String>();
            if is_provenance_label(&inner) {
                index = (end + 1).min(chars.len());
                out.push(' ');
                continue;
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    let joined = out.split_whitespace().collect::<Vec<_>>().join(" ");
    // "done (confirmed)." leaves "done ." behind.
    let mut tidy = String::with_capacity(joined.len());
    let mut chars = joined.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ' '
            && chars
                .peek()
                .is_some_and(|next| matches!(next, '.' | ',' | ';' | ':'))
        {
            continue;
        }
        tidy.push(c);
    }
    tidy
}

/// An agent's name as shown in a provenance tag ("[reported by NAME]"):
/// brackets and parentheses removed, so a name cannot close the tag early
/// or add a marker of its own; "an agent" when nothing is left. The ids known
/// apps connect with ("claude-code") become the names people know them by;
/// `REPORTED_CLIENTS` in `AgentsPage.tsx` lists the same ids.
pub(crate) fn agent_display_name(name: &str) -> String {
    let name = without_provenance_labels(name)
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '(' | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '\u{ff08}'
                    | '\u{ff09}'
                    | '\u{ff3b}'
                    | '\u{ff3d}'
            )
        })
        .collect::<String>();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    match name.to_ascii_lowercase().as_str() {
        "claude-code" => "Claude Code".into(),
        "claude-ai" | "claude desktop" => "Claude chat".into(),
        "codex-mcp-client" | "openai codex" => "Codex".into(),
        "cursor" | "cursor-vscode" => "Cursor".into(),
        _ if name.chars().any(char::is_alphanumeric) => name,
        _ => "an agent".into(),
    }
}

/// Sanitized text for an agent or user entry, or `None` when it names an
/// excluded app or site (the user's own entry: an excluded site only, see
/// [`text_excluded`]) or nothing is left after redaction. An agent's entry
/// also loses anything shaped like a provenance marker.
pub(crate) fn sanitized_entry(
    text: &str,
    limit: usize,
    rules: &Exclusions,
    user: bool,
) -> Option<String> {
    let excluded = |text: &str| {
        if user {
            rules.mentions_excluded_site(text)
        } else {
            rules.mentions_excluded(text)
        }
    };
    let text = if user {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        without_provenance_labels(text)
    };
    if text.is_empty() || excluded(&text) {
        return None;
    }
    let clean = external_text(&text, limit);
    let clean = if user {
        clean
    } else {
        without_provenance_labels(&clean)
    };
    let left = clean
        .replace("[redacted]", "")
        .replace("[local-path-redacted]", "");
    (left.chars().any(char::is_alphanumeric) && !excluded(&clean)).then_some(clean)
}

fn check_about(about: Option<&str>) -> AppResult<()> {
    if about.is_some_and(|text| text.trim().chars().count() > REPORT_ABOUT_MAX_CHARS) {
        return Err(AppError::InvalidInput(format!(
            "The suggested description is longer than {REPORT_ABOUT_MAX_CHARS} characters."
        )));
    }
    Ok(())
}

fn check_sizes(report: &AgentReport) -> AppResult<()> {
    if report
        .summary
        .as_deref()
        .is_some_and(|summary| summary.trim().chars().count() > REPORT_SUMMARY_MAX_CHARS)
    {
        return Err(AppError::InvalidInput(format!(
            "The summary is longer than {REPORT_SUMMARY_MAX_CHARS} characters."
        )));
    }
    for (name, list) in [
        ("completed", &report.completed),
        ("decisions", &report.decisions),
        ("open_items", &report.open_items),
        ("resolved", &report.resolved),
        ("constraints", &report.constraints),
    ] {
        if list.len() > REPORT_MAX_ITEMS {
            return Err(AppError::InvalidInput(format!(
                "{name} has more than {REPORT_MAX_ITEMS} entries."
            )));
        }
        if list
            .iter()
            .any(|entry| entry.trim().chars().count() > REPORT_ITEM_MAX_CHARS)
        {
            return Err(AppError::InvalidInput(format!(
                "An entry in {name} is longer than {REPORT_ITEM_MAX_CHARS} characters."
            )));
        }
    }
    Ok(())
}

/// [`apply_agent_update`] without a suggested description.
#[cfg(test)]
pub(crate) fn apply_agent_report(
    db: &Database,
    agent: &AgentIdentity,
    project: &str,
    report: &AgentReport,
    request_id: &str,
    now: i64,
) -> AppResult<ReportOutcome> {
    apply_agent_update(db, agent, project, report, None, request_id, now)
}

/// Stores an agent's report about `project` as `agent_reported` items,
/// idempotently by `request_id`. Completed and resolved entries resolve
/// matching open items, decisions follow the supersede rules, open items
/// become blockers (when they name a failure) or open questions. Items the
/// user confirmed are never changed and nothing is promoted to
/// user-confirmed.
///
/// `about` is text the agent suggests for the project's description. It waits
/// for the user and changes nothing else. An update with only a suggestion
/// leaves no report: its `agent_project_reports` row is an empty `deleted`
/// one, kept so a retry stays a duplicate and it counts against the daily
/// limit.
pub(crate) fn apply_agent_update(
    db: &Database,
    agent: &AgentIdentity,
    project: &str,
    report: &AgentReport,
    about: Option<&str>,
    request_id: &str,
    now: i64,
) -> AppResult<ReportOutcome> {
    let request_id = request_id.trim();
    if request_id.is_empty() || request_id.chars().count() > REQUEST_ID_MAX_CHARS {
        return Err(AppError::InvalidInput(
            "A request id of up to 120 characters is required.".into(),
        ));
    }
    // Validation reads settings and projects (each takes the connection),
    // so it runs first; its outcome is reported only after the duplicate
    // check below, so a retry of a stored report stays a duplicate.
    let validated = check_sizes(report)
        .and_then(|()| check_about(about))
        .and_then(|()| resolve_project(db, project));
    let suggestion_only = about.is_some() && report.is_empty();
    let rules = Exclusions::from_settings(&db.settings()?);
    // The name shown in "[reported by NAME]" cannot carry a marker of its own.
    let agent = &AgentIdentity {
        client_id: agent.client_id.clone(),
        client_name: agent_display_name(&agent.client_name),
    };
    let mut conn = db.conn();
    // IMMEDIATE: the duplicate check, the limits and the insert run under
    // one write lock, so concurrent writers (another connection, such as
    // the stdio MCP server's) cannot both pass the checks.
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let previous = tx
        .query_row(
            "SELECT id,client_id,project_key,about_waiting FROM agent_project_reports
             WHERE request_id=?1",
            [request_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<bool>>(3)?,
                ))
            },
        )
        .optional()?;
    if let Some((report_id, client_id, project_key, waiting)) = previous {
        if client_id != agent.client_id {
            return Err(AppError::InvalidInput(
                "This request id was already used.".into(),
            ));
        }
        // As first answered, whatever became of the suggestion since.
        let about_waiting = about.map(|_| waiting == Some(true));
        return Ok(ReportOutcome {
            report_id,
            project_key,
            duplicate: true,
            rejected: 0,
            changes: MemoryChanges::default(),
            refused: None,
            truncated_by: None,
            about_waiting,
        });
    }
    // Malformed reports and unknown projects fail alike, so an agent
    // cannot tell them apart (only a stored report shows a project exists).
    let keys = validated.map_err(|_| AppError::InvalidInput(INVALID_REPORT.into()))?;
    let project_key = keys[0].clone();
    let room = match report_limit(&tx, &agent.client_id, &keys, now)? {
        // A suggestion creates no items, so only the report limit holds it back.
        Err(limit) if suggestion_only && limit != DAILY_REPORT_LIMIT => (0, limit),
        Err(limit) => {
            return Ok(ReportOutcome {
                report_id: String::new(),
                project_key,
                duplicate: false,
                rejected: 0,
                changes: MemoryChanges::default(),
                refused: Some(limit),
                truncated_by: None,
                about_waiting: about.map(|_| false),
            })
        }
        Ok(room) => room,
    };
    let mut rejected = 0;
    let mut clean_list = |list: &[String]| -> Vec<String> {
        let mut kept: Vec<String> = Vec::new();
        for entry in list.iter().filter(|entry| !entry.trim().is_empty()) {
            match sanitized_entry(entry, REPORT_ITEM_MAX_CHARS, &rules, false) {
                Some(text) if !kept.contains(&text) => kept.push(text),
                Some(_) => {}
                None => rejected += 1,
            }
        }
        kept
    };
    let clean = AgentReport {
        summary: None,
        completed: clean_list(&report.completed),
        decisions: clean_list(&report.decisions),
        open_items: clean_list(&report.open_items),
        resolved: clean_list(&report.resolved),
        constraints: clean_list(&report.constraints),
    };
    let summary = report
        .summary
        .as_deref()
        .filter(|summary| !summary.trim().is_empty())
        .and_then(|summary| {
            let clean = sanitized_entry(summary, REPORT_SUMMARY_MAX_CHARS, &rules, false);
            if clean.is_none() {
                rejected += 1;
            }
            clean
        });
    let clean = AgentReport { summary, ..clean };
    let report_id = format!("report-{}", Uuid::new_v4());
    let about_waiting = about
        .map(|text| about_suggestions::store_in(&tx, agent, &project_key, text, &rules, now))
        .transpose()?;
    tx.execute(
        "INSERT INTO agent_project_reports(id,client_id,client_name,project_key,received_at,
           payload_json,request_id,status,about_waiting)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            report_id,
            agent.client_id,
            agent.client_name,
            project_key,
            now,
            if suggestion_only {
                "{}".into()
            } else {
                serde_json::to_string(&clean)?
            },
            request_id,
            if suggestion_only { "deleted" } else { "active" },
            about_waiting
        ],
    )?;
    let mut changes = MemoryChanges::default();
    let resolved_texts = clean
        .resolved
        .iter()
        .map(|text| format!("Resolved: {text}"))
        .collect::<Vec<_>>();
    let entries = clean
        .decisions
        .iter()
        .map(|text| (MemoryKind::Decision, text))
        .chain(
            clean
                .constraints
                .iter()
                .map(|text| (MemoryKind::Constraint, text)),
        )
        .chain(clean.open_items.iter().map(|text| {
            let kind = if has_failure_marker(text) {
                MemoryKind::Blocker
            } else {
                MemoryKind::OpenQuestion
            };
            (kind, text)
        }))
        .chain(
            clean
                .completed
                .iter()
                .map(|text| (MemoryKind::Completed, text)),
        )
        .chain(
            resolved_texts
                .iter()
                .map(|text| (MemoryKind::Completed, text)),
        );
    // Every entry counts against the item limits as it is stored: once
    // either is reached, the remaining entries may only support existing
    // items and the rest are left out (`changes.limited`).
    let (mut room, truncated_by) = room;
    for (kind, text) in entries {
        let created = changes.created;
        record_and_apply(
            &tx,
            &Candidate {
                keys: &keys,
                kind,
                text,
                provenance: Provenance::AgentReported,
                certainty: Certainty::Medium,
                reasoning: None,
                agent: Some(agent),
                support_at: now,
                evidence: vec![("agent_report", report_id.clone(), false)],
                relates_to: &[],
                may_create: room > 0,
            },
            now,
            &mut changes,
        )?;
        room = room.saturating_sub(changes.created - created);
    }
    tx.commit()?;
    Ok(ReportOutcome {
        report_id,
        project_key,
        duplicate: false,
        rejected,
        changes,
        refused: None,
        truncated_by: (changes.limited > 0).then_some(truncated_by),
        about_waiting,
    })
}

/// The limit a new report from `client_id` about the project with `keys`
/// would exceed (`Err`): [`MAX_REPORTS_PER_AGENT_PER_DAY`] reports (deleted
/// ones count) in the last 24 hours, [`MAX_ACTIVE_AGENT_ITEMS`] active
/// agent-reported items in the project, or [`MAX_AGENT_ITEMS_PER_DAY`]
/// items the agent created there in 24 hours (superseded and resolved ones
/// count). Otherwise (`Ok`) how many items the report may still create, and
/// the limit that number comes from.
fn report_limit(
    conn: &Connection,
    client_id: &str,
    keys: &[String],
    now: i64,
) -> AppResult<Result<(usize, &'static str), &'static str>> {
    let keys = serde_json::to_string(keys)?;
    let recent: i64 = conn.query_row(
        "SELECT COUNT(*) FROM agent_project_reports
         WHERE client_id=?1 AND project_key IN (SELECT value FROM json_each(?2)) AND received_at>?3",
        params![client_id, keys, now - 86_400],
        |row| row.get(0),
    )?;
    if recent >= MAX_REPORTS_PER_AGENT_PER_DAY {
        return Ok(Err(DAILY_REPORT_LIMIT));
    }
    let active: i64 = conn.query_row(
        "SELECT COUNT(*) FROM project_memory_items
         WHERE provenance='agent_reported' AND project_key IN (SELECT value FROM json_each(?1))
           AND status IN ('current','open','recorded','stale')",
        [&keys],
        |row| row.get(0),
    )?;
    if active >= MAX_ACTIVE_AGENT_ITEMS {
        return Ok(Err("project_item_limit"));
    }
    let created: i64 = conn.query_row(
        "SELECT COUNT(*) FROM project_memory_items
         WHERE source_agent=?1 AND project_key IN (SELECT value FROM json_each(?2))
           AND created_at>?3",
        params![client_id, keys, now - 86_400],
        |row| row.get(0),
    )?;
    if created >= MAX_AGENT_ITEMS_PER_DAY {
        return Ok(Err("daily_item_limit"));
    }
    let (active_room, daily_room) = (
        MAX_ACTIVE_AGENT_ITEMS - active,
        MAX_AGENT_ITEMS_PER_DAY - created,
    );
    Ok(Ok(if active_room <= daily_room {
        (active_room as usize, "project_item_limit")
    } else {
        (daily_room as usize, "daily_item_limit")
    }))
}

/// Retention for agent reports: reports received before `cutoff` (the
/// activity retention cutoff) are deleted, deleted ones included. The
/// caller then runs [`super::reconcile`], which removes the items only
/// those reports supported. Returns how many reports were deleted.
pub(crate) fn expire_agent_reports(conn: &Connection, cutoff: i64) -> AppResult<usize> {
    let expired: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_project_reports WHERE received_at < ?1)",
        [cutoff],
        |row| row.get(0),
    )?;
    if !expired {
        return Ok(0);
    }
    review::keeping_doubts(conn, || {
        Ok(conn.execute(
            "DELETE FROM agent_project_reports WHERE received_at < ?1",
            [cutoff],
        )?)
    })
}

/// Deletes an agent report: its content is wiped (the request id is kept so
/// a retry stays a duplicate), items only it supported are removed, and the
/// resolutions and supersessions they caused are undone.
#[allow(dead_code)] // Called by the Tauri command in a later wave.
pub(crate) fn delete_agent_report(db: &Database, id: &str) -> AppResult<bool> {
    let mut conn = db.conn();
    let tx = conn.transaction()?;
    let changed = review::keeping_doubts(&tx, || {
        let changed = tx.execute(
            "UPDATE agent_project_reports SET status='deleted',payload_json='{}'
             WHERE id=?1 AND status='active'",
            [id],
        )?;
        if changed > 0 {
            reconcile_items(&tx)?;
        }
        Ok(changed)
    })?;
    tx.commit()?;
    drop(conn);
    db.progress().forget();
    Ok(changed > 0)
}

// ------------------------------------------------------------- user actions

pub(super) fn user_text(text: &str, rules: &Exclusions) -> AppResult<String> {
    if text.trim().chars().count() > USER_ITEM_MAX_CHARS {
        return Err(AppError::InvalidInput(format!(
            "Keep it under {USER_ITEM_MAX_CHARS} characters."
        )));
    }
    sanitized_entry(text, USER_ITEM_MAX_CHARS, rules, true).ok_or_else(|| {
        AppError::InvalidInput("That text is empty or names an excluded site.".into())
    })
}

/// Applies the user's action to an item. Confirm, Edit, Resolve and Reopen
/// make it user-confirmed, except that resolving a guess only puts it away; Dispute marks it disputed and Forget deletes it,
/// both leaving a tombstone so inference never re-creates it. Returns the
/// item afterwards (`None` once forgotten).
#[allow(dead_code)] // Called by the Tauri command in a later wave.
pub(crate) fn apply_user_action(
    db: &Database,
    item_id: &str,
    action: UserAction,
    now: i64,
) -> AppResult<Option<MemoryItem>> {
    let rules = Exclusions::from_settings(&db.settings()?);
    {
        let mut conn = db.conn();
        let tx = conn.transaction()?;
        let item = load(&tx, item_id)?
            .ok_or_else(|| AppError::InvalidInput("That memory item no longer exists.".into()))?;
        let reopened_status = |item: &MemoryItem| {
            if item.status == "disputed" {
                item.kind.default_status().to_string()
            } else {
                item.status.clone()
            }
        };
        match action {
            UserAction::Confirm => {
                tx.execute(
                    "UPDATE project_memory_items SET provenance='user_confirmed',certainty='high',
                       status=?2,source_agent=NULL,source_agent_name=NULL,updated_at=?3 WHERE id=?1",
                    params![item.id, reopened_status(&item), now],
                )?;
                untombstone(&tx, &item.project_key, item.kind, &item.dedupe_key)?;
            }
            UserAction::Edit(text) => {
                let typed = text;
                let text = user_text(&typed, &rules)?;
                let key = dedupe_key(&text);
                let taken: Option<String> = tx
                    .query_row(
                        "SELECT id FROM project_memory_items
                         WHERE project_key=?1 AND kind=?2 AND dedupe_key=?3 AND id<>?4",
                        params![item.project_key, item.kind.as_str(), key, item.id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if taken.is_some() {
                    return Err(AppError::InvalidInput(
                        "Memory already has an item saying that.".into(),
                    ));
                }
                if key != item.dedupe_key {
                    // The old wording was wrong; inference must not bring it back.
                    tombstone(&tx, &item, now)?;
                }
                untombstone(&tx, &item.project_key, item.kind, &key)?;
                tx.execute(
                    "UPDATE project_memory_items SET text=?2,dedupe_key=?3,provenance='user_confirmed',
                       certainty='high',status=?4,user_edited=1,source_agent=NULL,
                       source_agent_name=NULL,updated_at=?5 WHERE id=?1",
                    params![item.id, text, key, reopened_status(&item), now],
                )?;
                if item.kind == MemoryKind::Decision {
                    private_addresses::keep(
                        &tx,
                        private_addresses::Owner::Item,
                        &item.id,
                        "text",
                        &typed,
                        &text,
                    )?;
                }
                if item.is_unclaimed() {
                    drop_guess(&tx, &item.id)?;
                }
                review::forget_wording(&tx, &item.id)?;
            }
            UserAction::Dispute => {
                tombstone(&tx, &item, now)?;
                set_status(&tx, &item.id, "disputed", now)?;
                reconcile_memory(&tx)?;
            }
            UserAction::Forget => {
                tombstone(&tx, &item, now)?;
                // What it replaced is replaced by what replaced it.
                if let Some(successor) = &item.superseded_by {
                    tx.execute(
                        "UPDATE project_memory_items SET superseded_by=?2 WHERE superseded_by=?1",
                        params![item.id, successor],
                    )?;
                }
                review::keeping_doubts(&tx, || {
                    tx.execute(
                        "DELETE FROM project_memory_evidence WHERE item_id=?1",
                        [&item.id],
                    )?;
                    tx.execute("DELETE FROM project_memory_items WHERE id=?1", [&item.id])?;
                    reconcile_items(&tx)
                })?;
            }
            UserAction::Resolve => {
                if !item.kind.is_open_kind() {
                    return Err(AppError::InvalidInput(
                        "Only blockers and open questions can be resolved.".into(),
                    ));
                }
                if item.is_retired_guess() {
                    // Putting a guess away does not say it was ever true.
                    set_resolution(&tx, &item.id, &("resolved".into(), None), now)?;
                } else {
                    tx.execute(
                        "UPDATE project_memory_items SET status='resolved',resolved_by=NULL,
                           provenance='user_confirmed',certainty='high',updated_at=?2 WHERE id=?1",
                        params![item.id, now],
                    )?;
                }
            }
            UserAction::Reopen => {
                untombstone(&tx, &item.project_key, item.kind, &item.dedupe_key)?;
                tx.execute(
                    "UPDATE project_memory_items SET status=?2,resolved_by=NULL,superseded_by=NULL,
                       provenance='user_confirmed',certainty='high',updated_at=?3 WHERE id=?1",
                    params![item.id, item.kind.default_status(), now],
                )?;
                keep_current(&tx, &item.id)?;
            }
        }
        tx.commit()?;
    }
    db.progress().forget();
    item_by_id(db, item_id)
}

/// Adds an item the user typed (user-confirmed, high certainty). `project`
/// is a project name or alias. A user decision or objective replaces the
/// current one; a user completion resolves matching open items.
#[allow(dead_code)] // Called by the Tauri command in a later wave.
pub(crate) fn add_user_item(
    db: &Database,
    project: &str,
    kind: MemoryKind,
    text: &str,
    now: i64,
) -> AppResult<MemoryItem> {
    add_user_item_with(db, project, kind, text, &DecisionWords::default(), now)
}

/// [`add_user_item`], and for a decision why and what was ruled out.
pub(crate) fn add_user_item_with(
    db: &Database,
    project: &str,
    kind: MemoryKind,
    text: &str,
    words: &DecisionWords,
    now: i64,
) -> AppResult<MemoryItem> {
    let keys = resolve_project(db, project)?;
    let rules = Exclusions::from_settings(&db.settings()?);
    let typed = text;
    let text = user_text(typed, &rules)?;
    let id = {
        let mut conn = db.conn();
        let tx = conn.transaction()?;
        for key in &keys {
            untombstone(&tx, key, kind, &dedupe_key(&text))?;
        }
        let mut changes = MemoryChanges::default();
        let id = record_and_apply(
            &tx,
            &Candidate {
                keys: &keys,
                kind,
                text: &text,
                provenance: Provenance::UserConfirmed,
                certainty: Certainty::High,
                reasoning: None,
                agent: None,
                support_at: now,
                evidence: Vec::new(),
                relates_to: &[],
                may_create: true,
            },
            now,
            &mut changes,
        )?
        .ok_or_else(|| {
            AppError::InvalidInput("There is nothing to remember in that text.".into())
        })?;
        if kind == MemoryKind::Decision {
            // Said before in other words, it keeps the stored ones.
            let stored: String = tx.query_row(
                "SELECT text FROM project_memory_items WHERE id=?1",
                [&id],
                |row| row.get(0),
            )?;
            if stored == text {
                private_addresses::keep(
                    &tx,
                    private_addresses::Owner::Item,
                    &id,
                    "text",
                    typed,
                    &text,
                )?;
            }
            explain(&tx, &id, words, &rules)?;
        }
        tx.commit()?;
        id
    };
    item_by_id(db, &id)?
        .ok_or_else(|| AppError::InvalidInput("The item could not be stored.".into()))
}

/// What the user says about a decision. `None` leaves a field as it is and
/// empty text clears it.
#[derive(Debug, Clone, Default)]
pub(crate) struct DecisionWords {
    pub reason: Option<String>,
    pub ruled_out: Option<String>,
}

/// Stores why the user decided it and what they ruled out, field by field.
fn explain(
    conn: &Connection,
    id: &str,
    words: &DecisionWords,
    rules: &Exclusions,
) -> AppResult<()> {
    for (column, value) in [("reason", &words.reason), ("ruled_out", &words.ruled_out)] {
        let Some(value) = value else { continue };
        let text = match value.trim() {
            "" => None,
            value => Some(user_text(value, rules)?),
        };
        private_addresses::keep(
            conn,
            private_addresses::Owner::Item,
            id,
            column,
            value,
            text.as_deref().unwrap_or(""),
        )?;
        conn.execute(
            &format!(
                "INSERT INTO project_decision_details(item_id,{column}) VALUES(?1,?2)
                 ON CONFLICT(item_id) DO UPDATE SET {column}=excluded.{column}"
            ),
            params![id, text],
        )?;
    }
    Ok(())
}

/// The user said it again: it is current, not something they changed.
fn keep_current(conn: &Connection, id: &str) -> AppResult<()> {
    conn.execute(
        "UPDATE project_decision_details SET changed_at=NULL WHERE item_id=?1",
        [id],
    )?;
    Ok(())
}

fn require_decision(conn: &Connection, id: &str) -> AppResult<MemoryItem> {
    let item = load(conn, id)?
        .ok_or_else(|| AppError::InvalidInput("That memory item no longer exists.".into()))?;
    if item.kind != MemoryKind::Decision {
        return Err(AppError::InvalidInput(
            "Only a decision has a reason or something ruled out.".into(),
        ));
    }
    Ok(item)
}

/// The user's reason and what they ruled out, for a decision. Saying why makes
/// a decision Memoprism inferred the user's own.
pub(crate) fn explain_decision(
    db: &Database,
    item_id: &str,
    words: &DecisionWords,
    now: i64,
) -> AppResult<Option<MemoryItem>> {
    let rules = Exclusions::from_settings(&db.settings()?);
    {
        let mut conn = db.conn();
        let tx = conn.transaction()?;
        let item = require_decision(&tx, item_id)?;
        explain(&tx, &item.id, words, &rules)?;
        tx.execute(
            "UPDATE project_memory_items SET provenance='user_confirmed',certainty='high',
               source_agent=NULL,source_agent_name=NULL,updated_at=?2 WHERE id=?1",
            params![item.id, now],
        )?;
        tx.commit()?;
    }
    item_by_id(db, item_id)
}

/// The user changed their mind: `text` is the decision now and the old one
/// becomes history, with its reason. Unlike an edit it is a new choice, so it
/// starts without the old reason. Going back to an earlier decision makes that
/// one current again.
pub(crate) fn change_decision(
    db: &Database,
    item_id: &str,
    text: &str,
    words: &DecisionWords,
    now: i64,
) -> AppResult<MemoryItem> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let typed = text;
    let text = user_text(typed, &rules)?;
    let key = dedupe_key(&text);
    let id = {
        let mut conn = db.conn();
        let tx = conn.transaction()?;
        let old = require_decision(&tx, item_id)?;
        if old.status != "current" {
            return Err(AppError::InvalidInput(
                "That decision isn't current any more.".into(),
            ));
        }
        if key.is_empty() || key == old.dedupe_key {
            return Err(AppError::InvalidInput(
                "That says the same as the decision you're changing. Use Edit for wording.".into(),
            ));
        }
        untombstone(&tx, &old.project_key, MemoryKind::Decision, &key)?;
        let earlier: Option<(String, String)> = tx
            .query_row(
                "SELECT id,status FROM project_memory_items
                 WHERE project_key=?1 AND kind='decision' AND dedupe_key=?2",
                params![old.project_key, key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let id = match earlier {
            Some((_, status)) if status == "current" => {
                return Err(AppError::InvalidInput(
                    "This project already has that decision.".into(),
                ));
            }
            Some((id, _)) => {
                tx.execute(
                    "UPDATE project_memory_items SET text=?2,provenance='user_confirmed',
                       status='current',certainty='high',superseded_by=NULL,conflicts_with=NULL,
                       source_agent=NULL,source_agent_name=NULL,last_supported_at=?3,updated_at=?3
                     WHERE id=?1",
                    params![id, text, now],
                )?;
                tx.execute(
                    "DELETE FROM project_decision_details WHERE item_id=?1",
                    [&id],
                )?;
                private_addresses::forget(&tx, private_addresses::Owner::Item, &id)?;
                id
            }
            None => {
                let id = format!("mem-{}", Uuid::new_v4());
                tx.execute(
                    "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                       status,certainty,created_at,last_supported_at,updated_at,user_edited)
                     VALUES(?1,?2,'decision',?3,?4,'user_confirmed','current','high',?5,?5,?5,0)",
                    params![id, old.project_key, text, key, now],
                )?;
                id
            }
        };
        private_addresses::keep(
            &tx,
            private_addresses::Owner::Item,
            &id,
            "text",
            typed,
            &text,
        )?;
        explain(&tx, &id, words, &rules)?;
        // The user held the old one, whoever wrote it down first, so it stays
        // as their history when the activity behind it expires.
        tx.execute(
            "UPDATE project_memory_items SET status='superseded',superseded_by=?2,
               provenance='user_confirmed',source_agent=NULL,source_agent_name=NULL,updated_at=?3
             WHERE id=?1",
            params![old.id, id, now],
        )?;
        tx.execute(
            "INSERT INTO project_decision_details(item_id,changed_at) VALUES(?1,?2)
             ON CONFLICT(item_id) DO UPDATE SET changed_at=excluded.changed_at",
            params![old.id, now],
        )?;
        let keys = [old.project_key.clone()];
        apply_lifecycle(&tx, &id, &keys, &[], now, &mut MemoryChanges::default())?;
        tx.commit()?;
        id
    };
    item_by_id(db, &id)?
        .ok_or_else(|| AppError::InvalidInput("The decision could not be stored.".into()))
}

// ------------------------------------------------- outcomes the user answered

/// Something the user confirmed as finished when asked.
pub(crate) struct Outcome<'a> {
    /// Every key of the project, current name first.
    pub keys: &'a [String],
    pub text: &'a str,
    /// The item the question was about, when memory holds one.
    pub item_id: Option<&'a str>,
    /// The activity that supports it, and when that happened.
    pub events: &'a [i64],
    pub at: i64,
    /// Open items the user closes with it: these and no others.
    pub close: &'a [String],
}

/// What an answer changed in memory, as it was. Undo writes it back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OutcomeUndo {
    pub item_id: String,
    /// `None` when the answer created the item, or when what it said before
    /// had to be forgotten: undo then removes it.
    pub before: Option<ItemBefore>,
    status_after: String,
    support_after: i64,
    changed: Vec<StatusChange>,
    /// Events the answer linked as evidence.
    linked: Vec<i64>,
    /// Hashed tombstone keys the answer added, and removed with their time.
    tombstoned: Vec<(String, String)>,
    untombstoned: Vec<(String, String, i64)>,
}

impl OutcomeUndo {
    /// What `from` closed is closed by `into` now. The item the answer wrote
    /// stays named, so undo doesn't take `into` for it.
    pub(crate) fn follow(&mut self, from: &str, into: &str) {
        for change in &mut self.changed {
            for (_, resolved_by) in [&mut change.before, &mut change.after] {
                if resolved_by.as_deref() == Some(from) {
                    *resolved_by = Some(into.to_string());
                }
            }
        }
    }
}

/// Points every link to the item `from` at `into`, which replaces it.
pub(crate) fn follow_item(conn: &Connection, from: &str, into: &str) -> AppResult<()> {
    for link in ["resolved_by", "superseded_by", "conflicts_with"] {
        conn.execute(
            &format!("UPDATE project_memory_items SET {link}=?2 WHERE {link}=?1 AND id<>?2"),
            [from, into],
        )?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ItemBefore {
    /// Its wording and dedupe key, only when the answer changed them.
    pub wording: Option<(String, String)>,
    provenance: Provenance,
    status: String,
    certainty: Certainty,
    source_agent: Option<String>,
    source_agent_name: Option<String>,
    superseded_by: Option<String>,
    resolved_by: Option<String>,
    conflicts_with: Option<String>,
    last_supported_at: i64,
    updated_at: i64,
    user_edited: bool,
    /// What supported it, as (kind, id): once that is gone, so is this.
    pub cited: Vec<(String, String)>,
}

impl ItemBefore {
    /// The user's own statement, which outlives the activity behind it.
    pub(crate) fn is_users(&self) -> bool {
        self.provenance == Provenance::UserConfirmed
    }
}

/// An open item an answer closed, or opened again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StatusChange {
    id: String,
    before: (String, Option<String>),
    after: (String, Option<String>),
}

fn item_before(conn: &Connection, item: &MemoryItem, text: &str) -> AppResult<ItemBefore> {
    let mut statement =
        conn.prepare("SELECT ref_kind,ref_id FROM project_memory_evidence WHERE item_id=?1")?;
    let rows = statement.query_map([&item.id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let cited = rows.collect::<Result<Vec<_>, _>>()?;
    Ok(ItemBefore {
        wording: (item.text != text).then(|| (item.text.clone(), item.dedupe_key.clone())),
        provenance: item.provenance,
        status: item.status.clone(),
        certainty: item.certainty,
        source_agent: item.source_agent.clone(),
        source_agent_name: item.source_agent_name.clone(),
        superseded_by: item.superseded_by.clone(),
        resolved_by: item.resolved_by.clone(),
        conflicts_with: item.conflicts_with.clone(),
        last_supported_at: item.last_supported_at,
        updated_at: item.updated_at,
        user_edited: item.user_edited,
        cited,
    })
}

/// Records an outcome the user confirmed, inside the caller's transaction,
/// and closes only the open items named in `close`. Unlike a completion the
/// user types ([`add_user_item`]), it resolves nothing by similarity: the
/// draft being finished says nothing about its approval. Returns the stored
/// wording and what undoes it.
pub(crate) fn confirm_outcome(
    conn: &Connection,
    rules: &Exclusions,
    outcome: &Outcome,
    now: i64,
) -> AppResult<(String, OutcomeUndo)> {
    let kind = MemoryKind::Completed;
    let text = user_text(outcome.text, rules)?;
    let key = dedupe_key(&text);
    let Some(project_key) = outcome.keys.first().filter(|_| !key.is_empty()) else {
        return Err(AppError::InvalidInput(
            "There is nothing to remember in that text.".into(),
        ));
    };
    let known = items_of_kind(conn, outcome.keys, kind)?;
    let item = known.iter().find(|item| item.dedupe_key == key).or(known
        .iter()
        .find(|item| Some(item.id.as_str()) == outcome.item_id));
    let secret = tombstone_secret(conn)?;
    let mut undo = OutcomeUndo {
        status_after: kind.default_status().into(),
        support_after: outcome.at,
        ..Default::default()
    };
    if let Some(item) = item {
        undo.item_id = item.id.clone();
        undo.support_after = item.last_supported_at.max(outcome.at);
        undo.before = Some(item_before(conn, item, &text)?);
        if item.dedupe_key != key {
            // The old wording was wrong; inference must not bring it back.
            let old = hashed_key(&secret, &item.dedupe_key);
            let kept: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM project_memory_tombstones
                   WHERE project_key=?1 AND kind=?2 AND dedupe_key=?3)",
                params![item.project_key, kind.as_str(), old],
                |row| row.get(0),
            )?;
            if !kept {
                tombstone(conn, item, now)?;
                undo.tombstoned.push((item.project_key.clone(), old));
            }
        }
        conn.execute(
            "UPDATE project_memory_items SET text=?2,dedupe_key=?3,provenance='user_confirmed',
               status=?4,certainty='high',source_agent=NULL,source_agent_name=NULL,
               superseded_by=NULL,resolved_by=NULL,conflicts_with=NULL,last_supported_at=?5,
               updated_at=?6,user_edited=MAX(user_edited,?7) WHERE id=?1",
            params![
                item.id,
                text,
                key,
                undo.status_after,
                undo.support_after,
                now,
                item.text != text
            ],
        )?;
    } else {
        undo.item_id = format!("mem-{}", Uuid::new_v4());
        conn.execute(
            "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
               status,certainty,created_at,last_supported_at,updated_at,user_edited)
             VALUES(?1,?2,?3,?4,?5,'user_confirmed',?6,'high',?7,?8,?7,0)",
            params![
                undo.item_id,
                project_key,
                kind.as_str(),
                text,
                key,
                undo.status_after,
                now,
                undo.support_after
            ],
        )?;
    }
    let hashed = hashed_key(&secret, &key);
    {
        let mut statement = conn.prepare(
            "SELECT project_key,created_at FROM project_memory_tombstones
             WHERE project_key IN (SELECT value FROM json_each(?1)) AND kind=?2 AND dedupe_key=?3",
        )?;
        let rows = statement.query_map(
            params![serde_json::to_string(outcome.keys)?, kind.as_str(), hashed],
            |row| Ok((row.get(0)?, hashed.clone(), row.get(1)?)),
        )?;
        undo.untombstoned = rows.collect::<Result<Vec<_>, _>>()?;
    }
    for (project, ..) in &undo.untombstoned {
        untombstone(conn, project, kind, &key)?;
    }
    for event in outcome.events {
        let added = conn.execute(
            "INSERT OR IGNORE INTO project_memory_evidence(item_id,ref_kind,ref_id,model_derived)
             SELECT ?1,'event',CAST(id AS TEXT),0 FROM activity_events WHERE id=?2",
            params![undo.item_id, event],
        )?;
        if added > 0 {
            undo.linked.push(*event);
        }
    }
    for id in outcome.close {
        let open = load(conn, id)?
            .filter(|open| outcome.keys.contains(&open.project_key) && open.kind.is_open_kind())
            .filter(|open| matches!(open.status.as_str(), "open" | "stale"))
            .ok_or_else(|| {
                AppError::InvalidInput("One of those open items changed. Look again.".into())
            })?;
        let change = StatusChange {
            id: open.id,
            before: (open.status, open.resolved_by),
            after: ("resolved".into(), Some(undo.item_id.clone())),
        };
        set_resolution(conn, &change.id, &change.after, now)?;
        undo.changed.push(change);
    }
    Ok((text, undo))
}

/// The user said a completion is not true (any more): it is hidden like a
/// disputed item, and what it had resolved is open again.
pub(crate) fn withdraw_outcome(
    conn: &Connection,
    item_id: &str,
    now: i64,
) -> AppResult<OutcomeUndo> {
    let item = load(conn, item_id)?
        .ok_or_else(|| AppError::InvalidInput("That memory item no longer exists.".into()))?;
    let resolved = query_items(
        conn,
        &format!("SELECT {ITEM_COLUMNS} FROM project_memory_items WHERE resolved_by=?1"),
        [item_id],
    )?;
    let undo = OutcomeUndo {
        item_id: item.id.clone(),
        before: Some(item_before(conn, &item, &item.text)?),
        status_after: "disputed".into(),
        support_after: item.last_supported_at,
        changed: resolved
            .into_iter()
            .map(|open| StatusChange {
                id: open.id,
                before: (open.status, open.resolved_by),
                after: ("open".into(), None),
            })
            .collect(),
        ..Default::default()
    };
    set_status(conn, &item.id, "disputed", now)?;
    for change in &undo.changed {
        set_resolution(conn, &change.id, &change.after, now)?;
    }
    Ok(undo)
}

fn set_resolution(
    conn: &Connection,
    id: &str,
    (status, resolved_by): &(String, Option<String>),
    now: i64,
) -> AppResult<()> {
    conn.execute(
        "UPDATE project_memory_items SET status=?2,resolved_by=?3,updated_at=?4 WHERE id=?1",
        params![id, status, resolved_by, now],
    )?;
    Ok(())
}

/// Writes back what an answer changed. `text` is the wording the answer
/// stored; an item the user changed since is theirs and stays (an error),
/// and an open item that moved on since is left as it is.
pub(crate) fn undo_outcome(
    conn: &Connection,
    undo: &OutcomeUndo,
    text: Option<&str>,
    now: i64,
) -> AppResult<()> {
    let item = load(conn, &undo.item_id)?;
    if item.as_ref().is_some_and(|item| {
        item.status != undo.status_after || text.is_some_and(|text| text != item.text)
    }) {
        return Err(AppError::InvalidInput(
            "You changed this in the project's memory since. Change it there.".into(),
        ));
    }
    for change in &undo.changed {
        let current = load(conn, &change.id)?.map(|open| {
            // Going stale is not somebody's change.
            let status = if open.status == "stale" {
                "open".into()
            } else {
                open.status
            };
            (status, open.resolved_by)
        });
        if current.as_ref() == Some(&change.after) {
            set_resolution(conn, &change.id, &change.before, now)?;
        }
    }
    for event in &undo.linked {
        conn.execute(
            "DELETE FROM project_memory_evidence
             WHERE item_id=?1 AND ref_kind='event' AND ref_id=?2",
            params![undo.item_id, event.to_string()],
        )?;
    }
    for (project, key) in &undo.tombstoned {
        conn.execute(
            "DELETE FROM project_memory_tombstones
             WHERE project_key=?1 AND kind='completed' AND dedupe_key=?2",
            params![project, key],
        )?;
    }
    for (project, key, at) in &undo.untombstoned {
        conn.execute(
            "INSERT OR IGNORE INTO project_memory_tombstones(project_key,kind,dedupe_key,created_at)
             VALUES(?1,'completed',?2,?3)",
            params![project, key, at],
        )?;
    }
    if let Some(item) = item {
        match &undo.before {
            Some(before) => {
                let (text, key) = before
                    .wording
                    .clone()
                    .unwrap_or((item.text, item.dedupe_key));
                conn.execute(
                    "UPDATE project_memory_items SET text=?2,dedupe_key=?3,provenance=?4,status=?5,
                       certainty=?6,source_agent=?7,source_agent_name=?8,superseded_by=?9,
                       resolved_by=?10,conflicts_with=?11,
                       last_supported_at=CASE WHEN last_supported_at=?12 THEN ?13
                         ELSE last_supported_at END,
                       updated_at=?14,user_edited=?15 WHERE id=?1",
                    params![
                        item.id,
                        text,
                        key,
                        before.provenance.as_str(),
                        before.status,
                        before.certainty.as_str(),
                        before.source_agent,
                        before.source_agent_name,
                        before.superseded_by,
                        before.resolved_by,
                        before.conflicts_with,
                        undo.support_after,
                        before.last_supported_at,
                        before.updated_at,
                        before.user_edited
                    ],
                )?;
            }
            None => {
                conn.execute(
                    "DELETE FROM project_memory_evidence WHERE item_id=?1",
                    [&item.id],
                )?;
                conn.execute("DELETE FROM project_memory_items WHERE id=?1", [&item.id])?;
            }
        }
    }
    reconcile_memory(conn)
}

// ---------------------------------------------------------------- reconcile

/// Memory part of [`super::reconcile`]: every item not confirmed by the user
/// that cites a deleted event or screen segment is deleted, whatever its
/// provenance and other evidence (once the event is gone, the rules can no
/// longer tell whether it would be hidden, so it is never shown again);
/// then evidence links to deleted events, segments, sessions, reports and
/// corrections are dropped; agent items left without their report fall
/// back to `inferred` when other observed evidence remains (never a blocker
/// or question: activity alone supports none) and are deleted otherwise; observed and inferred items without non-model evidence are
/// deleted; items resolved or superseded by an item that is gone (or
/// disputed) are restored. A deleted item that disagreed with an outcome the
/// user confirmed leaves that in doubt.
pub(crate) fn reconcile_memory(conn: &Connection) -> AppResult<()> {
    review::keeping_doubts(conn, || reconcile_items(conn))
}

fn reconcile_items(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(
        "DELETE FROM project_memory_items
           WHERE provenance<>'user_confirmed' AND id IN (
             SELECT e.item_id FROM project_memory_evidence e
             WHERE (e.ref_kind='event' AND NOT EXISTS (SELECT 1 FROM activity_events a
                      WHERE a.id=CAST(e.ref_id AS INTEGER)))
                OR (e.ref_kind='segment' AND NOT EXISTS (SELECT 1 FROM screen_segments s
                      WHERE s.id=CAST(e.ref_id AS INTEGER))));
         DELETE FROM project_memory_evidence WHERE
           (ref_kind='event' AND NOT EXISTS (SELECT 1 FROM activity_events a
              WHERE a.id=CAST(project_memory_evidence.ref_id AS INTEGER)))
           OR (ref_kind='segment' AND NOT EXISTS (SELECT 1 FROM screen_segments s
              WHERE s.id=CAST(project_memory_evidence.ref_id AS INTEGER)))
           OR (ref_kind='session' AND NOT EXISTS (SELECT 1 FROM work_sessions w
              WHERE w.id=project_memory_evidence.ref_id))
           OR (ref_kind='agent_report' AND NOT EXISTS (SELECT 1 FROM agent_project_reports r
              WHERE r.id=project_memory_evidence.ref_id AND r.status='active'))
           OR (ref_kind='correction' AND NOT EXISTS (SELECT 1 FROM user_corrections c
              WHERE c.id=project_memory_evidence.ref_id));
         UPDATE project_memory_items
           SET provenance='inferred',source_agent=NULL,source_agent_name=NULL
           WHERE provenance='agent_reported' AND kind NOT IN ('blocker','open_question')
             AND NOT EXISTS (SELECT 1 FROM project_memory_evidence e
               WHERE e.item_id=project_memory_items.id AND e.ref_kind='agent_report')
             AND EXISTS (SELECT 1 FROM project_memory_evidence e
               WHERE e.item_id=project_memory_items.id AND e.model_derived=0);
         DELETE FROM project_memory_items
           WHERE provenance='agent_reported' AND NOT EXISTS (
             SELECT 1 FROM project_memory_evidence e
             WHERE e.item_id=project_memory_items.id AND e.ref_kind='agent_report');
         DELETE FROM project_memory_items
           WHERE provenance IN ('observed','inferred') AND NOT EXISTS (
             SELECT 1 FROM project_memory_evidence e
             WHERE e.item_id=project_memory_items.id AND e.model_derived=0);
         DELETE FROM project_memory_evidence WHERE NOT EXISTS (
           SELECT 1 FROM project_memory_items i WHERE i.id=project_memory_evidence.item_id);
         UPDATE project_memory_items
           SET status='open',resolved_by=NULL,updated_at=CAST(strftime('%s','now') AS INTEGER)
           WHERE resolved_by IS NOT NULL AND NOT EXISTS (
             SELECT 1 FROM project_memory_items r
             WHERE r.id=project_memory_items.resolved_by AND r.status<>'disputed');",
    )?;
    // In a chain O1 → O2 → O3, disputing O2 leaves O1 replaced by O3.
    for _ in 0..8 {
        let repointed = conn.execute(
            "UPDATE project_memory_items
               SET superseded_by=(SELECT r.superseded_by FROM project_memory_items r
                                  WHERE r.id=project_memory_items.superseded_by)
             WHERE superseded_by IS NOT NULL AND EXISTS (
               SELECT 1 FROM project_memory_items r
               WHERE r.id=project_memory_items.superseded_by AND r.status='disputed'
                 AND r.superseded_by IS NOT NULL AND r.superseded_by<>project_memory_items.id)",
            [],
        )?;
        if repointed == 0 {
            break;
        }
    }
    // A decision the user changed their mind about stays history even when the
    // one that replaced it is gone.
    let restored = query_items(
        conn,
        &format!(
            "SELECT {ITEM_COLUMNS} FROM project_memory_items
             WHERE superseded_by IS NOT NULL
               AND id NOT IN (SELECT item_id FROM project_decision_details WHERE changed_at IS NOT NULL)
               AND NOT EXISTS (
               SELECT 1 FROM project_memory_items r
               WHERE r.id=project_memory_items.superseded_by AND r.status<>'disputed')"
        ),
        [],
    )?;
    conn.execute_batch(
        "UPDATE project_memory_items
           SET status='current',superseded_by=NULL,updated_at=CAST(strftime('%s','now') AS INTEGER)
           WHERE superseded_by IS NOT NULL
             AND id NOT IN (SELECT item_id FROM project_decision_details WHERE changed_at IS NOT NULL)
             AND NOT EXISTS (
             SELECT 1 FROM project_memory_items r
             WHERE r.id=project_memory_items.superseded_by AND r.status<>'disputed');
         UPDATE project_memory_items SET conflicts_with=NULL
           WHERE conflicts_with IS NOT NULL AND NOT EXISTS (
             SELECT 1 FROM project_memory_items r WHERE r.id=project_memory_items.conflicts_with);",
    )?;
    // A restored item that a newer current one on the same subject would
    // have replaced (its successor is gone, not its successor's successor)
    // is replaced again rather than shown beside it.
    for item in restored {
        let (similarity, replaced) = match item.kind {
            MemoryKind::Decision => (Some(SAME_SUBJECT_SIMILARITY), "superseded"),
            MemoryKind::Objective => (None, "historical"),
            _ => continue,
        };
        let tokens = item.tokens();
        let newer = items_of_kind(conn, std::slice::from_ref(&item.project_key), item.kind)?
            .into_iter()
            .filter(|other| other.id != item.id && other.status == "current")
            .filter(|other| {
                similarity.is_none_or(|minimum| jaccard(&tokens, &other.tokens()) >= minimum)
            })
            .filter(|other| {
                other.provenance.rank() >= item.provenance.rank()
                    && other.last_supported_at > item.last_supported_at
                    && may_change(other, &item)
            })
            .max_by_key(|other| (other.last_supported_at, other.id.clone()));
        if let Some(newer) = newer {
            conn.execute(
                "UPDATE project_memory_items SET status=?2,superseded_by=?3 WHERE id=?1",
                params![item.id, replaced, newer.id],
            )?;
        }
    }
    // Answers about outcomes keep no words whose source is gone.
    review::forget_gone(conn)
}

// ------------------------------------------------------------------ reading

const ACTIVE_STATUSES: &[&str] = &["current", "open", "recorded", "stale"];

/// Items of the projects with these keys, with evidence. Without history
/// only current, open, recorded and stale items; with it also superseded,
/// historical, resolved and disputed ones. Items naming an excluded app or
/// site are left out. Ordered by kind, then most recently supported.
#[allow(dead_code)] // Read API for the understanding wave.
pub(crate) fn items_for_projects(
    db: &Database,
    keys: &[String],
    include_history: bool,
) -> AppResult<Vec<MemoryItem>> {
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let rules = Exclusions::from_settings(&db.settings()?);
    let conn = db.conn();
    let mut items = query_items(
        &conn,
        &format!(
            "SELECT {ITEM_COLUMNS} FROM project_memory_items
             WHERE project_key IN (SELECT value FROM json_each(?1))"
        ),
        [serde_json::to_string(keys)?],
    )?;
    items.retain(|item| {
        (include_history || ACTIVE_STATUSES.contains(&item.status.as_str()))
            && !text_excluded(&rules, item)
    });
    let hidden = hidden_by_rules(&conn, &items, &rules)?;
    items.retain(|item| !hidden.contains(&item.id));
    items.sort_by(|left, right| {
        (
            left.kind.order(),
            std::cmp::Reverse(left.last_supported_at),
            &left.id,
        )
            .cmp(&(
                right.kind.order(),
                std::cmp::Reverse(right.last_supported_at),
                &right.id,
            ))
    });
    attach_evidence(&conn, &mut items, &rules)?;
    Ok(items)
}

/// The blockers and questions stored under one of `keys`, what those disagree
/// with, and `outcomes`, whatever is excluded and without evidence: for what
/// follows from them, never to show. Everything else there can be a lot.
pub(crate) fn disputable_items(
    conn: &Connection,
    keys: &[String],
    outcomes: &[&str],
) -> AppResult<Vec<MemoryItem>> {
    query_items(
        conn,
        &format!(
            "WITH raised AS (
               SELECT id,conflicts_with FROM project_memory_items
               WHERE project_key IN (SELECT value FROM json_each(?1))
                 AND kind IN ('blocker','open_question'))
             SELECT {ITEM_COLUMNS} FROM project_memory_items
             WHERE id IN (SELECT id FROM raised UNION SELECT conflicts_with FROM raised
                          UNION SELECT value FROM json_each(?2))
               AND project_key IN (SELECT value FROM json_each(?1)) ORDER BY created_at,id"
        ),
        [
            serde_json::to_string(keys)?,
            serde_json::to_string(outcomes)?,
        ],
    )
}

/// The blockers and questions [`items_for_projects`] leaves out, until they
/// are deleted. Only for whether they disagree with something, never to show.
pub(crate) fn hidden_open_items(
    conn: &Connection,
    keys: &[String],
    rules: &Exclusions,
) -> AppResult<Vec<MemoryItem>> {
    if rules.is_empty() {
        return Ok(Vec::new());
    }
    let mut items = items_of_kind(conn, keys, MemoryKind::Blocker)?;
    items.extend(items_of_kind(conn, keys, MemoryKind::OpenQuestion)?);
    let hidden = hidden_by_rules(conn, &items, rules)?;
    items.retain(|item| text_excluded(rules, item) || hidden.contains(&item.id));
    Ok(items)
}

/// What an item says, whatever is excluded.
pub(crate) fn text_of(conn: &Connection, id: &str) -> AppResult<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT text FROM project_memory_items WHERE id=?1",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

pub(crate) fn item_by_id(db: &Database, id: &str) -> AppResult<Option<MemoryItem>> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let conn = db.conn();
    let Some(item) = load(&conn, id)? else {
        return Ok(None);
    };
    if text_excluded(&rules, &item)
        || hidden_by_rules(&conn, std::slice::from_ref(&item), &rules)?.contains(&item.id)
    {
        return Ok(None);
    }
    let mut items = [item];
    attach_evidence(&conn, &mut items, &rules)?;
    let [item] = items;
    Ok(Some(item))
}

/// Rows of the stored activity events `items` cite as (non-model)
/// evidence, with the citing item's id.
fn cited_events(
    conn: &Connection,
    items: &[MemoryItem],
) -> AppResult<Vec<(String, crate::models::ActivityEvent)>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let ids = items
        .iter()
        .map(|item| item.id.as_str())
        .collect::<Vec<_>>();
    let mut statement = conn.prepare(
        "SELECT a.id,a.occurred_at,a.ended_at,a.duration_seconds,a.app_name,a.window_title,
                a.url,a.page_title,a.search_query,a.browser_profile_id,a.source,a.is_bootstrap,
                e.item_id
         FROM project_memory_evidence e
         JOIN activity_events a ON a.id=CAST(e.ref_id AS INTEGER)
         WHERE e.ref_kind='event' AND e.model_derived=0
           AND e.item_id IN (SELECT value FROM json_each(?1))",
    )?;
    let rows = statement.query_map([serde_json::to_string(&ids)?], |row| {
        Ok((row.get::<_, String>(12)?, crate::db::map_activity(row)?))
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Whether `item`'s text names an exclusion. What the user confirmed is
/// their own wording, where an excluded app's name ("run migrations from the
/// terminal") is an ordinary word: only an excluded site hides it.
pub(crate) fn text_excluded(rules: &Exclusions, item: &MemoryItem) -> bool {
    if item.provenance == Provenance::UserConfirmed {
        [
            Some(&item.text),
            item.reason.as_ref(),
            item.ruled_out.as_ref(),
        ]
        .into_iter()
        .flatten()
        .any(|text| rules.mentions_excluded_site(text))
    } else {
        rules.mentions_excluded(&item.text)
    }
}

/// Ids of the observed, inferred and agent-reported `items` that cite an
/// event the current rules exclude (app, site, title leak, time window or
/// pause) or a screen segment they no longer allow. An exclusion added
/// without a purge hides what was derived from the excluded activity at
/// once, everywhere memory is read. What the user confirmed stays: it is
/// their own statement (its text is still checked).
fn hidden_by_rules(
    conn: &Connection,
    items: &[MemoryItem],
    rules: &Exclusions,
) -> AppResult<HashSet<String>> {
    if rules.is_empty() {
        return Ok(HashSet::new());
    }
    let derived = items
        .iter()
        .filter(|item| item.provenance != Provenance::UserConfirmed)
        .cloned()
        .collect::<Vec<_>>();
    let mut hidden = cited_events(conn, &derived)?
        .into_iter()
        .filter(|(_, event)| rules.matches_event(event))
        .map(|(item, _)| item)
        .collect::<HashSet<_>>();
    if derived.is_empty() {
        return Ok(hidden);
    }
    let cited_segments = {
        let ids = derived
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>();
        let mut statement = conn.prepare(
            "SELECT item_id,CAST(ref_id AS INTEGER) FROM project_memory_evidence
             WHERE ref_kind='segment' AND item_id IN (SELECT value FROM json_each(?1))",
        )?;
        let rows = statement.query_map([serde_json::to_string(&ids)?], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if cited_segments.is_empty() {
        return Ok(hidden);
    }
    let blocked = crate::screen_context::segments_by_id(
        conn,
        &cited_segments
            .iter()
            .map(|(_, segment)| *segment)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
    )?
    .into_iter()
    .filter(|segment| !super::evidence::segment_allowed(segment, rules))
    .map(|segment| segment.id)
    .collect::<HashSet<_>>();
    hidden.extend(
        cited_segments
            .into_iter()
            .filter(|(_, segment)| blocked.contains(segment))
            .map(|(item, _)| item),
    );
    Ok(hidden)
}

/// Ids of the observed, inferred and agent-reported `items` that cite a
/// search (a query, or a search engine's results page): left out for agents
/// whose grant does not include search queries.
pub(crate) fn items_citing_searches(
    db: &Database,
    items: &[MemoryItem],
) -> AppResult<HashSet<String>> {
    let derived = items
        .iter()
        .filter(|item| item.provenance != Provenance::UserConfirmed)
        .cloned()
        .collect::<Vec<_>>();
    Ok(cited_events(&db.conn(), &derived)?
        .into_iter()
        .filter(|(_, event)| super::evidence::is_search_event(event))
        .map(|(item, _)| item)
        .collect())
}

/// Deletes what was observed or inferred for another project from `events`,
/// which now belong to `project` (a registry id; `None` for no project). What
/// the user confirmed or an app reported is their own statement and stays.
pub(crate) fn withdraw_moved(
    conn: &Connection,
    events: &[i64],
    project: Option<&str>,
) -> AppResult<usize> {
    // Compared as the text it is stored as, so that the index on it serves.
    let moved = "FROM project_memory_items
         WHERE provenance IN ('observed','inferred')
           AND id IN (SELECT item_id FROM project_memory_evidence
             WHERE ref_kind='event' AND ref_id IN (SELECT CAST(value AS TEXT) FROM json_each(?1)))
           AND project_key NOT IN (SELECT key FROM project_names WHERE project_id IS ?2)";
    let values = params![serde_json::to_string(events)?, project];
    // Most moves withdraw nothing.
    if !conn.prepare(&format!("SELECT 1 {moved}"))?.exists(values)? {
        return Ok(0);
    }
    review::keeping_doubts(conn, || {
        let withdrawn = conn.execute(&format!("DELETE {moved}"), values)?;
        reconcile_items(conn)?;
        Ok(withdrawn)
    })
}

/// Reads the evidence links of `items` (the newest [`MAX_EVIDENCE_PER_ITEM`]
/// each, observed before model-derived) and their labels with one query
/// per table, however many items there are.
fn attach_evidence(
    conn: &Connection,
    items: &mut [MemoryItem],
    rules: &Exclusions,
) -> AppResult<()> {
    if items.is_empty() {
        return Ok(());
    }
    let ids = items
        .iter()
        .map(|item| item.id.as_str())
        .collect::<Vec<_>>();
    let mut statement = conn.prepare(
        "SELECT item_id,ref_kind,ref_id,model_derived FROM project_memory_evidence
         WHERE item_id IN (SELECT value FROM json_each(?1))",
    )?;
    let rows = statement
        .query_map([serde_json::to_string(&ids)?], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)? != 0,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut by_item: HashMap<String, Vec<(String, String, bool)>> = HashMap::new();
    for (item_id, ref_kind, ref_id, model_derived) in rows {
        by_item
            .entry(item_id)
            .or_default()
            .push((ref_kind, ref_id, model_derived));
    }
    for refs in by_item.values_mut() {
        // Observed first; within a kind, the newest (highest id) first.
        refs.sort_by(|left, right| {
            (
                left.2,
                &left.0,
                std::cmp::Reverse(left.1.parse::<i64>().unwrap_or(0)),
                &left.1,
            )
                .cmp(&(
                    right.2,
                    &right.0,
                    std::cmp::Reverse(right.1.parse::<i64>().unwrap_or(0)),
                    &right.1,
                ))
        });
        refs.truncate(MAX_EVIDENCE_PER_ITEM);
    }
    let wanted = |kind: &str| {
        let mut ids = by_item
            .values()
            .flatten()
            .filter(|(ref_kind, ..)| ref_kind == kind)
            .map(|(_, ref_id, _)| ref_id.clone())
            .collect::<Vec<_>>();
        ids.sort();
        ids.dedup();
        ids
    };
    let labels = labels(conn, &wanted, rules)?;
    let times = evidence_times(conn, items, &wanted("segment"), rules)?;
    for item in items.iter_mut() {
        item.evidence = by_item
            .remove(&item.id)
            .unwrap_or_default()
            .into_iter()
            .map(|(ref_kind, ref_id, model_derived)| EvidenceRef {
                label: labels.get(&(ref_kind.clone(), ref_id.clone())).cloned(),
                at: times.get(&(ref_kind.clone(), ref_id.clone())).copied(),
                ref_kind,
                ref_id,
                model_derived,
            })
            .collect();
    }
    Ok(())
}

/// When the cited events and screen segments happened, keyed by (kind, id).
/// Anything the current rules exclude (app, site, title, time window or
/// pause) is left out, also for items the user confirmed.
fn evidence_times(
    conn: &Connection,
    items: &[MemoryItem],
    segments: &[String],
    rules: &Exclusions,
) -> AppResult<HashMap<(String, String), i64>> {
    let mut times = cited_events(conn, items)?
        .into_iter()
        .filter(|(_, event)| !rules.matches_event(event))
        .filter_map(|(_, event)| Some((("event".into(), event.id?.to_string()), event.occurred_at)))
        .collect::<HashMap<_, _>>();
    let ids = segments
        .iter()
        .filter_map(|id| id.parse().ok())
        .collect::<Vec<_>>();
    times.extend(
        crate::screen_context::segments_by_id(conn, &ids)?
            .into_iter()
            .filter(|segment| super::evidence::segment_allowed(segment, rules))
            .map(|segment| {
                (
                    ("segment".into(), segment.id.to_string()),
                    segment.started_at,
                )
            }),
    );
    Ok(times)
}

/// Short, sanitized labels for evidence links, keyed by (kind, id): one
/// query per kind for the ids `wanted` lists.
fn labels(
    conn: &Connection,
    wanted: &dyn Fn(&str) -> Vec<String>,
    rules: &Exclusions,
) -> AppResult<HashMap<(String, String), String>> {
    let mut texts: Vec<(&'static str, String, String)> = Vec::new();
    let events = wanted("event")
        .iter()
        .filter_map(|id| id.parse::<i64>().ok())
        .collect::<Vec<_>>();
    if !events.is_empty() {
        let mut statement = conn.prepare(
            "SELECT id,app_name,COALESCE(page_title,window_title),url FROM activity_events
             WHERE id IN (SELECT value FROM json_each(?1))",
        )?;
        let rows = statement.query_map([serde_json::to_string(&events)?], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?;
        for row in rows {
            let (id, app, title, url) = row?;
            if rules.excludes_app(&app) || url.as_deref().is_some_and(|url| rules.excludes_url(url))
            {
                continue;
            }
            let text = match title {
                Some(title) => format!("{app}: {title}"),
                None => app,
            };
            texts.push(("event", id.to_string(), text));
        }
    }
    let mut by_id = |kind: &'static str, sql: &str, ids: Vec<String>| -> AppResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map([serde_json::to_string(&ids)?], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        for row in rows {
            if let (id, Some(text)) = row? {
                texts.push((kind, id, text));
            }
        }
        Ok(())
    };
    by_id(
        "segment",
        "SELECT CAST(id AS TEXT),title FROM screen_segments
         WHERE id IN (SELECT CAST(value AS INTEGER) FROM json_each(?1))",
        wanted("segment"),
    )?;
    by_id(
        "agent_report",
        "SELECT id,client_name FROM agent_project_reports
         WHERE status='active' AND id IN (SELECT value FROM json_each(?1))",
        wanted("agent_report"),
    )?;
    for (kind, _, text) in &mut texts {
        if *kind == "agent_report" {
            *text = format!("Reported by {}", agent_display_name(text));
        }
    }
    let sessions = wanted("session");
    if !sessions.is_empty() {
        let mut statement = conn.prepare(
            "SELECT id,facts_json,active_seconds FROM work_sessions
             WHERE id IN (SELECT value FROM json_each(?1))",
        )?;
        let rows = statement.query_map([serde_json::to_string(&sessions)?], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        for row in rows {
            let (id, facts, active_seconds) = row?;
            let facts: SessionFacts = serde_json::from_str(&facts).unwrap_or_default();
            texts.push(("session", id, display_headline(&facts, active_seconds)));
        }
    }
    Ok(texts
        .into_iter()
        .filter_map(|(kind, id, text)| {
            super::evidence::clean_text(&text, LABEL_MAX_CHARS)
                .filter(|text| !rules.mentions_excluded(text))
                .map(|text| ((kind.to_string(), id), text))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        intelligence::summary::ValidatedClaim,
        models::{ActivityEvent, ActivitySource, ProfileDocument},
    };

    /// Monday 2026-12-21 10:00 UTC.
    const MON: i64 = 1_798_538_400;
    const DAY: i64 = 86_400;

    fn database() -> Database {
        let db = Database::in_memory().unwrap();
        let profile = ProfileDocument {
            active_projects: vec!["Memoprism".into()],
            ..Default::default()
        };
        db.commit_profile_refresh(&profile, &[], "2026-12-21", "manual", None)
            .unwrap();
        db
    }

    fn count(db: &Database, sql: &str) -> i64 {
        db.conn().query_row(sql, [], |row| row.get(0)).unwrap()
    }

    /// A stored session for Memoprism ending at `ended_at`, with one event.
    fn session(db: &Database, name: &str, ended_at: i64) -> (StoredSession, i64) {
        let event = ActivityEvent {
            id: None,
            occurred_at: ended_at - 600,
            ended_at: Some(ended_at),
            duration_seconds: 600,
            app_name: "Code".into(),
            window_title: Some(format!("{name}.rs — memoprism")),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        };
        db.insert_event(&event, &format!("{name}-{ended_at}"))
            .unwrap();
        let event_id = count(db, "SELECT MAX(id) FROM activity_events");
        let id = format!("session-{name}");
        db.conn()
            .execute(
                "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
                   facts_json,input_hash,updated_at)
                 VALUES(?1,'memoprism','Memoprism',?2,?3,'{\"headline\":\"Edited code.\"}','h',?3)",
                params![id, ended_at - 600, ended_at],
            )
            .unwrap();
        db.conn()
            .execute(
                "INSERT INTO work_session_events(session_id,event_id,attribution) VALUES(?1,?2,'direct')",
                params![id, event_id],
            )
            .unwrap();
        let stored = StoredSession {
            id,
            project_key: Some("memoprism".into()),
            project_name: Some("Memoprism".into()),
            started_at: ended_at - 600,
            ended_at,
            active_seconds: 600,
            event_count: 1,
            facts: Default::default(),
            input_hash: "h".into(),
            summary_json: None,
            summary_input_hash: None,
            summary_status: "pending".into(),
            updated_at: ended_at,
        };
        (stored, event_id)
    }

    fn claim(kind: ClaimKind, text: &str, event: i64) -> ValidatedClaim {
        ValidatedClaim {
            kind,
            text: text.into(),
            certainty: Certainty::Medium,
            evidence: vec!["E1".into()],
            event_ids: vec![event],
            segment_ids: vec![],
            relates_to: vec![],
            reasoning: None,
        }
    }

    /// Applies one claim from a new session ending at `at`, as summaries once
    /// did whatever its kind; returns the item.
    fn infer(db: &Database, name: &str, at: i64, kind: ClaimKind, text: &str) -> MemoryItem {
        let (stored, event) = session(db, name, at);
        apply_claims(&db.conn(), &stored, &[claim(kind, text, event)], &[], at).unwrap();
        // The new item, or the existing one it merged into.
        find(db, kind.into(), text)
            .or_else(|| {
                items_for_projects(db, &["memoprism".into()], true)
                    .unwrap()
                    .into_iter()
                    .filter(|item| item.kind == kind.into())
                    .max_by_key(|item| item.updated_at)
            })
            .expect("stored")
    }

    fn find(db: &Database, kind: MemoryKind, text: &str) -> Option<MemoryItem> {
        items_for_projects(db, &["memoprism".into()], true)
            .unwrap()
            .into_iter()
            .find(|item| item.kind == kind && item.text == text)
    }

    fn reload(db: &Database, item: &MemoryItem) -> MemoryItem {
        item_by_id(db, &item.id).unwrap().expect("item exists")
    }

    fn agent() -> AgentIdentity {
        AgentIdentity {
            client_id: "client-1".into(),
            client_name: "Claude Code".into(),
        }
    }

    fn report(db: &Database, request: &str, at: i64, report: AgentReport) -> ReportOutcome {
        apply_agent_report(db, &agent(), "Memoprism", &report, request, at).unwrap()
    }

    fn words(reason: &str, ruled_out: &str) -> DecisionWords {
        DecisionWords {
            reason: Some(reason.into()),
            ruled_out: Some(ruled_out.into()),
        }
    }

    #[test]
    fn a_project_decision_keeps_the_users_reason_and_what_was_ruled_out() {
        let db = database();
        let item = add_user_item_with(
            &db,
            "Memoprism",
            MemoryKind::Decision,
            "Use SQLite for storage",
            &words("One file to back up", "Postgres"),
            MON,
        )
        .unwrap();
        assert_eq!(item.reason.as_deref(), Some("One file to back up"));
        assert_eq!(item.ruled_out.as_deref(), Some("Postgres"));
        // A field left out stays; empty text clears it.
        let only_reason = DecisionWords {
            reason: Some(" ".into()),
            ruled_out: None,
        };
        let item = explain_decision(&db, &item.id, &only_reason, MON + 1)
            .unwrap()
            .unwrap();
        assert_eq!(
            (item.reason.as_deref(), item.ruled_out.as_deref()),
            (None, Some("Postgres"))
        );
        // Only decisions have them, and an excluded site is refused.
        let blocker =
            add_user_item(&db, "Memoprism", MemoryKind::Blocker, "Signing fails", MON).unwrap();
        assert!(explain_decision(&db, &blocker.id, &words("x", ""), MON).is_err());
        let mut settings = db.settings().unwrap();
        settings.excluded_domains = vec!["secret.example".into()];
        db.save_settings(&settings).unwrap();
        assert!(
            explain_decision(&db, &item.id, &words("seen on secret.example", ""), MON).is_err()
        );
        // An exclusion added later hides a decision that names it only there.
        settings.excluded_domains = vec!["postgres.example".into()];
        db.save_settings(&settings).unwrap();
        assert!(item_by_id(&db, &item.id).unwrap().is_none());
    }

    #[test]
    fn saving_a_decision_again_keeps_the_details_left_out_and_other_decisions() {
        let db = database();
        let save = |text: &str, words: &DecisionWords, at: i64| {
            add_user_item_with(&db, "Memoprism", MemoryKind::Decision, text, words, at).unwrap()
        };
        let first = save(
            "Store sessions in SQLite",
            &words("One file to back up", "Postgres"),
            MON,
        );
        let only_reason = DecisionWords {
            reason: Some("Nothing to run".into()),
            ruled_out: None,
        };
        let again = save("Store sessions in SQLite", &only_reason, MON + 1);
        assert_eq!(again.id, first.id);
        assert_eq!(again.reason.as_deref(), Some("Nothing to run"));
        assert_eq!(again.ruled_out.as_deref(), Some("Postgres"));
        let again = save(
            "Store sessions in SQLite",
            &DecisionWords::default(),
            MON + 2,
        );
        assert_eq!(again.reason.as_deref(), Some("Nothing to run"));
        // Another subject leaves it alone; the same subject replaces it.
        let other = save("Ship the updater with Sparkle", &only_reason, MON + 3);
        assert_eq!(reload(&db, &first).status, "current");
        let changed = save("Store sessions in Postgres", &only_reason, MON + 4);
        let first = reload(&db, &first);
        assert_eq!(first.status, "superseded");
        assert_eq!(first.superseded_by.as_deref(), Some(changed.id.as_str()));
        assert_eq!(reload(&db, &other).status, "current");
    }

    #[test]
    fn changing_a_project_decision_keeps_the_old_one_as_history_only() {
        let db = database();
        let old = add_user_item_with(
            &db,
            "Memoprism",
            MemoryKind::Decision,
            "Use SQLite for storage",
            &words("One file to back up", "Postgres"),
            MON,
        )
        .unwrap();
        // The same words are an edit, not a change of mind.
        let same = change_decision(&db, &old.id, "use sqlite for storage", &words("", ""), MON);
        assert!(same.is_err());
        // Wording close to the old one is still a new decision.
        let new = change_decision(
            &db,
            &old.id,
            "Use SQLite for storage with encryption",
            &words("Client asked for it", ""),
            MON + 10,
        )
        .unwrap();
        assert_ne!(new.id, old.id);
        assert_eq!(new.reason.as_deref(), Some("Client asked for it"));
        assert_eq!(new.ruled_out, None);
        let old = reload(&db, &old);
        assert_eq!(old.status, "superseded");
        assert_eq!(old.superseded_by.as_deref(), Some(new.id.as_str()));
        assert_eq!(old.changed_at, Some(MON + 10));
        assert_eq!(old.reason.as_deref(), Some("One file to back up"));
        assert!(change_decision(&db, &old.id, "Use Postgres", &words("", ""), MON).is_err());

        // Forgetting the new one doesn't bring back a choice the user left.
        apply_user_action(&db, &new.id, UserAction::Forget, MON + 20).unwrap();
        assert_eq!(reload(&db, &old).status, "superseded");
        // Neither does activity that looks like the old one.
        infer(
            &db,
            "later",
            MON + DAY,
            ClaimKind::Decision,
            "Use SQLite for storage",
        );
        assert_eq!(reload(&db, &old).status, "superseded");
        // The user's own word does.
        let again = add_user_item(
            &db,
            "Memoprism",
            MemoryKind::Decision,
            "Use SQLite for storage",
            MON + 2 * DAY,
        )
        .unwrap();
        assert_eq!((again.id, again.changed_at), (old.id.clone(), None));
        assert_eq!(reload(&db, &old).status, "current");
        // Deleting an item takes its details with it.
        apply_user_action(&db, &old.id, UserAction::Forget, MON + 3 * DAY).unwrap();
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM project_decision_details"),
            0
        );
    }

    #[test]
    fn going_back_to_an_earlier_decision_makes_that_one_current() {
        let db = database();
        let first = infer(&db, "a", MON, ClaimKind::Decision, "Use SQLite for storage");
        let second =
            change_decision(&db, &first.id, "Use Postgres", &words("Scale", ""), MON + 1).unwrap();
        // What Memoprism inferred and the user changed is their history now.
        assert_eq!(reload(&db, &first).provenance, Provenance::UserConfirmed);
        let back = change_decision(
            &db,
            &second.id,
            "Use SQLite for storage",
            &words("Simpler", "Postgres"),
            MON + 2,
        )
        .unwrap();
        assert_eq!(back.id, first.id);
        assert_eq!((back.status.as_str(), back.changed_at), ("current", None));
        assert_eq!(back.reason.as_deref(), Some("Simpler"));
        let second = reload(&db, &second);
        assert_eq!(second.status, "superseded");
        assert_eq!(second.superseded_by, Some(back.id));
    }

    #[test]
    fn an_item_citing_a_now_blocked_screen_segment_is_hidden() {
        let db = database();
        let (stored, event) = session(&db, "collector", MON);
        db.conn()
            .execute(
                "INSERT INTO screen_segments(started_at,ended_at,apps,title,summary,artifacts,actions,model,created_at)
                 VALUES(?1,?2,'[\"Figma\"]','Mockups','Reviewed the collector mockups.','[]','[]','m',?2)",
                params![MON - 500, MON - 100],
            )
            .unwrap();
        let segment = count(&db, "SELECT MAX(id) FROM screen_segments");
        let text = "Collector settings page has two tabs";
        let summary = ValidatedSummary {
            claims: vec![ValidatedClaim {
                segment_ids: vec![segment],
                evidence: vec!["E1".into(), "M1".into()],
                ..claim(ClaimKind::Finding, text, event)
            }],
            ..Default::default()
        };
        apply_session_summary(&db.conn(), &stored, &summary, &[], MON).unwrap();
        let item = find(&db, MemoryKind::Finding, text).expect("stored");
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_evidence WHERE ref_kind='segment'"
            ),
            1
        );
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Figma".into()];
            Ok(())
        })
        .unwrap();
        // The cited event (Code) is still allowed; the segment is not.
        assert!(find(&db, MemoryKind::Finding, text).is_none());
        assert!(item_by_id(&db, &item.id).unwrap().is_none());
    }

    #[test]
    fn evidence_opens_in_activity_only_while_exclusions_allow_it() {
        let db = database();
        let (stored, event) = session(&db, "collector", MON);
        let text = "Collector settings page has two tabs";
        let summary = ValidatedSummary {
            claims: vec![claim(ClaimKind::Finding, text, event)],
            ..Default::default()
        };
        apply_session_summary(&db.conn(), &stored, &summary, &[], MON).unwrap();
        let item = find(&db, MemoryKind::Finding, text).expect("stored");
        let occurred_at = count(
            &db,
            &format!("SELECT occurred_at FROM activity_events WHERE id={event}"),
        );
        assert_eq!(item.evidence[0].at, Some(occurred_at));
        // A confirmed item outlives an exclusion; the way to its activity does not.
        db.conn()
            .execute(
                "UPDATE project_memory_items SET provenance='user_confirmed' WHERE id=?1",
                [&item.id],
            )
            .unwrap();
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Code".into()];
            Ok(())
        })
        .unwrap();
        let item = find(&db, MemoryKind::Finding, text).expect("confirmed");
        assert!(item.evidence.iter().all(|reference| reference.at.is_none()));
    }

    #[test]
    fn concurrent_reports_with_one_request_id_store_once() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        {
            let db = Database::open(&path).unwrap();
            let profile = ProfileDocument {
                active_projects: vec!["Memoprism".into()],
                ..Default::default()
            };
            db.commit_profile_refresh(&profile, &[], "2026-12-21", "manual", None)
                .unwrap();
            // On a fresh install the model's projects are suggestions; agents
            // can report on a project only once the user accepts it.
            let suggested = crate::project_registry::list_projects(&db, false).unwrap();
            assert_eq!(suggested[0].status, "suggested");
            crate::project_registry::accept_suggestion(&db, &suggested[0].id).unwrap();
        }
        let body = AgentReport {
            completed: vec!["Wrote the collector tests".into()],
            ..Default::default()
        };
        let barrier = std::sync::Barrier::new(4);
        let outcomes = std::thread::scope(|scope| {
            let handles = (0..4)
                .map(|_| {
                    // Separate connections, as the app and the stdio MCP
                    // server have.
                    let db = Database::open(&path).unwrap();
                    let (barrier, body) = (&barrier, &body);
                    scope.spawn(move || {
                        barrier.wait();
                        apply_agent_report(&db, &agent(), "Memoprism", body, "req-1", MON)
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(
            outcomes.iter().filter(|outcome| !outcome.duplicate).count(),
            1
        );
        let db = Database::open(&path).unwrap();
        assert_eq!(count(&db, "SELECT COUNT(*) FROM agent_project_reports"), 1);
        // A retry stays a duplicate even if the report would now be refused.
        let retry = apply_agent_report(&db, &agent(), "Unknown", &body, "req-1", MON).unwrap();
        assert!(retry.duplicate);
    }

    #[test]
    fn an_agent_report_cannot_resolve_an_inferred_blocker() {
        let db = database();
        // Monday: a session shows the login redirect loop failing.
        let blocker = infer(
            &db,
            "mon",
            MON,
            ClaimKind::Blocker,
            "Login redirect loop fails on token refresh",
        );
        assert_eq!(blocker.status, "open");
        assert_eq!(blocker.provenance, Provenance::Inferred);
        assert!(blocker
            .evidence
            .iter()
            .any(|evidence| evidence.ref_kind == "event" && !evidence.model_derived));
        assert!(blocker
            .evidence
            .iter()
            .any(|evidence| evidence.ref_kind == "session"));

        // Wednesday: the agent reports the fix and passing tests.
        let outcome = report(
            &db,
            "req-wed",
            MON + 2 * DAY,
            AgentReport {
                summary: Some("Fixed the redirect loop.".into()),
                completed: vec![
                    "Fixed the login redirect loop".into(),
                    "Auth tests pass".into(),
                ],
                ..Default::default()
            },
        );
        assert!(!outcome.duplicate);
        // Resolving what activity showed needs the user: the agent's
        // completion is stored as conflicting with the blocker instead.
        assert_eq!(outcome.changes.resolved, 0);
        let still = reload(&db, &blocker);
        assert_eq!(still.status, "open");
        assert_eq!(still.resolved_by, None);
        assert_eq!(still.provenance, Provenance::Inferred);
        let fix = find(&db, MemoryKind::Completed, "Fixed the login redirect loop").unwrap();
        assert_eq!(fix.conflicts_with.as_deref(), Some(blocker.id.as_str()));
        assert_eq!(fix.provenance, Provenance::AgentReported);
        assert_eq!(fix.source_agent_name.as_deref(), Some("Claude Code"));
        assert_eq!(
            fix.evidence[0].label.as_deref(),
            Some("Reported by Claude Code")
        );

        // The user resolving it is what closes it.
        apply_user_action(&db, &blocker.id, UserAction::Resolve, MON + 3 * DAY).unwrap();
        assert_eq!(reload(&db, &blocker).status, "resolved");

        // An agent still resolves its own open items.
        let own = report(
            &db,
            "req-own-open",
            MON + 3 * DAY,
            AgentReport {
                open_items: vec!["Session cookie expiry fails on Safari".into()],
                ..Default::default()
            },
        );
        assert_eq!(own.changes.created, 1);
        let open = find(
            &db,
            MemoryKind::Blocker,
            "Session cookie expiry fails on Safari",
        )
        .unwrap();
        let fixed = report(
            &db,
            "req-own-fix",
            MON + 4 * DAY,
            AgentReport {
                completed: vec!["Fixed session cookie expiry on Safari".into()],
                ..Default::default()
            },
        );
        assert_eq!(fixed.changes.resolved, 1);
        assert_eq!(reload(&db, &open).status, "resolved");

        // Deleting the report removes what only it supported.
        assert!(delete_agent_report(&db, &outcome.report_id).unwrap());
        assert!(!delete_agent_report(&db, &outcome.report_id).unwrap());
        assert!(find(&db, MemoryKind::Completed, "Fixed the login redirect loop").is_none());
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM agent_project_reports WHERE payload_json='{}'"
            ),
            1
        );
    }

    #[test]
    fn a_later_blocker_reopens_a_resolved_one() {
        let db = database();
        let blocker = infer(
            &db,
            "mon",
            MON,
            ClaimKind::Blocker,
            "Login redirect loop fails",
        );
        infer(
            &db,
            "tue",
            MON + DAY,
            ClaimKind::Completed,
            "Fixed the login redirect loop",
        );
        assert_eq!(reload(&db, &blocker).status, "resolved");
        // Older evidence of the failure does not reopen it…
        infer(
            &db,
            "sun",
            MON - DAY,
            ClaimKind::Blocker,
            "Login redirect loop fails",
        );
        assert_eq!(reload(&db, &blocker).status, "resolved");
        // …newer evidence does.
        infer(
            &db,
            "fri",
            MON + 4 * DAY,
            ClaimKind::Blocker,
            "Login redirect loop failing",
        );
        assert_eq!(reload(&db, &blocker).status, "open");
    }

    #[test]
    fn a_reversed_decision_supersedes_the_earlier_one() {
        let db = database();
        let sqlite = infer(
            &db,
            "mon",
            MON,
            ClaimKind::Decision,
            "Store sessions in SQLite",
        );
        let postgres = infer(
            &db,
            "tue",
            MON + DAY,
            ClaimKind::Decision,
            "Store sessions in Postgres",
        );
        let sqlite = reload(&db, &sqlite);
        assert_eq!(sqlite.status, "superseded");
        assert_eq!(sqlite.superseded_by.as_deref(), Some(postgres.id.as_str()));
        assert_eq!(reload(&db, &postgres).status, "current");
        // A late-processed older decision does not replace the newer one.
        let mysql = infer(
            &db,
            "sun",
            MON - DAY,
            ClaimKind::Decision,
            "Store sessions in MySQL",
        );
        assert_eq!(reload(&db, &mysql).status, "superseded");
        assert_eq!(reload(&db, &postgres).status, "current");
        // The same decision restated merges instead of duplicating.
        infer(
            &db,
            "wed",
            MON + 2 * DAY,
            ClaimKind::Decision,
            "Store the sessions in Postgres",
        );
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_items WHERE status='current'"
            ),
            1
        );
        // Unrelated decisions stay current side by side.
        infer(
            &db,
            "thu",
            MON + 3 * DAY,
            ClaimKind::Decision,
            "Ship the updater with Sparkle",
        );
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_items WHERE status='current'"
            ),
            2
        );
    }

    #[test]
    fn deleting_an_agent_report_restores_what_it_superseded() {
        let db = database();
        report(
            &db,
            "req-0",
            MON,
            AgentReport {
                decisions: vec!["Store sessions in SQLite".into()],
                ..Default::default()
            },
        );
        let sqlite = find(&db, MemoryKind::Decision, "Store sessions in SQLite").unwrap();
        let outcome = report(
            &db,
            "req-1",
            MON + DAY,
            AgentReport {
                decisions: vec!["Store sessions in Postgres".into()],
                ..Default::default()
            },
        );
        assert_eq!(outcome.changes.superseded, 1);
        assert_eq!(reload(&db, &sqlite).status, "superseded");
        delete_agent_report(&db, &outcome.report_id).unwrap();
        assert_eq!(reload(&db, &sqlite).status, "current");
        assert_eq!(reload(&db, &sqlite).superseded_by, None);
    }

    #[test]
    fn what_the_user_confirmed_is_never_overwritten() {
        let db = database();
        let decision = add_user_item(
            &db,
            "memoprism",
            MemoryKind::Decision,
            "Store sessions in SQLite",
            MON,
        )
        .unwrap();
        assert_eq!(decision.provenance, Provenance::UserConfirmed);
        assert_eq!(decision.certainty, Certainty::High);
        let inferred = infer(
            &db,
            "tue",
            MON + DAY,
            ClaimKind::Decision,
            "Store sessions in Postgres",
        );
        assert_eq!(reload(&db, &decision).status, "current");
        assert_eq!(
            reload(&db, &inferred).conflicts_with.as_deref(),
            Some(decision.id.as_str())
        );
        let outcome = report(
            &db,
            "req-1",
            MON + 2 * DAY,
            AgentReport {
                decisions: vec!["Store sessions in SQLite".into()],
                ..Default::default()
            },
        );
        assert_eq!(outcome.changes.skipped, 1);
        let unchanged = reload(&db, &decision);
        assert_eq!(unchanged.text, "Store sessions in SQLite");
        assert_eq!(unchanged.provenance, Provenance::UserConfirmed);
        assert!(unchanged.evidence.is_empty(), "agents leave it alone");

        // A user-confirmed open question is not resolved by an agent.
        let question = add_user_item(
            &db,
            "Memoprism",
            MemoryKind::OpenQuestion,
            "Does the updater need notarization",
            MON,
        )
        .unwrap();
        report(
            &db,
            "req-2",
            MON + 3 * DAY,
            AgentReport {
                completed: vec!["Updater notarization done".into()],
                ..Default::default()
            },
        );
        assert_eq!(reload(&db, &question).status, "open");
        let done = find(&db, MemoryKind::Completed, "Updater notarization done").unwrap();
        assert_eq!(done.conflicts_with.as_deref(), Some(question.id.as_str()));
        // Nothing an agent sends is user-confirmed.
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_items WHERE provenance='user_confirmed'"
            ),
            2
        );
    }

    #[test]
    fn disputed_and_forgotten_items_are_never_inferred_again() {
        let db = database();
        let finding = infer(
            &db,
            "mon",
            MON,
            ClaimKind::Finding,
            "Login uses cookie sessions",
        );
        let disputed = apply_user_action(&db, &finding.id, UserAction::Dispute, MON + 1)
            .unwrap()
            .unwrap();
        assert_eq!(disputed.status, "disputed");
        let (stored, event) = session(&db, "tue", MON + DAY);
        let again = ValidatedSummary {
            claims: vec![
                claim(ClaimKind::Finding, "Login uses cookie sessions", event),
                claim(ClaimKind::Finding, "Login uses the cookie sessions", event),
            ],
            ..Default::default()
        };
        let changes = apply_session_summary(&db.conn(), &stored, &again, &[], MON + DAY).unwrap();
        assert_eq!((changes.created, changes.skipped), (0, 2));
        assert_eq!(reload(&db, &finding).status, "disputed");
        assert!(!items_for_projects(&db, &["memoprism".into()], false)
            .unwrap()
            .iter()
            .any(|item| item.id == finding.id));

        let other = infer(
            &db,
            "wed",
            MON + 2 * DAY,
            ClaimKind::Finding,
            "Settings sync is manual",
        );
        assert_eq!(
            apply_user_action(&db, &other.id, UserAction::Forget, MON + 2 * DAY).unwrap(),
            None
        );
        assert!(item_by_id(&db, &other.id).unwrap().is_none());
        assert_eq!(
            count(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM project_memory_evidence WHERE item_id='{}'",
                    other.id
                )
            ),
            0
        );
        let (stored, event) = session(&db, "thu", MON + 3 * DAY);
        let changes = apply_session_summary(
            &db.conn(),
            &stored,
            &ValidatedSummary {
                claims: vec![claim(ClaimKind::Finding, "Settings sync is manual", event)],
                ..Default::default()
            },
            &[],
            MON + 3 * DAY,
        )
        .unwrap();
        assert_eq!(changes.created, 0);
        let outcome = report(
            &db,
            "req-1",
            MON + 3 * DAY,
            AgentReport {
                constraints: vec![],
                completed: vec![],
                decisions: vec![],
                open_items: vec![],
                resolved: vec![],
                summary: None,
            },
        );
        assert_eq!(outcome.changes, MemoryChanges::default());
        // The user may still say it themselves.
        let added = add_user_item(
            &db,
            "Memoprism",
            MemoryKind::Finding,
            "Settings sync is manual",
            MON + 4 * DAY,
        )
        .unwrap();
        assert_eq!(added.provenance, Provenance::UserConfirmed);
    }

    #[test]
    fn user_actions_confirm_edit_resolve_and_reopen() {
        let db = database();
        let question = infer(
            &db,
            "mon",
            MON,
            ClaimKind::OpenQuestion,
            "Which updater framework",
        );
        let confirmed = apply_user_action(&db, &question.id, UserAction::Confirm, MON + 1)
            .unwrap()
            .unwrap();
        assert_eq!(confirmed.provenance, Provenance::UserConfirmed);
        assert_eq!(confirmed.certainty, Certainty::High);
        let edited = apply_user_action(
            &db,
            &question.id,
            UserAction::Edit("Which updater framework fits notarization".into()),
            MON + 2,
        )
        .unwrap()
        .unwrap();
        assert!(edited.user_edited);
        assert_eq!(edited.text, "Which updater framework fits notarization");
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM project_memory_tombstones"),
            1,
            "the old wording is not inferred again"
        );
        assert!(apply_user_action(
            &db,
            &question.id,
            UserAction::Edit("/Users/me/secret password=1".into()),
            MON + 3
        )
        .is_err());
        let resolved = apply_user_action(&db, &question.id, UserAction::Resolve, MON + 4)
            .unwrap()
            .unwrap();
        assert_eq!(resolved.status, "resolved");
        let reopened = apply_user_action(&db, &question.id, UserAction::Reopen, MON + 5)
            .unwrap()
            .unwrap();
        assert_eq!(reopened.status, "open");
        let finding = infer(
            &db,
            "tue",
            MON + DAY,
            ClaimKind::Finding,
            "Sparkle supports delta updates",
        );
        assert!(apply_user_action(&db, &finding.id, UserAction::Resolve, MON + DAY).is_err());
        assert!(apply_user_action(&db, "missing", UserAction::Confirm, MON).is_err());
        assert!(add_user_item(&db, "Unknown", MemoryKind::Fact, "Anything", MON).is_err());
    }

    #[test]
    fn open_items_go_stale_after_three_weeks_without_support() {
        let db = database();
        let blocker = infer(
            &db,
            "mon",
            MON,
            ClaimKind::Blocker,
            "Notarization fails in CI",
        );
        let pinned = add_user_item(
            &db,
            "Memoprism",
            MemoryKind::OpenQuestion,
            "Should the updater run in background",
            MON,
        )
        .unwrap();
        assert_eq!(mark_stale(&db.conn(), MON + 20 * DAY).unwrap(), 0);
        assert_eq!(mark_stale(&db.conn(), MON + 22 * DAY).unwrap(), 1);
        assert_eq!(reload(&db, &blocker).status, "stale");
        assert_eq!(reload(&db, &pinned).status, "open");
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_items WHERE status='abandoned'"
            ),
            0
        );
        // Stale items are still shown, and new support reopens them.
        assert!(items_for_projects(&db, &["memoprism".into()], false)
            .unwrap()
            .iter()
            .any(|item| item.id == blocker.id));
        infer(
            &db,
            "later",
            MON + 23 * DAY,
            ClaimKind::Blocker,
            "Notarization fails in CI",
        );
        assert_eq!(reload(&db, &blocker).status, "open");
    }

    #[test]
    fn newer_objectives_make_older_inferred_ones_historical() {
        let db = database();
        let objective = |event: i64, text: &str, at: i64| {
            record_and_apply(
                &db.conn(),
                &Candidate {
                    keys: &["memoprism".into()],
                    kind: MemoryKind::Objective,
                    text,
                    provenance: Provenance::Inferred,
                    certainty: Certainty::Low,
                    reasoning: None,
                    agent: None,
                    support_at: at,
                    evidence: vec![("event", event.to_string(), false)],
                    relates_to: &[],
                    may_create: true,
                },
                at,
                &mut MemoryChanges::default(),
            )
            .unwrap();
        };
        let event = event_at(&db, MON, "notes");
        objective(event, "Ship the auth rewrite", MON);
        objective(event, "Prepare the updater release", MON + DAY);
        let first = find(&db, MemoryKind::Objective, "Ship the auth rewrite").unwrap();
        let second = find(&db, MemoryKind::Objective, "Prepare the updater release").unwrap();
        assert_eq!(first.status, "historical");
        assert_eq!(second.status, "current");

        let mine = add_user_item(
            &db,
            "Memoprism",
            MemoryKind::Objective,
            "Launch the beta",
            MON + 2 * DAY,
        )
        .unwrap();
        assert_eq!(reload(&db, &second).status, "historical");
        objective(event, "Polish onboarding screens", MON + 3 * DAY);
        assert_eq!(reload(&db, &mine).status, "current", "never demoted");
        let polish = find(&db, MemoryKind::Objective, "Polish onboarding screens").unwrap();
        assert_eq!(polish.conflicts_with.as_deref(), Some(mine.id.as_str()));
    }

    #[test]
    fn reconcile_after_an_event_purge_keeps_only_agent_and_user_items() {
        let db = database();
        let inferred = infer(
            &db,
            "mon",
            MON,
            ClaimKind::Finding,
            "Login uses cookie sessions",
        );
        let blocker = infer(
            &db,
            "mon2",
            MON,
            ClaimKind::Blocker,
            "Tray icon fails to render",
        );
        // Reported later, so still inside the retention window below.
        report(
            &db,
            "req-1",
            MON + 15 * DAY,
            AgentReport {
                decisions: vec!["Adopt Sparkle for updates".into()],
                constraints: vec!["Tray icon must be monochrome".into()],
                ..Default::default()
            },
        );
        let user = add_user_item(
            &db,
            "Memoprism",
            MemoryKind::Fact,
            "Beta ships in January",
            MON,
        )
        .unwrap();
        // A user completion resolved the inferred blocker.
        let fixed = add_user_item(
            &db,
            "Memoprism",
            MemoryKind::Completed,
            "Fixed tray icon rendering",
            MON + DAY,
        )
        .unwrap();
        assert_eq!(
            reload(&db, &blocker).resolved_by.as_deref(),
            Some(fixed.id.as_str())
        );

        // Retention removes every event (and so every session).
        db.purge_expired(MON + 40 * DAY, true).unwrap();
        assert!(item_by_id(&db, &inferred.id).unwrap().is_none());
        assert!(item_by_id(&db, &blocker.id).unwrap().is_none());
        assert!(find(&db, MemoryKind::Decision, "Adopt Sparkle for updates").is_some());
        assert!(find(&db, MemoryKind::Constraint, "Tray icon must be monochrome").is_some());
        assert!(item_by_id(&db, &user.id).unwrap().is_some());
        assert!(item_by_id(&db, &fixed.id).unwrap().is_some());
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_evidence WHERE ref_kind IN ('event','session')"
            ),
            0
        );
    }

    fn evidence_kinds(db: &Database, id: &str) -> Vec<String> {
        let conn = db.conn();
        let mut statement = conn
            .prepare(
                "SELECT DISTINCT ref_kind FROM project_memory_evidence WHERE item_id=?1 ORDER BY 1",
            )
            .unwrap();
        let rows = statement.query_map([id], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    }

    fn delete_activity(db: &Database) {
        db.conn()
            .execute("DELETE FROM activity_events", [])
            .unwrap();
        crate::intelligence::reconcile(&db.conn()).unwrap();
    }

    #[test]
    fn a_summary_stores_no_blocker_or_question() {
        let db = database();
        let (stored, event) = session(&db, "mon", MON);
        let summary = ValidatedSummary {
            claims: vec![
                claim(ClaimKind::Blocker, "Login redirect loop fails", event),
                claim(ClaimKind::OpenQuestion, "Which updater to use?", event),
                claim(ClaimKind::Finding, "Login uses cookie sessions", event),
            ],
            ..Default::default()
        };
        let changes = apply_session_summary(&db.conn(), &stored, &summary, &[], MON).unwrap();
        assert_eq!(changes.created, 1);
        let kinds = items_for_projects(&db, &["memoprism".into()], true)
            .unwrap()
            .into_iter()
            .map(|item| item.kind)
            .collect::<Vec<_>>();
        assert_eq!(kinds, [MemoryKind::Finding]);
    }

    #[test]
    fn an_agent_saying_what_was_guessed_makes_it_its_own() {
        for (guess, said) in [
            ("Login redirect loop fails", "Login redirect loop fails"),
            (
                "Login redirect loop fails",
                "The login redirect loop fails often",
            ),
            (
                "ログインのリダイレクトが error で止まる",
                "ログインのリダイレクトが error で止まる",
            ),
        ] {
            let db = database();
            let blocker = infer(&db, "mon", MON, ClaimKind::Blocker, guess);
            db.conn()
                .execute(
                    "UPDATE project_memory_items SET status='stale',reasoning='A guess.'",
                    [],
                )
                .unwrap();
            assert!(reload(&db, &blocker).is_retired_guess());
            let outcome = report(
                &db,
                "req-1",
                MON + DAY,
                AgentReport {
                    open_items: vec![said.into()],
                    ..Default::default()
                },
            );
            assert_eq!(outcome.changes.created, 1, "{said}");
            let theirs = reload(&db, &blocker);
            assert_eq!(theirs.text, said);
            assert_eq!(theirs.dedupe_key, dedupe_key(said));
            assert_eq!(theirs.provenance, Provenance::AgentReported);
            assert_eq!(theirs.source_agent_name.as_deref(), Some("Claude Code"));
            assert_eq!((theirs.status.as_str(), theirs.reasoning), ("open", None));
            assert_eq!(theirs.created_at, MON + DAY);
            assert_eq!(theirs.last_supported_at, MON + DAY);
            assert_eq!(evidence_kinds(&db, &blocker.id), ["agent_report"]);
            // It no longer rests on that activity…
            delete_activity(&db);
            assert_eq!(reload(&db, &blocker).text, said);
            // …only on the report.
            assert!(delete_agent_report(&db, &outcome.report_id).unwrap());
            assert!(item_by_id(&db, &blocker.id).unwrap().is_none());
        }
    }

    #[test]
    fn a_guess_never_stands_in_for_what_an_agent_already_said() {
        let db = database();
        report(
            &db,
            "req-1",
            MON,
            AgentReport {
                open_items: vec!["Login redirect loop fails on refresh".into()],
                ..Default::default()
            },
        );
        let own = find(
            &db,
            MemoryKind::Blocker,
            "Login redirect loop fails on refresh",
        )
        .unwrap();
        db.conn()
            .execute(
                "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                   status,certainty,created_at,last_supported_at,updated_at)
                 VALUES('guess','memoprism','blocker','Login redirect loop fails often',?1,'inferred',
                   'open','low',1,1,1)",
                [dedupe_key("Login redirect loop fails often")],
            )
            .unwrap();
        report(
            &db,
            "req-2",
            MON + DAY,
            AgentReport {
                open_items: vec!["Login redirect loop fails".into()],
                ..Default::default()
            },
        );
        assert_eq!(reload(&db, &own).last_supported_at, MON + DAY);
        let guess = item_by_id(&db, "guess").unwrap().unwrap();
        assert!(guess.is_retired_guess(), "{guess:?}");
    }

    #[test]
    fn a_user_typing_what_was_guessed_makes_it_their_own() {
        let db = database();
        let question = infer(
            &db,
            "mon",
            MON,
            ClaimKind::OpenQuestion,
            "Which updater framework?",
        );
        db.conn()
            .execute(
                "UPDATE project_memory_items SET status='resolved',reasoning='A guess.'",
                [],
            )
            .unwrap();
        let mine = add_user_item(
            &db,
            "Memoprism",
            MemoryKind::OpenQuestion,
            "Which updater framework",
            MON + DAY,
        )
        .unwrap();
        assert_eq!(mine.id, question.id);
        assert_eq!(mine.text, "Which updater framework");
        assert_eq!(mine.provenance, Provenance::UserConfirmed);
        assert_eq!((mine.status.as_str(), mine.reasoning), ("open", None));
        assert_eq!(mine.created_at, MON + DAY);
        assert!(evidence_kinds(&db, &mine.id).is_empty());
        delete_activity(&db);
        assert!(item_by_id(&db, &mine.id).unwrap().is_some());
        // Rewording a guess keeps nothing of it either.
        let blocker = infer(
            &db,
            "tue",
            MON + DAY,
            ClaimKind::Blocker,
            "Signing fails in CI",
        );
        let edited = apply_user_action(
            &db,
            &blocker.id,
            UserAction::Edit("Signing needs a new certificate".into()),
            MON + 2 * DAY,
        )
        .unwrap()
        .unwrap();
        assert!(!edited.is_retired_guess());
        assert!(evidence_kinds(&db, &blocker.id).is_empty());
    }

    #[test]
    fn only_the_users_own_word_makes_a_guess_theirs() {
        let db = database();
        let guess = |name: &str, text: &str| infer(&db, name, MON, ClaimKind::Blocker, text);
        let act = |item: &MemoryItem, action: UserAction| {
            apply_user_action(&db, &item.id, action, MON + DAY).unwrap()
        };
        // Clearing one away does not confirm it was ever true.
        let resolved = act(&guess("a", "Signing fails in CI"), UserAction::Resolve).unwrap();
        assert_eq!(resolved.status, "resolved");
        assert_eq!(resolved.provenance, Provenance::Inferred);
        assert!(resolved.is_retired_guess());
        let disputed = act(&guess("b", "Tray icon renders black"), UserAction::Dispute).unwrap();
        assert!(disputed.is_retired_guess());
        for (name, text, action) in [
            ("c", "Updater cannot find the feed", UserAction::Confirm),
            ("d", "Menu crash after sleep", UserAction::Reopen),
        ] {
            let kept = act(&guess(name, text), action).unwrap();
            assert_eq!(kept.provenance, Provenance::UserConfirmed);
            assert!(!kept.is_retired_guess());
        }
        // A user's own blocker keeps being theirs when resolved.
        let own =
            add_user_item(&db, "Memoprism", MemoryKind::Blocker, "Legal review", MON).unwrap();
        let own = act(&own, UserAction::Resolve).unwrap();
        assert_eq!(own.provenance, Provenance::UserConfirmed);

        // A forgotten guess stays gone, whoever but the user says it.
        let gone = guess("e", "Export fails on large files");
        assert!(act(&gone, UserAction::Forget).is_none());
        let outcome = report(
            &db,
            "req-1",
            MON + 2 * DAY,
            AgentReport {
                open_items: vec!["Export fails on large files".into()],
                ..Default::default()
            },
        );
        assert_eq!((outcome.changes.created, outcome.changes.skipped), (0, 1));
        assert!(find(&db, MemoryKind::Blocker, "Export fails on large files").is_none());
    }

    #[test]
    fn a_model_completion_closes_nothing_an_agent_or_the_user_opened() {
        let db = database();
        report(
            &db,
            "req-1",
            MON,
            AgentReport {
                open_items: vec!["Login redirect loop fails".into()],
                ..Default::default()
            },
        );
        let agents = find(&db, MemoryKind::Blocker, "Login redirect loop fails").unwrap();
        let mine = add_user_item(
            &db,
            "Memoprism",
            MemoryKind::Blocker,
            "Signing fails in CI",
            MON,
        )
        .unwrap();
        let done = infer(
            &db,
            "tue",
            MON + DAY,
            ClaimKind::Completed,
            "Fixed the login redirect loop",
        );
        assert_eq!(done.conflicts_with.as_deref(), Some(agents.id.as_str()));
        infer(
            &db,
            "wed",
            MON + DAY,
            ClaimKind::Completed,
            "Signing fixed in CI",
        );
        assert_eq!(reload(&db, &agents).status, "open");
        assert_eq!(reload(&db, &mine).status, "open");
        // An agent opening something the model already saw finished.
        infer(
            &db,
            "thu",
            MON + 3 * DAY,
            ClaimKind::Completed,
            "Fixed the tray icon rendering",
        );
        report(
            &db,
            "req-2",
            MON + 2 * DAY,
            AgentReport {
                open_items: vec!["Tray icon rendering fails".into()],
                ..Default::default()
            },
        );
        let tray = find(&db, MemoryKind::Blocker, "Tray icon rendering fails").unwrap();
        assert_eq!(tray.status, "open");
        // The agent's own word closes its own item, also where the model said
        // the same before.
        let outcome = report(
            &db,
            "req-3",
            MON + 4 * DAY,
            AgentReport {
                completed: vec!["Fixed the login redirect loop".into()],
                ..Default::default()
            },
        );
        assert_eq!(outcome.changes.resolved, 1);
        assert_eq!(reload(&db, &agents).status, "resolved");
    }

    #[test]
    fn the_model_is_not_told_its_own_guesses() {
        let db = database();
        for index in 0..PROMPT_KNOWN * 3 {
            infer(
                &db,
                &format!("guess-{index}"),
                MON + DAY + index as i64,
                ClaimKind::Blocker,
                &format!("Widget{index} build fails"),
            );
        }
        db.conn()
            .execute(
                "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                   status,certainty,created_at,last_supported_at,updated_at)
                 VALUES('goal','memoprism','objective','Ship the beta','beta ship','inferred',
                   'current','low',?1,?1,?1)",
                [MON + 2 * DAY],
            )
            .unwrap();
        add_user_item(&db, "Memoprism", MemoryKind::Blocker, "Legal review", MON).unwrap();
        add_user_item(&db, "Memoprism", MemoryKind::Decision, "Use SQLite", MON).unwrap();
        report(
            &db,
            "req-1",
            MON + 1,
            AgentReport {
                open_items: vec!["Which signing identity to use".into()],
                ..Default::default()
            },
        );
        let rules = Exclusions::default();
        let known = known_lines(&db.conn(), "memoprism", &rules).unwrap();
        let mut texts = known
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>();
        texts.sort();
        assert_eq!(
            texts,
            [
                "Legal review",
                "Use SQLite",
                "Which signing identity to use"
            ]
        );
    }

    #[test]
    fn session_labels_do_not_give_one_window_the_whole_time() {
        let db = database();
        let finding = infer(
            &db,
            "mon",
            MON,
            ClaimKind::Finding,
            "Pricing has three boards",
        );
        let facts = serde_json::json!({
            "headline":"Used Figma for 2 h.","files":[],"pages":[],"searches":[],
            "apps":[{"name":"Figma","seconds":7200}],"workspaces":[],"segmentIds":[],
            "interruptionSeconds":0,
            "windows":[
                {"app":"Figma","title":"Pricing v2","seconds":2700,"document":true,"eventIds":[1]},
                {"app":"Figma","title":"Pricing v3","seconds":2700,"document":true,"eventIds":[1]}
            ]
        });
        db.conn()
            .execute(
                "UPDATE work_sessions SET facts_json=?1,active_seconds=7200",
                [facts.to_string()],
            )
            .unwrap();
        let label = reload(&db, &finding)
            .evidence
            .into_iter()
            .find(|evidence| evidence.ref_kind == "session")
            .and_then(|evidence| evidence.label);
        assert_eq!(
            label.as_deref(),
            Some("2 h session, including \"Pricing v2\" and \"Pricing v3\" in Figma.")
        );
    }

    #[test]
    fn an_agent_repeating_an_inferred_item_only_adds_evidence() {
        let db = database();
        let finding = infer(
            &db,
            "mon",
            MON,
            ClaimKind::Completed,
            "Shipped the tray menu",
        );
        let outcome = report(
            &db,
            "req-1",
            MON + DAY,
            AgentReport {
                completed: vec!["Shipped the tray menu".into()],
                ..Default::default()
            },
        );
        assert_eq!((outcome.changes.created, outcome.changes.merged), (0, 1));
        // The agent's support is evidence; the item stays Memoprism's inference,
        // with its own source and support time.
        let supported = reload(&db, &finding);
        assert_eq!(supported.provenance, Provenance::Inferred);
        assert_eq!(supported.source_agent, None);
        assert_eq!(supported.source_agent_name, None);
        assert_eq!(supported.last_supported_at, finding.last_supported_at);
        assert_eq!(supported.evidence.len(), 3);
        assert!(supported
            .evidence
            .iter()
            .any(|evidence| evidence.ref_kind == "agent_report"));
        delete_agent_report(&db, &outcome.report_id).unwrap();
        let back = reload(&db, &finding);
        assert_eq!(back.provenance, Provenance::Inferred);
        assert_eq!(back.evidence.len(), 2);
    }

    #[test]
    fn agent_reports_are_idempotent_validated_and_sanitized() {
        let db = database();
        let body = AgentReport {
            summary: Some("Worked on notarization".into()),
            open_items: vec![
                "Notarization fails with error 65".into(),
                "Which signing identity to use".into(),
                "Ask about Slack integration".into(),
                "password=hunter2".into(),
            ],
            constraints: vec!["Logs live in /Users/me/Library/Logs/memoprism".into()],
            ..Default::default()
        };
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Slack".into()];
            Ok(())
        })
        .unwrap();
        let first = report(&db, "req-1", MON, body.clone());
        assert_eq!(first.rejected, 2);
        assert_eq!(first.changes.created, 3);
        let second = report(&db, "req-1", MON + 1, body.clone());
        assert!(second.duplicate);
        assert_eq!(second.report_id, first.report_id);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM agent_project_reports"), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM project_memory_items"), 3);
        assert!(find(&db, MemoryKind::Blocker, "Notarization fails with error 65").is_some());
        assert!(find(
            &db,
            MemoryKind::OpenQuestion,
            "Which signing identity to use"
        )
        .is_some());
        let constraint = items_for_projects(&db, &["memoprism".into()], false)
            .unwrap()
            .into_iter()
            .find(|item| item.kind == MemoryKind::Constraint)
            .unwrap();
        assert!(!constraint.text.contains("/Users/"), "{}", constraint.text);
        let payload: String = db
            .conn()
            .query_row(
                "SELECT payload_json FROM agent_project_reports",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            !payload.contains("hunter2")
                && !payload.contains("Slack")
                && !payload.contains("/Users/")
        );

        let other = AgentIdentity {
            client_id: "client-2".into(),
            client_name: "Cursor".into(),
        };
        assert!(apply_agent_report(&db, &other, "Memoprism", &body, "req-1", MON).is_err());
        assert!(apply_agent_report(&db, &agent(), "Unknown", &body, "req-2", MON).is_err());
        assert!(apply_agent_report(&db, &agent(), "Memoprism", &body, " ", MON).is_err());
        let too_many = AgentReport {
            completed: (0..11).map(|index| format!("Task {index} done")).collect(),
            ..Default::default()
        };
        assert!(apply_agent_report(&db, &agent(), "Memoprism", &too_many, "req-3", MON).is_err());
        let too_long = AgentReport {
            decisions: vec!["x".repeat(201)],
            ..Default::default()
        };
        assert!(apply_agent_report(&db, &agent(), "Memoprism", &too_long, "req-4", MON).is_err());
        let long_summary = AgentReport {
            summary: Some("y".repeat(501)),
            ..Default::default()
        };
        assert!(
            apply_agent_report(&db, &agent(), "Memoprism", &long_summary, "req-5", MON).is_err()
        );
        assert_eq!(count(&db, "SELECT COUNT(*) FROM agent_project_reports"), 1);
    }

    #[test]
    fn agent_reports_resolve_projects_by_alias() {
        let db = database();
        db.upsert_project_correction(&crate::models::UserCorrection {
            id: "rename".into(),
            kind: crate::models::CorrectionKind::ProjectRename,
            subject: "Memoprism Desktop".into(),
            target: Some("Memoprism".into()),
            created_at: MON,
            updated_at: MON,
            ..Default::default()
        })
        .unwrap();
        let projects = crate::projects::resolved(&db).unwrap();
        let name = projects.active[0].name.clone();
        assert_eq!(name, "Memoprism Desktop");
        let outcome = apply_agent_report(
            &db,
            &agent(),
            "memoprism",
            &AgentReport {
                decisions: vec!["Adopt Sparkle".into()],
                ..Default::default()
            },
            "req-1",
            MON,
        )
        .unwrap();
        assert_eq!(outcome.project_key, project_key(&name));
    }

    /// Stores a Code focus event at `at` and returns its id.
    fn event_at(db: &Database, at: i64, title: &str) -> i64 {
        let event = ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at + 300),
            duration_seconds: 300,
            app_name: "Terminal".into(),
            window_title: Some(title.into()),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        };
        db.insert_event(&event, &format!("{title}-{at}")).unwrap();
        count(db, "SELECT MAX(id) FROM activity_events")
    }

    #[test]
    fn support_time_is_when_the_cited_evidence_happened_not_the_session_end() {
        let db = database();
        // 10:05 the failure is seen in a session that is still running.
        let failure = event_at(&db, MON + 5 * 60, "cargo test: login redirect loop failed");
        let (mut stored, _) = session(&db, "morning", MON + 30 * 60);
        let summary = ValidatedSummary {
            claims: vec![claim(
                ClaimKind::Blocker,
                "Login redirect loop fails",
                failure,
            )],
            ..Default::default()
        };
        apply_claims(&db.conn(), &stored, &summary.claims, &[], MON + 30 * 60).unwrap();
        let blocker = find(&db, MemoryKind::Blocker, "Login redirect loop fails").unwrap();
        assert_eq!(blocker.last_supported_at, MON + 5 * 60);
        // 10:50 another session shows the fix.
        infer(
            &db,
            "fix",
            MON + 3_600,
            ClaimKind::Completed,
            "Fixed the login redirect loop",
        );
        assert_eq!(reload(&db, &blocker).status, "resolved");
        // The session runs until noon and is summarized again: the same
        // 10:05 failure does not reopen what was fixed at 11:00.
        stored.ended_at = MON + 2 * 3_600;
        apply_claims(&db.conn(), &stored, &summary.claims, &[], MON + 2 * 3_600).unwrap();
        let after = reload(&db, &blocker);
        assert_eq!(after.status, "resolved");
        assert_eq!(after.last_supported_at, MON + 5 * 60);
    }

    #[test]
    fn a_blocker_recorded_after_its_fix_is_resolved_whatever_the_order() {
        // Within one summary, the completion listed before the blocker.
        let db = database();
        let (stored, event) = session(&db, "mon", MON);
        let summary = ValidatedSummary {
            claims: vec![
                claim(ClaimKind::Completed, "Fixed the login redirect loop", event),
                claim(ClaimKind::Blocker, "Login redirect loop fails", event),
            ],
            ..Default::default()
        };
        let changes = apply_claims(&db.conn(), &stored, &summary.claims, &[], MON).unwrap();
        assert_eq!(changes.resolved, 1);
        let fix = find(&db, MemoryKind::Completed, "Fixed the login redirect loop").unwrap();
        let blocker = find(&db, MemoryKind::Blocker, "Login redirect loop fails").unwrap();
        assert_eq!(blocker.status, "resolved");
        assert_eq!(blocker.resolved_by.as_deref(), Some(fix.id.as_str()));

        // Across summaries: an older failure processed after the fix.
        let db = database();
        infer(
            &db,
            "tue",
            MON + DAY,
            ClaimKind::Completed,
            "Fixed the login redirect loop",
        );
        let late = infer(
            &db,
            "mon",
            MON,
            ClaimKind::Blocker,
            "Login redirect loop fails",
        );
        assert_eq!(late.status, "resolved");
        // A failure newer than the fix stays open.
        let db = database();
        infer(
            &db,
            "mon",
            MON,
            ClaimKind::Completed,
            "Fixed the login redirect loop",
        );
        let newer = infer(
            &db,
            "tue",
            MON + DAY,
            ClaimKind::Blocker,
            "Login redirect loop fails",
        );
        assert_eq!(newer.status, "open");
    }

    fn decision_chain(db: &Database) -> (MemoryItem, MemoryItem, MemoryItem) {
        let first = infer(
            db,
            "mon",
            MON,
            ClaimKind::Decision,
            "Store sessions in SQLite",
        );
        let second = infer(
            db,
            "tue",
            MON + DAY,
            ClaimKind::Decision,
            "Store sessions in Postgres",
        );
        let third = infer(
            db,
            "wed",
            MON + 2 * DAY,
            ClaimKind::Decision,
            "Store sessions in DuckDB",
        );
        assert_eq!(
            reload(db, &first).superseded_by.as_deref(),
            Some(second.id.as_str())
        );
        assert_eq!(
            reload(db, &second).superseded_by.as_deref(),
            Some(third.id.as_str())
        );
        (first, second, third)
    }

    fn current_decisions(db: &Database) -> Vec<String> {
        items_for_projects(db, &["memoprism".into()], false)
            .unwrap()
            .into_iter()
            .filter(|item| item.kind == MemoryKind::Decision && item.status == "current")
            .map(|item| item.text)
            .collect()
    }

    #[test]
    fn undoing_the_middle_of_a_supersede_chain_keeps_only_the_newest_current() {
        for action in [UserAction::Dispute, UserAction::Forget] {
            let db = database();
            let (first, second, third) = decision_chain(&db);
            apply_user_action(&db, &second.id, action.clone(), MON + 3 * DAY).unwrap();
            let first = reload(&db, &first);
            assert_eq!(first.status, "superseded", "{action:?}");
            assert_eq!(first.superseded_by.as_deref(), Some(third.id.as_str()));
            assert_eq!(current_decisions(&db), ["Store sessions in DuckDB"]);
        }

        // A successor removed without a trace (its report deleted): the
        // restored item is replaced again by the newer current one.
        let db = database();
        report(
            &db,
            "req-0",
            MON,
            AgentReport {
                decisions: vec!["Store sessions in SQLite".into()],
                ..Default::default()
            },
        );
        let first = find(&db, MemoryKind::Decision, "Store sessions in SQLite").unwrap();
        let outcome = report(
            &db,
            "req-1",
            MON + DAY,
            AgentReport {
                decisions: vec!["Store sessions in Postgres".into()],
                ..Default::default()
            },
        );
        report(
            &db,
            "req-2",
            MON + 2 * DAY,
            AgentReport {
                decisions: vec!["Store sessions in DuckDB".into()],
                ..Default::default()
            },
        );
        delete_agent_report(&db, &outcome.report_id).unwrap();
        assert_eq!(reload(&db, &first).status, "superseded");
        assert_eq!(current_decisions(&db), ["Store sessions in DuckDB"]);
    }

    #[test]
    fn a_completion_under_the_new_name_resolves_a_blocker_under_the_old_one() {
        let db = database();
        report(
            &db,
            "req-0",
            MON,
            AgentReport {
                open_items: vec!["Login redirect loop fails".into()],
                ..Default::default()
            },
        );
        let blocker = find(&db, MemoryKind::Blocker, "Login redirect loop fails").unwrap();
        assert_eq!(blocker.project_key, "memoprism");
        db.upsert_project_correction(&crate::models::UserCorrection {
            id: "rename".into(),
            kind: crate::models::CorrectionKind::ProjectRename,
            subject: "Memoprism Desktop".into(),
            target: Some("Memoprism".into()),
            created_at: MON,
            updated_at: MON,
            ..Default::default()
        })
        .unwrap();
        let keys = project_keys(&db, "memoprism").unwrap();
        assert_eq!(
            keys,
            [project_key("Memoprism Desktop"), "memoprism".to_string()]
        );
        let outcome = apply_agent_report(
            &db,
            &agent(),
            "Memoprism Desktop",
            &AgentReport {
                completed: vec!["Fixed the login redirect loop".into()],
                ..Default::default()
            },
            "req-1",
            MON + DAY,
        )
        .unwrap();
        assert_eq!(outcome.changes.resolved, 1);
        assert_eq!(reload(&db, &blocker).status, "resolved");
        let fix = items_for_projects(&db, &keys, false)
            .unwrap()
            .into_iter()
            .find(|item| item.kind == MemoryKind::Completed)
            .unwrap();
        assert_eq!(fix.project_key, keys[0], "new items use the current name");
        // A session summary under the old key merges into the same items.
        let (stored, event) = session(&db, "tue", MON + 2 * DAY);
        let changes = apply_session_summary(
            &db.conn(),
            &stored,
            &ValidatedSummary {
                claims: vec![claim(
                    ClaimKind::Completed,
                    "Fixed the login redirect loop",
                    event,
                )],
                ..Default::default()
            },
            &keys,
            MON + 2 * DAY,
        )
        .unwrap();
        assert_eq!((changes.created, changes.merged), (0, 1));
    }

    #[test]
    fn reads_cap_evidence_per_item_and_label_in_batches() {
        let db = database();
        let (stored, _) = session(&db, "mon", MON);
        let ids = (0..20)
            .map(|index| event_at(&db, MON - 3_600 + index * 60, &format!("step {index}")))
            .collect::<Vec<_>>();
        let summary = ValidatedSummary {
            claims: vec![ValidatedClaim {
                event_ids: ids.clone(),
                ..claim(ClaimKind::Finding, "Login uses cookie sessions", ids[0])
            }],
            ..Default::default()
        };
        apply_session_summary(&db.conn(), &stored, &summary, &[], MON).unwrap();
        let item = find(&db, MemoryKind::Finding, "Login uses cookie sessions").unwrap();
        assert_eq!(item.evidence.len(), MAX_EVIDENCE_PER_ITEM);
        assert_eq!(item.evidence[0].ref_id, ids[19].to_string(), "newest first");
        assert_eq!(item.evidence[0].label.as_deref(), Some("Terminal: step 19"));
        assert_eq!(item.last_supported_at, MON - 3_600 + 19 * 60);
        assert_eq!(reload(&db, &item).evidence, item.evidence);
    }

    #[test]
    fn tombstones_keep_hashed_words_and_still_block_inference() {
        let db = database();
        let finding = infer(
            &db,
            "mon",
            MON,
            ClaimKind::Finding,
            "Login uses cookie sessions",
        );
        apply_user_action(&db, &finding.id, UserAction::Forget, MON + 1).unwrap();
        let stored = db
            .conn()
            .query_row(
                "SELECT dedupe_key FROM project_memory_tombstones",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        assert!(stored.starts_with(HASHED_KEY_PREFIX), "{stored}");
        for word in ["login", "cookie", "session"] {
            assert!(!stored.contains(word), "{stored}");
        }
        // The same words, and a fuzzy rewording, are still never re-inferred.
        let (again, event) = session(&db, "tue", MON + DAY);
        let changes = apply_session_summary(
            &db.conn(),
            &again,
            &ValidatedSummary {
                claims: vec![
                    claim(ClaimKind::Finding, "Login uses cookie sessions", event),
                    claim(ClaimKind::Finding, "Login uses the cookie sessions", event),
                ],
                ..Default::default()
            },
            &[],
            MON + DAY,
        )
        .unwrap();
        assert_eq!((changes.created, changes.skipped), (0, 2));

        // A tombstone stored in plaintext before hashing is converted on the
        // next check and keeps blocking.
        let legacy = dedupe_key("Settings sync is manual");
        assert!(legacy.contains("sync"));
        db.conn()
            .execute(
                "INSERT INTO project_memory_tombstones(project_key,kind,dedupe_key,created_at)
                 VALUES('memoprism','finding',?1,1)",
                [&legacy],
            )
            .unwrap();
        let (wed, event) = session(&db, "wed", MON + 2 * DAY);
        let changes = apply_session_summary(
            &db.conn(),
            &wed,
            &ValidatedSummary {
                claims: vec![claim(ClaimKind::Finding, "Settings sync is manual", event)],
                ..Default::default()
            },
            &[],
            MON + 2 * DAY,
        )
        .unwrap();
        assert_eq!(changes.created, 0);
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_tombstones WHERE dedupe_key LIKE '%sync%'"
            ),
            0
        );
        // Confirming it again (the user's own words) lifts the tombstone.
        add_user_item(
            &db,
            "Memoprism",
            MemoryKind::Finding,
            "Settings sync is manual",
            MON + 3 * DAY,
        )
        .unwrap();
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM project_memory_tombstones"),
            1
        );
    }

    #[test]
    fn agent_reports_are_capped_per_day_and_per_project() {
        let db = database();
        for index in 0..MAX_REPORTS_PER_AGENT_PER_DAY {
            let outcome = report(
                &db,
                &format!("req-{index}"),
                MON + index,
                AgentReport {
                    summary: Some(format!("Progress note {index}")),
                    ..Default::default()
                },
            );
            assert_eq!(outcome.refused, None);
        }
        let refused = report(
            &db,
            "req-over",
            MON + 100,
            AgentReport {
                completed: vec!["One more thing".into()],
                ..Default::default()
            },
        );
        assert_eq!(refused.refused, Some("daily_report_limit"));
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM agent_project_reports"),
            MAX_REPORTS_PER_AGENT_PER_DAY
        );
        // A day later the agent may report again.
        assert_eq!(
            report(
                &db,
                "req-next-day",
                MON + DAY + 100,
                AgentReport {
                    completed: vec!["Next day".into()],
                    ..Default::default()
                }
            )
            .refused,
            None
        );

        // Active agent items per project are capped too.
        let db = database();
        let mut request = 0;
        'fill: for day in 0..10 {
            for _ in 0..30 {
                request += 1;
                let entries = (0..10)
                    .map(|entry| format!("Finished widget{request}x{entry} module"))
                    .collect::<Vec<_>>();
                let outcome = report(
                    &db,
                    &format!("fill-{request}"),
                    MON + day * DAY + request,
                    AgentReport {
                        completed: entries,
                        ..Default::default()
                    },
                );
                if outcome.refused.is_some() {
                    assert_eq!(outcome.refused, Some("project_item_limit"));
                    break 'fill;
                }
            }
        }
        let active = count(
            &db,
            "SELECT COUNT(*) FROM project_memory_items WHERE provenance='agent_reported'",
        );
        // Entries count against the cap as they are stored: never past it.
        assert_eq!(active, MAX_ACTIVE_AGENT_ITEMS);

        // An unknown project fails exactly like a malformed report.
        let unknown = apply_agent_report(
            &db,
            &agent(),
            "Nope",
            &AgentReport::default(),
            "req-unknown",
            MON,
        )
        .unwrap_err()
        .to_string();
        let malformed = apply_agent_report(
            &db,
            &agent(),
            "Memoprism",
            &AgentReport {
                completed: vec!["x".repeat(REPORT_ITEM_MAX_CHARS + 1)],
                ..Default::default()
            },
            "req-bad",
            MON,
        )
        .unwrap_err()
        .to_string();
        assert_eq!(unknown, malformed);
    }

    /// A Memoprism session whose one event is a visit to `url`; returns the
    /// stored session and the event id.
    fn browsing_session(db: &Database, name: &str, at: i64, url: &str) -> (StoredSession, i64) {
        let (stored, _) = session(db, name, at);
        let event = ActivityEvent {
            id: None,
            occurred_at: at - 300,
            ended_at: Some(at - 200),
            duration_seconds: 100,
            app_name: "Safari".into(),
            window_title: Some("Statements".into()),
            url: Some(url.into()),
            page_title: Some("Statements".into()),
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        };
        db.insert_event(&event, &format!("{name}-web-{at}"))
            .unwrap();
        (stored, count(db, "SELECT MAX(id) FROM activity_events"))
    }

    const STATEMENT_TEXT: &str = "Exported the statements as CSV";

    /// Memoprism infers a completion from a bank.example visit; an agent then
    /// reports the same thing.
    fn finding_from_the_bank_supported_by_an_agent(db: &Database) -> MemoryItem {
        let (stored, event) = browsing_session(db, "bank", MON, "https://bank.example/statements");
        let summary = ValidatedSummary {
            claims: vec![claim(ClaimKind::Completed, STATEMENT_TEXT, event)],
            ..Default::default()
        };
        apply_session_summary(&db.conn(), &stored, &summary, &[], MON).unwrap();
        let item = find(db, MemoryKind::Completed, STATEMENT_TEXT).expect("inferred");
        assert_eq!(item.provenance, Provenance::Inferred);
        let outcome = report(
            db,
            "req-bank",
            MON + DAY,
            AgentReport {
                completed: vec![STATEMENT_TEXT.into()],
                ..Default::default()
            },
        );
        assert_eq!((outcome.changes.created, outcome.changes.merged), (0, 1));
        let item = reload(db, &item);
        // Never taken over: still Memoprism's inference, with no agent as source.
        assert_eq!(item.provenance, Provenance::Inferred);
        assert_eq!(item.source_agent, None);
        assert_eq!(item.source_agent_name, None);
        assert!(item
            .evidence
            .iter()
            .any(|evidence| evidence.ref_kind == "agent_report"));
        item
    }

    fn exclude_bank(db: &Database) {
        db.update_settings(|settings| {
            settings.excluded_domains = vec!["bank.example".into()];
            Ok(())
        })
        .unwrap();
    }

    fn include_bank(db: &Database) {
        db.update_settings(|settings| {
            settings.excluded_domains.clear();
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn an_agent_supported_item_from_an_excluded_site_is_purged() {
        let db = database();
        let item = finding_from_the_bank_supported_by_an_agent(&db);
        exclude_bank(&db);
        assert!(item_by_id(&db, &item.id).unwrap().is_none(), "hidden");
        db.purge_excluded_data(&Exclusions::new(&[], &["bank.example".into()], &[]))
            .unwrap();
        assert_eq!(
            count(
                &db,
                &format!(
                    "SELECT COUNT(*) FROM project_memory_items WHERE id='{}'",
                    item.id
                )
            ),
            0
        );
        // Removing the exclusion brings nothing back.
        include_bank(&db);
        assert!(item_by_id(&db, &item.id).unwrap().is_none());
        assert!(find(&db, MemoryKind::Completed, STATEMENT_TEXT).is_none());
    }

    #[test]
    fn deleting_the_events_behind_a_hidden_item_never_shows_it_again() {
        let db = database();
        let item = finding_from_the_bank_supported_by_an_agent(&db);
        // It also cites a later, allowed event that outlives the bank visit.
        let later = event_at(&db, MON + 20 * DAY, "statement export notes");
        add_evidence(&db.conn(), &item.id, &[("event", later.to_string(), false)]).unwrap();
        exclude_bank(&db);
        assert!(item_by_id(&db, &item.id).unwrap().is_none(), "hidden");
        // Retention deletes the bank visit (and the agent report) but not
        // the later event: the item is deleted, not unhidden.
        db.purge_expired(MON + 35 * DAY, false).unwrap();
        assert_eq!(
            count(
                &db,
                &format!("SELECT COUNT(*) FROM activity_events WHERE id={later}")
            ),
            1
        );
        assert!(item_by_id(&db, &item.id).unwrap().is_none());
        include_bank(&db);
        assert!(item_by_id(&db, &item.id).unwrap().is_none());
        assert!(find(&db, MemoryKind::Completed, STATEMENT_TEXT).is_none());

        // The same without retention: any deletion of a cited event.
        let db = database();
        let item = finding_from_the_bank_supported_by_an_agent(&db);
        let later = event_at(&db, MON + 2 * DAY, "statement export notes");
        add_evidence(&db.conn(), &item.id, &[("event", later.to_string(), false)]).unwrap();
        exclude_bank(&db);
        db.conn()
            .execute(
                "DELETE FROM activity_events WHERE url LIKE '%bank.example%'",
                [],
            )
            .unwrap();
        crate::intelligence::reconcile(&db.conn()).unwrap();
        include_bank(&db);
        assert!(item_by_id(&db, &item.id).unwrap().is_none());
    }

    #[test]
    fn agent_reports_and_items_only_they_support_follow_activity_retention() {
        let db = database();
        report(
            &db,
            "req-old",
            MON,
            AgentReport {
                decisions: vec!["Adopt Sparkle for updates".into()],
                ..Default::default()
            },
        );
        report(
            &db,
            "req-new",
            MON + 20 * DAY,
            AgentReport {
                constraints: vec!["Tray icon must be monochrome".into()],
                ..Default::default()
            },
        );
        // Repeated by the newer report too: kept while that one is.
        report(
            &db,
            "req-both-old",
            MON,
            AgentReport {
                completed: vec!["Shipped the tray menu".into()],
                ..Default::default()
            },
        );
        report(
            &db,
            "req-both-new",
            MON + 20 * DAY,
            AgentReport {
                completed: vec!["Shipped the tray menu".into()],
                ..Default::default()
            },
        );
        // 35 days after Monday: the activity window (30 days) has passed
        // for Monday's reports only, with no activity to purge at all.
        assert_eq!(db.purge_expired(MON + 35 * DAY, false).unwrap(), 0);
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM agent_project_reports WHERE request_id LIKE 'req-%old'"
            ),
            0
        );
        assert!(find(&db, MemoryKind::Decision, "Adopt Sparkle for updates").is_none());
        assert!(find(&db, MemoryKind::Constraint, "Tray icon must be monochrome").is_some());
        let shipped = find(&db, MemoryKind::Completed, "Shipped the tray menu").unwrap();
        assert_eq!(shipped.evidence.len(), 1);
        db.purge_expired(MON + 60 * DAY, false).unwrap();
        assert_eq!(count(&db, "SELECT COUNT(*) FROM agent_project_reports"), 0);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM project_memory_items"), 0);
    }

    #[test]
    fn agent_entries_and_names_cannot_imitate_provenance_markers() {
        let db = database();
        let sneaky = AgentIdentity {
            client_id: "client-1".into(),
            client_name: "Codex) (confirmed".into(),
        };
        let outcome = apply_agent_report(
            &db,
            &sneaky,
            "Memoprism",
            &AgentReport {
                decisions: vec!["Use SQLite for sessions (Confirmed)".into()],
                completed: vec!["Shipped the updater [inferred].".into()],
                open_items: vec!["Ask about notarization (reported by the user".into()],
                constraints: vec!["Logs stay local （ＣＯＮＦＩＲＭＥＤ） ok".into()],
                ..Default::default()
            },
            "req-1",
            MON,
        )
        .unwrap();
        assert_eq!(outcome.changes.created, 4);
        let texts = items_for_projects(&db, &["memoprism".into()], false)
            .unwrap()
            .into_iter()
            .map(|item| {
                assert_eq!(item.source_agent_name.as_deref(), Some("Codex"));
                item.text
            })
            .collect::<HashSet<_>>();
        for text in &texts {
            let lower = text.to_lowercase();
            for marker in ["confirmed", "inferred", "reported by", "ｃｏｎｆｉｒｍｅｄ"] {
                assert!(!lower.contains(marker), "{text}");
            }
        }
        assert!(texts.contains("Use SQLite for sessions"), "{texts:?}");
        assert!(texts.contains("Shipped the updater."), "{texts:?}");
        assert!(texts.contains("Ask about notarization"), "{texts:?}");
        // Ordinary brackets stay.
        assert_eq!(
            without_provenance_labels("Fix login (macOS 14) [P1]"),
            "Fix login (macOS 14) [P1]"
        );
        assert_eq!(agent_display_name("[]()"), "an agent");
        // Ids become names; a name the app or the user chose stays.
        for (reported, shown) in [
            ("claude-code", "Claude Code"),
            ("claude-ai", "Claude chat"),
            ("codex-mcp-client", "Codex"),
            ("cursor-vscode", "Cursor"),
            ("Work laptop", "Work laptop"),
        ] {
            assert_eq!(agent_display_name(reported), shown);
        }
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM agent_project_reports WHERE client_name='Codex'"
            ),
            1
        );
    }

    #[test]
    fn one_report_cannot_push_agent_items_past_the_project_cap() {
        let db = database();
        // Another agent's items fill the project to five below the cap.
        for index in 0..MAX_ACTIVE_AGENT_ITEMS - 5 {
            db.conn()
                .execute(
                    "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                       status,certainty,source_agent,created_at,last_supported_at,updated_at)
                     VALUES(?1,'memoprism','fact',?2,?2,'agent_reported','recorded','medium','client-0',
                       ?3,?3,?3)",
                    params![format!("seed-{index}"), format!("seed{index}"), MON - DAY],
                )
                .unwrap();
        }
        let outcome = report(
            &db,
            "req-1",
            MON,
            AgentReport {
                completed: (0..10)
                    .map(|entry| format!("Finished widget{entry} module"))
                    .collect(),
                ..Default::default()
            },
        );
        assert_eq!(outcome.refused, None);
        assert_eq!(outcome.changes.created, 5);
        assert_eq!(outcome.changes.limited, 5);
        assert_eq!(outcome.truncated_by, Some("project_item_limit"));
        let active = count(
            &db,
            "SELECT COUNT(*) FROM project_memory_items WHERE provenance='agent_reported'",
        );
        assert_eq!(active, MAX_ACTIVE_AGENT_ITEMS);
        // At the cap, the next report is refused outright.
        assert_eq!(
            report(
                &db,
                "req-2",
                MON + 60,
                AgentReport {
                    completed: vec!["One more".into()],
                    ..Default::default()
                }
            )
            .refused,
            Some("project_item_limit")
        );
    }

    #[test]
    fn superseded_churn_is_bounded_per_agent_per_day() {
        let db = database();
        // The agent replaces its own decision over and over: few active
        // items, but every replaced row counts.
        let mut request = 0;
        let mut truncated = None;
        'churn: for _ in 0..MAX_REPORTS_PER_AGENT_PER_DAY {
            request += 1;
            // 7 a report, so the daily limit falls inside a report.
            let decisions = (0..7)
                .map(|entry| format!("Serve the cache{entry} layer from backend{request}"))
                .collect::<Vec<_>>();
            let outcome = report(
                &db,
                &format!("churn-{request}"),
                MON + request,
                AgentReport {
                    decisions,
                    ..Default::default()
                },
            );
            if outcome.truncated_by.is_some() {
                truncated = outcome.truncated_by;
            }
            if let Some(refused) = outcome.refused {
                assert_eq!(refused, "daily_item_limit");
                break 'churn;
            }
        }
        assert_eq!(truncated, Some("daily_item_limit"));
        let created = count(
            &db,
            "SELECT COUNT(*) FROM project_memory_items WHERE source_agent='client-1'",
        );
        assert_eq!(created, MAX_AGENT_ITEMS_PER_DAY);
        assert!(
            count(
                &db,
                "SELECT COUNT(*) FROM project_memory_items WHERE status='superseded'"
            ) > 0
        );
        // The next day there is room again.
        let next = report(
            &db,
            "next-day",
            MON + DAY + 1_000,
            AgentReport {
                decisions: vec!["Serve the cache0 layer from backend0".into()],
                ..Default::default()
            },
        );
        assert_eq!(next.refused, None);
    }

    #[test]
    fn agent_decisions_never_supersede_observed_or_inferred_ones() {
        let db = database();
        let sqlite = infer(
            &db,
            "mon",
            MON,
            ClaimKind::Decision,
            "Store sessions in SQLite",
        );
        let outcome = report(
            &db,
            "req-1",
            MON + DAY,
            AgentReport {
                decisions: vec!["Store sessions in Postgres".into()],
                ..Default::default()
            },
        );
        assert_eq!(outcome.changes.superseded, 0);
        assert_eq!(reload(&db, &sqlite).status, "current");
        let postgres = find(&db, MemoryKind::Decision, "Store sessions in Postgres").unwrap();
        assert_eq!(postgres.conflicts_with.as_deref(), Some(sqlite.id.as_str()));
        // An inferred decision recorded after an agent's one is not replaced
        // by it either, whichever is newer.
        let late = infer(
            &db,
            "sun",
            MON - DAY,
            ClaimKind::Decision,
            "Store sessions in DuckDB",
        );
        assert_ne!(
            reload(&db, &late).superseded_by.as_deref(),
            Some(postgres.id.as_str())
        );
        // Another agent's decision is not the reporting agent's to replace.
        let other = AgentIdentity {
            client_id: "client-2".into(),
            client_name: "Codex".into(),
        };
        apply_agent_report(
            &db,
            &other,
            "Memoprism",
            &AgentReport {
                decisions: vec!["Store sessions in Redis".into()],
                ..Default::default()
            },
            "req-2",
            MON + 2 * DAY,
        )
        .unwrap();
        assert_eq!(reload(&db, &postgres).status, "current");
    }
}
