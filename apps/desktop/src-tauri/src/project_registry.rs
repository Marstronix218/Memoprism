//! The project registry: one stored row per project with a stable id.
//!
//! `projects` holds each project's id (`prj_…`), name, status and the user's
//! own context (about, objective, instructions). `project_names` maps every
//! name key (current name, earlier names, model names) to exactly one
//! project, so the tables keyed by `project_key` (sessions, memory, tombstones,
//! agent reports) resolve to a project through it.
//!
//! [`sync_in`] reconciles the registry with the legacy inputs, idempotently:
//!
//! - The first sync (flag `projects_registry_v1`) carries over what the user
//!   could already see: every visible project becomes `active` (origin `user`
//!   for user-added ones, `migrated` otherwise) and every retired one
//!   `archived`.
//! - Later syncs apply each typed project correction once (add → create or
//!   restore, rename → rename keeping the old name as an alias, retire →
//!   archive; removing a retirement restores), hide dismissed model projects
//!   (suggested → ignored, active → archived), and turn model-inferred names
//!   no project owns into `suggested` projects. Ignored projects keep their
//!   name keys, so they are never suggested again.
//! - Agent allowlists (legacy JSON arrays of name keys) are converted once to
//!   project ids; keys that resolve to no active or archived project are
//!   dropped, so access only narrows. After that, ids of projects that no
//!   longer exist (deleted, merged, ignored) are pruned.
//!
//! Model output never writes the user's context fields.

pub(crate) mod about_suggestions;
mod visible_text;

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    models::{CorrectionKind, ProfileDocument, UserCorrection},
    projects::{project_key, AssociationRule, ResolvedProjects},
};

const BASELINE_KEY: &str = "projects_registry_v1";
const ALLOWLIST_KEY: &str = "projects_allowlist_ids_v1";
const APPLIED_KEY: &str = "projects_registry_applied";

pub(crate) const MAX_ABOUT_CHARS: usize = 50_000;
pub(crate) const MAX_OBJECTIVE_CHARS: usize = 2_000;
pub(crate) const MAX_INSTRUCTIONS_CHARS: usize = 20_000;
const MAX_DESCRIPTION_CHARS: usize = 1_000;
const MAX_ASSOCIATION_CHARS: usize = 1_024;
/// Window a suggestion's reason counts work sessions in.
const SUGGESTION_WINDOW_SECONDS: i64 = 14 * 86_400;
/// A session this long (or with this many events) gives a project headline.
const MEANINGFUL_ACTIVE_SECONDS: i64 = 120;
const MEANINGFUL_EVENTS: i64 = 2;
const MAX_HISTORY_LIMIT: usize = 200;

// ------------------------------------------------------------ rows

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    id: String,
    name: String,
    description: String,
    about: String,
    objective: String,
    instructions: String,
    color: Option<String>,
    status: String,
    origin: String,
    pinned: bool,
    merged_into: Option<String>,
    suggestion_reason: Option<String>,
    created_at: i64,
    updated_at: i64,
    archived_at: Option<i64>,
    context_updated_at: i64,
}

const COLUMNS: &str = "id,name,description,about,objective,instructions,color,status,origin,\
    pinned,merged_into,suggestion_reason,created_at,updated_at,archived_at,context_updated_at";

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok(Row {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        about: row.get(3)?,
        objective: row.get(4)?,
        instructions: row.get(5)?,
        color: row.get(6)?,
        status: row.get(7)?,
        origin: row.get(8)?,
        pinned: row.get(9)?,
        merged_into: row.get(10)?,
        suggestion_reason: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
        archived_at: row.get(14)?,
        context_updated_at: row.get(15)?,
    })
}

fn row_in(conn: &Connection, id: &str) -> AppResult<Option<Row>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM projects WHERE id=?1"),
            [id],
            map_row,
        )
        .optional()?)
}

/// A project the user can act on (not merged away).
fn require(conn: &Connection, id: &str) -> AppResult<Row> {
    row_in(conn, id.trim())?
        .filter(|row| row.status != "merged")
        .ok_or_else(|| AppError::InvalidInput("That project no longer exists.".into()))
}

/// The project that owns the name key `key`.
fn owner(conn: &Connection, key: &str) -> AppResult<Option<String>> {
    if key.is_empty() {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT project_id FROM project_names WHERE key=?1",
            [key],
            |row| row.get(0),
        )
        .optional()?)
}

/// Every name key of a project, oldest first.
fn keys_of(conn: &Connection, id: &str) -> AppResult<Vec<String>> {
    let mut statement =
        conn.prepare_cached("SELECT key FROM project_names WHERE project_id=?1 ORDER BY rowid")?;
    let rows = statement.query_map([id], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Tables whose rows a project reads through its name keys: learned
/// memory, attributed work sessions and agent reports.
const LEARNED_TABLES: &[&str] = &[
    "project_memory_items",
    "work_sessions",
    "agent_project_reports",
];

/// Whether anything learned is stored under the name key `key`.
fn has_learned(conn: &Connection, key: &str) -> AppResult<bool> {
    for table in LEARNED_TABLES {
        let found = conn
            .query_row(
                &format!("SELECT 1 FROM {table} WHERE project_key=?1 LIMIT 1"),
                [key],
                |_| Ok(()),
            )
            .optional()?;
        if found.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Why project `id` cannot take the name key `key`, if it cannot: another
/// project owns it, or learned data (an ignored suggestion's, or one left
/// by a deleted project) is stored under it. Taking such a key would
/// silently attach that data to `id` and widen which agents can read it.
fn rename_conflict(
    conn: &Connection,
    id: &str,
    key: &str,
    name: &str,
) -> AppResult<Option<String>> {
    let ignored = match owner(conn, key)? {
        Some(other) if other == id => return Ok(None),
        Some(other) => {
            let other = require(conn, &other)?;
            if other.status != "ignored" {
                return Ok(Some(format!(
                    "Another project is already named \"{}\". To combine them, use Merge instead: it previews what moves and which agents gain access.",
                    other.name
                )));
            }
            true
        }
        None => false,
    };
    if has_learned(conn, key)? {
        let whose = if ignored {
            "a dismissed suggestion"
        } else {
            "a deleted project"
        };
        return Ok(Some(format!(
            "Memoprism has learned activity stored under \"{}\" from {whose}. Renaming would attach it to this project and share it with the agents that can read this project. Choose another name, or create \"{}\" as its own project and use Merge, which previews the agents gaining access.",
            name.trim(),
            name.trim()
        )));
    }
    Ok(None)
}

/// Moves learned rows stored under `key` that no project owns out of reach
/// (a key `project_key` never produces), so a new project with that name
/// starts empty instead of inheriting a deleted project's memory.
fn detach_learned(conn: &Connection, key: &str) -> AppResult<()> {
    let detached = format!("#detached:{}:{key}", new_id());
    for table in LEARNED_TABLES {
        conn.execute(
            &format!("UPDATE {table} SET project_key=?2 WHERE project_key=?1"),
            params![key, detached],
        )?;
    }
    Ok(())
}

/// Refuses a legacy rename correction (`from` → `to`) that would take a
/// name another project owns or learned data is stored under: the old path
/// merged silently, without a preview.
pub(crate) fn check_rename_correction(db: &Database, from: &str, to: &str) -> AppResult<()> {
    let conn = db.conn();
    let Some(source) = owner(&conn, &project_key(from))? else {
        return Ok(());
    };
    match rename_conflict(&conn, &source, &project_key(to), to)? {
        Some(message) => Err(AppError::InvalidInput(message)),
        None => Ok(()),
    }
}

/// Gives `display`'s key to project `id` unless another project owns it.
fn claim(conn: &Connection, id: &str, display: &str, source: &str, now: i64) -> AppResult<bool> {
    let key = project_key(display);
    if key.is_empty() {
        return Ok(false);
    }
    Ok(conn.execute(
        "INSERT OR IGNORE INTO project_names(key,project_id,display,source,created_at)
         VALUES(?1,?2,?3,?4,?5)",
        params![key, id, display.trim(), source, now],
    )? == 1)
}

fn log(
    conn: &Connection,
    id: &str,
    kind: &str,
    title: &str,
    detail: Option<&str>,
    now: i64,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO project_events(project_id,at,kind,title,detail) VALUES(?1,?2,?3,?4,?5)",
        params![id, now, kind, title, detail],
    )?;
    Ok(())
}

fn new_id() -> String {
    format!("prj_{}", Uuid::new_v4().simple())
}

/// Inserts a project and claims its name key. Fails when another project
/// already owns the key.
fn insert(
    conn: &Connection,
    name: &str,
    status: &str,
    origin: &str,
    reason: Option<&str>,
    description: &str,
    now: i64,
) -> AppResult<String> {
    let id = new_id();
    let name = name.trim();
    conn.execute(
        "INSERT INTO projects(id,name,description,status,origin,suggestion_reason,created_at,
           updated_at,archived_at,context_updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?7,?8,?7)",
        params![
            id,
            name,
            description,
            status,
            origin,
            reason,
            now,
            (status == "archived").then_some(now)
        ],
    )?;
    if !claim(conn, &id, name, "name", now)? {
        return Err(AppError::InvalidInput(format!(
            "A project named \"{name}\" already exists."
        )));
    }
    let title = match (status, origin) {
        ("suggested", _) => format!("Suggested {name}"),
        (_, "migrated") => format!("Carried over {name}"),
        _ => format!("Created {name}"),
    };
    log(conn, &id, "created", &title, None, now)?;
    Ok(id)
}

fn set_status_row(conn: &Connection, id: &str, status: &str, now: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE projects SET status=?2, updated_at=?3,
           archived_at=CASE WHEN ?2='archived' THEN ?3 ELSE NULL END
         WHERE id=?1",
        params![id, status, now],
    )?;
    Ok(())
}

// ------------------------------------------------------------ state

fn state_get(conn: &Connection, key: &str) -> AppResult<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM intelligence_state WHERE key=?1",
            [key],
            |row| row.get(0),
        )
        .optional()?)
}

fn state_set(conn: &Connection, key: &str, value: &str) -> AppResult<()> {
    conn.execute(
        "INSERT INTO intelligence_state(key,value) VALUES(?1,?2)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [key, value],
    )?;
    Ok(())
}

/// The typed corrections and dismissals the registry already applied.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Applied {
    corrections: Vec<AppliedCorrection>,
    suppressed: Vec<String>,
    /// Notes as `id@updated_at`.
    #[serde(default)]
    notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AppliedCorrection {
    id: String,
    kind: String,
    subject: String,
    target: Option<String>,
    updated_at: i64,
}

impl AppliedCorrection {
    fn of(correction: &UserCorrection) -> Self {
        Self {
            id: correction.id.clone(),
            kind: correction.kind.as_str().to_string(),
            subject: correction.subject.trim().to_string(),
            target: correction
                .target
                .as_deref()
                .map(|value| value.trim().to_string()),
            updated_at: correction.updated_at,
        }
    }
}

// ------------------------------------------------------------ sync

/// Reconciles the registry with the profile, corrections and settings, then
/// converts (once) and prunes agent allowlists. Idempotent; runs inside the
/// caller's transaction (startup, profile refresh, correction saves).
pub(crate) fn sync_in(conn: &Connection) -> AppResult<()> {
    let now = Utc::now().timestamp();
    let settings = crate::db::read_settings(conn)?;
    let rules = Exclusions::from_settings(&settings);
    let profile = crate::db::read_profile(conn)?;
    let all_corrections = crate::db::read_corrections(conn)?;
    let notes = all_corrections
        .iter()
        .filter(|correction| correction.kind == CorrectionKind::Note)
        .cloned()
        .collect::<Vec<_>>();
    let note_tags = notes
        .iter()
        .map(|note| format!("{}@{}", note.id, note.updated_at))
        .collect::<Vec<_>>();
    let mut corrections = all_corrections
        .into_iter()
        .filter(|correction| correction.kind != CorrectionKind::Note)
        .filter(|correction| !correction.subject.trim().is_empty())
        .collect::<Vec<_>>();
    corrections.sort_by(|a, b| {
        (a.created_at, a.updated_at, &a.id).cmp(&(b.created_at, b.updated_at, &b.id))
    });
    let legacy = crate::projects::effective_projects(
        &profile.active_projects,
        &corrections
            .iter()
            .chain(&notes)
            .cloned()
            .collect::<Vec<_>>(),
        &settings.suppressed_profile_items,
        &rules,
    );
    let current = corrections
        .iter()
        .map(AppliedCorrection::of)
        .collect::<Vec<_>>();
    if state_get(conn, BASELINE_KEY)?.is_none() {
        seed(conn, &legacy, now)?;
        state_set(conn, BASELINE_KEY, &now.to_string())?;
    } else {
        let applied = state_get(conn, APPLIED_KEY)?
            .and_then(|value| serde_json::from_str::<Applied>(&value).ok())
            .unwrap_or_default();
        // A removed retirement restores its project, as before the registry.
        for gone in applied
            .corrections
            .iter()
            .filter(|old| !current.iter().any(|now| now.id == old.id))
            .filter(|old| old.kind == CorrectionKind::ProjectRetire.as_str())
        {
            if let Some(id) = owner(conn, &project_key(&gone.subject))? {
                if row_in(conn, &id)?.is_some_and(|row| row.status == "archived") {
                    set_status_row(conn, &id, "active", now)?;
                    log(conn, &id, "restored", "Restored", None, now)?;
                }
            }
        }
        for (correction, tag) in corrections.iter().zip(&current) {
            if !applied.corrections.contains(tag) {
                apply_correction(conn, correction, now)?;
            }
        }
        for id in settings
            .suppressed_profile_items
            .iter()
            .filter(|id| !applied.suppressed.contains(id))
        {
            apply_dismissal(conn, &profile, id, now)?;
        }
        for (note, tag) in notes.iter().zip(&note_tags) {
            if !applied.notes.contains(tag) {
                apply_note(conn, note, now)?;
            }
        }
        discover(conn, &rules, &legacy, now)?;
    }
    let applied = serde_json::to_string(&Applied {
        corrections: current,
        suppressed: settings.suppressed_profile_items.clone(),
        notes: note_tags,
    })?;
    if state_get(conn, APPLIED_KEY)?.as_deref() != Some(applied.as_str()) {
        state_set(conn, APPLIED_KEY, &applied)?;
    }
    convert_allowlists_once(conn)?;
    prune_allowlists_in(conn)?;
    Ok(())
}

/// First sync: what the user could see becomes the registry.
fn seed(conn: &Connection, legacy: &ResolvedProjects, now: i64) -> AppResult<()> {
    for project in &legacy.active {
        let names = names_of(project);
        let id = match names
            .iter()
            .map(|(name, _)| owner(conn, &project_key(name)))
            .find_map(|found| found.transpose())
            .transpose()?
        {
            Some(id) => id,
            None => {
                let origin = if project.added_by.is_some() {
                    "user"
                } else {
                    "migrated"
                };
                insert(conn, &project.name, "active", origin, None, "", now)?
            }
        };
        for (name, source) in &names {
            claim(conn, &id, name, source, now)?;
        }
    }
    for retired in &legacy.retired {
        if owner(conn, &project_key(&retired.name))?.is_none() {
            insert(conn, &retired.name, "archived", "migrated", None, "", now)?;
        }
    }
    Ok(())
}

/// A legacy project's names with their `project_names` source.
fn names_of(project: &crate::projects::Project) -> Vec<(String, &'static str)> {
    std::iter::once((project.name.clone(), "name"))
        .chain(project.aliases.iter().map(|alias| (alias.clone(), "alias")))
        .chain(
            project
                .model_name
                .iter()
                .map(|name| (name.clone(), "model")),
        )
        .collect()
}

fn apply_correction(conn: &Connection, correction: &UserCorrection, now: i64) -> AppResult<()> {
    let subject = correction.subject.trim();
    match correction.kind {
        CorrectionKind::ProjectAdd => match owner(conn, &project_key(subject))? {
            None => {
                insert(conn, subject, "active", "user", None, "", now)?;
            }
            Some(id) => {
                let row = require(conn, &id)?;
                match row.status.as_str() {
                    "archived" => {
                        set_status_row(conn, &id, "active", now)?;
                        log(conn, &id, "restored", "Restored", None, now)?;
                    }
                    "suggested" | "ignored" => {
                        set_status_row(conn, &id, "active", now)?;
                        log(conn, &id, "created", "Added by you", None, now)?;
                    }
                    _ => {}
                }
            }
        },
        CorrectionKind::ProjectRename => {
            let Some(from) = correction.target.as_deref().map(str::trim) else {
                return Ok(());
            };
            // A rename onto another project's name, or onto learned data,
            // is refused when saved (`check_rename_correction`); one stored
            // before that check is skipped, never merged without a preview.
            if let Some(source) = owner(conn, &project_key(from))? {
                let row = require(conn, &source)?;
                if row.name != subject
                    && rename_conflict(conn, &source, &project_key(subject), subject)?.is_none()
                {
                    rename_in(conn, &source, subject, now)?;
                }
            }
        }
        CorrectionKind::ProjectRetire => {
            if let Some(id) = owner(conn, &project_key(subject))? {
                let row = require(conn, &id)?;
                if matches!(row.status.as_str(), "active" | "suggested") {
                    set_status_row(conn, &id, "archived", now)?;
                    log(conn, &id, "archived", "Archived", None, now)?;
                }
            }
        }
        CorrectionKind::Note => {}
    }
    Ok(())
}

