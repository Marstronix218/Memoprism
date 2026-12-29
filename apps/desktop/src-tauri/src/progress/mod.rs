//! Project progress: where the time went, what moved forward and what is
//! still open, for every project over one local date range.
//!
//! [`time`] measures foreground time once per second across all projects,
//! [`classify`] and [`deliverables`] say what kind of work it was and what it
//! produced, [`review`] finds outcomes worth asking about and keeps the
//! user's answers, [`prompts`] picks the one the app may bring up by itself,
//! [`tasks`] holds imported task lists, [`facts`] states what changed and
//! where each project stands, and [`report`] words the review and the
//! hand-off. [`snapshot`] lets all of them share one reading of the activity.
//! Everything is deterministic and works without a model.
//!
//! Nothing here is served to agents: a confirmed outcome reaches them only as
//! project memory, through the existing consent checks.

#[cfg(test)]
mod bench;
pub(crate) mod classify;
pub(crate) mod deliverables;
pub(crate) mod facts;
#[cfg(test)]
mod journey;
pub(crate) mod overview;
pub(crate) mod period;
pub(crate) mod prompts;
pub(crate) mod report;
pub(crate) mod review;
pub(crate) mod snapshot;
pub(crate) mod tasks;
pub(crate) mod time;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{db::Database, error::AppResult};
pub(crate) use period::{Period, PeriodKey};

/// What the user was doing. Always an estimate from apps, files and pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkType {
    Design,
    Development,
    Research,
    Planning,
    Writing,
    Communication,
    /// Nothing says what it was; never guessed.
    Unclassified,
}

impl WorkType {
    pub(crate) const ALL: [Self; 7] = [
        Self::Design,
        Self::Development,
        Self::Research,
        Self::Planning,
        Self::Writing,
        Self::Communication,
        Self::Unclassified,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Design => "design",
            Self::Development => "development",
            Self::Research => "research",
            Self::Planning => "planning",
            Self::Writing => "writing",
            Self::Communication => "communication",
            Self::Unclassified => "unclassified",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Design => "Design",
            Self::Development => "Development",
            Self::Research => "Research",
            Self::Planning => "Planning",
            Self::Writing => "Writing",
            Self::Communication => "Communication",
            Self::Unclassified => "Unclassified",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }
}

/// Where a statement comes from. The interface words each one differently,
/// so an estimate never reads like a fact the user confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FactSource {
    /// Seen in recorded activity (a file was open). Says nothing about outcome.
    Observed,
    /// A source that records the event itself: a merge commit.
    External,
    /// The user's imported task list, as of its import.
    TaskList,
    AgentReported,
    Inferred,
    UserConfirmed,
}

/// Something that opens the moment in Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EvidenceLink {
    pub label: String,
    pub at: i64,
}

/// One supported statement about a project, with its source and date.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProgressFact {
    pub text: String,
    pub source: FactSource,
    /// "Confirmed by you", "Reported by Claude", "Task list · Client plan".
    pub source_label: String,
    pub at: i64,
    pub evidence: Vec<EvidenceLink>,
    /// The project-memory item behind it, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
}

/// The project's present state. Separate from its lifecycle
/// (active, suggested, archived) and from what changed in the period.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkState {
    ReviewNeeded,
    Blocked,
    Waiting,
    Testing,
    InProgress,
    OpenItems,
    Recorded,
    NoActivity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectState {
    pub kind: WorkState,
    pub label: String,
    /// What the state rests on, in one line.
    pub detail: Option<String>,
    pub source: Option<FactSource>,
    pub source_label: Option<String>,
    pub at: Option<i64>,
}

/// An unresolved item: a memory blocker or question, or an unfinished task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenItem {
    /// `item:<memory id>` or `task:<task id>`.
    pub id: String,
    pub text: String,
    /// `blocker`, `question`, `waiting`, `testing` or `task`.
    pub kind: &'static str,
    pub source: FactSource,
    pub source_label: String,
    pub at: i64,
    /// "YYYY-MM-DD" from a task list; never inferred.
    pub due_on: Option<String>,
    /// The due date passed and the list still says unfinished.
    pub overdue: bool,
    /// Ids of the same thing in another list or in memory, shown as this one.
    pub also: Vec<String>,
}

/// What B's modules know about one project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProjectFacts {
    /// The latest supported change inside the period.
    pub change: Option<ProgressFact>,
    /// Every supported outcome inside the period, newest first.
    pub outcomes: Vec<ProgressFact>,
    /// What the user confirmed, whatever the period, newest first. One that
    /// something newer disagrees with says so.
    pub confirmed: Vec<ProgressFact>,
    pub state: Option<ProjectState>,
    /// Unresolved items, the next one first.
    pub open: Vec<OpenItem>,
    /// Finished of a known task set; `None` without one.
    pub milestones: Option<Milestones>,
}

/// A count over an explicit imported list, never over time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Milestones {
    pub done: usize,
    pub total: usize,
    /// What the total counts: "tasks in Client plan, imported Dec 22".
    pub basis: String,
}

/// Matches new activity to projects and measures it, as every view does.
#[cfg(test)]
pub(crate) fn refresh(db: &Database, now: i64) -> AppResult<()> {
    snapshot::matched(db, now).map(|_| ())
}

/// Matches newly recorded activity to projects before anything is measured.
/// Without it, time and questions would rest on sessions that may be out of
/// date, so [`snapshot`] turns a failure into the caller's
/// [`crate::error::AppError::ProgressOutOfDate`]: nothing is shown as current.
fn refresh_sessions(db: &Database, now: i64) -> AppResult<crate::intelligence::RefreshStats> {
    #[cfg(test)]
    if let Some(error) = tests::REFRESH_FAILURES.with(|errors| errors.borrow_mut().pop_front()) {
        return Err(error);
    }
    crate::intelligence::refresh_sessions(db, now)
}

/// A registry project, with every key its memory and sessions may be under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectRef {
    pub id: String,
    pub name: String,
    /// `active`, `suggested` or `archived`.
    pub lifecycle: String,
    /// Keys of the current name and every earlier one.
    pub keys: Vec<String>,
}

/// Every project a person can see, pinned first, then oldest first. As in the
/// project list, one named after something excluded is hidden.
pub(crate) fn projects_in(conn: &Connection) -> AppResult<Vec<ProjectRef>> {
    let rules = crate::project_registry::rules_of(conn)?;
    Ok(crate::project_registry::entries_in(conn)?
        .into_iter()
        .filter(|entry| !rules.mentions_excluded(&entry.name))
        .map(|entry| {
            let mut keys = std::iter::once(&entry.name)
                .chain(&entry.aliases)
                .map(|name| crate::projects::project_key(name))
                .filter(|key| !key.is_empty())
                .collect::<Vec<_>>();
            keys.dedup();
            ProjectRef {
                id: entry.id,
                name: entry.name,
                lifecycle: entry.status,
                keys,
            }
        })
        .collect())
}

/// The keyed hash of `parts`, as an id that keeps none of their words.
/// `secret` is [`crate::intelligence::memory_store::tombstone_secret`].
pub(crate) fn keyed_id(prefix: &str, secret: &str, parts: &[&str]) -> String {
    let mut digest = Sha256::new();
    digest.update(b"memoprism-progress\0");
    digest.update(secret.as_bytes());
    for part in parts {
        digest.update([0]);
        digest.update(part.as_bytes());
    }
    format!("{prefix}-{}", &format!("{:x}", digest.finalize())[..24])
}