/// A dismissed model project: a suggestion is ignored, a project archived.
fn apply_dismissal(
    conn: &Connection,
    profile: &ProfileDocument,
    dismissed: &str,
    now: i64,
) -> AppResult<()> {
    let Some(name) = profile
        .active_projects
        .iter()
        .find(|name| crate::commands::stable_profile_id("projects", name) == dismissed)
    else {
        return Ok(());
    };
    let Some(id) = owner(conn, &project_key(name))? else {
        return Ok(());
    };
    let row = require(conn, &id)?;
    match row.status.as_str() {
        "suggested" => set_status_row(conn, &id, "ignored", now)?,
        "active" => {
            set_status_row(conn, &id, "archived", now)?;
            log(conn, &id, "archived", "Archived", None, now)?;
        }
        _ => {}
    }
    Ok(())
}

/// A new note saying the user stopped working on a project ("I stopped
/// working on Payroll") archives it, unless the user created or added it,
/// as before the registry.
fn apply_note(conn: &Connection, note: &UserCorrection, now: i64) -> AppResult<()> {
    let candidates = {
        let mut statement = conn.prepare(
            "SELECT id FROM projects WHERE status IN ('active','suggested') AND origin<>'user'",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for id in candidates {
        let names = {
            let mut statement =
                conn.prepare_cached("SELECT display FROM project_names WHERE project_id=?1")?;
            let rows = statement.query_map([&id], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        if names
            .iter()
            .any(|name| crate::work_threads::project_retired_by(name, std::slice::from_ref(note)))
        {
            set_status_row(conn, &id, "archived", now)?;
            log(
                conn,
                &id,
                "archived",
                "Archived",
                Some("You noted you stopped working on it."),
                now,
            )?;
        }
    }
    Ok(())
}

/// The part before the dot of a one-word product name ("Piece" in
/// "Piece.ai").
fn domain_stem(name: &str) -> Option<&str> {
    let name = name.trim();
    let (stem, suffix) = name.rsplit_once('.')?;
    let listed = ["ai", "com", "app", "io"]
        .iter()
        .any(|known| suffix.eq_ignore_ascii_case(known));
    (listed && stem.chars().count() >= 3 && !name.contains(char::is_whitespace)).then_some(stem)
}

/// Whether two display names look like one product written with and
/// without its domain ending ("Piece.ai" and "piece").
fn name_variants(left: &str, right: &str) -> bool {
    let is_stem_of = |name: &str, other: &str| {
        domain_stem(name).is_some_and(|stem| stem.to_lowercase() == other.trim().to_lowercase())
    };
    is_stem_of(left, right) || is_stem_of(right, left)
}

/// Whether `names` hold another spelling of a project that has `owned`. Not
/// when both have an ending of their own: "Piece.io" is not "Piece.ai", even
/// if that one is also known as "piece".
fn spell_same_project(names: &[&str], owned: &[String]) -> bool {
    let pairs = || {
        names
            .iter()
            .flat_map(|name| owned.iter().map(move |other| (*name, other.as_str())))
    };
    let conflicts = |(left, right): (&str, &str)| match (domain_stem(left), domain_stem(right)) {
        (Some(a), Some(b)) => {
            a.to_lowercase() == b.to_lowercase()
                && left.trim().to_lowercase() != right.trim().to_lowercase()
        }
        _ => false,
    };
    pairs().any(|(left, right)| name_variants(left, right)) && !pairs().any(conflicts)
}

/// The projects that `names` are another spelling of, with their status.
/// Projects the exclusions hide are left out.
fn variant_projects(
    conn: &Connection,
    rules: &Exclusions,
    names: &[&str],
) -> AppResult<Vec<(ProjectVariant, String)>> {
    let mut statement = conn.prepare_cached(
        "SELECT p.id,p.name,p.status,n.display FROM projects p
         JOIN project_names n ON n.project_id=p.id ORDER BY p.id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            ProjectVariant {
                id: row.get(0)?,
                name: row.get(1)?,
            },
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    let mut projects: Vec<(ProjectVariant, String, Vec<String>)> = Vec::new();
    for row in rows {
        let (project, status, display) = row?;
        match projects.last_mut() {
            Some((last, _, owned)) if last.id == project.id => owned.push(display),
            _ => projects.push((project, status, vec![display])),
        }
    }
    Ok(projects
        .into_iter()
        .filter(|(project, _, owned)| {
            spell_same_project(names, owned) && !rules.mentions_excluded(&project.name)
        })
        .map(|(project, status, _)| (project, status))
        .collect())
}

/// The suggested or ignored project that new model names are only another
/// spelling of. AI apps can read neither. Joining an active project would also
/// move past activity to where they may read it, so that takes a merge.
/// `None` when several match or something learned is stored under a new name.
fn variant_owner(
    conn: &Connection,
    rules: &Exclusions,
    names: &[(String, &str)],
) -> AppResult<Option<String>> {
    for (name, _) in names {
        if has_learned(conn, &project_key(name))? {
            return Ok(None);
        }
    }
    let names = names
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>();
    Ok(match variant_projects(conn, rules, &names)?.as_slice() {
        [(project, status)] if matches!(status.as_str(), "suggested" | "ignored") => {
            Some(project.id.clone())
        }
        _ => None,
    })
}

/// Model-inferred names: known ones, and other spellings of one suggestion,
/// add their missing names as aliases; unknown ones become suggestions.
/// Suggestion reasons are refreshed.
fn discover(
    conn: &Connection,
    rules: &Exclusions,
    legacy: &ResolvedProjects,
    now: i64,
) -> AppResult<()> {
    for project in &legacy.active {
        let names = names_of(project);
        let found = names
            .iter()
            .map(|(name, _)| owner(conn, &project_key(name)))
            .find_map(|found| found.transpose())
            .transpose()?;
        let found = match found {
            Some(id) => Some(id),
            None => variant_owner(conn, rules, &names)?,
        };
        let id = match found {
            Some(id) => id,
            None => {
                let keys = names
                    .iter()
                    .map(|(name, _)| project_key(name))
                    .collect::<Vec<_>>();
                let reason = suggestion_reason(conn, &keys, now)?;
                insert(
                    conn,
                    &project.name,
                    "suggested",
                    "discovered",
                    Some(&reason),
                    "",
                    now,
                )?
            }
        };
        for (name, source) in &names {
            let source = if *source == "name" { "alias" } else { source };
            claim(conn, &id, name, source, now)?;
        }
    }
    let suggested = {
        let mut statement = conn.prepare(
            "SELECT id,COALESCE(suggestion_reason,'') FROM projects WHERE status='suggested'",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (id, old) in suggested {
        let reason = suggestion_reason(conn, &keys_of(conn, &id)?, now)?;
        if reason != old {
            conn.execute(
                "UPDATE projects SET suggestion_reason=?2 WHERE id=?1",
                params![id, reason],
            )?;
        }
    }
    Ok(())
}

/// Why a project is suggested, from what is stored (no model wording).
fn suggestion_reason(conn: &Connection, keys: &[String], now: i64) -> AppResult<String> {
    let sessions: i64 = conn.query_row(
        "SELECT COUNT(*) FROM work_sessions
         WHERE project_key IN (SELECT value FROM json_each(?1)) AND ended_at >= ?2",
        params![
            serde_json::to_string(keys)?,
            now - SUGGESTION_WINDOW_SECONDS
        ],
        |row| row.get(0),
    )?;
    Ok(match sessions {
        0 => "Named in Memoprism's latest summary of your work; no work sessions matched it yet."
            .into(),
        1 => "Seen in 1 work session in the last 14 days.".into(),
        count => format!("Seen in {count} work sessions in the last 14 days."),
    })
}

// ------------------------------------------------------------ allowlists

fn stored_allowlists(conn: &Connection) -> AppResult<Vec<(String, String)>> {
    let mut statement = conn.prepare(
        "SELECT id,project_allowlist FROM mcp_clients WHERE project_allowlist IS NOT NULL",
    )?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Legacy allowlists (name keys) become project ids, once. A key that
/// resolves to no active or archived project is dropped: access narrows,
/// never widens.
fn convert_allowlists_once(conn: &Connection) -> AppResult<()> {
    if state_get(conn, ALLOWLIST_KEY)?.is_some() {
        return Ok(());
    }
    for (client, json) in stored_allowlists(conn)? {
        // An unreadable allowlist already fails closed (no projects).
        let Ok(keys) = serde_json::from_str::<Vec<String>>(&json) else {
            continue;
        };
        let mut ids: Vec<String> = Vec::new();
        for key in keys {
            let Some(id) = owner(conn, &key)? else {
                continue;
            };
            let servable = row_in(conn, &id)?
                .is_some_and(|row| matches!(row.status.as_str(), "active" | "archived"));
            if servable && !ids.contains(&id) {
                ids.push(id);
            }
        }
        conn.execute(
            "UPDATE mcp_clients SET project_allowlist=?2 WHERE id=?1",
            params![client, serde_json::to_string(&ids)?],
        )?;
    }
    state_set(conn, ALLOWLIST_KEY, &Utc::now().timestamp().to_string())
}

/// Drops every allowlist id that is not an active or archived project (an
/// archived one keeps its entry, so restoring returns the same access).
/// Does nothing before the one-time conversion. Returns how many agents
/// changed.
pub(crate) fn prune_allowlists_in(conn: &Connection) -> AppResult<usize> {
    if state_get(conn, ALLOWLIST_KEY)?.is_none() {
        return Ok(0);
    }
    let kept_ids = {
        let mut statement =
            conn.prepare("SELECT id FROM projects WHERE status IN ('active','archived')")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<HashSet<_>, _>>()?
    };
    let mut changed = 0;
    for (client, json) in stored_allowlists(conn)? {
        let Ok(ids) = serde_json::from_str::<Vec<String>>(&json) else {
            continue;
        };
        let kept = ids
            .iter()
            .filter(|id| kept_ids.contains(*id))
            .cloned()
            .collect::<Vec<_>>();
        if kept.len() == ids.len() {
            continue;
        }
        // Only if the list is still the one read, so a concurrent save wins.
        changed += conn.execute(
            "UPDATE mcp_clients SET project_allowlist=?2 WHERE id=?1 AND project_allowlist=?3",
            params![client, serde_json::to_string(&kept)?, json],
        )?;
    }
    Ok(changed)
}

/// Resolves allowlist entries (project ids, or names for compatibility) to
/// the ids of active or archived projects. An entry naming nothing is an
/// error, so a typo never silently shares less (or more) than chosen.
pub(crate) fn allowlist_ids(db: &Database, entries: &[String]) -> AppResult<Vec<String>> {
    let conn = db.conn();
    let mut ids: Vec<String> = Vec::new();
    for entry in entries {
        let entry = entry.trim();
        let id = match row_in(&conn, entry)? {
            Some(row) => Some(row.id),
            None => owner(&conn, &project_key(entry))?,
        };
        let servable = match &id {
            Some(id) => row_in(&conn, id)?
                .is_some_and(|row| matches!(row.status.as_str(), "active" | "archived")),
            None => false,
        };
        let (Some(id), true) = (id, servable) else {
            return Err(AppError::InvalidInput(
                "Choose projects from your current project list.".into(),
            ));
        };
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

fn remove_from_allowlists(conn: &Connection, id: &str) -> AppResult<()> {
    for (client, json) in stored_allowlists(conn)? {
        let Ok(ids) = serde_json::from_str::<Vec<String>>(&json) else {
            continue;
        };
        if ids.iter().any(|value| value == id) {
            let kept = ids
                .into_iter()
                .filter(|value| value != id)
                .collect::<Vec<_>>();
            conn.execute(
                "UPDATE mcp_clients SET project_allowlist=?2 WHERE id=?1",
                params![client, serde_json::to_string(&kept)?],
            )?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------ reads for the pipeline

/// A registry project as the rest of the app reads it.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub id: String,
    pub name: String,
    pub status: String,
    /// Every other name the project owns, oldest first.
    pub aliases: Vec<String>,
    pub associations: Vec<AssociationRule>,
}

/// Active, suggested and archived projects, pinned first, then oldest first.
pub(crate) fn entries_in(conn: &Connection) -> AppResult<Vec<Entry>> {
    let rows = {
        let mut statement = conn.prepare(
            "SELECT id,name,status FROM projects WHERE status IN ('active','suggested','archived')
             ORDER BY pinned DESC, rowid",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut names: HashMap<String, Vec<(String, String)>> = HashMap::new();
    {
        let mut statement =
            conn.prepare("SELECT project_id,key,display FROM project_names ORDER BY rowid")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, key, display) = row?;
            names.entry(id).or_default().push((key, display));
        }
    }
    let mut associations: HashMap<String, Vec<AssociationRule>> = HashMap::new();
    {
        let mut statement = conn.prepare(
            "SELECT project_id,kind,value,mode FROM project_associations ORDER BY created_at, id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (id, kind, value, mode) = row?;
            associations.entry(id).or_default().push(AssociationRule {
                kind,
                value,
                include: mode == "include",
            });
        }
    }
    Ok(rows
        .into_iter()
        .map(|(id, name, status)| {
            let key = project_key(&name);
            let aliases = names
                .get(&id)
                .into_iter()
                .flatten()
                .filter(|(alias_key, _)| *alias_key != key)
                .map(|(_, display)| display.clone())
                .collect();
            Entry {
                associations: associations.remove(&id).unwrap_or_default(),
                id,
                name,
                status,
                aliases,
            }
        })
        .collect())
}

/// The user's own context of the project with registry id `id`, if any is set.
pub(crate) fn user_context(db: &Database, id: &str) -> AppResult<Option<ProjectContext>> {
    if id.is_empty() {
        return Ok(None);
    }
    let conn = db.conn();
    row_in(&conn, id)?
        .map(|row| context_of(&conn, &row))
        .transpose()
}

/// Session overrides as (session id → `Some((key, name))` of the project, or
/// `None` for unassigned). An override naming a project that is not active
/// is ignored.
pub(crate) fn session_overrides_in(
    conn: &Connection,
) -> AppResult<HashMap<String, Option<(String, String)>>> {
    let mut statement = conn.prepare(
        "SELECT o.session_id,o.project_id,p.name,p.status FROM work_session_overrides o
         LEFT JOIN projects p ON p.id=o.project_id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut overrides = HashMap::new();
    for row in rows {
        match row? {
            (session, None, _, _) => {
                overrides.insert(session, None);
            }
            (session, Some(_), Some(name), Some(status)) if status == "active" => {
                overrides.insert(session, Some((project_key(&name), name)));
            }
            _ => {}
        }
    }
    Ok(overrides)
}

// ------------------------------------------------------------ records

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub status: String,
    pub origin: String,
    pub pinned: bool,
    pub aliases: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_headline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion_reason: Option<String>,
    /// Only for suggested projects: the active project it looks like another
    /// spelling of, so the user can merge them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant_of: Option<ProjectVariant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ProjectVariant {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectContext {
    pub project_id: String,
    pub about: String,
    pub objective: String,
    /// One the user confirmed in memory, in force while `objective` is empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirmed_objective: Option<String>,
    pub instructions: String,
    /// Optimistic-concurrency token: pass it back as `expectedUpdatedAt`.
    pub updated_at: i64,
}

fn context_of(conn: &Connection, row: &Row) -> AppResult<ProjectContext> {
    let confirmed_objective = match non_empty(&row.objective) {
        true => None,
        false => Some(objective_in_force(conn, row)?).filter(|text| non_empty(text)),
    };
    Ok(ProjectContext {
        confirmed_objective,
        project_id: row.id.clone(),
        about: row.about.clone(),
        objective: row.objective.clone(),
        instructions: row.instructions.clone(),
        updated_at: row.context_updated_at,
    })
}

/// The only active project that a suggestion called `name` is another spelling of.
fn variant_of(
    conn: &Connection,
    rules: &Exclusions,
    name: &str,
) -> AppResult<Option<ProjectVariant>> {
    let mut active = variant_projects(conn, rules, &[name])?
        .into_iter()
        .filter(|(_, status)| status == "active")
        .map(|(project, _)| project);
    Ok(match (active.next(), active.next()) {
        (Some(project), None) => Some(project),
        _ => None,
    })
}

fn record_in(conn: &Connection, rules: &Exclusions, row: Row) -> AppResult<ProjectRecord> {
    let current = project_key(&row.name);
    let names = {
        let mut statement = conn.prepare_cached(
            "SELECT key,display FROM project_names WHERE project_id=?1 ORDER BY rowid",
        )?;
        let rows = statement.query_map([&row.id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let keys = names.iter().map(|(key, _)| key.clone()).collect::<Vec<_>>();
    let aliases = names
        .into_iter()
        .filter(|(key, _)| *key != current)
        .map(|(_, display)| display)
        .filter(|alias| !rules.mentions_excluded(alias))
        .collect();
    let (last_active_at, latest_headline) = latest_activity(conn, rules, &keys)?;
    let variant_of = match row.status.as_str() {
        "suggested" => variant_of(conn, rules, &row.name)?,
        _ => None,
    };
    Ok(ProjectRecord {
        variant_of,
        suggestion_reason: (row.status == "suggested")
            .then_some(row.suggestion_reason)
            .flatten(),
        id: row.id,
        name: row.name,
        description: row.description,
        color: row.color,
        status: row.status,
        origin: row.origin,
        pinned: row.pinned,
        aliases,
        created_at: row.created_at,
        updated_at: row.updated_at,
        archived_at: row.archived_at,
        last_active_at,
        latest_headline,
    })
}

/// When the project's newest allowed session ended, and the headline of its
/// newest meaningful one. Reads a few rows by the `(project_key, ended_at)`
/// index.
fn latest_activity(
    conn: &Connection,
    rules: &Exclusions,
    keys: &[String],
) -> AppResult<(Option<i64>, Option<String>)> {
    if keys.is_empty() {
        return Ok((None, None));
    }
    let mut statement = conn.prepare_cached(&format!(
        "SELECT ended_at,active_seconds,event_count,project_name,facts_json FROM work_sessions
         WHERE id IN (SELECT id FROM work_sessions WHERE {}
                      ORDER BY ended_at DESC LIMIT 12)
         ORDER BY ended_at DESC",
        crate::intelligence::sessions::OF_PROJECTS
    ))?;
    let rows = statement.query_map([serde_json::to_string(keys)?], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, String>(4)?,
        ))
    })?;
    let (mut last, mut headline) = (None, None);
    for row in rows {
        let (ended_at, active_seconds, events, name, facts) = row?;
        let facts: crate::intelligence::summary::SessionFacts =
            serde_json::from_str(&facts).unwrap_or_default();
        if !crate::intelligence::sessions::session_allowed(name.as_deref(), &facts, rules) {
            continue;
        }
        last = last.or(Some(ended_at));
        if active_seconds >= MEANINGFUL_ACTIVE_SECONDS || events >= MEANINGFUL_EVENTS {
            let text = crate::intelligence::summary::display_headline(&facts, active_seconds);
            if !text.trim().is_empty() && !rules.mentions_excluded(&text) {
                headline = crate::intelligence::evidence::clean_text(&text, 300);
                break;
            }
        }
    }
    Ok((last, headline))
}

pub(crate) fn rules_of(conn: &Connection) -> AppResult<Exclusions> {
    Ok(Exclusions::from_settings(&crate::db::read_settings(conn)?))
}

/// Active and suggested projects (and archived ones when asked), pinned
/// first, then oldest first. Projects whose name names an excluded app or
/// site are left out.
pub(crate) fn list_projects(
    db: &Database,
    include_archived: bool,
) -> AppResult<Vec<ProjectRecord>> {
    let conn = db.conn();
    let rules = rules_of(&conn)?;
    let rows = {
        let mut statement = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM projects
             WHERE status IN ('active','suggested') OR (?1 AND status='archived')
             ORDER BY pinned DESC, rowid"
        ))?;
        let rows = statement.query_map([include_archived], map_row)?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    rows.into_iter()
        .filter(|row| !rules.mentions_excluded(&row.name))
        .map(|row| record_in(&conn, &rules, row))
        .collect()
}

pub(crate) fn get_project(db: &Database, id: &str) -> AppResult<ProjectRecord> {
    let conn = db.conn();
    let rules = rules_of(&conn)?;
    let row = require(&conn, id)?;
    if row.status == "ignored" {
        return Err(AppError::InvalidInput(
            "That project no longer exists.".into(),
        ));
    }
    record_in(&conn, &rules, row)
}

// ------------------------------------------------------------ validation

/// A project name: trimmed, 1–120 characters, no control characters.
fn clean_name(name: &str) -> AppResult<String> {
    crate::projects::validate_project_correction(CorrectionKind::ProjectAdd, name, None)
        .map(|(name, _)| name)
        .map_err(AppError::InvalidInput)
}

fn clean_description(value: &str) -> AppResult<String> {
    let value = value.trim();
    if value.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(AppError::InvalidInput(format!(
            "A description must be {MAX_DESCRIPTION_CHARS} characters or fewer."
        )));
    }
    if value
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(AppError::InvalidInput(
            "A description cannot contain control characters.".into(),
        ));
    }
    Ok(value.to_string())
}

fn clean_color(value: &str) -> AppResult<Option<String>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let hex = value.strip_prefix('#').unwrap_or_default();
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(Some(format!("#{}", hex.to_ascii_lowercase())))
    } else {
        Err(AppError::InvalidInput(
            "A color must look like #3366ff.".into(),
        ))
    }
}

/// The user's text for one context field: line breaks and tabs kept,
/// trailing whitespace trimmed, at most `max` characters.
fn clean_context(value: &str, label: &str, max: usize) -> AppResult<String> {
    let value = value.trim_end();
    if value.chars().count() > max {
        return Err(AppError::InvalidInput(format!(
            "{label} must be {max} characters or fewer."
        )));
    }
    if value
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    {
        return Err(AppError::InvalidInput(format!(
            "{label} cannot contain control characters."
        )));
    }
    Ok(value.to_string())
}

// ------------------------------------------------------------ lifecycle

fn write<T>(db: &Database, apply: impl FnOnce(&Connection, i64) -> AppResult<T>) -> AppResult<T> {
    let mut conn = db.conn();
    let tx = conn.transaction()?;
    let value = apply(&tx, Utc::now().timestamp())?;
    tx.commit()?;
    Ok(value)
}

/// Creates a project. A name matching a suggestion accepts it; one matching
/// an archived project is refused (restore it instead); one matching an
/// ignored suggestion takes it back as a project of the user's.
pub(crate) fn create_project(
    db: &Database,
    name: &str,
    description: Option<&str>,
) -> AppResult<ProjectRecord> {
    let name = clean_name(name)?;
    let description = clean_description(description.unwrap_or_default())?;
    let id = write(db, |conn, now| {
        // A project the user creates is a confirmed one: later model names
        // are suggestions, never silently confirmed by a first sync.
        if state_get(conn, BASELINE_KEY)?.is_none() {
            sync_in(conn)?;
        }
        let id = match owner(conn, &project_key(&name))? {
            None => {
                // Learned data a deleted project left under this name is not
                // inherited: a new project starts empty, so no agent that can
                // read it gains that history.
                detach_learned(conn, &project_key(&name))?;
                insert(conn, &name, "active", "user", None, &description, now)?
            }
            Some(id) => {
                let row = require(conn, &id)?;
                match row.status.as_str() {
                    "archived" => {
                        return Err(AppError::InvalidInput(format!(
                            "\"{}\" already exists and is archived. Restore it instead.",
                            row.name
                        )))
                    }
                    "active" => {
                        return Err(AppError::InvalidInput(format!(
                            "A project named \"{}\" already exists.",
                            row.name
                        )))
                    }
                    _ => {
                        conn.execute(
                            "UPDATE projects SET status='active', origin=CASE WHEN status='ignored'
                               THEN 'user' ELSE origin END, suggestion_reason=NULL,
                               updated_at=?2, archived_at=NULL WHERE id=?1",
                            params![id, now],
                        )?;
                        log(
                            conn,
                            &id,
                            "created",
                            &format!("Created {}", row.name),
                            None,
                            now,
                        )?;
                        id
                    }
                }
            }
        };
        if !description.is_empty() {
            conn.execute(
                "UPDATE projects SET description=?2 WHERE id=?1",
                params![id, description],
            )?;
        }
        Ok(id)
    })?;
    get_project(db, &id)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectPatch {
    pub name: Option<String>,
    pub description: Option<String>,
    pub color: Option<String>,
    pub pinned: Option<bool>,
}

/// Renames `id` to `name`, keeping the old name as an alias. Fails when
/// another (not ignored) project owns the new name's key, or learned data
/// is stored under it (see [`rename_conflict`]); an ignored suggestion with
/// nothing learned gives it up.
fn rename_in(conn: &Connection, id: &str, name: &str, now: i64) -> AppResult<()> {
    let row = require(conn, id)?;
    let key = project_key(name);
    if key.is_empty() {
        return Err(AppError::InvalidInput("Project name is required.".into()));
    }
    if let Some(message) = rename_conflict(conn, id, &key, name)? {
        return Err(AppError::InvalidInput(message));
    }
    if owner(conn, &key)?.is_some_and(|other| other != id) {
        // An ignored suggestion with nothing learned gives the name up.
        conn.execute("DELETE FROM project_names WHERE key=?1", [&key])?;
    }
    conn.execute(
        "UPDATE project_names SET source='alias' WHERE project_id=?1 AND source='name'",
        [id],
    )?;
    conn.execute(
        "INSERT INTO project_names(key,project_id,display,source,created_at) VALUES(?1,?2,?3,'name',?4)
         ON CONFLICT(key) DO UPDATE SET display=excluded.display, source='name'",
        params![key, id, name.trim(), now],
    )?;
    conn.execute(
        "UPDATE projects SET name=?2, updated_at=?3 WHERE id=?1",
        params![id, name.trim(), now],
    )?;
    if row.name != name.trim() {
        log(
            conn,
            id,
            "renamed",
            &format!("Renamed to {}", name.trim()),
            Some(&format!("Was {}", row.name)),
            now,
        )?;
    }
    Ok(())
}

pub(crate) fn update_project(
    db: &Database,
    id: &str,
    patch: &ProjectPatch,
) -> AppResult<ProjectRecord> {
    let name = patch.name.as_deref().map(clean_name).transpose()?;
    let description = patch
        .description
        .as_deref()
        .map(clean_description)
        .transpose()?;
    let color = patch.color.as_deref().map(clean_color).transpose()?;
    write(db, |conn, now| {
        let row = require(conn, id)?;
        if row.status == "ignored" {
            return Err(AppError::InvalidInput(
                "That project no longer exists.".into(),
            ));
        }
        if let Some(name) = &name {
            rename_in(conn, &row.id, name, now)?;
        }
        if let Some(description) = &description {
            conn.execute(
                "UPDATE projects SET description=?2, updated_at=?3 WHERE id=?1",
                params![row.id, description, now],
            )?;
        }
        if let Some(color) = &color {
            conn.execute(
                "UPDATE projects SET color=?2, updated_at=?3 WHERE id=?1",
                params![row.id, color, now],
            )?;
        }
        if let Some(pinned) = patch.pinned {
            conn.execute(
                "UPDATE projects SET pinned=?2, updated_at=?3 WHERE id=?1",
                params![row.id, pinned, now],
            )?;
        }
        Ok(())
    })?;
    get_project(db, id.trim())
}

/// `active` (restore or accept) or `archived`.
pub(crate) fn set_project_status(
    db: &Database,
    id: &str,
    status: &str,
) -> AppResult<ProjectRecord> {
    if !matches!(status, "active" | "archived") {
        return Err(AppError::InvalidInput(
            "A project can be set active or archived.".into(),
        ));
    }
    write(db, |conn, now| {
        let row = require(conn, id)?;
        match (row.status.as_str(), status) {
            ("archived", "active") => {
                set_status_row(conn, &row.id, "active", now)?;
                log(conn, &row.id, "restored", "Restored", None, now)
            }
            ("suggested", "active") => accept_in(conn, &row, now),
            ("active" | "suggested", "archived") => {
                set_status_row(conn, &row.id, "archived", now)?;
                log(conn, &row.id, "archived", "Archived", None, now)
            }
            (current, wanted) if current == wanted => Ok(()),
            _ => Err(AppError::InvalidInput(
                "That project no longer exists.".into(),
            )),
        }
    })?;
    get_project(db, id.trim())
}

fn accept_in(conn: &Connection, row: &Row, now: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE projects SET status='active', suggestion_reason=NULL, updated_at=?2,
           archived_at=NULL WHERE id=?1",
        params![row.id, now],
    )?;
    log(
        conn,
        &row.id,
        "created",
        &format!("Accepted {}", row.name),
        None,
        now,
    )
}

pub(crate) fn accept_suggestion(db: &Database, id: &str) -> AppResult<ProjectRecord> {
    write(db, |conn, now| {
        let row = require(conn, id)?;
        if row.status != "suggested" {
            return Err(AppError::InvalidInput(
                "That project is not a suggestion.".into(),
            ));
        }
        accept_in(conn, &row, now)
    })?;
    get_project(db, id.trim())
}

/// Ignores a suggestion. It keeps its name keys, so it is never suggested
/// again.
pub(crate) fn ignore_suggestion(db: &Database, id: &str) -> AppResult<()> {
    write(db, |conn, now| {
        let row = require(conn, id)?;
        if row.status != "suggested" {
            return Err(AppError::InvalidInput(
                "That project is not a suggestion.".into(),
            ));
        }
        set_status_row(conn, &row.id, "ignored", now)
    })
}

/// Deletes a project and everything the user attached to it (associations,
/// suggested descriptions, resources, session overrides, lifecycle events), and removes it from
/// every agent allowlist. Raw activity is never touched.
///
/// - `forget_learned = true`: memory items (with their evidence links),
///   tombstones and agent reports stored under any of its names are
///   deleted, and its work sessions are unlinked (no project).
/// - `forget_learned = false`: what was learned stays stored under the old
///   name keys, detached: nothing lists or serves it. Creating a project
///   with one of those names later does not inherit it (the rows move to a
///   key no project can own), and renaming a project onto one is refused.
///
/// A name the model still infers can come back later as a suggestion.
pub(crate) fn delete_project(db: &Database, id: &str, forget_learned: bool) -> AppResult<()> {
    write(db, |conn, _| {
        let row = row_in(conn, id.trim())?
            .ok_or_else(|| AppError::InvalidInput("That project no longer exists.".into()))?;
        let keys = keys_of(conn, &row.id)?;
        if forget_learned && !keys.is_empty() {
            let keys = serde_json::to_string(&keys)?;
            conn.execute(
                "DELETE FROM project_memory_evidence WHERE item_id IN (
                   SELECT id FROM project_memory_items
                   WHERE project_key IN (SELECT value FROM json_each(?1)))",
                [&keys],
            )?;
            for table in [
                "project_memory_items",
                "project_memory_tombstones",
                "agent_project_reports",
            ] {
                conn.execute(
                    &format!(
                        "DELETE FROM {table} WHERE project_key IN (SELECT value FROM json_each(?1))"
                    ),
                    [&keys],
                )?;
            }
            conn.execute(
                "UPDATE work_sessions SET project_key=NULL, project_name=NULL
                 WHERE project_key IN (SELECT value FROM json_each(?1))",
                [&keys],
            )?;
        }
        // Explicit: connections without foreign keys enabled do not cascade.
        for table in [
            "project_about_suggestions",
            "work_session_overrides",
            "activity_corrections",
            "project_deliverables",
            "progress_reviews",
            "project_tasks",
            "project_associations",
            "project_resources",
            "project_events",
            "project_names",
        ] {
            conn.execute(
                &format!("DELETE FROM {table} WHERE project_id=?1"),
                [&row.id],
            )?;
        }
        conn.execute(
            "UPDATE projects SET merged_into=NULL WHERE merged_into=?1",
            [&row.id],
        )?;
        conn.execute("DELETE FROM projects WHERE id=?1", [&row.id])?;
        remove_from_allowlists(conn, &row.id)
    })?;
    db.checkpoint_truncate();
    Ok(())
}

// ------------------------------------------------------------ user context

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ContextPatch {
    pub about: Option<String>,
    pub objective: Option<String>,
    pub instructions: Option<String>,
}

pub(crate) fn get_user_context(db: &Database, id: &str) -> AppResult<ProjectContext> {
    let conn = db.conn();
    let mut context = context_of(&conn, &require(&conn, id)?)?;
    drop(conn);
    // The same rule as memory: an excluded site hides what names it.
    if context.confirmed_objective.is_some() {
        let rules = Exclusions::from_settings(&db.settings()?);
        context
            .confirmed_objective
            .take_if(|text| rules.mentions_excluded_site(text));
    }
    Ok(context)
}

/// The objective in force: the one in the user's context, else the newest
/// they confirmed in memory, else empty.
fn objective_in_force(conn: &Connection, row: &Row) -> AppResult<String> {
    if non_empty(&row.objective) {
        return Ok(row.objective.clone());
    }
    Ok(conn
        .query_row(
            "SELECT text FROM project_memory_items
             WHERE kind='objective' AND provenance='user_confirmed' AND status='current'
               AND project_key IN (SELECT value FROM json_each(?1))
             ORDER BY last_supported_at DESC,id LIMIT 1",
            [serde_json::to_string(&keys_of(conn, &row.id)?)?],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default())
}

/// Makes the objectives the user confirmed in memory history, unlinked from
/// each other so that forgetting one brings no other back. Returns how many
/// were current.
fn end_confirmed_objectives(conn: &Connection, keys: &[String], now: i64) -> AppResult<usize> {
    let keys = serde_json::to_string(keys)?;
    let of_user = "kind='objective' AND provenance='user_confirmed'
           AND project_key IN (SELECT value FROM json_each(?1))";
    let ended = conn.execute(
        &format!(
            "UPDATE project_memory_items SET status='historical',updated_at=?2
             WHERE status='current' AND {of_user}"
        ),
        params![keys, now],
    )?;
    conn.execute(
        &format!(
            "UPDATE project_memory_items SET superseded_by=NULL
             WHERE superseded_by IS NOT NULL AND {of_user}"
        ),
        [&keys],
    )?;
    Ok(ended)
}

/// Saves the user's context fields. `expected_updated_at` must be the
/// `updatedAt` the editor loaded; otherwise the save is refused with a
/// `conflict:` error and nothing changes.
pub(crate) fn save_user_context(
    db: &Database,
    id: &str,
    patch: &ContextPatch,
    expected_updated_at: i64,
) -> AppResult<ProjectContext> {
    write(db, |conn, now| {
        save_context_in(conn, id, patch, expected_updated_at, now)
    })
}

fn save_context_in(
    conn: &Connection,
    id: &str,
    patch: &ContextPatch,
    expected_updated_at: i64,
    now: i64,
) -> AppResult<ProjectContext> {
    let about = patch
        .about
        .as_deref()
        .map(|value| clean_context(value, "About", MAX_ABOUT_CHARS))
        .transpose()?;
    let objective = patch
        .objective
        .as_deref()
        .map(|value| clean_context(value.trim(), "The objective", MAX_OBJECTIVE_CHARS))
        .transpose()?;
    let instructions = patch
        .instructions
        .as_deref()
        .map(|value| clean_context(value, "Instructions", MAX_INSTRUCTIONS_CHARS))
        .transpose()?;
    let row = require(conn, id)?;
    if row.context_updated_at != expected_updated_at {
        return Err(AppError::Conflict(
            "this project's context was changed elsewhere. Reload it and try again.".into(),
        ));
    }
    let mut changed = Vec::new();
    for (field, label, value, old) in [
        ("about", "About", &about, &row.about),
        ("objective", "Objective", &objective, &row.objective),
        (
            "instructions",
            "Instructions",
            &instructions,
            &row.instructions,
        ),
    ] {
        if let Some(value) = value.as_ref().filter(|value| *value != old) {
            conn.execute(
                &format!("UPDATE projects SET {field}=?2 WHERE id=?1"),
                params![row.id, value],
            )?;
            changed.push(label);
        }
    }
    // Clearing it also ends the one confirmed in memory, which would
    // otherwise take its place.
    if objective.as_ref().is_some_and(String::is_empty)
        && end_confirmed_objectives(conn, &keys_of(conn, &row.id)?, now)? > 0
        && !changed.contains(&"Objective")
    {
        changed.push("Objective");
    }
    if !changed.is_empty() {
        // Strictly increasing, so two saves in one second still conflict.
        conn.execute(
            "UPDATE projects SET context_updated_at=MAX(?2, context_updated_at + 1), updated_at=?2
             WHERE id=?1",
            params![row.id, now],
        )?;
        log(
            conn,
            &row.id,
            "contextEdited",
            &format!("Edited {}", changed.join(", ").to_lowercase()),
            None,
            now,
        )?;
    }
    context_of(conn, &require(conn, &row.id)?)
}

// ------------------------------------------------------------ associations

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectAssociation {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub value: String,
    pub mode: String,
    pub created_at: i64,
}

/// The stored form of an association value, or why it is not valid.
/// Hosts shared by many unrelated projects: an include rule on one would
/// attribute unrelated work (and share it with the project's agents).
const BROAD_HOSTS: &[&str] = &[
    "github.com",
    "github.io",
    "gitlab.com",
    "bitbucket.org",
    "google.com",
    "docs.google.com",
    "drive.google.com",
    "mail.google.com",
    "notion.so",
    "notion.site",
    "figma.com",
    "slack.com",
    "linear.app",
    "atlassian.net",
    "vercel.app",
    "netlify.app",
    "herokuapp.com",
    "amazonaws.com",
    "cloudfront.net",
    "dropbox.com",
    "microsoft.com",
    "office.com",
    "sharepoint.com",
    "live.com",
    "apple.com",
    "icloud.com",
    "youtube.com",
    "medium.com",
    "stackoverflow.com",
    "wikipedia.org",
    "reddit.com",
    "x.com",
    "twitter.com",
];

/// Second-level labels registries sell names under (`co.uk`, `com.au`).
const PUBLIC_SECOND_LEVELS: &[&str] = &["co", "com", "net", "org", "gov", "ac", "edu", "ne", "or"];

/// Whether `host` (lowercase) is a public suffix or a broad shared host.
fn broad_host(host: &str) -> bool {
    let labels = host.split('.').collect::<Vec<_>>();
    match labels.as_slice() {
        [_] => true,
        [second, top] if top.len() == 2 && PUBLIC_SECOND_LEVELS.contains(second) => true,
        _ => BROAD_HOSTS.contains(&host),
    }
}

fn clean_association(kind: &str, value: &str) -> AppResult<String> {
    let value = value.trim();
    let invalid = |message: &str| Err(AppError::InvalidInput(message.into()));
    if value.is_empty() || value.chars().count() > MAX_ASSOCIATION_CHARS {
        return invalid("Enter a value of at most 1024 characters.");
    }
    if value.chars().any(char::is_control) {
        return invalid("The value cannot contain control characters.");
    }
    let web = |value: &str| {
        url::Url::parse(value)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
    };
    match kind {
        "folder" => {
            if value.starts_with('/') || value.starts_with("~/") {
                Ok(value.trim_end_matches('/').to_string()).map(|path: String| {
                    if path.is_empty() {
                        "/".to_string()
                    } else {
                        path
                    }
                })
            } else {
                invalid("A folder must be an absolute path, like ~/code/memoprism.")
            }
        }
        "repository" => {
            if value.starts_with('/') || value.starts_with("~/") {
                Ok(value.trim_end_matches('/').to_string())
            } else if let Some(url) = web(value) {
                Ok(url.as_str().trim_end_matches('/').to_string())
            } else if value.starts_with("git@") && value.contains(':') {
                Ok(value.to_string())
            } else {
                invalid("A repository must be a local path or a repository URL.")
            }
        }
        "domain" => {
            let domain = value.to_ascii_lowercase();
            let domain = domain.trim_start_matches("www.");
            if domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && domain
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
            {
                if broad_host(domain) {
                    return invalid(&format!(
                        "\"{domain}\" is shared by many unrelated sites or projects, so matching every page on it would pull unrelated work into this project and to its agents. Add a URL prefix with a path instead, like https://{domain}/your-team/your-project."
                    ));
                }
                Ok(domain.to_string())
            } else {
                invalid("A domain looks like example.com (no https:// or path).")
            }
        }
        "urlPrefix" => match web(value) {
            Some(mut url) => {
                url.set_fragment(None);
                url.set_query(None);
                let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
                let host = host.trim_start_matches("www.");
                if url.path().trim_matches('/').is_empty() && broad_host(host) {
                    return invalid(&format!(
                        "\"{host}\" is shared by many unrelated sites or projects. Add a path to the URL prefix, like https://{host}/your-team/your-project."
                    ));
                }
                Ok(url.to_string())
            }
            None => invalid("A URL prefix must start with http:// or https://."),
        },
        _ => invalid("Unknown association kind."),
    }
}

pub(crate) fn list_associations(db: &Database, id: &str) -> AppResult<Vec<ProjectAssociation>> {
    let conn = db.conn();
    let row = require(&conn, id)?;
    let mut statement = conn.prepare(
        "SELECT id,project_id,kind,value,mode,created_at FROM project_associations
         WHERE project_id=?1 ORDER BY created_at, id",
    )?;
    let rows = statement.query_map([&row.id], |row| {
        Ok(ProjectAssociation {
            id: row.get(0)?,
            project_id: row.get(1)?,
            kind: row.get(2)?,
            value: row.get(3)?,
            mode: row.get(4)?,
            created_at: row.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(crate) fn add_association(
    db: &Database,
    id: &str,
    kind: &str,
    value: &str,
    mode: &str,
) -> AppResult<ProjectAssociation> {
    if !matches!(mode, "include" | "exclude") {
        return Err(AppError::InvalidInput(
            "An association includes or excludes.".into(),
        ));
    }
    let value = clean_association(kind, value)?;
    let association_id = write(db, |conn, now| {
        let row = require(conn, id)?;
        let existing: Option<String> = conn
            .query_row(
                "SELECT id FROM project_associations
                 WHERE project_id=?1 AND kind=?2 AND value=?3 AND mode=?4",
                params![row.id, kind, value, mode],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(existing) = existing {
            return Ok(existing);
        }
        let association_id = format!("pas_{}", Uuid::new_v4().simple());
        conn.execute(
            "INSERT INTO project_associations(id,project_id,kind,value,mode,created_at)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![association_id, row.id, kind, value, mode, now],
        )?;
        Ok(association_id)
    })?;
    list_associations(db, id)?
        .into_iter()
        .find(|association| association.id == association_id)
        .ok_or_else(|| AppError::InvalidInput("The association was not saved.".into()))
}

pub(crate) fn remove_association(db: &Database, id: &str, association_id: &str) -> AppResult<()> {
    write(db, |conn, _| {
        let row = require(conn, id)?;
        conn.execute(
            "DELETE FROM project_associations WHERE id=?1 AND project_id=?2",
            params![association_id, row.id],
        )?;
        Ok(())
    })
}

// ------------------------------------------------------------ merge

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MergeConflict {
    pub field: &'static str,
    pub source: String,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentRef {
    pub client_id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MergePreview {
    pub source: ProjectRecord,
    pub target: ProjectRecord,
    /// Names that move to the target (kept as its aliases).
    pub names: Vec<String>,
    pub sessions: usize,
    pub memory_items: usize,
    pub resources: usize,
    pub agent_reports: usize,
    pub conflicts: Vec<MergeConflict>,
    /// Agents that can read the target but not the source: they would see
    /// the source's content after the merge.
    pub agents_gaining_access: Vec<AgentRef>,
    /// Agents that can read the source but not the target: they lose it.
    pub agents_losing_access: Vec<AgentRef>,
}

fn count_by_keys(conn: &Connection, table: &str, keys: &[String], extra: &str) -> AppResult<usize> {
    let count: i64 = conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM {table} WHERE project_key IN (SELECT value FROM json_each(?1)){extra}"
        ),
        [serde_json::to_string(keys)?],
        |row| row.get(0),
    )?;
    Ok(count as usize)
}

/// Approved agents with a current `projects` grant (their own or global),
/// with their allowlist (`None` = every project).
fn reading_agents(conn: &Connection) -> AppResult<Vec<(AgentRef, Option<Vec<String>>)>> {
    let now = Utc::now().timestamp();
    let (global, global_deny): (bool, bool) = conn.query_row(
        "SELECT
           EXISTS(SELECT 1 FROM mcp_grants WHERE client_id IS NULL AND scope='projects'
             AND mode<>'deny' AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?1)),
           EXISTS(SELECT 1 FROM mcp_grants WHERE client_id IS NULL AND scope='projects'
             AND mode='deny' AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?1))",
        [now],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if global_deny {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare(
        "SELECT c.id,c.label,c.project_allowlist,
           EXISTS(SELECT 1 FROM mcp_grants g WHERE g.client_id=c.id AND g.scope='projects'
             AND g.mode<>'deny' AND g.revoked_at IS NULL
             AND (g.expires_at IS NULL OR g.expires_at > ?1)),
           EXISTS(SELECT 1 FROM mcp_grants g WHERE g.client_id=c.id AND g.scope='projects'
             AND g.mode='deny' AND g.revoked_at IS NULL
             AND (g.expires_at IS NULL OR g.expires_at > ?1))
         FROM mcp_clients c WHERE c.status='approved' ORDER BY c.created_at, c.id",
    )?;
    let rows = statement.query_map([now], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, bool>(3)?,
            row.get::<_, bool>(4)?,
        ))
    })?;
    let mut agents = Vec::new();
    for row in rows {
        let (client_id, label, allowlist, granted, denied) = row?;
        // `ask` counts: the agent can ask for and be given access.
        if denied || !(granted || global) {
            continue;
        }
        // An unreadable allowlist fails closed: no projects.
        let allowlist = allowlist.map(|json| serde_json::from_str(&json).unwrap_or_default());
        agents.push((AgentRef { client_id, label }, allowlist));
    }
    Ok(agents)
}

fn non_empty(value: &str) -> bool {
    !value.trim().is_empty()
}

fn merge_pair(conn: &Connection, source_id: &str, target_id: &str) -> AppResult<(Row, Row)> {
    let source = require(conn, source_id)?;
    let target = require(conn, target_id)?;
    if source.id == target.id {
        return Err(AppError::InvalidInput(
            "Choose two different projects to merge.".into(),
        ));
    }
    if source.status == "ignored" || target.status == "ignored" {
        return Err(AppError::InvalidInput(
            "That project no longer exists.".into(),
        ));
    }
    Ok((source, target))
}

pub(crate) fn preview_merge(
    db: &Database,
    source_id: &str,
    target_id: &str,
) -> AppResult<MergePreview> {
    let conn = db.conn();
    let rules = rules_of(&conn)?;
    let (source, target) = merge_pair(&conn, source_id, target_id)?;
    let keys = keys_of(&conn, &source.id)?;
    let names = {
        let mut statement =
            conn.prepare("SELECT display FROM project_names WHERE project_id=?1 ORDER BY rowid")?;
        let rows = statement.query_map([&source.id], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let resources: i64 = conn.query_row(
        "SELECT COUNT(*) FROM project_resources WHERE project_id=?1",
        [&source.id],
        |row| row.get(0),
    )?;
    let mut conflicts = Vec::new();
    let objectives = (
        objective_in_force(&conn, &source)?,
        objective_in_force(&conn, &target)?,
    );
    for (field, source_text, target_text) in [
        ("objective", &objectives.0, &objectives.1),
        ("instructions", &source.instructions, &target.instructions),
        ("about", &source.about, &target.about),
    ] {
        if non_empty(source_text) && non_empty(target_text) && source_text != target_text {
            conflicts.push(MergeConflict {
                field,
                source: source_text.clone(),
                target: target_text.clone(),
            });
        }
    }
    let can_read = |allowlist: &Option<Vec<String>>, id: &str| {
        allowlist
            .as_ref()
            .is_none_or(|ids| ids.iter().any(|value| value == id))
    };
    let mut gaining = Vec::new();
    let mut losing = Vec::new();
    for (agent, allowlist) in reading_agents(&conn)? {
        match (
            can_read(&allowlist, &source.id),
            can_read(&allowlist, &target.id),
        ) {
            (false, true) => gaining.push(agent),
            (true, false) => losing.push(agent),
            _ => {}
        }
    }
    Ok(MergePreview {
        names,
        sessions: count_by_keys(&conn, "work_sessions", &keys, "")?,
        memory_items: count_by_keys(&conn, "project_memory_items", &keys, "")?,
        resources: resources as usize,
        agent_reports: count_by_keys(
            &conn,
            "agent_project_reports",
            &keys,
            " AND status='active'",
        )?,
        conflicts,
        agents_gaining_access: gaining,
        agents_losing_access: losing,
        source: record_in(&conn, &rules, source)?,
        target: record_in(&conn, &rules, target)?,
    })
}

/// Merges `source` into `target`: names, memory (the target's item wins a
/// dedupe collision), tombstones, agent reports, sessions, overrides,
/// suggested descriptions, resources and associations move to the target;
/// the source is marked
/// `merged`. The user's text is never silently combined: an empty target
/// field takes the source's; otherwise about and instructions get the
/// source's text appended under "From <source name>", and the target's
/// objective is kept. Allowlists never gain the target.
fn merge_in(conn: &Connection, source_id: &str, target_id: &str, now: i64) -> AppResult<()> {
    let (source, target) = merge_pair(conn, source_id, target_id)?;
    let target_key = project_key(&target.name);
    let keys = keys_of(conn, &source.id)?;
    let json_keys = serde_json::to_string(&keys)?;
    let keeps_objective = non_empty(&objective_in_force(conn, &target)?);
    if keeps_objective {
        end_confirmed_objectives(conn, &keys, now)?;
    }
    conn.execute(
        "UPDATE project_names SET project_id=?2,
           source=CASE source WHEN 'name' THEN 'merged' ELSE source END
         WHERE project_id=?1",
        params![source.id, target.id],
    )?;
    // Memory: re-keyed to the target's name; a collision keeps the target's,
    // unless only the source's was confirmed by the user, or the target's
    // outcome was taken back since.
    let pairs = |only: &str| -> AppResult<Vec<(String, String)>> {
        let mut statement = conn.prepare(&format!(
            "SELECT s.id,t.id FROM project_memory_items t
             JOIN project_memory_items s ON s.kind=t.kind AND s.dedupe_key=t.dedupe_key
             WHERE t.project_key=?2 AND s.project_key<>?2 {only}
               AND s.project_key IN (SELECT value FROM json_each(?1))"
        ))?;
        let rows = statement.query_map(params![json_keys, target_key], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    };
    let outranking = "AND s.provenance='user_confirmed' AND (t.provenance<>'user_confirmed'
          OR (t.kind='completed' AND t.status<>'recorded' AND s.status='recorded')
          OR (t.kind='objective' AND t.status<>'current' AND s.status='current'))";
    let mut replaced = HashSet::new();
    for (kept, dropped) in pairs(outranking)? {
        // Two old names of the source can both say it; the first stays.
        if replaced.insert(dropped.clone()) {
            crate::progress::review::follow_item(conn, &dropped, &kept)?;
        }
    }
    let replaced = serde_json::to_string(&replaced)?;
    for (table, column) in [
        ("project_memory_evidence", "item_id"),
        ("project_memory_items", "id"),
    ] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE {column} IN (SELECT value FROM json_each(?1))"),
            [&replaced],
        )?;
    }
    conn.execute(
        "UPDATE OR IGNORE project_memory_items SET project_key=?2
         WHERE project_key IN (SELECT value FROM json_each(?1))",
        params![json_keys, target_key],
    )?;
    for (dropped, kept) in pairs("")? {
        crate::progress::review::follow_item(conn, &dropped, &kept)?;
    }
    let leftover = "SELECT id FROM project_memory_items
         WHERE project_key IN (SELECT value FROM json_each(?1)) AND project_key<>?2";
    conn.execute(
        &format!("DELETE FROM project_memory_evidence WHERE item_id IN ({leftover})"),
        params![json_keys, target_key],
    )?;
    conn.execute(
        &format!("DELETE FROM project_memory_items WHERE id IN ({leftover})"),
        params![json_keys, target_key],
    )?;
    conn.execute(
        "UPDATE OR IGNORE project_memory_tombstones SET project_key=?2
         WHERE project_key IN (SELECT value FROM json_each(?1))",
        params![json_keys, target_key],
    )?;
    conn.execute(
        "DELETE FROM project_memory_tombstones
         WHERE project_key IN (SELECT value FROM json_each(?1)) AND project_key<>?2",
        params![json_keys, target_key],
    )?;
    conn.execute(
        "UPDATE agent_project_reports SET project_key=?2
         WHERE project_key IN (SELECT value FROM json_each(?1))",
        params![json_keys, target_key],
    )?;
    conn.execute(
        "UPDATE work_sessions SET project_key=?2, project_name=?3
         WHERE project_key IN (SELECT value FROM json_each(?1))",
        params![json_keys, target_key, target.name],
    )?;
    for table in [
        "work_session_overrides",
        "project_resources",
        "activity_corrections",
    ] {
        conn.execute(
            &format!("UPDATE {table} SET project_id=?2 WHERE project_id=?1"),
            params![source.id, target.id],
        )?;
    }
    crate::progress::tasks::merge_in(conn, &source.id, &source.name, &target.id)?;
    crate::progress::review::merge_in(conn, &source.id, &target.id)?;
    about_suggestions::merge_in(conn, &source.id, &target.id, now)?;
    // Where both name the same deliverable, the target's stays.
    for table in ["project_deliverables", "progress_reviews"] {
        conn.execute(
            &format!("UPDATE OR IGNORE {table} SET project_id=?2 WHERE project_id=?1"),
            params![source.id, target.id],
        )?;
        conn.execute(
            &format!("DELETE FROM {table} WHERE project_id=?1"),
            [&source.id],
        )?;
    }
    conn.execute(
        "UPDATE OR IGNORE project_associations SET project_id=?2 WHERE project_id=?1",
        params![source.id, target.id],
    )?;
    conn.execute(
        "DELETE FROM project_associations WHERE project_id=?1",
        [&source.id],
    )?;
    // The user's own text.
    let combine = |source_text: &str, target_text: &str| -> String {
        if !non_empty(source_text) || source_text == target_text {
            target_text.to_string()
        } else if !non_empty(target_text) {
            source_text.to_string()
        } else {
            format!(
                "{}\n\n## From {}\n\n{}",
                target_text.trim_end(),
                source.name,
                source_text.trim()
            )
        }
    };
    let about = combine(&source.about, &target.about);
    let instructions = combine(&source.instructions, &target.instructions);
    let objective = if keeps_objective {
        target.objective.clone()
    } else {
        source.objective.clone()
    };
    if (&about, &instructions, &objective)
        != (&target.about, &target.instructions, &target.objective)
    {
        conn.execute(
            "UPDATE projects SET about=?2, instructions=?3, objective=?4,
               context_updated_at=MAX(?5, context_updated_at + 1) WHERE id=?1",
            params![target.id, about, instructions, objective, now],
        )?;
    }
    conn.execute(
        "UPDATE projects SET updated_at=?2 WHERE id=?1",
        params![target.id, now],
    )?;
    conn.execute(
        "UPDATE projects SET status='merged', merged_into=?2, updated_at=?3, archived_at=NULL
         WHERE id=?1",
        params![source.id, target.id, now],
    )?;
    log(
        conn,
        &source.id,
        "merged",
        &format!("Merged into {}", target.name),
        None,
        now,
    )?;
    log(
        conn,
        &target.id,
        "merged",
        &format!("Merged {} into this project", source.name),
        None,
        now,
    )?;
    remove_from_allowlists(conn, &source.id)
}

pub(crate) fn merge_projects(
    db: &Database,
    source_id: &str,
    target_id: &str,
) -> AppResult<ProjectRecord> {
    write(db, |conn, now| {
        // Where both say the same, one of two memory items goes.
        crate::progress::review::merging(conn, || {
            merge_in(conn, source_id.trim(), target_id.trim(), now)
        })
    })?;
    get_project(db, target_id.trim())
}

// ------------------------------------------------------------ sessions

/// Assigns a work session to an active project, or to none (`None`). The
/// stored session changes now; the override keeps it through rebuilds. When
/// single events of it were corrected before, the move is stored on its
/// events instead, so the latest answer wins for all of them.
pub(crate) fn reassign_work_session(
    db: &Database,
    session_id: &str,
    project_id: Option<&str>,
) -> AppResult<()> {
    write(db, |conn, now| {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_sessions WHERE id=?1)",
            [session_id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(AppError::InvalidInput(
                "That work session no longer exists.".into(),
            ));
        }
        let project = match project_id.map(str::trim).filter(|id| !id.is_empty()) {
            Some(id) => {
                let row = require(conn, id)?;
                if row.status != "active" {
                    return Err(AppError::InvalidInput(
                        "Work can only be assigned to an active project.".into(),
                    ));
                }
                Some(row)
            }
            None => None,
        };
        let project_id = project.as_ref().map(|row| row.id.as_str());
        let events = {
            let mut statement = conn.prepare(
                "SELECT event_id FROM work_session_events
                 WHERE session_id=?1 AND attribution<>'interruption'",
            )?;
            let rows = statement.query_map([session_id], |row| row.get::<_, i64>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let corrected: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM activity_corrections WHERE project_set=1
               AND event_id IN (SELECT value FROM json_each(?1)))",
            [serde_json::to_string(&events)?],
            |row| row.get(0),
        )?;
        if corrected {
            crate::progress::correct_events_in(conn, &events, project_id, now)?;
        } else {
            conn.execute(
                "INSERT INTO work_session_overrides(session_id,project_id,created_at) VALUES(?1,?2,?3)
                 ON CONFLICT(session_id) DO UPDATE SET project_id=excluded.project_id,
                   created_at=excluded.created_at",
                params![session_id, project_id, now],
            )?;
            crate::intelligence::memory_store::withdraw_moved(conn, &events, project_id)?;
        }
        conn.execute(
            "UPDATE work_sessions SET project_key=?2, project_name=?3, updated_at=?4 WHERE id=?1",
            params![
                session_id,
                project.as_ref().map(|row| project_key(&row.name)),
                project.as_ref().map(|row| &row.name),
                now
            ],
        )?;
        Ok(())
    })
}

// ------------------------------------------------------------ history

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectHistoryEntry {
    pub id: String,
    pub at: i64,
    pub kind: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
    /// The AI app that reported it, by the name people know it by.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
}

/// The project's history, newest first, strictly before `before` (all when
/// `None`), at most `limit` entries: work sessions, memory lifecycle
/// (objectives, decisions, completions, blockers, resolutions), agent
/// reports and the project's own lifecycle events. Text naming an excluded
/// app or site is left out.
pub(crate) fn project_history(
    db: &Database,
    id: &str,
    before: Option<i64>,
    limit: usize,
) -> AppResult<Vec<ProjectHistoryEntry>> {
    use crate::intelligence::memory_store::{
        agent_display_name, items_for_projects, text_excluded, MemoryKind,
    };
    let limit = limit.clamp(1, MAX_HISTORY_LIMIT);
    let before = before.unwrap_or(i64::MAX);
    let (row, keys, rules) = {
        let conn = db.conn();
        let row = require(&conn, id)?;
        let keys = keys_of(&conn, &row.id)?;
        (row, keys, rules_of(&conn)?)
    };
    let clean = |text: &str| {
        crate::intelligence::evidence::clean_text(text, 300)
            .filter(|text| !rules.mentions_excluded(text))
    };
    let mut entries = Vec::new();
    // Work sessions.
    let since = 0;
    for session in
        crate::intelligence::sessions::sessions_for_projects(db, &keys, since, usize::MAX)?
            .into_iter()
            .filter(|session| session.ended_at < before)
            .take(limit)
    {
        let Some(title) = clean(&crate::intelligence::summary::display_headline(
            &session.facts,
            session.active_seconds,
        )) else {
            continue;
        };
        entries.push(ProjectHistoryEntry {
            id: format!("session:{}", session.id),
            at: session.ended_at,
            kind: "session".into(),
            title,
            detail: None,
            provenance: Some("observed".into()),
            agent_name: None,
            session_id: Some(session.id),
            item_id: None,
        });
    }
    // Memory lifecycle.
    for item in items_for_projects(db, &keys, true)? {
        if !item.may_be_stated() || text_excluded(&rules, &item) {
            continue;
        }
        let kind = match item.kind {
            MemoryKind::Decision => "decision",
            MemoryKind::Completed => "completed",
            MemoryKind::Objective => "objective",
            MemoryKind::Blocker => "blocker",
            _ => "",
        };
        let Some(text) = clean(&item.text) else {
            continue;
        };
        let agent_name = item.source_agent_name.as_deref().and_then(clean);
        if !kind.is_empty() && item.created_at < before {
            entries.push(ProjectHistoryEntry {
                id: format!("item:{}", item.id),
                at: item.created_at,
                kind: kind.into(),
                title: text.clone(),
                detail: None,
                provenance: Some(item.provenance.as_str().into()),
                agent_name: agent_name.clone(),
                session_id: None,
                item_id: Some(item.id.clone()),
            });
        }
        if item.status == "resolved" && item.updated_at < before {
            entries.push(ProjectHistoryEntry {
                id: format!("resolved:{}", item.id),
                at: item.updated_at,
                kind: "resolved".into(),
                title: text,
                detail: None,
                provenance: Some(item.provenance.as_str().into()),
                agent_name,
                session_id: None,
                item_id: Some(item.id),
            });
        }
    }
    let conn = db.conn();
    // Agent reports.
    {
        let mut statement = conn.prepare(
            "SELECT id,client_name,received_at,payload_json FROM agent_project_reports
             WHERE status='active' AND received_at < ?2
               AND project_key IN (SELECT value FROM json_each(?1))
             ORDER BY received_at DESC LIMIT ?3",
        )?;
        let rows = statement.query_map(
            params![serde_json::to_string(&keys)?, before, limit as i64],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )?;
        for row in rows {
            let (report_id, client, at, payload) = row?;
            let report: crate::intelligence::memory_store::AgentReport =
                serde_json::from_str(&payload).unwrap_or_default();
            let agent_name = clean(&agent_display_name(&client));
            entries.push(ProjectHistoryEntry {
                id: format!("report:{report_id}"),
                at,
                kind: "agentReport".into(),
                title: format!(
                    "Update from {}",
                    agent_name.as_deref().unwrap_or("an AI app")
                ),
                detail: report.summary.as_deref().and_then(clean),
                provenance: Some("agent_reported".into()),
                agent_name,
                session_id: None,
                item_id: None,
            });
        }
    }
    // Lifecycle events.
    {
        let mut statement = conn.prepare(
            "SELECT id,at,kind,title,detail FROM project_events
             WHERE project_id=?1 AND at < ?2 ORDER BY at DESC, id DESC LIMIT ?3",
        )?;
        let rows = statement.query_map(params![row.id, before, limit as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (event_id, at, kind, title, detail) = row?;
            entries.push(ProjectHistoryEntry {
                id: format!("event:{event_id}"),
                at,
                kind,
                title: clean(&title).unwrap_or_default(),
                detail: detail.as_deref().and_then(clean),
                provenance: None,
                agent_name: None,
                session_id: None,
                item_id: None,
            });
        }
    }
    // Stable: each source is already newest first, so equal times keep it.
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.at));
    entries.truncate(limit);
    Ok(entries)
}

/// Fewest recorded occurrences inside the project's sessions before a
/// workflow is listed as the project's.
const MIN_PROJECT_WORKFLOW_OCCURRENCES: usize = 2;

/// A workflow linked to a project: most of its recorded occurrences
/// happened during work sessions attributed to the project.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectWorkflow {
    #[serde(flatten)]
    pub workflow: crate::agent::Workflow,
    /// Recorded occurrences that overlap one of the project's sessions.
    pub project_occurrences: usize,
    /// Occurrences recorded for the workflow (its evidence).
    pub recorded_occurrences: usize,
}

/// The workflows seen during this project's work, most linked first. A
/// workflow is linked when at least two of its recorded occurrences, and at
/// least half of them, overlap a work session attributed to the project
/// (by any of its names). Dismissed workflows are left out. Read only: this
/// never enables or changes a workflow.
pub(crate) fn project_workflows(db: &Database, id: &str) -> AppResult<Vec<ProjectWorkflow>> {
    let sessions = {
        let conn = db.conn();
        let row = require(&conn, id)?;
        let keys = keys_of(&conn, &row.id)?;
        let mut statement = conn.prepare(&format!(
            "SELECT started_at,ended_at FROM work_sessions WHERE {}",
            crate::intelligence::sessions::OF_PROJECTS
        ))?;
        let rows = statement.query_map([serde_json::to_string(&keys)?], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let mut linked = crate::agent::workflows(db)?
        .into_iter()
        .filter(|workflow| workflow.status != "dismissed")
        .filter_map(|workflow| {
            let recorded = workflow.evidence.len();
            let matched = workflow
                .evidence
                .iter()
                .filter(|occurrence| {
                    sessions.iter().any(|(start, end)| {
                        occurrence.started_at <= *end && occurrence.ended_at >= *start
                    })
                })
                .count();
            (matched >= MIN_PROJECT_WORKFLOW_OCCURRENCES && matched * 2 >= recorded).then_some(
                ProjectWorkflow {
                    workflow,
                    project_occurrences: matched,
                    recorded_occurrences: recorded,
                },
            )
        })
        .collect::<Vec<_>>();
    linked.sort_by(|left, right| {
        right
            .project_occurrences
            .cmp(&left.project_occurrences)
            .then_with(|| right.workflow.last_seen_at.cmp(&left.workflow.last_seen_at))
    });
    Ok(linked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::MIGRATIONS,
        intelligence::understanding::{
            agent_context_for, project_understanding, render_brief, Purpose,
        },
        models::ActivityEvent,
    };

    const NOW: i64 = 1_800_000_000;

    fn profile(db: &Database, names: &[&str], day: &str) {
        let profile = ProfileDocument {
            active_projects: names.iter().map(|name| name.to_string()).collect(),
            ..Default::default()
        };
        db.commit_profile_refresh(&profile, &[], day, "daily", None)
            .unwrap();
    }

    fn by_name(db: &Database, name: &str) -> ProjectRecord {
        list_projects(db, true)
            .unwrap()
            .into_iter()
            .find(|project| project.name == name)
            .unwrap_or_else(|| panic!("no project {name}"))
    }

    fn statuses(db: &Database) -> Vec<(String, String)> {
        list_projects(db, true)
            .unwrap()
            .into_iter()
            .map(|project| (project.name, project.status))
            .collect()
    }

    fn rules(db: &Database) -> Exclusions {
        Exclusions::from_settings(&db.settings().unwrap())
    }

    fn agent_projects(db: &Database, allowlist: Option<&[String]>) -> Vec<String> {
        crate::projects::resolved(db)
            .unwrap()
            .active
            .into_iter()
            .filter(|project| crate::projects::allowlist_covers(allowlist, project))
            .map(|project| project.name)
            .collect()
    }

    fn agent_context(
        db: &Database,
        allowlist: Option<&[String]>,
        project: &str,
    ) -> AppResult<String> {
        agent_context_for(
            db,
            &rules(db),
            allowlist,
            Some(project),
            None,
            NOW - 30 * 86_400,
            false,
            NOW,
            1 << 20,
        )
        .map(|value| value.to_string())
    }

    fn insert_item(
        db: &Database,
        id: &str,
        key: &str,
        kind: &str,
        text: &str,
        provenance: &str,
        at: i64,
    ) {
        db.conn()
            .execute(
                "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                   status,certainty,created_at,last_supported_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,'current','high',?7,?7,?7)",
                params![
                    id,
                    key,
                    kind,
                    text,
                    crate::intelligence::memory_store::dedupe_key(text),
                    provenance,
                    at
                ],
            )
            .unwrap();
    }

    /// A database at user_version 17 (before the registry) with name-based
    /// projects, typed corrections, memory and a key allowlist.
    fn legacy_fixture(path: &std::path::Path) {
        let conn = Connection::open(path).unwrap();
        for sql in &MIGRATIONS[..17] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 17).unwrap();
        let profile = ProfileDocument {
            summary: "Builds developer tools".into(),
            active_projects: vec!["Memoprism alpha".into(), "Atlas".into(), "Payroll".into()],
            ..Default::default()
        };
        conn.execute(
            "INSERT INTO profile_versions(created_at,run_day,run_kind,document)
             VALUES(1,'2026-12-01','daily',?1)",
            [serde_json::to_string(&profile).unwrap()],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO user_corrections(id,kind,subject,target,value,created_at,updated_at) VALUES
               ('rename','project_rename','Memoprism','Memoprism alpha','',10,10),
               ('retire','project_retire','Payroll',NULL,'',11,11),
               ('add','project_add','Orion',NULL,'',12,12);
             INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,status,
               certainty,created_at,last_supported_at,updated_at) VALUES
               ('m1','memoprism alpha','decision','Store everything locally in SQLite','sqlite',
                'user_confirmed','current','high',5,5,5);
             INSERT INTO mcp_clients(id,label,kind,status,reported_name,created_at,project_allowlist)
             VALUES
               ('c1','Codex','codex','pending','codex',1,'[\"memoprism alpha\",\"payroll\",\"gone\"]'),
               ('c2','Cursor','cursor','pending','cursor',1,NULL);",
        )
        .unwrap();
    }

    #[test]
    fn upgrade_migrates_visible_projects_and_converts_allowlists_once() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        legacy_fixture(&path);
        let db = Database::open(&path).unwrap();
        // The pre-migration backup still happens.
        assert_eq!(
            std::fs::read_dir(directory.path().join("backups"))
                .unwrap()
                .count(),
            1
        );
        assert_eq!(
            statuses(&db),
            [
                ("Memoprism".to_string(), "active".to_string()),
                ("Atlas".into(), "active".into()),
                ("Orion".into(), "active".into()),
                ("Payroll".into(), "archived".into()),
            ]
        );
        let memoprism = by_name(&db, "Memoprism");
        assert_eq!(memoprism.origin, "migrated");
        assert_eq!(memoprism.aliases, ["Memoprism alpha"]);
        assert_eq!(by_name(&db, "Orion").origin, "user");
        assert!(memoprism.id.starts_with("prj_") && memoprism.id.len() == 36);
        // The renamed project keeps its memory through the alias.
        let memory = crate::intelligence::understanding::project_memory(
            &db,
            &rules(&db),
            Some(&memoprism.id),
        )
        .unwrap();
        assert_eq!(memory[0].items.len(), 1);
        // Legacy keys become ids; the archived project keeps its entry; an
        // unknown key is dropped; no allowlist stays "every project".
        let payroll = by_name(&db, "Payroll").id;
        let stored =
            |db: &Database, id: &str| db.mcp_client(id).unwrap().unwrap().project_allowlist;
        assert_eq!(
            stored(&db, "c1"),
            Some(vec![memoprism.id.clone(), payroll.clone()])
        );
        assert_eq!(stored(&db, "c2"), None);
        // Agents see only active projects in their allowlist.
        let allowlist = stored(&db, "c1").unwrap();
        assert_eq!(agent_projects(&db, Some(&allowlist)), ["Memoprism"]);

        // Re-syncing and reopening create nothing new and keep ids.
        let before = list_projects(&db, true).unwrap();
        db.sync_project_registry().unwrap();
        drop(db);
        let db = Database::open(&path).unwrap();
        let after = list_projects(&db, true).unwrap();
        assert_eq!(
            before
                .iter()
                .map(|p| (&p.id, &p.name, &p.status))
                .collect::<Vec<_>>(),
            after
                .iter()
                .map(|p| (&p.id, &p.name, &p.status))
                .collect::<Vec<_>>()
        );
        let count: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM projects", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 4);
        assert_eq!(stored(&db, "c1"), Some(vec![memoprism.id, payroll]));
    }

    #[test]
    fn new_model_names_are_suggestions_and_ignored_ones_never_return() {
        let db = Database::in_memory().unwrap();
        profile(&db, &["Atlas"], "2026-12-01");
        profile(&db, &["Atlas", "Garden planner"], "2026-12-02");
        let garden = by_name(&db, "Garden planner");
        assert_eq!(
            (garden.status.as_str(), garden.origin.as_str()),
            ("suggested", "discovered")
        );
        assert!(garden
            .suggestion_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("no work sessions")));
        // Suggestions are used for attribution only: not confirmed, not served.
        let resolved = crate::projects::resolved(&db).unwrap();
        assert_eq!(resolved.names(), ["Atlas"]);
        assert_eq!(resolved.suggested[0].name, "Garden planner");
        assert_eq!(agent_projects(&db, None), ["Atlas"]);
        assert!(agent_context(&db, None, "Garden planner").is_err());
        let attribution = crate::projects::attribution_projects(&db).unwrap();
        assert_eq!(
            attribution
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["Atlas", "Garden planner"]
        );

        ignore_suggestion(&db, &garden.id).unwrap();
        profile(&db, &["Atlas", "garden PLANNER"], "2026-12-03");
        db.sync_project_registry().unwrap();
        assert_eq!(statuses(&db), [("Atlas".to_string(), "active".to_string())]);
        // Creating it by hand takes it back as the user's own project.
        let created = create_project(&db, "Garden Planner", Some("Raised beds")).unwrap();
        assert_eq!(
            (created.id.as_str(), created.status.as_str()),
            (garden.id.as_str(), "active")
        );
        assert_eq!(created.description, "Raised beds");

        // Accepting a suggestion confirms it.
        profile(&db, &["Atlas", "Lyra"], "2026-12-04");
        let lyra = accept_suggestion(&db, &by_name(&db, "Lyra").id).unwrap();
        assert_eq!(lyra.status, "active");
        assert_eq!(lyra.suggestion_reason, None);
    }

    #[test]
    fn create_validates_and_refuses_duplicates_and_archived_names() {
        let db = Database::in_memory().unwrap();
        assert!(create_project(&db, "   ", None).is_err());
        assert!(create_project(&db, &"x".repeat(121), None).is_err());
        let atlas = create_project(&db, "  Atlas  ", None).unwrap();
        assert_eq!(
            (atlas.name.as_str(), atlas.origin.as_str()),
            ("Atlas", "user")
        );
        assert!(create_project(&db, "atlas", None)
            .unwrap_err()
            .to_string()
            .contains("already exists"));
        set_project_status(&db, &atlas.id, "archived").unwrap();
        let error = create_project(&db, "ATLAS", None).unwrap_err().to_string();
        assert!(error.contains("archived"), "{error}");
        // A model name arriving after a user-created project is a suggestion.
        profile(&db, &["Atlas", "Vega"], "2026-12-01");
        assert_eq!(by_name(&db, "Vega").status, "suggested");
        assert_eq!(by_name(&db, "Atlas").status, "archived");
    }

    #[test]
    fn rename_keeps_id_aliases_and_agent_access() {
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        let vega = create_project(&db, "Vega", None).unwrap();
        let allowlist = vec![atlas.id.clone()];
        let renamed = update_project(
            &db,
            &atlas.id,
            &ProjectPatch {
                name: Some("Atlas 2".into()),
                color: Some("#3366FF".into()),
                pinned: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(renamed.id, atlas.id);
        assert_eq!(renamed.aliases, ["Atlas"]);
        assert_eq!(renamed.color.as_deref(), Some("#3366ff"));
        assert_eq!(agent_projects(&db, Some(&allowlist)), ["Atlas 2"]);
        assert!(agent_context(&db, Some(&allowlist), "Atlas").is_ok());
        // Another project's name (or alias) cannot be taken.
        let patch = |name: &str| ProjectPatch {
            name: Some(name.into()),
            ..Default::default()
        };
        assert!(update_project(&db, &vega.id, &patch("atlas")).is_err());
        assert!(update_project(&db, &vega.id, &patch("Atlas 2")).is_err());
        assert!(update_project(&db, &vega.id, &patch("Vega")).is_ok());
        assert!(update_project(
            &db,
            &vega.id,
            &ProjectPatch {
                color: Some("blue".into()),
                ..Default::default()
            }
        )
        .is_err());
        // The rename is in the history.
        let history = project_history(&db, &atlas.id, None, 10).unwrap();
        assert!(history
            .iter()
            .any(|entry| entry.kind == "renamed" && entry.title == "Renamed to Atlas 2"));
    }

    #[test]
    fn archive_hides_from_agents_and_restore_returns_the_same_access() {
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        create_project(&db, "Vega", None).unwrap();
        let allowlist = vec![atlas.id.clone()];
        set_project_status(&db, &atlas.id, "archived").unwrap();
        assert_eq!(agent_projects(&db, None), ["Vega"]);
        assert!(agent_context(&db, Some(&allowlist), "Atlas").is_err());
        // Still readable in the app, by id or name.
        let understanding =
            project_understanding(&db, &rules(&db), &atlas.id, NOW, Purpose::Ui).unwrap();
        assert_eq!(understanding.unwrap().project.project_id, atlas.id);
        assert!(list_projects(&db, false)
            .unwrap()
            .iter()
            .all(|project| project.id != atlas.id));
        // No new session attribution while archived.
        assert!(crate::projects::attribution_projects(&db)
            .unwrap()
            .iter()
            .all(|project| project.id != atlas.id));
        set_project_status(&db, &atlas.id, "active").unwrap();
        assert_eq!(agent_projects(&db, Some(&allowlist)), ["Atlas"]);
        assert!(agent_context(&db, Some(&allowlist), "Atlas").is_ok());
    }

    #[test]
    fn delete_forgets_or_detaches_learned_memory_and_access_never_returns() {
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        let orion = create_project(&db, "Orion", None).unwrap();
        insert_item(&db, "a1", "atlas", "decision", "Ship weekly", "observed", 1);
        insert_item(&db, "o1", "orion", "decision", "Use Rust", "observed", 1);
        db.conn()
            .execute_batch(
                "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
                   facts_json,input_hash,updated_at) VALUES
                   ('s1','atlas','Atlas',1,2,'{}','h',3),('s2','orion','Orion',1,2,'{}','h',3);
                 INSERT INTO activity_events(occurred_at,duration_seconds,app_name,source)
                   VALUES(1,0,'Code','app_focus');",
            )
            .unwrap();
        let (agent, _) = db.mcp_create_client("codex", "Agent", None, 1).unwrap();
        db.mcp_set_project_allowlist(&agent.id, Some(&[atlas.id.clone(), orion.id.clone()]), 2)
            .unwrap();
        let count = |sql: &str| -> i64 { db.conn().query_row(sql, [], |row| row.get(0)).unwrap() };

        delete_project(&db, &atlas.id, true).unwrap();
        assert_eq!(
            count("SELECT COUNT(*) FROM project_memory_items WHERE project_key='atlas'"),
            0
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM work_sessions WHERE project_key IS NULL"),
            1
        );
        assert_eq!(count("SELECT COUNT(*) FROM activity_events"), 1);
        delete_project(&db, &orion.id, false).unwrap();
        // Kept, detached: stored under the old key, served by no project.
        assert_eq!(
            count("SELECT COUNT(*) FROM project_memory_items WHERE project_key='orion'"),
            1
        );
        assert_eq!(
            db.mcp_client(&agent.id).unwrap().unwrap().project_allowlist,
            Some(vec![])
        );
        assert!(get_project(&db, &atlas.id).is_err());
        // Recreating a name does not regain access: it is a new id.
        let again = create_project(&db, "Atlas", None).unwrap();
        assert_ne!(again.id, atlas.id);
        assert!(agent_projects(&db, Some(&[atlas.id.clone(), orion.id.clone()])).is_empty());
    }

    #[test]
    fn user_context_is_cleaned_for_agents_but_kept_for_the_user() {
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        let token = get_user_context(&db, &atlas.id).unwrap().updated_at;
        save_user_context(
            &db,
            &atlas.id,
            &ContextPatch {
                about: Some("Billing service.\nOwner: dana@example.com".into()),
                objective: Some("Ship the export from /Users/dana/code/atlas".into()),
                instructions: Some("Run tests first.\nDeploy with token=abc123secret".into()),
            },
            token,
        )
        .unwrap();
        let context = agent_context(&db, None, "Atlas").unwrap();
        for leaked in ["dana@example.com", "/Users/dana", "abc123secret"] {
            assert!(!context.contains(leaked), "{leaked}: {context}");
        }
        assert!(context.contains("Billing service."), "{context}");
        assert!(context.contains("Run tests first."), "{context}");
        let stored = get_user_context(&db, &atlas.id).unwrap();
        assert!(stored.about.contains("dana@example.com"));
        assert!(stored.instructions.contains("token=abc123secret"));
        assert!(stored.objective.contains("/Users/dana/code/atlas"));
    }

    #[test]
    fn names_with_learned_data_are_never_silently_attached() {
        let db = Database::in_memory().unwrap();
        let orion = create_project(&db, "Orion", None).unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        insert_item(&db, "o1", "orion", "decision", "Use Rust", "observed", 1);
        db.conn()
            .execute_batch(
                "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
                   facts_json,input_hash,updated_at) VALUES('s1','orion','Orion',1,2,'{}','h',3);",
            )
            .unwrap();
        delete_project(&db, &orion.id, false).unwrap();
        let count = |sql: &str| -> i64 { db.conn().query_row(sql, [], |row| row.get(0)).unwrap() };

        // Renaming onto the orphaned name is refused.
        let rename = |id: &str, name: &str| {
            update_project(
                &db,
                id,
                &ProjectPatch {
                    name: Some(name.into()),
                    ..Default::default()
                },
            )
        };
        let error = rename(&atlas.id, "orion").unwrap_err().to_string();
        assert!(error.contains("Merge"), "{error}");
        assert_eq!(by_name(&db, "Atlas").aliases, Vec::<String>::new());

        // Renaming onto an ignored suggestion's learned data is refused too.
        profile(&db, &["Atlas", "Lyra"], "2026-12-04");
        let lyra = by_name(&db, "Lyra");
        db.conn()
            .execute_batch(
                "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
                   facts_json,input_hash,updated_at) VALUES('s2','lyra','Lyra',1,2,'{}','h',3);",
            )
            .unwrap();
        ignore_suggestion(&db, &lyra.id).unwrap();
        let error = rename(&atlas.id, "Lyra").unwrap_err().to_string();
        assert!(error.contains("Merge"), "{error}");
        // And onto another project's name, pointing at Merge.
        let vega = create_project(&db, "Vega", None).unwrap();
        let error = rename(&atlas.id, "Vega").unwrap_err().to_string();
        assert!(error.contains("use Merge"), "{error}");
        // A legacy rename correction onto it is refused before it is saved.
        assert!(check_rename_correction(&db, "Atlas", "vega").is_err());
        assert!(check_rename_correction(&db, "Atlas", "Atlas two").is_ok());
        assert_eq!(get_project(&db, &vega.id).unwrap().status, "active");

        // Creating a project with the orphaned name starts it empty: the old
        // memory and sessions are not attached.
        let again = create_project(&db, "Orion", None).unwrap();
        assert_ne!(again.id, orion.id);
        assert_eq!(
            count("SELECT COUNT(*) FROM project_memory_items WHERE project_key='orion'"),
            0
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM work_sessions WHERE project_key='orion'"),
            0
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM project_memory_items WHERE project_key LIKE '#detached:%'"),
            1
        );
        let context = agent_context(&db, None, "Orion").unwrap();
        assert!(!context.contains("Use Rust"), "{context}");
    }

    #[test]
    fn only_domain_endings_make_names_variants() {
        for (left, right) in [
            ("Piece.ai", "piece"),
            ("piece", "PIECE.AI"),
            ("Linear.app", "Linear"),
            ("Cal.com", "cal"),
            ("Socket.io", "socket"),
        ] {
            assert!(name_variants(left, right), "{left} / {right}");
        }
        for (left, right) in [
            ("Atlas", "Atlas Mobile"),
            ("Piece AI", "piece"),
            ("Piece.ai", "Piece.io"),
            ("Node.js", "node"),
            ("The Piece.ai", "The Piece"),
            ("Go.ai", "go"),
            ("Piece", "piece"),
        ] {
            assert!(!name_variants(left, right), "{left} / {right}");
        }
    }

    #[test]
    fn another_spelling_of_a_suggestion_joins_it_and_is_attributed_to_it() {
        let db = Database::in_memory().unwrap();
        profile(&db, &["Atlas"], "2026-12-01");
        profile(&db, &["Atlas", "Piece.ai"], "2026-12-02");
        let piece = by_name(&db, "Piece.ai");
        profile(&db, &["Atlas", "piece"], "2026-12-03");
        // Adding it leaves no second suggestion behind.
        accept_suggestion(&db, &piece.id).unwrap();
        assert!(list_projects(&db, true)
            .unwrap()
            .iter()
            .all(|project| project.status == "active"));

        assert_eq!(list_projects(&db, true).unwrap().len(), 2);
        assert_eq!(get_project(&db, &piece.id).unwrap().aliases, ["piece"]);
        let projects = crate::projects::attribution_projects(&db).unwrap();
        let event = ActivityEvent {
            id: Some(1),
            occurred_at: NOW,
            ended_at: None,
            duration_seconds: 60,
            app_name: "Code".into(),
            window_title: Some("next-env.d.ts — piece".into()),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: crate::models::ActivitySource::AppFocus,
            is_bootstrap: false,
        };
        let matched = crate::work_threads::attribute_events(&[event], &[], &projects);
        assert_eq!(projects[matched[0].unwrap()].id, piece.id);
    }

    #[test]
    fn another_spelling_never_joins_an_active_or_archived_project_by_itself() {
        let db = Database::in_memory().unwrap();
        profile(&db, &["Atlas"], "2026-12-01");
        let piece = create_project(&db, "Piece.ai", None).unwrap();
        let cal = create_project(&db, "Cal.com", None).unwrap();
        db.conn()
            .execute(
                "UPDATE projects SET status='archived' WHERE id=?1",
                [&cal.id],
            )
            .unwrap();
        profile(&db, &["Atlas", "piece", "cal"], "2026-12-02");

        let suggestion = by_name(&db, "piece");
        assert_eq!(suggestion.status, "suggested");
        assert_eq!(suggestion.variant_of.unwrap().id, piece.id);
        assert_eq!(by_name(&db, "Piece.ai").aliases, Vec::<String>::new());
        assert_eq!(by_name(&db, "cal").status, "suggested");
        assert_eq!(by_name(&db, "cal").variant_of, None);
    }

    #[test]
    fn different_endings_stay_apart_even_through_a_shared_spelling() {
        for names in [
            ["piece", "Piece.ai", "Piece.io"],
            ["Piece.ai", "piece", "Piece.io"],
        ] {
            let db = Database::in_memory().unwrap();
            profile(&db, &["Atlas"], "2026-12-01");
            profile(&db, &["Atlas", names[0], names[1], names[2]], "2026-12-02");
            let first = by_name(&db, names[0]);
            assert_eq!(first.aliases, [names[1]]);
            assert_eq!(by_name(&db, "Piece.io").status, "suggested");
            accept_suggestion(&db, &first.id).unwrap();
            assert_eq!(by_name(&db, "Piece.io").variant_of, None);
        }
    }

    #[test]
    fn a_name_never_joins_a_project_that_exclusions_hide() {
        let db = Database::in_memory().unwrap();
        profile(&db, &["Atlas"], "2026-12-01");
        profile(&db, &["Atlas", "Piece.ai"], "2026-12-02");
        let hidden = by_name(&db, "Piece.ai");
        let mut settings = db.settings().unwrap();
        settings.excluded_domains.push("piece.ai".into());
        db.save_settings(&settings).unwrap();
        profile(&db, &["Atlas", "piece"], "2026-12-03");
        assert_ne!(owner(&db.conn(), "piece").unwrap(), Some(hidden.id));
        assert_eq!(by_name(&db, "piece").status, "suggested");
    }

    #[test]
    fn variants_arriving_together_make_one_suggestion() {
        for (day, names) in [
            ("2026-12-02", ["Piece.ai", "piece"]),
            ("2026-12-03", ["piece", "Piece.ai"]),
        ] {
            let db = Database::in_memory().unwrap();
            profile(&db, &["Atlas"], "2026-12-01");
            profile(&db, &["Atlas", names[0], names[1]], day);
            let all = list_projects(&db, true).unwrap();
            assert_eq!(all.len(), 2, "{all:?}");
            assert_eq!(by_name(&db, names[0]).aliases, [names[1]]);
        }
    }

    #[test]
    fn a_variant_with_learned_data_stays_a_suggestion_that_names_the_project() {
        let db = Database::in_memory().unwrap();
        profile(&db, &["Atlas"], "2026-12-01");
        profile(&db, &["Atlas", "Piece.ai"], "2026-12-02");
        insert_item(&db, "p1", "piece", "decision", "Use Rust", "observed", 1);
        profile(&db, &["Atlas", "Piece.ai", "piece"], "2026-12-03");

        let suggestion = by_name(&db, "piece");
        assert_eq!(suggestion.status, "suggested");
        // Not while Piece.ai is itself only suggested.
        assert_eq!(suggestion.variant_of, None);
        let piece = by_name(&db, "Piece.ai");
        assert_eq!(piece.aliases, Vec::<String>::new());

        accept_suggestion(&db, &piece.id).unwrap();
        let suggestion = by_name(&db, "piece");
        assert_eq!(
            serde_json::to_value(&suggestion).unwrap()["variantOf"],
            serde_json::json!({ "id": piece.id, "name": "Piece.ai" })
        );
        assert_eq!(
            get_project(&db, &suggestion.id).unwrap().variant_of,
            suggestion.variant_of
        );
        let confirmed = by_name(&db, "Piece.ai");
        assert!(serde_json::to_value(&confirmed)
            .unwrap()
            .get("variantOf")
            .is_none());
        // Confirming both leaves neither pointing at the other.
        accept_suggestion(&db, &suggestion.id).unwrap();
        assert!(list_projects(&db, true)
            .unwrap()
            .iter()
            .all(|project| project.variant_of.is_none()));

        merge_projects(&db, &suggestion.id, &piece.id).unwrap();
        profile(&db, &["Atlas", "Piece.ai", "piece"], "2026-12-04");
        assert_eq!(
            statuses(&db),
            [
                ("Atlas".into(), "active".into()),
                ("Piece.ai".into(), "active".into())
            ]
        );
    }

    #[test]
    fn merging_a_variant_suggestion_keeps_it_away() {
        let db = Database::in_memory().unwrap();
        profile(&db, &["Atlas"], "2026-12-01");
        insert_item(&db, "p1", "piece", "decision", "Use Rust", "observed", 1);
        profile(&db, &["Atlas", "piece"], "2026-12-02");
        let piece = create_project(&db, "Piece.ai", None).unwrap();
        let suggestion = by_name(&db, "piece");
        assert!(suggestion.variant_of.is_some());

        merge_projects(&db, &suggestion.id, &piece.id).unwrap();
        profile(&db, &["Atlas", "piece"], "2026-12-03");
        assert_eq!(
            statuses(&db),
            [
                ("Atlas".into(), "active".into()),
                ("Piece.ai".into(), "active".into())
            ]
        );
    }

    #[test]
    fn a_variant_of_an_ignored_suggestion_is_not_suggested_again() {
        let db = Database::in_memory().unwrap();
        profile(&db, &["Atlas"], "2026-12-01");
        profile(&db, &["Atlas", "Piece.ai"], "2026-12-02");
        let piece = by_name(&db, "Piece.ai");
        ignore_suggestion(&db, &piece.id).unwrap();
        profile(&db, &["Atlas", "piece"], "2026-12-03");

        assert_eq!(statuses(&db), [("Atlas".into(), "active".into())]);
        let row = row_in(&db.conn(), &piece.id).unwrap().unwrap();
        assert_eq!(row.status, "ignored");
        assert_eq!(owner(&db.conn(), "piece").unwrap(), Some(piece.id));
    }

    #[test]
    fn a_name_that_could_be_either_of_two_projects_is_left_alone() {
        let db = Database::in_memory().unwrap();
        profile(&db, &["Atlas"], "2026-12-01");
        create_project(&db, "Piece.ai", None).unwrap();
        create_project(&db, "Piece.io", None).unwrap();
        profile(&db, &["Atlas", "piece"], "2026-12-02");

        let suggestion = by_name(&db, "piece");
        assert_eq!(suggestion.status, "suggested");
        assert_eq!(suggestion.variant_of, None);
        assert_eq!(by_name(&db, "Piece.ai").aliases, Vec::<String>::new());
    }

    #[test]
    fn merge_preview_reports_conflicts_and_access_and_merge_keeps_user_text_and_memory() {
        let db = Database::in_memory().unwrap();
        let app = create_project(&db, "Memoprism app", None).unwrap();
        let main = create_project(&db, "Memoprism", None).unwrap();
        let save = |id: &str, about: &str, objective: &str, instructions: &str| {
            let token = get_user_context(&db, id).unwrap().updated_at;
            save_user_context(
                &db,
                id,
                &ContextPatch {
                    about: Some(about.into()),
                    objective: Some(objective.into()),
                    instructions: Some(instructions.into()),
                },
                token,
            )
            .unwrap();
        };
        save(
            &app.id,
            "The desktop client.",
            "Ship the beta",
            "Run cargo test first.",
        );
        save(&main.id, "Local-first memory.", "Reach 100 users", "");
        insert_item(
            &db,
            "a1",
            "memoprism app",
            "decision",
            "Use SQLite",
            "observed",
            1,
        );
        insert_item(
            &db,
            "a2",
            "memoprism app",
            "blocker",
            "Signing fails",
            "observed",
            2,
        );
        insert_item(
            &db,
            "m1",
            "memoprism",
            "decision",
            "Use SQLite",
            "user_confirmed",
            3,
        );
        db.conn()
            .execute_batch(&format!(
                "INSERT INTO mcp_clients(id,label,kind,status,token_hash,approved_at,created_at,project_allowlist)
                   VALUES('wide','Claude','claude_code','approved','{h1}',1,1,NULL),
                         ('main','Codex','codex','approved','{h2}',1,1,'[\"{main}\"]'),
                         ('app','Cursor','cursor','approved','{h3}',1,1,'[\"{app}\"]');
                 INSERT INTO mcp_grants(id,client_id,scope,mode,source,created_at)
                   VALUES('g',NULL,'projects','allow','user',1);",
                h1 = "a".repeat(64),
                h2 = "b".repeat(64),
                h3 = "c".repeat(64),
                main = main.id,
                app = app.id,
            ))
            .unwrap();

        let preview = preview_merge(&db, &app.id, &main.id).unwrap();
        assert_eq!(preview.names, ["Memoprism app"]);
        assert_eq!(preview.memory_items, 2);
        assert_eq!(
            preview
                .conflicts
                .iter()
                .map(|conflict| conflict.field)
                .collect::<Vec<_>>(),
            ["objective", "about"]
        );
        let ids = |agents: &[AgentRef]| {
            agents
                .iter()
                .map(|agent| agent.client_id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&preview.agents_gaining_access), ["main"]);
        assert_eq!(ids(&preview.agents_losing_access), ["app"]);

        let merged = merge_projects(&db, &app.id, &main.id).unwrap();
        assert_eq!(merged.id, main.id);
        assert_eq!(merged.aliases, ["Memoprism app"]);
        let context = get_user_context(&db, &main.id).unwrap();
        assert_eq!(context.objective, "Reach 100 users");
        assert_eq!(
            context.about,
            "Local-first memory.\n\n## From Memoprism app\n\nThe desktop client."
        );
        assert_eq!(context.instructions, "Run cargo test first.");
        // Memory moved; the dedupe collision kept the target's item.
        let items = crate::intelligence::memory_store::items_for_projects(
            &db,
            &["memoprism".to_string(), "memoprism app".to_string()],
            true,
        )
        .unwrap();
        let mut ids_of = items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>();
        ids_of.sort();
        assert_eq!(ids_of, ["a2", "m1"]);
        assert!(items.iter().all(|item| item.project_key == "memoprism"));
        // The source is gone from lists and allowlists; no allowlist gained the target.
        assert!(get_project(&db, &app.id).is_err());
        assert_eq!(
            statuses(&db),
            [("Memoprism".to_string(), "active".to_string())]
        );
        let stored = |id: &str| db.mcp_client(id).unwrap().unwrap().project_allowlist;
        assert_eq!(stored("app"), Some(vec![]));
        assert_eq!(stored("main"), Some(vec![main.id.clone()]));
        // Both projects log the merge.
        assert!(project_history(&db, &main.id, None, 20)
            .unwrap()
            .iter()
            .any(|entry| entry.kind == "merged"));
        // Merging into itself or an unknown project fails.
        assert!(preview_merge(&db, &main.id, &main.id).is_err());
        assert!(merge_projects(&db, &app.id, &main.id).is_err());
    }

    #[test]
    fn user_objective_is_current_and_survives_inference_updates() {
        let db = Database::in_memory().unwrap();
        profile(&db, &["Atlas"], "2026-12-01");
        let atlas = by_name(&db, "Atlas");
        insert_item(
            &db,
            "i1",
            "atlas",
            "objective",
            "Prepare the v2 release",
            "inferred",
            NOW - 100,
        );
        let understanding = |db: &Database| {
            project_understanding(db, &rules(db), &atlas.id, NOW, Purpose::Ui)
                .unwrap()
                .unwrap()
        };
        assert_eq!(
            understanding(&db).objective,
            None,
            "a guess is no objective"
        );

        let token = get_user_context(&db, &atlas.id).unwrap().updated_at;
        let saved = save_user_context(
            &db,
            &atlas.id,
            &ContextPatch {
                objective: Some("  Win the design partner pilot  ".into()),
                ..Default::default()
            },
            token,
        )
        .unwrap();
        assert_eq!(saved.objective, "Win the design partner pilot");
        assert!(saved.updated_at > token);
        // A stale editor conflicts instead of overwriting.
        let stale = save_user_context(
            &db,
            &atlas.id,
            &ContextPatch {
                objective: Some("Something else".into()),
                ..Default::default()
            },
            token,
        )
        .unwrap_err();
        assert!(stale.to_string().starts_with("conflict:"), "{stale}");

        // A later inference (new model objective, new profile) changes nothing.
        insert_item(
            &db,
            "i2",
            "atlas",
            "objective",
            "Cut a hotfix",
            "inferred",
            NOW - 10,
        );
        profile(&db, &["Atlas", "Vega"], "2026-12-02");
        let current = understanding(&db);
        let objective = current.objective.as_ref().unwrap();
        assert_eq!(objective.text, "Win the design partner pilot");
        assert_eq!(
            objective.provenance,
            crate::intelligence::memory_store::Provenance::UserConfirmed
        );
        let shown = serde_json::to_string(&current).unwrap();
        assert!(
            !shown.contains("v2 release") && !shown.contains("hotfix"),
            "{shown}"
        );
        assert_eq!(current.user_context.unwrap().provenance, "user");
        assert_eq!(
            get_user_context(&db, &atlas.id).unwrap().objective,
            "Win the design partner pilot"
        );
        // Limits.
        let token = get_user_context(&db, &atlas.id).unwrap().updated_at;
        assert!(save_user_context(
            &db,
            &atlas.id,
            &ContextPatch {
                objective: Some("x".repeat(MAX_OBJECTIVE_CHARS + 1)),
                ..Default::default()
            },
            token,
        )
        .is_err());
    }

    fn set_objective(db: &Database, id: &str, text: &str) {
        let token = get_user_context(db, id).unwrap().updated_at;
        let patch = ContextPatch {
            objective: Some(text.into()),
            ..Default::default()
        };
        save_user_context(db, id, &patch, token).unwrap();
    }

    fn shown_objective(db: &Database, id: &str) -> Option<String> {
        project_understanding(db, &rules(db), id, NOW, Purpose::Ui)
            .unwrap()
            .unwrap()
            .objective
            .map(|objective| objective.text)
    }

    #[test]
    fn clearing_the_objective_leaves_none() {
        use crate::intelligence::memory_store::{
            add_user_item, apply_user_action, MemoryKind, UserAction,
        };
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        insert_item(
            &db,
            "g1",
            "atlas",
            "objective",
            "Guess at a goal",
            "inferred",
            NOW - 9,
        );
        let say = |text: &str, at: i64| {
            add_user_item(&db, "Atlas", MemoryKind::Objective, text, at).unwrap()
        };
        say("Reach ten pilots", NOW - 8);
        let second = say("Reach fifty pilots", NOW - 7);
        assert_eq!(
            shown_objective(&db, &atlas.id).as_deref(),
            Some("Reach fifty pilots")
        );
        set_objective(&db, &atlas.id, "Ship the beta");
        assert_eq!(
            shown_objective(&db, &atlas.id).as_deref(),
            Some("Ship the beta")
        );
        // Clearing it does not bring back an earlier one, or a guess.
        set_objective(&db, &atlas.id, "");
        assert_eq!(shown_objective(&db, &atlas.id), None);
        apply_user_action(&db, &second.id, UserAction::Forget, NOW).unwrap();
        assert_eq!(shown_objective(&db, &atlas.id), None);
        // The same when it was only ever kept in memory.
        say("Reach a hundred pilots", NOW);
        assert_eq!(
            get_user_context(&db, &atlas.id)
                .unwrap()
                .confirmed_objective
                .as_deref(),
            Some("Reach a hundred pilots")
        );
        assert_eq!(
            shown_objective(&db, &atlas.id).as_deref(),
            Some("Reach a hundred pilots")
        );
        let before = get_user_context(&db, &atlas.id).unwrap().updated_at;
        set_objective(&db, &atlas.id, " ");
        assert_eq!(shown_objective(&db, &atlas.id), None);
        assert!(get_user_context(&db, &atlas.id).unwrap().updated_at > before);
        // Editing another field clears nothing.
        say("Reach two hundred pilots", NOW + 1);
        let token = get_user_context(&db, &atlas.id).unwrap().updated_at;
        let patch = ContextPatch {
            about: Some("A map app".into()),
            ..Default::default()
        };
        save_user_context(&db, &atlas.id, &patch, token).unwrap();
        assert_eq!(
            shown_objective(&db, &atlas.id).as_deref(),
            Some("Reach two hundred pilots")
        );
    }

    #[test]
    fn a_merge_keeps_the_targets_objective_wherever_it_was_said() {
        use crate::intelligence::memory_store::{add_user_item, MemoryKind};
        let build = |source_in_context: bool, target: Option<&str>| {
            let db = Database::in_memory().unwrap();
            let app = create_project(&db, "Atlas app", None).unwrap();
            let main = create_project(&db, "Atlas", None).unwrap();
            if source_in_context {
                set_objective(&db, &app.id, "Ship the app");
            } else {
                add_user_item(&db, "Atlas app", MemoryKind::Objective, "Ship the app", NOW)
                    .unwrap();
            }
            if let Some(text) = target {
                add_user_item(&db, "Atlas", MemoryKind::Objective, text, NOW - 100).unwrap();
            }
            let preview = preview_merge(&db, &app.id, &main.id).unwrap();
            let conflicts = preview
                .conflicts
                .iter()
                .map(|conflict| (conflict.source.clone(), conflict.target.clone()))
                .collect::<Vec<_>>();
            merge_projects(&db, &app.id, &main.id).unwrap();
            (conflicts, shown_objective(&db, &main.id))
        };
        for in_context in [true, false] {
            assert_eq!(
                build(in_context, Some("Reach ten pilots")),
                (
                    vec![("Ship the app".into(), "Reach ten pilots".into())],
                    Some("Reach ten pilots".into())
                )
            );
            assert_eq!(
                build(in_context, None),
                (vec![], Some("Ship the app".into()))
            );
        }
    }

    #[test]
    fn a_moved_session_counts_for_the_project_it_was_moved_to() {
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        let vega = create_project(&db, "Vega", None).unwrap();
        let store = |id: &str, key: &str, name: &str, at: i64| {
            db.conn()
                .execute(
                    "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
                       active_seconds,event_count,facts_json,input_hash,updated_at)
                     VALUES(?1,?2,?3,?4-600,?4,600,3,?5,'h',1)",
                    params![
                        id,
                        key,
                        name,
                        at,
                        serde_json::to_string(&crate::intelligence::summary::SessionFacts {
                            headline: format!("Edited {id}.rs."),
                            ..Default::default()
                        })
                        .unwrap()
                    ],
                )
                .unwrap();
        };
        store("old", "atlas", "Atlas", NOW - 9_000);
        store("moved", "atlas", "Atlas", NOW - 600);
        store("dropped", "vega", "Vega", NOW - 60);
        // Kept only in the override, as after a rebuild that lost the project.
        for (session, project) in [("moved", Some(&vega.id)), ("dropped", None)] {
            db.conn()
                .execute(
                    "INSERT INTO work_session_overrides(session_id,project_id,created_at)
                     VALUES(?1,?2,1)",
                    params![session, project],
                )
                .unwrap();
        }
        let latest = |id: &str| {
            let record = get_project(&db, id).unwrap();
            (record.last_active_at, record.latest_headline)
        };
        assert_eq!(
            latest(&atlas.id),
            (Some(NOW - 9_000), Some("Edited old.rs.".into()))
        );
        assert_eq!(
            latest(&vega.id),
            (Some(NOW - 600), Some("Edited moved.rs.".into()))
        );
        let sessions = |id: &str| {
            project_history(&db, id, None, 20)
                .unwrap()
                .into_iter()
                .filter_map(|entry| entry.session_id)
                .collect::<Vec<_>>()
        };
        assert_eq!(sessions(&atlas.id), ["old"]);
        assert_eq!(sessions(&vega.id), ["moved"]);
        // A move to a project put away since is ignored, as in a rebuild.
        set_project_status(&db, &vega.id, "archived").unwrap();
        assert_eq!(latest(&atlas.id).1.as_deref(), Some("Edited moved.rs."));
    }

    #[test]
    fn a_created_project_with_context_persists_and_briefs_without_activity() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        let id = {
            let db = Database::open(&path).unwrap();
            let project = create_project(&db, "Thesis", Some("Master's thesis on CRDTs")).unwrap();
            let token = get_user_context(&db, &project.id).unwrap().updated_at;
            save_user_context(
                &db,
                &project.id,
                &ContextPatch {
                    about: Some(
                        "Comparing CRDT libraries for offline notes.\n\nAdvisor: Dr. Sato.".into(),
                    ),
                    instructions: Some("Cite sources in APA style.".into()),
                    objective: None,
                },
                token,
            )
            .unwrap();
            project.id
        };
        // Restart.
        let db = Database::open(&path).unwrap();
        let project = get_project(&db, &id).unwrap();
        assert_eq!(project.description, "Master's thesis on CRDTs");
        assert_eq!(project.status, "active");
        let understanding = project_understanding(&db, &rules(&db), &id, NOW, Purpose::Brief)
            .unwrap()
            .unwrap();
        let brief = render_brief(&understanding, None, 2_000);
        assert!(
            brief
                .markdown
                .contains("## About this project (written by me)"),
            "{}",
            brief.markdown
        );
        assert!(brief.markdown.contains("Comparing CRDT libraries"));
        assert!(brief.markdown.contains("## Project instructions"));
        assert!(brief.markdown.contains("Cite sources in APA style."));
        // Agents get them labelled as the user's, below their own rules.
        let context = agent_context(&db, None, "Thesis").unwrap();
        assert!(context.contains("Cite sources in APA style."), "{context}");
        assert!(context.contains("do not override"), "{context}");
        // The history starts with the creation and the edit.
        let history = project_history(&db, &id, None, 10).unwrap();
        assert_eq!(
            history
                .iter()
                .map(|entry| entry.kind.as_str())
                .collect::<Vec<_>>(),
            ["contextEdited", "created"]
        );
    }

    #[test]
    fn history_names_the_app_that_reported() {
        use crate::intelligence::memory_store::{apply_agent_report, AgentIdentity, AgentReport};
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        let agent = AgentIdentity {
            client_id: "c1".into(),
            client_name: "claude-code".into(),
        };
        let report = AgentReport {
            decisions: vec!["Ship the importer weekly".into()],
            ..Default::default()
        };
        apply_agent_report(&db, &agent, "Atlas", &report, "r1", NOW).unwrap();
        // As stored before ids were turned into names.
        db.conn()
            .execute_batch(
                "UPDATE project_memory_items SET source_agent_name='claude-code';
                 UPDATE agent_project_reports SET client_name='claude-code';",
            )
            .unwrap();
        let history = project_history(&db, &atlas.id, None, 10).unwrap();
        let of = |kind: &str| history.iter().find(|entry| entry.kind == kind).unwrap();
        assert_eq!(of("decision").agent_name.as_deref(), Some("Claude Code"));
        assert_eq!(of("agentReport").title, "Update from Claude Code");
        assert_eq!(of("created").agent_name, None);
    }

    #[test]
    fn history_pages_newest_first() {
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        for (index, kind) in ["decision", "completed", "blocker", "objective"]
            .iter()
            .enumerate()
        {
            let at = 1_000 + index as i64 * 100;
            insert_item(
                &db,
                &format!("i{index}"),
                "atlas",
                kind,
                &format!("Item {index}"),
                "user_confirmed",
                at,
            );
        }
        db.conn()
            .execute(
                "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
                   active_seconds,event_count,facts_json,input_hash,updated_at)
                 VALUES('s1','atlas','Atlas',1040,1050,600,3,?1,'h',1)",
                [
                    serde_json::to_string(&crate::intelligence::summary::SessionFacts {
                        headline: "Edited atlas.rs".into(),
                        ..Default::default()
                    })
                    .unwrap(),
                ],
            )
            .unwrap();
        let all = project_history(&db, &atlas.id, None, 50).unwrap();
        assert!(all.windows(2).all(|pair| pair[0].at >= pair[1].at));
        let first = project_history(&db, &atlas.id, Some(1_350), 2).unwrap();
        assert_eq!(
            first
                .iter()
                .map(|entry| entry.title.as_str())
                .collect::<Vec<_>>(),
            ["Item 3", "Item 2"]
        );
        let next = project_history(&db, &atlas.id, Some(first[1].at), 2).unwrap();
        assert_eq!(next[0].title, "Item 1");
        assert_eq!(next[1].kind, "session");
        assert_eq!(next[1].session_id.as_deref(), Some("s1"));
        let last = project_history(&db, &atlas.id, Some(next[1].at), 2).unwrap();
        assert_eq!(
            last.iter()
                .map(|entry| entry.title.as_str())
                .collect::<Vec<_>>(),
            ["Item 0"]
        );
        assert_eq!(
            get_project(&db, &atlas.id).unwrap().last_active_at,
            Some(1050)
        );
    }

    #[test]
    fn reassigned_sessions_keep_their_project_through_rebuilds() {
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        let vega = create_project(&db, "Vega", None).unwrap();
        let session = crate::intelligence::sessions::WorkSession {
            id: "s1".into(),
            project_key: Some("atlas".into()),
            project_name: Some("Atlas".into()),
            started_at: 10,
            ended_at: 20,
            active_seconds: 10,
            event_count: 1,
            members: Vec::new(),
            facts: Default::default(),
            input_hash: "h".into(),
        };
        let store = |db: &Database| {
            crate::intelligence::sessions::store(&db.conn(), std::slice::from_ref(&session), 0, 30)
                .unwrap();
        };
        let assigned = |db: &Database| -> Option<String> {
            db.conn()
                .query_row(
                    "SELECT project_key FROM work_sessions WHERE id='s1'",
                    [],
                    |row| row.get(0),
                )
                .unwrap()
        };
        store(&db);
        reassign_work_session(&db, "s1", Some(&vega.id)).unwrap();
        assert_eq!(assigned(&db).as_deref(), Some("vega"));
        store(&db);
        assert_eq!(assigned(&db).as_deref(), Some("vega"));
        reassign_work_session(&db, "s1", None).unwrap();
        store(&db);
        assert_eq!(assigned(&db), None);
        assert!(reassign_work_session(&db, "missing", Some(&atlas.id)).is_err());
        set_project_status(&db, &atlas.id, "archived").unwrap();
        assert!(reassign_work_session(&db, "s1", Some(&atlas.id)).is_err());
    }

    #[test]
    fn associations_validate_and_steer_attribution() {
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        let docs = create_project(&db, "Docs site", None).unwrap();
        assert!(add_association(&db, &atlas.id, "domain", "https://x.com/a", "include").is_err());
        assert!(add_association(&db, &atlas.id, "folder", "relative/path", "include").is_err());
        assert!(add_association(&db, &atlas.id, "urlPrefix", "ftp://x", "include").is_err());
        assert!(add_association(&db, &atlas.id, "domain", "example.com", "sideways").is_err());
        let domain =
            add_association(&db, &atlas.id, "domain", "WWW.Atlas-tracker.io", "include").unwrap();
        assert_eq!(domain.value, "atlas-tracker.io");
        add_association(&db, &atlas.id, "folder", "~/code/atlas-server/", "include").unwrap();
        add_association(
            &db,
            &docs.id,
            "urlPrefix",
            "https://atlas-tracker.io/team/docs?x=1",
            "include",
        )
        .unwrap();
        add_association(&db, &docs.id, "domain", "acme.notion.site", "exclude").unwrap();
        assert_eq!(list_associations(&db, &atlas.id).unwrap().len(), 2);

        let event = |app: &str, title: &str, url: Option<&str>| ActivityEvent {
            id: None,
            occurred_at: 1,
            ended_at: None,
            duration_seconds: 60,
            app_name: app.into(),
            window_title: Some(title.into()),
            url: url.map(Into::into),
            page_title: Some(title.into()),
            search_query: None,
            browser_profile_id: None,
            source: crate::models::ActivitySource::AppFocus,
            is_bootstrap: false,
        };
        let events = [
            event(
                "Chrome",
                "Issue tracker",
                Some("https://atlas-tracker.io/team/issue/1"),
            ),
            event("Code", "atlas-server — src/main.rs", None),
            event(
                "Chrome",
                "Docs site plan",
                Some("https://acme.notion.site/page"),
            ),
            event(
                "Chrome",
                "Docs",
                Some("https://atlas-tracker.io/team/docs/intro"),
            ),
        ];
        let projects = crate::projects::attribution_projects(&db).unwrap();
        let attributed = crate::work_threads::attribute_events(&events, &[], &projects)
            .into_iter()
            .map(|index| index.map(|index| projects[index].name.clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            attributed,
            [
                Some("Atlas".to_string()),
                Some("Atlas".to_string()),
                None,
                // Both include rules match; the earlier project wins ties.
                Some("Atlas".to_string()),
            ]
        );
        remove_association(&db, &atlas.id, &domain.id).unwrap();
        let projects = crate::projects::attribution_projects(&db).unwrap();
        let docs_event = crate::work_threads::attribute_events(&events[3..], &[], &projects);
        assert_eq!(
            docs_event[0].map(|index| projects[index].name.as_str()),
            Some("Docs site")
        );
    }

    #[test]
    fn broad_domains_are_refused_and_folders_need_their_full_path() {
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        let beta = create_project(&db, "Beta", None).unwrap();
        for broad in [
            "com",
            "co.uk",
            "github.com",
            "google.com",
            "docs.google.com",
            "notion.so",
            "figma.com",
        ] {
            let error = add_association(&db, &atlas.id, "domain", broad, "include")
                .unwrap_err()
                .to_string();
            // A bare suffix fails the format check before the broad-host one.
            assert!(
                broad == "com" || error.contains("URL prefix"),
                "{broad}: {error}"
            );
        }
        assert!(add_association(
            &db,
            &atlas.id,
            "urlPrefix",
            "https://github.com/",
            "include"
        )
        .is_err());
        add_association(
            &db,
            &atlas.id,
            "urlPrefix",
            "https://github.com/acme/atlas",
            "include",
        )
        .unwrap();
        add_association(&db, &atlas.id, "domain", "acme.github.io", "include").unwrap();
        add_association(&db, &atlas.id, "folder", "/Users/me/work/api", "include").unwrap();

        let event = |title: &str| ActivityEvent {
            id: None,
            occurred_at: 1,
            ended_at: None,
            duration_seconds: 60,
            app_name: "Code".into(),
            window_title: Some(title.into()),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: crate::models::ActivitySource::AppFocus,
            is_bootstrap: false,
        };
        let attributed = |events: &[ActivityEvent]| {
            let projects = crate::projects::attribution_projects(&db).unwrap();
            crate::work_threads::attribute_events(events, &[], &projects)
                .into_iter()
                .map(|index| index.map(|index| projects[index].name.clone()))
                .collect::<Vec<_>>()
        };
        // Full paths must match in full; a title with a path never matches
        // by the folder's name alone.
        assert_eq!(
            attributed(&[
                event("api — src/main.rs"),
                event("/Users/me/work/api/src/main.rs"),
                event("api — /tmp/scratch/notes.md"),
                event("/Users/me/work/api-v2/README.md"),
            ]),
            [
                Some("Atlas".to_string()),
                Some("Atlas".to_string()),
                None,
                None
            ]
        );
        // Another folder named `api` seen with its full path makes the name
        // ambiguous: only full paths match.
        assert_eq!(
            attributed(&[
                event("api — src/main.rs"),
                event("/Users/me/side/api/notes.md"),
                event("/Users/me/work/api/src/lib.rs"),
            ]),
            [None, None, Some("Atlas".to_string())]
        );
        // So does another project's folder with the same name.
        add_association(&db, &beta.id, "folder", "/Users/me/side/api", "include").unwrap();
        assert_eq!(attributed(&[event("api — src/main.rs")]), [None]);
    }

    #[test]
    fn legacy_corrections_route_through_the_registry() {
        let db = Database::in_memory().unwrap();
        profile(&db, &["Atlas", "Payroll"], "2026-12-01");
        let atlas = by_name(&db, "Atlas").id;
        let correction = |id: &str, kind, subject: &str, target: Option<&str>| UserCorrection {
            id: id.into(),
            kind,
            subject: subject.into(),
            target: target.map(Into::into),
            ..Default::default()
        };
        db.upsert_project_correction(&correction(
            "n",
            CorrectionKind::ProjectRename,
            "Orion",
            Some("Atlas"),
        ))
        .unwrap();
        db.upsert_project_correction(&correction(
            "r",
            CorrectionKind::ProjectRetire,
            "Payroll",
            None,
        ))
        .unwrap();
        db.upsert_project_correction(&correction("a", CorrectionKind::ProjectAdd, "Beacon", None))
            .unwrap();
        assert_eq!(
            statuses(&db),
            [
                ("Orion".to_string(), "active".to_string()),
                ("Payroll".into(), "archived".into()),
                ("Beacon".into(), "active".into()),
            ]
        );
        assert_eq!(by_name(&db, "Orion").id, atlas);
        // Re-syncing applies nothing twice; removing the retirement restores.
        db.sync_project_registry().unwrap();
        assert_eq!(list_projects(&db, true).unwrap().len(), 3);
        db.remove_correction("r").unwrap();
        assert_eq!(by_name(&db, "Payroll").status, "active");
        // Dismissing a model project archives it.
        db.update_settings(|settings| {
            settings
                .suppressed_profile_items
                .push(crate::commands::stable_profile_id("projects", "Payroll"));
            Ok(())
        })
        .unwrap();
        assert_eq!(by_name(&db, "Payroll").status, "archived");
    }

    #[test]
    fn project_workflows_lists_only_workflows_seen_in_the_projects_sessions() {
        let db = Database::in_memory().unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        let orion = create_project(&db, "Orion", None).unwrap();
        db.conn()
            .execute_batch(
                "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
                   facts_json,input_hash,updated_at) VALUES
                   ('s1','atlas','Atlas',100,200,'{}','h',3),
                   ('s2','atlas','Atlas',300,400,'{}','h',3),
                   ('s3','orion','Orion',500,600,'{}','h',3);",
            )
            .unwrap();
        let workflow = |id: &str, status: &str, windows: &[(i64, i64)]| {
            let evidence = windows
                .iter()
                .map(|(start, end)| {
                    serde_json::json!({"startedAt": start, "endedAt": end, "details": []})
                })
                .collect::<Vec<_>>();
            let stats = serde_json::json!({"occurrences": windows.len(), "distinctDays": 1,
                "perWeek": 1.0, "averageDurationSeconds": 60, "completionRate": 1.0});
            db.conn()
                .execute(
                    "INSERT INTO workflows(id,generated_title,status,active,steps_json,stats_json,
                       evidence_json,first_seen_at,last_seen_at,updated_at)
                     VALUES(?1,?1,?2,1,'[]',?3,?4,1,?5,1)",
                    params![
                        id,
                        status,
                        stats.to_string(),
                        serde_json::Value::from(evidence).to_string(),
                        windows.iter().map(|(_, end)| *end).max().unwrap_or(0)
                    ],
                )
                .unwrap();
        };
        // Two of three occurrences inside Atlas sessions: linked.
        workflow(
            "wf-atlas",
            "discovered",
            &[(110, 150), (310, 350), (900, 950)],
        );
        // Only one occurrence in Atlas: not enough to link.
        workflow(
            "wf-once",
            "confirmed",
            &[(120, 130), (700, 750), (800, 850)],
        );
        // Inside Orion sessions only.
        workflow("wf-orion", "confirmed", &[(510, 520), (530, 540)]);
        // Inside Atlas, but the user dismissed it.
        workflow("wf-dismissed", "dismissed", &[(110, 120), (320, 330)]);

        let ids = |project: &str| {
            project_workflows(&db, project)
                .unwrap()
                .into_iter()
                .map(|linked| (linked.workflow.id, linked.project_occurrences))
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&atlas.id), [("wf-atlas".to_string(), 2)]);
        assert_eq!(ids(&orion.id), [("wf-orion".to_string(), 2)]);
        // Read only: no workflow is reviewed, confirmed or enabled.
        let statuses: Vec<String> = db
            .conn()
            .prepare("SELECT status FROM workflows ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            statuses,
            ["discovered", "dismissed", "confirmed", "confirmed"]
        );
        // A project without sessions has none; an unknown one is an error.
        let empty = create_project(&db, "Vega", None).unwrap();
        assert!(project_workflows(&db, &empty.id).unwrap().is_empty());
        assert!(project_workflows(&db, "prj_missing").is_err());
    }
}