/// The project corrections of single events, as event id → project id (`None`
/// for "no project"). One naming a project that is not active is ignored, as
/// for session overrides.
pub(crate) fn project_corrections_in(
    conn: &Connection,
) -> AppResult<std::collections::HashMap<i64, Option<String>>> {
    let mut statement = conn.prepare(
        "SELECT c.event_id,c.project_id FROM activity_corrections c
         LEFT JOIN projects p ON p.id=c.project_id
         WHERE c.project_set=1 AND (c.project_id IS NULL OR p.status='active')",
    )?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Assigns `events` to `project` (`None`: to no project), whatever they
/// matched, and withdraws what was derived from them for another project.
/// A deliverable only belongs to one project, so moving clears it.
///
/// Work sessions are rebuilt around corrected events, which can change the
/// id a whole-session move is stored under. A moved session that holds any of
/// `events` therefore has its move stored on its other events first.
pub(crate) fn correct_events_in(
    conn: &Connection,
    events: &[i64],
    project: Option<&str>,
    now: i64,
) -> AppResult<()> {
    let ids = serde_json::to_string(events)?;
    let moved_sessions = "SELECT o.session_id FROM work_session_overrides o
         JOIN work_session_events e ON e.session_id=o.session_id
         WHERE e.event_id IN (SELECT value FROM json_each(?1))";
    conn.execute(
        &format!(
            "INSERT INTO activity_corrections(event_id,project_set,project_id,deliverable_set,created_at)
             SELECT e.event_id,1,o.project_id,0,?2 FROM work_session_events e
             JOIN work_session_overrides o ON o.session_id=e.session_id
             WHERE e.session_id IN ({moved_sessions}) AND e.attribution<>'interruption'
             ON CONFLICT(event_id) DO UPDATE SET project_id=excluded.project_id,project_set=1
               WHERE activity_corrections.project_set=0"
        ),
        params![ids, now],
    )?;
    conn.execute(
        &format!("DELETE FROM work_session_overrides WHERE session_id IN ({moved_sessions})"),
        [&ids],
    )?;
    conn.execute(
        "INSERT INTO activity_corrections(event_id,project_set,project_id,deliverable_set,created_at)
         SELECT a.id,1,?2,0,?3 FROM activity_events a
         WHERE a.id IN (SELECT value FROM json_each(?1))
         ON CONFLICT(event_id) DO UPDATE SET project_set=1,project_id=excluded.project_id,
           deliverable_id=CASE WHEN activity_corrections.project_id IS excluded.project_id
             THEN activity_corrections.deliverable_id END,
           deliverable_set=CASE WHEN activity_corrections.project_id IS excluded.project_id
             THEN activity_corrections.deliverable_set ELSE 0 END,
           created_at=excluded.created_at",
        params![ids, project, now],
    )?;
    crate::intelligence::memory_store::withdraw_moved(conn, events, project)?;
    Ok(())
}

/// Drops corrections whose event is gone and answers whose confirmed item is
/// gone (their words go too; the answer stays, so nobody is asked again).
/// Runs in [`crate::intelligence::reconcile`]. Explicit because not every
/// connection enforces foreign keys.
pub(crate) fn reconcile_in(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(
        "DELETE FROM activity_corrections WHERE NOT EXISTS (
           SELECT 1 FROM activity_events a WHERE a.id=activity_corrections.event_id);
         UPDATE progress_reviews SET text=NULL,prior_json=NULL,item_id=NULL
           WHERE item_id IS NOT NULL AND NOT EXISTS (
             SELECT 1 FROM project_memory_items i WHERE i.id=progress_reviews.item_id);",
    )?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{cell::RefCell, collections::VecDeque};

    use super::*;
    use crate::{
        error::AppError,
        intelligence::{memory_store, refresh_sessions, sessions},
        models::{ActivityEvent, ActivitySource},
        project_registry::{create_project, merge_projects, reassign_work_session},
    };

    thread_local! {
        /// What the next attempts to match new activity fail with.
        pub(super) static REFRESH_FAILURES: RefCell<VecDeque<AppError>> =
            const { RefCell::new(VecDeque::new()) };
    }

    /// Makes the next attempts on this thread to match new activity to
    /// projects fail, one per error.
    pub(crate) fn fail_refresh(errors: impl IntoIterator<Item = AppError>) {
        REFRESH_FAILURES.with(|slot| *slot.borrow_mut() = errors.into_iter().collect());
    }

    /// Foreground time in `app` with `title`; returns the event's id.
    pub(crate) fn focus(db: &Database, app: &str, title: &str, start: i64, seconds: i64) -> i64 {
        let event = ActivityEvent {
            id: None,
            occurred_at: start,
            ended_at: Some(start + seconds),
            duration_seconds: seconds,
            app_name: app.into(),
            window_title: Some(title.into()),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        };
        assert!(db
            .insert_event(&event, &format!("{app}|{title}|{start}"))
            .unwrap());
        db.conn()
            .query_row("SELECT MAX(id) FROM activity_events", [], |row| row.get(0))
            .unwrap()
    }

    fn assigned(db: &Database, now: i64) -> Vec<(i64, Option<String>)> {
        refresh_sessions(db, now).unwrap();
        let mut found = Vec::new();
        for session in sessions::sessions_between(db, 0, now).unwrap() {
            for member in sessions::session_members(db, &session.id).unwrap() {
                if member.attribution != sessions::Attribution::Interruption {
                    found.push((member.event_id, session.project_name.clone()));
                }
            }
        }
        found.sort_unstable();
        found
    }

    #[test]
    fn a_corrected_event_changes_its_session_and_stays_corrected() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("memoprism.sqlite3");
        let now = chrono::Utc::now().timestamp();
        let (first, second, atlas);
        {
            let db = Database::open(&path).unwrap();
            create_project(&db, "Acme", None).unwrap();
            atlas = create_project(&db, "Atlas", None).unwrap();
            first = focus(&db, "Figma", "Acme pricing", now - 7_200, 600);
            second = focus(&db, "Figma", "Acme homepage", now - 6_600, 600);
            let acme = Some("Acme".to_string());
            assert_eq!(assigned(&db, now), [(first, acme.clone()), (second, acme)]);
            correct_events_in(&db.conn(), &[first], Some(&atlas.id), now).unwrap();
            assert_eq!(
                assigned(&db, now),
                [(first, Some("Atlas".into())), (second, Some("Acme".into()))]
            );
        }
        let db = Database::open(&path).unwrap();
        let later = focus(&db, "Figma", "Acme pricing", now - 5_000, 60);
        assert_eq!(
            assigned(&db, now),
            [
                (first, Some("Atlas".into())),
                (second, Some("Acme".into())),
                (later, Some("Acme".into()))
            ],
            "a correction is about recorded time, not about a title"
        );
        // No project: it does not come back as related work either.
        correct_events_in(&db.conn(), &[second], None, now).unwrap();
        assert_eq!(assigned(&db, now)[1], (second, None));
    }

    #[test]
    fn a_moved_session_keeps_its_move_when_one_of_its_events_is_corrected() {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        create_project(&db, "Acme", None).unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        let orion = create_project(&db, "Orion", None).unwrap();
        let first = focus(&db, "Figma", "Acme pricing", now - 7_200, 600);
        let second = focus(&db, "Figma", "Acme homepage", now - 6_600, 600);
        refresh_sessions(&db, now).unwrap();
        let session = sessions::sessions_between(&db, 0, now).unwrap().remove(0);
        reassign_work_session(&db, &session.id, Some(&atlas.id)).unwrap();
        // The corrected event is the one the session's id comes from.
        correct_events_in(&db.conn(), &[first], Some(&orion.id), now).unwrap();
        assert_eq!(
            assigned(&db, now),
            [
                (first, Some("Orion".into())),
                (second, Some("Atlas".into()))
            ]
        );
        // Moving a session with corrected events moves all of them.
        let session = sessions::sessions_between(&db, 0, now)
            .unwrap()
            .into_iter()
            .find(|session| session.project_name.as_deref() == Some("Orion"))
            .unwrap();
        reassign_work_session(&db, &session.id, None).unwrap();
        assert_eq!(
            assigned(&db, now),
            [(first, None), (second, Some("Atlas".into()))]
        );
    }

    #[test]
    fn corrections_follow_merges_and_end_with_their_project_or_event() {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        let orion = create_project(&db, "Orion", None).unwrap();
        let first = focus(&db, "Notes", "Weekly plan", now - 7_200, 600);
        let second = focus(&db, "Notes", "Quarterly plan", now - 600, 600);
        correct_events_in(&db.conn(), &[first, second], Some(&atlas.id), now).unwrap();
        merge_projects(&db, &atlas.id, &orion.id).unwrap();
        assert_eq!(
            assigned(&db, now),
            [
                (first, Some("Orion".into())),
                (second, Some("Orion".into()))
            ]
        );
        db.conn()
            .execute("DELETE FROM activity_events WHERE id=?1", [first])
            .unwrap();
        crate::intelligence::reconcile(&db.conn()).unwrap();
        assert_eq!(project_corrections_in(&db.conn()).unwrap().len(), 1);
        crate::project_registry::delete_project(&db, &orion.id, false).unwrap();
        assert!(project_corrections_in(&db.conn()).unwrap().is_empty());
        assert_eq!(assigned(&db, now), [(second, None)]);
    }

    #[test]
    fn moving_time_withdraws_what_was_inferred_from_it_but_not_what_was_confirmed() {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        create_project(&db, "Acme", None).unwrap();
        let event = focus(&db, "Figma", "Acme pricing", now - 7_200, 600);
        {
            let conn = db.conn();
            for (id, provenance) in [("guess", "inferred"), ("said", "user_confirmed")] {
                conn.execute(
                    "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                       status,certainty,created_at,last_supported_at,updated_at)
                     VALUES(?1,'acme','completed',?1,?1,?2,'recorded','high',1,1,1)",
                    [id, provenance],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO project_memory_evidence(item_id,ref_kind,ref_id,model_derived)
                     VALUES(?1,'event',?2,0)",
                    params![id, event.to_string()],
                )
                .unwrap();
            }
            correct_events_in(&conn, &[event], None, now).unwrap();
        }
        let left = memory_store::items_for_projects(&db, &["acme".into()], true).unwrap();
        assert_eq!(
            left.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            ["said"]
        );
    }

    #[test]
    fn a_merge_keeps_what_the_user_confirmed_over_the_same_guess() {
        let db = Database::in_memory().unwrap();
        let acme = create_project(&db, "Acme", None).unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap();
        for (id, key, provenance) in [
            ("said", "acme", "user_confirmed"),
            ("guess", "atlas", "inferred"),
        ] {
            db.conn()
                .execute(
                    "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                       status,certainty,created_at,last_supported_at,updated_at)
                     VALUES(?1,?2,'completed','Pricing done','done pricing',?3,'recorded','high',1,1,1)",
                    [id, key, provenance],
                )
                .unwrap();
        }
        merge_projects(&db, &acme.id, &atlas.id).unwrap();
        let left = memory_store::items_for_projects(&db, &["atlas".into()], true).unwrap();
        assert_eq!(
            left.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
            ["said"]
        );
    }
}
