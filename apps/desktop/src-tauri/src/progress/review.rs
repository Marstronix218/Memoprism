//! Outcomes worth asking about, and the user's answers.
//!
//! A question is computed from what is stored and allowed right now. An
//! answer is a row in `progress_reviews` under keyed hashes of its subject
//! and evidence, so the same evidence is never asked about twice. What an
//! answer changed in project memory is kept beside it for undo, until the
//! source of those words is gone.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    facts::{self, Open},
    keyed_id,
    report::{short_date, spoken},
    tasks::{self, ProjectTask, TaskList, TaskState},
    time::{self, Slice, TimeReport},
    EvidenceLink, FactSource, PeriodKey, ProjectRef, WorkType,
};
use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    intelligence::{
        memory_store::{self, MemoryItem, MemoryKind, Outcome, OutcomeUndo, Provenance},
        sessions::stem,
        summary::has_failure_marker,
    },
    work_threads::{distinctive_words, normalized_words},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CandidateKind {
    /// A known task, work on it and then its exported file.
    Finished,
    /// Newer evidence disagrees with an outcome the user confirmed.
    Recheck,
}

/// An open item the user may close together with the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Closable {
    /// Same ids as [`super::OpenItem`].
    pub id: String,
    pub text: String,
    /// It is the very task asked about, so it is preselected.
    pub same_task: bool,
}

/// Something that may be finished. Computed from retained, allowed evidence
/// each time, so it disappears with that evidence; only answers are stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewCandidate {
    pub id: String,
    pub project_id: String,
    pub kind: CandidateKind,
    /// "Is the pricing draft finished?"
    pub question: String,
    /// The outcome a Yes records, editable: "Pricing draft finished".
    pub text: String,
    /// What was seen, without claiming more: one or two sentences.
    pub why: String,
    pub source: FactSource,
    pub at: i64,
    pub evidence: Vec<EvidenceLink>,
    /// Open items on the same subject. Only `same_task` ones are preselected;
    /// delivery and approval always stay open unless the user ticks them.
    pub closes: Vec<Closable>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct ReviewAnswer {
    pub decision: Decision,
    /// The user's wording; `None` keeps the proposed text.
    pub text: Option<String>,
    /// [`Closable`] ids to close with a confirmation.
    pub close: Vec<String>,
}

impl Default for ReviewAnswer {
    fn default() -> Self {
        Self {
            decision: Decision::Dismissed,
            text: None,
            close: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Decision {
    /// Finished (or, for a recheck, still finished).
    Confirmed,
    /// Not an outcome: never ask about this evidence again.
    Dismissed,
    /// Not finished yet (or, for a recheck, open again).
    StillWorking,
}

/// A stored answer the user can take back, also after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewDecision {
    pub id: String,
    pub project_id: String,
    pub decision: Decision,
    /// The confirmed wording; empty once forgotten, and for other answers.
    pub text: Option<String>,
    pub decided_at: i64,
}

/// Every open question, newest evidence first, whatever period is on screen.
pub(super) fn candidates(
    db: &Database,
    projects: &[ProjectRef],
    known: &Known,
    lists: &[TaskList],
    now: i64,
) -> AppResult<Vec<ReviewCandidate>> {
    let active = projects
        .iter()
        .filter(|project| project.lifecycle == "active")
        .cloned()
        .collect::<Vec<_>>();
    Ok(look_at(db, &active, known, lists, now)?
        .into_iter()
        .map(|found| found.candidate)
        .collect())
}

pub(crate) fn answer(
    db: &Database,
    candidate_id: &str,
    answer: &ReviewAnswer,
    now: i64,
) -> AppResult<ReviewDecision> {
    let found = look(db, now)?
        .into_iter()
        .find(|found| found.candidate.id == candidate_id)
        .ok_or_else(|| AppError::InvalidInput("That question is no longer open.".into()))?;
    store(db, &found, answer, now)
}

/// Takes an answer back: memory, closed items and the question return.
pub(crate) fn undo(db: &Database, decision_id: &str, now: i64) -> AppResult<()> {
    let mut conn = db.conn();
    let tx = conn.transaction()?;
    let rows = rows_in(&tx)?;
    let row = rows
        .iter()
        .find(|row| row.saved.id == decision_id)
        .ok_or_else(|| AppError::InvalidInput("That answer was already taken back.".into()))?;
    // What was said about this confirmation since ("Still finished") goes with
    // it, newest first; what was said about an earlier one stays.
    let secret = memory_store::tombstone_secret(&tx)?;
    let about = rows.iter().find(|other| {
        row.saved.decision == Decision::Confirmed
            && other.project_id == row.project_id
            && other.subject_key == recheck_key(&secret, &row.subject_key)
    });
    let (since, earlier): (Vec<_>, Vec<_>) = about
        .into_iter()
        .flat_map(|about| about.saved.versions())
        .partition(|saved| saved.place() > row.saved.place());
    let undone = since
        .iter()
        .copied()
        .chain([&row.saved])
        .collect::<Vec<_>>();
    if undone
        .iter()
        .find(|saved| saved.decision == Decision::Confirmed)
        .is_some_and(|latest| latest.text.is_none())
    {
        return Err(AppError::InvalidInput(
            "You changed this in the project's memory since. Change it there.".into(),
        ));
    }
    // Two questions answered in the same words are one item in memory. One
    // that was replaced since still counts: undo can bring it back.
    let blocked = rows
        .iter()
        .filter(|other| other.saved.id != row.saved.id)
        .flat_map(|other| other.saved.versions())
        .filter(|other| undone.iter().all(|saved| saved.id != other.id))
        .any(|other| undone.iter().any(|saved| other.builds_on(saved)));
    if blocked {
        return Err(AppError::InvalidInput(
            "Another answer is about the same outcome. Undo that one first.".into(),
        ));
    }
    for saved in &undone {
        if let Some(outcome) = saved.prior.as_ref().and_then(|it| it.outcome.as_ref()) {
            memory_store::undo_outcome(&tx, outcome, saved.text.as_deref(), now)?;
        }
        tx.execute("DELETE FROM progress_reviews WHERE id=?1", [&saved.id])?;
    }
    if let (Some(about), false, Some(earlier)) = (about, since.is_empty(), earlier.first()) {
        insert(&tx, &about.project_id, &about.subject_key, earlier)?;
    }
    let prior = row.saved.prior.clone().unwrap_or_default();
    if let Some(previous) = prior.previous {
        insert(&tx, &row.project_id, &row.subject_key, &previous)?;
        // Its item may have gone while it was replaced.
        forget_gone(&tx)?;
    }
    tx.commit()?;
    Ok(())
}

/// Answers given at or after `since`, newest first.
pub(crate) fn decisions_since(db: &Database, since: i64) -> AppResult<Vec<ReviewDecision>> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let mut rows = rows_in(&db.conn())?;
    rows.retain(|row| row.saved.decided_at >= since);
    rows.sort_by(|left, right| {
        (right.saved.decided_at, &right.saved.id).cmp(&(left.saved.decided_at, &left.saved.id))
    });
    Ok(rows.into_iter().map(|row| row.decision(&rules)).collect())
}

// ------------------------------------------------------------ words

/// Words that say what was done with a thing, or that it is one, never which.
const GENERIC: &[&str] = &[
    "draft",
    "final",
    "version",
    "copy",
    "file",
    "folder",
    "document",
    "doc",
    "design",
    "review",
    "update",
    "export",
    "task",
    "item",
    "note",
    "notes",
    "plan",
    "report",
    "meeting",
    "list",
    "todo",
    "write",
    "create",
    "make",
    "prepare",
    "build",
    "fix",
    "add",
    "send",
    "check",
    "test",
    "get",
    "set",
    "use",
    "first",
    "second",
    "next",
    "last",
    "image",
    "screenshot",
    "screen",
    "untitled",
    "presentation",
    "deck",
    "slide",
    "slides",
    "template",
    "example",
    "client",
    "customer",
    "user",
    "team",
    "internal",
    "implement",
    "work",
    "start",
    "continue",
    "edit",
    "change",
    "revise",
    "polish",
    "the",
    "all",
    "our",
    "your",
    "this",
    "that",
    "pdf",
    "png",
    "jpg",
    "jpeg",
    "svg",
    "gif",
    "webp",
    "key",
    "pptx",
    "ppt",
    "docx",
    "xlsx",
    "csv",
    "zip",
    "mp4",
    "mov",
    "epub",
    "fig",
    "sketch",
];

/// Words that only say a thing is finished.
const FINISHED: &[&str] = &["finish", "done", "complet", "still"];

/// Words for what happened to a thing, besides [`HANDS_OVER`].
const OUTCOMES: &[&str] = &["merg", "resolv", "clos"];

/// Handing over, approving and releasing are separate events: work and a
/// file never show them, so they are never asked about or preselected.
const HANDS_OVER: &[&str] = &[
    "approv",
    "approval",
    "deliver",
    "delivery",
    "send",
    "sent",
    "launch",
    "releas",
    "ship",
    "shipp",
    "publish",
    "deploy",
    "deployment",
    "submit",
    "submitt",
    "submission",
    "handoff",
    "handover",
    "signoff",
];

/// Distinct stemmed words of `text`, split at camelCase boundaries too.
fn stems(text: &str) -> Vec<String> {
    let mut split = String::with_capacity(text.len() + 8);
    let mut lower = false;
    for character in text.chars() {
        if character.is_uppercase() && lower {
            split.push(' ');
        }
        lower = character.is_lowercase();
        split.push(character);
    }
    let mut words = distinctive_words(&split)
        .iter()
        .map(|word| stem(word))
        .collect::<Vec<_>>();
    words.sort();
    words.dedup();
    words
}

/// What a task or outcome is called, whatever it says about being finished.
pub(super) fn full_words(text: &str) -> Vec<String> {
    let mut words = stems(text);
    words.retain(|word| !FINISHED.contains(&word.as_str()));
    if words.is_empty() {
        words = normalized_words(text)
            .split(' ')
            .filter(|word| !word.is_empty())
            .map(str::to_string)
            .collect();
        words.sort();
        words.dedup();
    }
    words
}

/// The words of `text` that name one thing and not just any: without generic
/// words, what happened to it, version numbers and the project's own name.
pub(super) fn specific_words(text: &str, project: &HashSet<String>) -> Vec<String> {
    let version = |word: &str| {
        word.strip_prefix('v')
            .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
    };
    full_words(text)
        .into_iter()
        .filter(|word| {
            !GENERIC.iter().any(|generic| stem(generic) == *word)
                && !HANDS_OVER.contains(&word.as_str())
                && !OUTCOMES.contains(&word.as_str())
                && !version(word)
                && !project.contains(word)
                && word.chars().any(char::is_alphabetic)
        })
        .collect()
}

pub(super) fn project_words(project: &ProjectRef) -> HashSet<String> {
    project.keys.iter().flat_map(|key| stems(key)).collect()
}

/// Shared words over all words.
pub(super) fn alike(left: &[String], right: &[String]) -> f64 {
    let shared = left.iter().filter(|word| right.contains(word)).count();
    let all = left.len() + right.len() - shared;
    if all == 0 {
        0.0
    } else {
        shared as f64 / all as f64
    }
}

pub(crate) fn same_words(left: &str, right: &str) -> bool {
    full_words(left) == full_words(right)
}

/// Whether `words` are about `subject`: all of one or two specific words,
/// most of a longer name. A name without a specific word matches nothing.
pub(super) fn about(subject: &[String], words: &[String]) -> bool {
    let shared = subject.iter().filter(|word| words.contains(word)).count();
    match subject.len() {
        0 => false,
        1 | 2 => shared == subject.len(),
        all => shared >= 2 && shared * 5 >= all * 3,
    }
}

pub(super) fn hands_over(text: &str) -> bool {
    let words = normalized_words(text);
    words
        .split(' ')
        .any(|word| HANDS_OVER.contains(&stem(word).as_str()))
        || ["sign off", "hand over", "hand off", "go live", "signed off"]
            .iter()
            .any(|phrase| format!(" {words} ").contains(&format!(" {phrase} ")))
}

// ------------------------------------------------------------ stored answers

/// What an answer replaced or changed, for undo. Holds words, so it is
/// cleared together with their source ([`forget_gone`], [`purge_in`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Prior {
    /// Its place among all answers. An answer that undo brings back keeps it.
    place: i64,
    /// Where in that order a merge made it rest on another project's item.
    moved: i64,
    outcome: Option<OutcomeUndo>,
    /// Imported tasks this answer closes in Memoprism. Their list keeps saying
    /// what it said.
    tasks: Vec<String>,
    /// The imported task the question was about.
    about: Option<String>,
    /// Several tasks may be the one, and none was picked. It stays that way
    /// when only one of them is left.
    unsure: bool,
    /// When something disagreed with this confirmation whose evidence is gone
    /// since. Without it, removing a list would make a doubt a claim again.
    withheld: Option<i64>,
    /// The same for what was only guessed ([`MemoryItem::is_retired_guess`]):
    /// it holds the outcome back as well, but nobody is asked about it.
    guessed: Option<i64>,
    /// The answer on the same subject that this one replaced.
    previous: Option<Box<Saved>>,
}

impl Prior {
    fn since(&mut self, guessed: bool) -> &mut Option<i64> {
        if guessed {
            &mut self.guessed
        } else {
            &mut self.withheld
        }
    }
}

/// An answer, without the project and subject it is stored under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    id: String,
    /// Hashes of all evidence answered for this subject, newest first.
    evidence: Vec<String>,
    decision: Decision,
    text: Option<String>,
    item_id: Option<String>,
    prior: Option<Prior>,
    decided_at: i64,
}

impl Saved {
    /// This answer and those it replaced, newest first.
    fn versions(&self) -> impl Iterator<Item = &Saved> {
        std::iter::successors(Some(self), |saved| {
            saved.prior.as_ref()?.previous.as_deref()
        })
    }

    fn place(&self) -> i64 {
        self.prior.as_ref().map_or(0, |prior| prior.place)
    }

    /// The memory item it confirms, if it is a confirmation.
    fn confirms(&self) -> Option<&str> {
        self.item_id
            .as_deref()
            .filter(|_| self.decision == Decision::Confirmed)
    }

    /// Remembers that something disagreed at `at`, if that is news to it.
    fn withhold(&mut self, at: i64, guessed: bool) {
        if at > self.decided_at {
            let prior = self.prior.get_or_insert_default();
            let since = prior.since(guessed);
            *since = (*since).max(Some(at));
        }
    }

    /// The answer that counts here: a dismissed doubt changes nothing, so it
    /// leaves the one it replaced in place.
    fn standing(&self) -> &Saved {
        self.versions()
            .find(|saved| saved.decision != Decision::Dismissed || saved.changed().is_some())
            .unwrap_or(self)
    }

    /// The memory item it changed, which a merge may have replaced since.
    fn changed(&self) -> Option<&str> {
        let outcome = self.prior.as_ref()?.outcome.as_ref()?;
        Some(&outcome.item_id)
    }

    /// Whether taking back `other` would pull the item from under this answer:
    /// it changed the item later, or a merge made its confirmation rest on it.
    fn builds_on(&self, other: &Saved) -> bool {
        let Some(item) = other.changed() else {
            return false;
        };
        if self.changed() == Some(item) {
            return self.place() > other.place();
        }
        let confirmed = |saved: &Saved| saved.decision == Decision::Confirmed;
        confirmed(self)
            && confirmed(other)
            && self.item_id.as_deref() == Some(item)
            && self.prior.as_ref().map_or(0, |prior| prior.moved) > other.place()
    }
}

/// A stored answer.
#[derive(Debug, Clone)]
struct Row {
    project_id: String,
    subject_key: String,
    saved: Saved,
    /// The memory item it confirmed still states the outcome.
    stands: bool,
    /// What that item says now; the user may have edited it since.
    current: Option<String>,
}

impl Row {
    fn decision(self, rules: &Exclusions) -> ReviewDecision {
        ReviewDecision {
            id: self.saved.id,
            project_id: self.project_id,
            decision: self.saved.decision,
            text: self
                .current
                .or(self.saved.text)
                .filter(|text| !rules.mentions_excluded_site(text)),
            decided_at: self.saved.decided_at,
        }
    }
}

/// The place after every answer there is.
fn next_place(rows: &[Row]) -> i64 {
    rows.iter()
        .flat_map(|row| row.saved.versions())
        .filter_map(|saved| saved.prior.as_ref())
        .map(|prior| prior.place.max(prior.moved))
        .max()
        .unwrap_or(0)
        + 1
}

const MAX_EVIDENCE_KEYS: usize = 40;
/// How many replaced answers in a row stay undoable.
const MAX_PREVIOUS: usize = 5;

fn decision_name(decision: Decision) -> &'static str {
    match decision {
        Decision::Confirmed => "confirmed",
        Decision::Dismissed => "dismissed",
        Decision::StillWorking => "still_working",
    }
}

fn rows_in(conn: &Connection) -> AppResult<Vec<Row>> {
    let mut statement = conn.prepare(
        "SELECT r.id,r.project_id,r.subject_key,r.evidence_key,r.decision,r.text,r.item_id,
                r.prior_json,r.decided_at,COALESCE(i.status='recorded',0),
                CASE WHEN r.decision='confirmed' THEN i.text END
         FROM progress_reviews r LEFT JOIN project_memory_items i ON i.id=r.item_id
         ORDER BY r.rowid",
    )?;
    let rows = statement.query_map([], |row| {
        let evidence: String = row.get(3)?;
        let decision: String = row.get(4)?;
        let prior: Option<String> = row.get(7)?;
        Ok(Row {
            project_id: row.get(1)?,
            subject_key: row.get(2)?,
            saved: Saved {
                id: row.get(0)?,
                evidence: evidence.split(' ').map(str::to_string).collect(),
                decision: match decision.as_str() {
                    "confirmed" => Decision::Confirmed,
                    "still_working" => Decision::StillWorking,
                    _ => Decision::Dismissed,
                },
                text: row.get(5)?,
                item_id: row.get(6)?,
                prior: prior.and_then(|json| serde_json::from_str(&json).ok()),
                decided_at: row.get(8)?,
            },
            stands: row.get(9)?,
            current: row.get(10)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn insert(conn: &Connection, project: &str, subject: &str, saved: &Saved) -> AppResult<()> {
    conn.execute(
        "INSERT INTO progress_reviews(id,project_id,subject_key,evidence_key,decision,text,item_id,
           prior_json,decided_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            saved.id,
            project,
            subject,
            saved.evidence.join(" "),
            decision_name(saved.decision),
            saved.text,
            saved.item_id,
            saved
                .prior
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            saved.decided_at
        ],
    )?;
    Ok(())
}

/// When the project's last answer was given.
pub(super) fn last_answer_in(conn: &Connection, project: &str) -> AppResult<Option<i64>> {
    Ok(conn.query_row(
        "SELECT MAX(decided_at) FROM progress_reviews WHERE project_id=?1",
        [project],
        |row| row.get(0),
    )?)
}

/// Before tasks go, or a row about one is left out: confirmations they
/// disagree with remember when, and nothing else. `lists` are all of the
/// project's, `against` the tasks with their list and what is said of them.
pub(super) fn withhold_in(
    conn: &Connection,
    project: &str,
    lists: &[TaskList],
    against: &[(&str, ProjectTask)],
) -> AppResult<()> {
    if against.is_empty() {
        return Ok(());
    }
    let rows = rows_in(conn)?;
    let mut since: HashMap<String, i64> = HashMap::new();
    for row in rows.iter().filter(|row| row.project_id == project) {
        for saved in row.saved.versions() {
            let Some(item) = saved.confirms().filter(|item| !since.contains_key(*item)) else {
                continue;
            };
            let links = Links::of(&rows, item);
            let words = memory_store::text_of(conn, item)?
                .map(|text| full_words(&text))
                .unwrap_or_default();
            let own = links.own_lists(lists, &words);
            // Without its own task, one of its name nobody can read counts.
            let gone = !lists
                .iter()
                .flat_map(|list| &list.tasks)
                .any(|task| task.in_latest && links.has(&task.id));
            let newest = against
                .iter()
                .filter(|(list, task)| {
                    if links.has(&task.id) {
                        !task.state.is_over()
                    } else {
                        (task.state.is_unfinished() || (gone && !task.state.is_over()))
                            && !own.contains(list)
                            && full_words(&task.title) == words
                    }
                })
                .map(|(_, task)| task.state_since)
                .max();
            since.insert(item.to_string(), newest.unwrap_or(i64::MIN));
        }
    }
    // Every version it is newer than: undo can bring an earlier one back.
    rewrite(conn, |saved| {
        if let Some(at) = saved.confirms().and_then(|item| since.get(item)) {
            saved.withhold(*at, false);
        }
        Ok(())
    })
}

/// An open item or report that disagrees with an answer.
struct Dispute {
    answer: String,
    at: i64,
    /// What it says, to find it said elsewhere.
    words: Vec<String>,
    source: Source,
    /// It holds the answer back because it was left open, not for its date.
    left_open: bool,
    /// Only a guess says so.
    guessed: bool,
}

enum Source {
    /// An item, with what finds the tombstone of it.
    Item(String, [String; 3]),
    /// A report, and which of its open items.
    Report(String, String),
}

impl Source {
    fn is_gone(&self, conn: &Connection) -> AppResult<bool> {
        Ok(match self {
            Self::Item(id, _) => !conn
                .prepare_cached("SELECT 1 FROM project_memory_items WHERE id=?1")?
                .exists([id])?,
            Self::Report(id, text) => {
                let payload = conn
                    .prepare_cached(
                        "SELECT payload_json FROM agent_project_reports
                         WHERE id=?1 AND status='active'",
                    )?
                    .query_row([id], |row| row.get::<_, String>(0))
                    .optional()?;
                !payload.is_some_and(|payload| open_items_of(&payload).contains(text))
            }
        })
    }

    /// Deleted by the user, who then has nothing left to resolve. Retention
    /// and the like leave no tombstone.
    fn is_forgotten(&self, conn: &Connection) -> AppResult<bool> {
        let Self::Item(_, [project, kind, words]) = self else {
            return Ok(false);
        };
        Ok(conn
            .prepare_cached(
                "SELECT 1 FROM project_memory_tombstones
                 WHERE project_key=?1 AND kind=?2 AND dedupe_key=?3",
            )?
            .exists([project, kind, &tombstone_of(conn, words)?])?)
    }
}

/// How a memory item is remembered as deleted.
fn tombstone_of(conn: &Connection, words: &str) -> AppResult<String> {
    Ok(memory_store::hashed_key(
        &memory_store::tombstone_secret(conn)?,
        words,
    ))
}

/// Runs `change`, which may delete open items and reports for whatever
/// reason. Confirmations that one of those disagreed with remember when, and
/// nothing else, or the change they hold back would be proposed again.
pub(crate) fn keeping_doubts<T>(
    conn: &Connection,
    change: impl FnOnce() -> AppResult<T>,
) -> AppResult<T> {
    let disputes = disputes_in(conn)?;
    if disputes.is_empty() {
        return change();
    }
    // Not every caller has a transaction, and one goes with the other.
    conn.execute_batch("SAVEPOINT keeping_doubts")?;
    let done = change().and_then(|value| {
        withhold_gone(conn, &disputes)?;
        Ok(value)
    });
    if done.is_err() {
        // The error that led here says more than one about this would.
        let _ = conn.execute_batch("ROLLBACK TO keeping_doubts; RELEASE keeping_doubts");
        return done;
    }
    conn.execute_batch("RELEASE keeping_doubts")?;
    done
}

fn withhold_gone(conn: &Connection, disputes: &[Dispute]) -> AppResult<()> {
    let mut gone = Vec::new();
    for dispute in disputes {
        if dispute.source.is_gone(conn)?
            && !(dispute.guessed && dispute.source.is_forgotten(conn)?)
        {
            gone.push(dispute);
        }
    }
    if gone.is_empty() {
        return Ok(());
    }
    // What still says the same disagrees for itself, and can be resolved. A
    // guess that is left does not speak for the agent whose report went.
    let left = disputes_in(conn)?;
    let said = |dispute: &Dispute| {
        left.iter().any(|it| {
            it.answer == dispute.answer
                && it.words == dispute.words
                && (dispute.guessed || !it.guessed)
        })
    };
    let mut since: HashMap<(&str, bool), i64> = HashMap::new();
    for dispute in gone.into_iter().filter(|dispute| !said(dispute)) {
        let at = since
            .entry((&dispute.answer, dispute.guessed))
            .or_insert(dispute.at);
        *at = dispute.at.max(*at);
    }
    if since.is_empty() {
        return Ok(());
    }
    rewrite(conn, |saved| {
        for guessed in [false, true] {
            if let Some(at) = since.get(&(saved.id.as_str(), guessed)) {
                saved.withhold(*at, guessed);
            }
        }
        Ok(())
    })
}

/// What memory and reports have against any confirmation, whatever the
/// exclusions, also against one that undo can bring back.
fn disputes_in(conn: &Connection) -> AppResult<Vec<Dispute>> {
    let rows = rows_in(conn)?;
    let confirmed = |row: &Row| row.saved.versions().any(|saved| saved.confirms().is_some());
    if !rows.iter().any(confirmed) {
        return Ok(Vec::new());
    }
    let now = chrono::Utc::now().timestamp();
    let reports = agent_open_items(conn, &Exclusions::default())?;
    let mut disputes = Vec::new();
    for project in super::projects_in(conn)? {
        let rows = rows
            .iter()
            .filter(|row| row.project_id == project.id && confirmed(row))
            .collect::<Vec<_>>();
        if rows.is_empty() {
            continue;
        }
        let outcomes = rows
            .iter()
            .flat_map(|row| row.saved.versions())
            .filter_map(Saved::confirms)
            .collect::<Vec<_>>();
        let items = memory_store::disputable_items(conn, &project.keys, &outcomes)?;
        let raised = Raised::new(&project, &items, &[], &reports);
        for saved in rows.iter().flat_map(|row| row.saved.versions()) {
            let Some(item) = saved
                .confirms()
                .and_then(|id| items.iter().find(|item| item.id == id))
            else {
                continue;
            };
            let words = full_words(&item.text);
            // Holding it back needed no newer date: it does from now on.
            let held = raised.left_open(&words, &items).map(|open| Doubt {
                at: now.max(saved.decided_at + 1),
                against: Against::Item(open),
            });
            let against = raised.against(item, &words, saved.decided_at);
            let against = against.into_iter().map(|doubt| (doubt, false));
            let held = held.map(|doubt| (doubt, true));
            disputes.extend(against.chain(held).filter_map(|(doubt, left_open)| {
                let guessed = doubt.is_guess();
                let (text, source) = match doubt.against {
                    Against::Item(open) => {
                        let (project, kind) = (open.project_key.clone(), open.kind.as_str());
                        let tombstone =
                            [project, kind.into(), memory_store::dedupe_key(&open.text)];
                        (&open.text, Source::Item(open.id.clone(), tombstone))
                    }
                    Against::Report(report) => (
                        &report.text,
                        Source::Report(report.report_id.clone(), report.text.clone()),
                    ),
                    Against::Task(_) | Against::Withheld | Against::Guess => return None,
                };
                Some(Dispute {
                    answer: saved.id.clone(),
                    at: doubt.at,
                    words: full_words(text),
                    source,
                    left_open,
                    guessed,
                })
            }));
        }
    }
    Ok(disputes)
}

/// Runs `merge`, which may leave one outcome where two projects had their
/// own. A doubt about one was not answered by confirming the other, however
/// much later that was, so it is asked about again.
pub(crate) fn merging<T>(conn: &Connection, merge: impl FnOnce() -> AppResult<T>) -> AppResult<T> {
    let doubted = unanswered_in(conn)?;
    let done = keeping_doubts(conn, merge)?;
    if doubted.is_empty() {
        return Ok(done);
    }
    let rows = rows_in(conn)?;
    rewrite(conn, |saved| {
        let Some(item) = saved.confirms().map(str::to_string) else {
            return Ok(());
        };
        for guessed in [false, true] {
            let since = doubted.get(&(saved.id.clone(), guessed)).copied();
            let newest = newest_word(conn, &rows, &item, guessed)?;
            if let (Some(since), Some(newest)) = (since, newest) {
                if newest >= since {
                    saved.withhold(newest + 1, guessed);
                }
            }
        }
        Ok(())
    })?;
    Ok(done)
}

/// Confirmations that something disagreed with since the outcome was last
/// confirmed, and when it did. Apart: what only a guess has against them.
fn unanswered_in(conn: &Connection) -> AppResult<HashMap<(String, bool), i64>> {
    let rows = rows_in(conn)?;
    let disputes = disputes_in(conn)?;
    let mut doubted = HashMap::new();
    for saved in rows.iter().flat_map(|row| row.saved.versions()) {
        let Some(item) = saved.confirms() else {
            continue;
        };
        for guessed in [false, true] {
            let answered = newest_word(conn, &rows, item, guessed)?.unwrap_or(saved.decided_at);
            let kept = saved
                .prior
                .clone()
                .and_then(|mut prior| *prior.since(guessed));
            let since = disputes
                .iter()
                .filter(|dispute| dispute.answer == saved.id && !dispute.left_open)
                .filter(|dispute| dispute.guessed == guessed)
                .map(|dispute| dispute.at)
                .chain(kept)
                .max()
                .filter(|since| *since > answered);
            doubted.extend(since.map(|since| ((saved.id.clone(), guessed), since)));
        }
    }
    Ok(doubted)
}

/// [`newest_answer`]. Against a guess the user's word in project memory
/// counts too: no question about it could ever be answered.
fn newest_word(
    conn: &Connection,
    rows: &[Row],
    item: &str,
    guessed: bool,
) -> AppResult<Option<i64>> {
    let answered = newest_answer(rows, item);
    if !guessed || answered.is_none() {
        return Ok(answered);
    }
    let said = conn
        .prepare_cached("SELECT updated_at FROM project_memory_items WHERE id=?1")?
        .query_row([item], |row| row.get::<_, i64>(0))
        .optional()?;
    Ok(answered.max(said))
}

/// When an outcome was last confirmed by an answer that still counts.
fn newest_answer(rows: &[Row], item: &str) -> Option<i64> {
    rows.iter()
        .map(|row| row.saved.standing())
        .filter(|saved| saved.confirms() == Some(item))
        .map(|saved| saved.decided_at)
        .max()
}

/// Before two projects become one: a confirmation that is about no task in
/// particular is not about one of the other project's that has its name.
pub(super) fn keep_apart(
    conn: &Connection,
    lists: &[TaskList],
    (from, into): (&str, &str),
) -> AppResult<()> {
    let rows = rows_in(conn)?;
    let mut unsure = HashSet::new();
    for (project, other) in [(from, into), (into, from)] {
        let named = lists
            .iter()
            .filter(|list| list.project_id == other)
            .flat_map(|list| &list.tasks)
            .filter(|task| !task.state.is_over())
            .map(|task| full_words(&task.title))
            .collect::<HashSet<_>>();
        for saved in rows
            .iter()
            .filter(|row| row.project_id == project)
            .flat_map(|row| row.saved.versions())
        {
            let Some(item) = saved.confirms() else {
                continue;
            };
            let text = memory_store::text_of(conn, item)?;
            if Links::of(&rows, item).is_empty()
                && text.is_some_and(|text| named.contains(&full_words(&text)))
            {
                unsure.insert(saved.id.clone());
            }
        }
    }
    if unsure.is_empty() {
        return Ok(());
    }
    rewrite(conn, |saved| {
        if unsure.contains(&saved.id) {
            saved.prior.get_or_insert_default().unsure = true;
        }
        Ok(())
    })
}

/// Memory items the user confirmed in a review.
pub(crate) fn confirmed_items(conn: &Connection) -> AppResult<HashSet<String>> {
    let mut statement = conn.prepare(
        "SELECT item_id FROM progress_reviews WHERE decision='confirmed' AND item_id IS NOT NULL",
    )?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Clears the words of answers whose memory item is gone, and what an item
/// said before an answer once the activity or report behind that is gone.
/// The hashed answer stays, so nobody is asked again.
pub(crate) fn forget_gone(conn: &Connection) -> AppResult<()> {
    let missing = |sql: &str, id: &str| -> AppResult<bool> {
        Ok(!conn
            .prepare_cached(sql)?
            .exists([id])
            .map_err(AppError::from)?)
    };
    rewrite(conn, |saved| {
        if let Some(item) = &saved.item_id {
            if missing("SELECT 1 FROM project_memory_items WHERE id=?1", item)? {
                saved.text = None;
                saved.item_id = None;
                // An answer it replaced is about another item, or gone too.
                saved.prior = saved.prior.take().map(|prior| Prior {
                    place: prior.place,
                    previous: prior.previous,
                    ..Default::default()
                });
            }
        }
        let before = saved
            .prior
            .as_mut()
            .and_then(|prior| prior.outcome.as_mut())
            .map(|outcome| &mut outcome.before);
        if let Some(before) = before {
            let mut gone = false;
            if let Some(before) = before.as_ref().filter(|before| !before.is_users()) {
                for (kind, id) in &before.cited {
                    gone |= match kind.as_str() {
                        "event" => missing("SELECT 1 FROM activity_events WHERE id=?1", id)?,
                        "segment" => missing("SELECT 1 FROM screen_segments WHERE id=?1", id)?,
                        "agent_report" => missing(
                            "SELECT 1 FROM agent_project_reports WHERE id=?1 AND status='active'",
                            id,
                        )?,
                        _ => false,
                    };
                }
            }
            if gone {
                *before = None;
            }
        }
        Ok(())
    })
}

/// The user reworded this item in project memory: answers about it keep
/// neither the old words nor what they replaced. Undo is refused from then on.
pub(crate) fn forget_wording(conn: &Connection, item_id: &str) -> AppResult<()> {
    rewrite(conn, |saved| {
        if saved.item_id.as_deref() == Some(item_id) {
            saved.text = None;
            if let Some(outcome) = saved
                .prior
                .as_mut()
                .and_then(|prior| prior.outcome.as_mut())
            {
                outcome.before = None;
            }
        }
        Ok(())
    })
}

/// Before the answers of `from` move to the project it is merged into: where
/// both have one on the same subject, that of `from` gets a subject of its
/// own. It was given about its own task, and undo has to find it.
pub(crate) fn merge_in(conn: &Connection, from: &str, into: &str) -> AppResult<()> {
    let secret = memory_store::tombstone_secret(conn)?;
    let rows = rows_in(conn)?;
    let subjects = |project: &str| {
        rows.iter()
            .filter(|row| row.project_id == project)
            .map(|row| row.subject_key.clone())
            .collect::<HashSet<_>>()
    };
    let (own, taken) = (subjects(from), subjects(into));
    // "Still finished" is found through the subject it was said about.
    let said_about = own
        .iter()
        .map(|subject| recheck_key(&secret, subject))
        .collect::<HashSet<_>>();
    for subject in own.intersection(&taken) {
        if said_about.contains(subject) {
            continue;
        }
        let key = keyed_id("merged", &secret, &[from, subject]);
        for (old, new) in [
            (recheck_key(&secret, subject), recheck_key(&secret, &key)),
            (subject.clone(), key),
        ] {
            conn.execute(
                "UPDATE progress_reviews SET subject_key=?3 WHERE project_id=?1 AND subject_key=?2",
                params![from, old, new],
            )?;
        }
    }
    Ok(())
}

/// A merge kept `into` of two memory items that say the same: answers that
/// confirmed `from` stand on it, and what those closed is closed by it.
pub(crate) fn follow_item(conn: &Connection, from: &str, into: &str) -> AppResult<()> {
    memory_store::follow_item(conn, from, into)?;
    let place = next_place(&rows_in(conn)?);
    rewrite(conn, |saved| {
        if saved.item_id.as_deref() == Some(from) {
            saved.item_id = Some(into.to_string());
            if let Some(prior) = saved.prior.as_mut() {
                prior.moved = place;
            }
        }
        if let Some(outcome) = saved.prior.as_mut().and_then(|it| it.outcome.as_mut()) {
            outcome.follow(from, into);
        }
        Ok(())
    })
}

/// Clears what answers keep in words that name an excluded app or site; in
/// the user's own wording only a site counts.
pub(crate) fn purge_in(conn: &Connection, exclusions: &Exclusions) -> AppResult<()> {
    if exclusions.is_empty() {
        return Ok(());
    }
    rewrite(conn, |saved| {
        if saved
            .text
            .as_deref()
            .is_some_and(|text| exclusions.mentions_excluded_site(text))
        {
            saved.text = None;
        }
        if let Some(outcome) = saved
            .prior
            .as_mut()
            .and_then(|prior| prior.outcome.as_mut())
        {
            let names = outcome.before.as_ref().is_some_and(|before| {
                before.wording.as_ref().is_some_and(|(text, _)| {
                    exclusions.mentions_excluded_site(text)
                        || (!before.is_users() && exclusions.mentions_excluded(text))
                })
            });
            if names {
                outcome.before = None;
            }
        }
        Ok(())
    })
}

/// Applies `change` to every stored answer and the answers it replaced.
fn rewrite(conn: &Connection, change: impl Fn(&mut Saved) -> AppResult<()>) -> AppResult<()> {
    fn walk(saved: &mut Saved, change: &dyn Fn(&mut Saved) -> AppResult<()>) -> AppResult<()> {
        change(saved)?;
        match saved
            .prior
            .as_mut()
            .and_then(|prior| prior.previous.as_mut())
        {
            Some(previous) => walk(previous, change),
            None => Ok(()),
        }
    }
    for row in rows_in(conn)? {
        let mut saved = row.saved.clone();
        walk(&mut saved, &change)?;
        if saved != row.saved {
            conn.execute(
                "UPDATE progress_reviews SET text=?2,item_id=?3,prior_json=?4 WHERE id=?1",
                params![
                    saved.id,
                    saved.text,
                    saved.item_id,
                    saved
                        .prior
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?
                ],
            )?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------ what is known

/// Project memory and answers of every project, read once.
pub(super) struct Known {
    pub rules: Exclusions,
    /// Project id → its memory, history included.
    pub items: HashMap<String, Vec<MemoryItem>>,
    /// Open items that may not be shown, which can still disagree.
    hidden_items: HashMap<String, Vec<MemoryItem>>,
    rows: Vec<Row>,
    /// What agents reported as open.
    reports: Vec<ReportedOpen>,
    /// Tasks that may not be shown, which can still disagree.
    hidden: Vec<TaskList>,
}

impl Known {
    pub(super) fn load(db: &Database, projects: &[ProjectRef]) -> AppResult<Self> {
        let by_key = projects
            .iter()
            .flat_map(|project| project.keys.iter().map(|key| (key.as_str(), &project.id)))
            .collect::<HashMap<_, _>>();
        let keys = by_key.keys().map(|key| key.to_string()).collect::<Vec<_>>();
        let by_project = |found: Vec<MemoryItem>| {
            let mut items: HashMap<String, Vec<MemoryItem>> = HashMap::new();
            for item in found {
                if let Some(project) = by_key.get(item.project_key.as_str()) {
                    items.entry((*project).clone()).or_default().push(item);
                }
            }
            items
        };
        let items = by_project(memory_store::items_for_projects(db, &keys, true)?);
        let rules = Exclusions::from_settings(&db.settings()?);
        let hidden = tasks::hidden(db, &rules)?;
        let conn = db.conn();
        Ok(Self {
            reports: agent_open_items(&conn, &rules)?,
            hidden_items: by_project(memory_store::hidden_open_items(&conn, &keys, &rules)?),
            hidden,
            rows: rows_in(&conn)?,
            rules,
            items,
        })
    }

    pub(super) fn items(&self, project: &str) -> &[MemoryItem] {
        self.items.get(project).map_or(&[], Vec::as_slice)
    }

    /// Confirmations that count now, of whatever outcome still stands.
    fn confirmations(&self) -> impl Iterator<Item = (&str, &Saved)> {
        self.rows.iter().filter_map(|row| {
            let saved = row.saved.standing();
            let item = saved.confirms()?;
            let stands = if saved.id == row.saved.id {
                row.stands
            } else {
                self.recorded(item)
            };
            stands.then_some((item, saved))
        })
    }

    fn recorded(&self, item: &str) -> bool {
        self.items
            .values()
            .flatten()
            .any(|other| other.id == item && other.status == "recorded")
    }

    /// The user's newest confirmation of an outcome, also as an answer to a
    /// doubt about it. One written down without a question counts as well.
    fn authorised_at(&self, item: &MemoryItem) -> i64 {
        self.confirmations()
            .filter(|(id, _)| *id == item.id)
            .map(|(_, saved)| saved.decided_at)
            .max()
            .unwrap_or(item.updated_at)
    }

    /// The outcomes whose confirmation closed this task, unless the list or
    /// something that is gone said otherwise since.
    fn closing<'a>(&'a self, task: &'a ProjectTask) -> impl Iterator<Item = &'a str> {
        self.confirmations().filter_map(|(item, saved)| {
            let ticked = |prior: &Prior| prior.tasks.contains(&task.id);
            (saved.prior.as_ref().is_some_and(ticked)
                && task.state_since <= saved.decided_at
                && [false, true]
                    .iter()
                    .all(|guessed| self.withheld_since(item, *guessed).is_none()))
            .then_some(item)
        })
    }

    fn closed(&self, task: &ProjectTask) -> bool {
        self.closing(task).next().is_some()
    }

    /// When something that is gone now, `guessed` or not, last disagreed with
    /// this outcome, if the user has not confirmed it again after that.
    fn withheld_since(&self, item: &str, guessed: bool) -> Option<i64> {
        let own = || self.confirmations().filter(|(id, _)| *id == item);
        let at = own().map(|(_, saved)| saved.decided_at).max()?;
        let since = own()
            .filter_map(|(_, saved)| {
                let prior = saved.prior.as_ref()?;
                if guessed {
                    prior.guessed
                } else {
                    prior.withheld
                }
            })
            .max()
            .filter(|since| *since > at)?;
        // Memory is only looked through once something was held back.
        let said = || {
            let mut items = self.items.values().flatten();
            items.find(|it| it.id == item).map(|it| it.updated_at)
        };
        (!guessed || Some(since) > said()).then_some(since)
    }

    /// When the user confirmed the outcome in a review.
    pub(super) fn confirmed_at(&self, item_id: &str) -> Option<i64> {
        self.rows
            .iter()
            .filter(|row| row.saved.decision == Decision::Confirmed)
            .find(|row| row.saved.item_id.as_deref() == Some(item_id))
            .map(|row| row.saved.decided_at)
    }

    fn row(&self, project: &str, subject_key: &str) -> Option<&Saved> {
        self.rows
            .iter()
            .find(|row| row.project_id == project && row.subject_key == subject_key)
            .map(|row| &row.saved)
    }
}

// ------------------------------------------------------------ what still holds

/// The imported tasks the user's confirmations of one outcome were about.
/// Kept when an answer is replaced: which task it was does not change.
#[derive(Default)]
struct Links<'a> {
    about: HashSet<&'a str>,
    ticked: HashSet<&'a str>,
    /// See [`Prior::unsure`].
    unsure: bool,
}

impl<'a> Links<'a> {
    fn of(rows: &'a [Row], item: &str) -> Self {
        let mut links = Self::default();
        for prior in rows
            .iter()
            .flat_map(|row| row.saved.versions())
            .filter(|saved| saved.confirms() == Some(item))
            .filter_map(|saved| saved.prior.as_ref())
        {
            links.about.extend(prior.about.as_deref());
            links.ticked.extend(prior.tasks.iter().map(String::as_str));
            links.unsure |= prior.unsure;
        }
        links
    }

    fn has(&self, task: &str) -> bool {
        self.about.contains(task) || self.ticked.contains(task)
    }

    fn is_empty(&self) -> bool {
        self.about.is_empty() && self.ticked.is_empty()
    }

    /// Lists that hold the task itself. Another task of its name there is
    /// another task; in any other list it may be the same thing.
    fn own_lists<'b>(&self, lists: &'b [TaskList], words: &[String]) -> HashSet<&'b str> {
        let own = |task: &ProjectTask| {
            self.about.contains(task.id.as_str())
                || (self.ticked.contains(task.id.as_str()) && full_words(&task.title) == words)
        };
        lists
            .iter()
            .filter(|list| list.tasks.iter().any(own))
            .map(|list| list.source.as_str())
            .collect()
    }
}

/// An imported task, with the words of its name.
struct Listed<'a> {
    list: &'a TaskList,
    task: &'a ProjectTask,
    words: Vec<String>,
    /// It may not be shown, only counted.
    hidden: bool,
}

/// What memory and agents have as open in one project, with the words of it.
struct Raised<'a> {
    noted: Vec<Noted<'a>>,
    reported: Vec<(&'a ReportedOpen, Vec<String>)>,
    /// Words of the project's own names.
    own: HashSet<String>,
}

/// A blocker or question in memory, whatever became of it.
struct Noted<'a> {
    item: &'a MemoryItem,
    words: Vec<String>,
    /// It may not be shown, only counted.
    hidden: bool,
}

impl Noted<'_> {
    fn is_open(&self) -> bool {
        matches!(self.item.status.as_str(), "open" | "stale")
    }
}

impl<'a> Raised<'a> {
    fn new(
        project: &ProjectRef,
        items: &'a [MemoryItem],
        hidden: &'a [MemoryItem],
        reports: &'a [ReportedOpen],
    ) -> Self {
        let noted = |items: &'a [MemoryItem], hidden| {
            items
                .iter()
                .filter(|item| matches!(item.kind, MemoryKind::Blocker | MemoryKind::OpenQuestion))
                .map(move |item| Noted {
                    item,
                    words: full_words(&item.text),
                    hidden,
                })
        };
        Self {
            noted: noted(items, false).chain(noted(hidden, true)).collect(),
            reported: reports
                .iter()
                .filter(|report| project.keys.contains(&report.project_key))
                .map(|report| (report, full_words(&report.text)))
                .collect(),
            own: project_words(project),
        }
    }

    /// Memory still has the very thing as open. A guess that it is was settled
    /// by the confirmation, unless it is newer ([`Self::against`]).
    fn left_open(&self, words: &[String], items: &[MemoryItem]) -> Option<&'a MemoryItem> {
        self.noted
            .iter()
            .filter(|it| !it.item.is_retired_guess())
            .find(|it| it.is_open() && it.words == words && !facts::disputed(it.item, items))
            .map(|it| it.item)
    }

    /// What disagrees with an outcome after `at`: it names the same thing and
    /// says that is broken, or is that very task. A new question about it is
    /// not one, and nothing for three weeks does not settle a blocker. What
    /// only a guess says counts as well ([`Doubt::is_guess`]).
    fn against(&self, outcome: &MemoryItem, words: &[String], at: i64) -> Vec<Doubt<'a>> {
        let newer = self.noted.iter().any(|it| it.item.last_supported_at > at)
            || self.reported.iter().any(|(report, _)| report.at > at);
        if !newer {
            return Vec::new();
        }
        let subject = specific_words(&outcome.text, &self.own);
        let disagrees = |text: &str, other: &[String], blocker: bool| {
            if hands_over(text) && !hands_over(&outcome.text) {
                return false;
            }
            let trouble = blocker || has_failure_marker(text) || reopened(text);
            other == words
                || (trouble && about(&subject, other))
                || (!text.trim_end().ends_with(['?', '？'])
                    && !subject.is_empty()
                    && alike(words, other) >= 0.6)
        };
        let by_outcome = |open: &MemoryItem| open.resolved_by.as_ref() == Some(&outcome.id);
        let items = self.noted.iter().filter(|it| {
            let (open, blocker) = (it.item, it.item.kind == MemoryKind::Blocker);
            open.last_supported_at > at
                && (it.is_open() || by_outcome(open))
                && disagrees(&open.text, &it.words, blocker)
                && facts::shown(open).is_some()
        });
        let reports = self.reported.iter().filter(|(report, other)| {
            report.at > at
                && disagrees(&report.text, other, false)
                // Settled in memory since, by the user or something newer.
                && !self.noted.iter().any(|it| {
                    it.words == *other
                        && !it.is_open()
                        && !by_outcome(it.item)
                        && it.item.updated_at >= report.at
                })
        });
        items
            .map(|it| Doubt {
                at: it.item.last_supported_at,
                against: match it.hidden {
                    true if it.item.is_retired_guess() => Against::Guess,
                    true => Against::Withheld,
                    false => Against::Item(it.item),
                },
            })
            .chain(reports.map(|(report, _)| Doubt {
                at: report.at,
                against: if report.hidden {
                    Against::Withheld
                } else {
                    Against::Report(report)
                },
            }))
            .collect()
    }
}

/// What disagrees with a confirmed outcome.
enum Against<'a> {
    Task(&'a Listed<'a>),
    Item(&'a MemoryItem),
    Report(&'a ReportedOpen),
    /// It is hidden or gone: when is all that may be said.
    Withheld,
    /// The same, and it was only ever a guess.
    Guess,
}

struct Doubt<'a> {
    at: i64,
    against: Against<'a>,
}

impl Doubt<'_> {
    /// Memoprism inferred it. It holds an outcome back like any other doubt,
    /// but says nothing: no question, and none of its words anywhere.
    fn is_guess(&self) -> bool {
        match self.against {
            Against::Item(item) => item.is_retired_guess(),
            Against::Guess => true,
            Against::Task(_) | Against::Report(_) | Against::Withheld => false,
        }
    }
}

/// What a confirmed outcome is worth now.
enum Standing<'a> {
    /// Nothing newer disagrees. With the task to mark as done, if one is
    /// known and may be named.
    Holds(Option<&'a Listed<'a>>),
    /// The list has it done or cancelled already.
    Settled,
    /// The user left its task open, or one that can't be told from it is.
    LeftOpen,
    /// Its task has a status nobody can read, since when.
    Unrecognised(Doubt<'a>),
    /// Several tasks had its name, and none was ever chosen.
    Ambiguous,
    /// Something newer disagrees, newest first.
    Doubted(Vec<Doubt<'a>>),
}

/// What a hand-off may do with a confirmed outcome.
pub(super) enum Verdict<'a> {
    /// Propose it, for this task if there is one.
    Propose(Option<(&'a TaskList, &'a ProjectTask)>),
    /// Say nothing: there is nothing to change.
    Skip,
    /// Hold it back: why, and the same without a word about the lists.
    Hold {
        why: &'static str,
        private: &'static str,
    },
}

/// One project's lists held against what the user confirmed. Every view asks
/// this one, so none says "done" where another says "open".
pub(super) struct Standings<'a> {
    known: &'a Known,
    project: &'a ProjectRef,
    tasks: Vec<Listed<'a>>,
    /// Places in `tasks`, by id and by the words of the name.
    by_id: HashMap<&'a str, usize>,
    by_name: HashMap<Vec<String>, Vec<usize>>,
    raised: Raised<'a>,
}

/// Ids of what the user confirmed as finished in the project under `keys` that
/// something newer disagrees with, so that no brief states it as settled.
/// What disagrees may be a private list: only the ids are given.
pub(crate) fn contested(db: &Database, keys: &[String]) -> AppResult<HashSet<String>> {
    let project = super::projects_in(&db.conn())?
        .into_iter()
        .find(|project| project.keys.iter().any(|key| keys.contains(key)));
    let Some(project) = project else {
        return Ok(HashSet::new());
    };
    let known = Known::load(db, std::slice::from_ref(&project))?;
    let lists = tasks::lists(db, Some(&project.id))?;
    let standings = Standings::new(&known, &project, &lists);
    let contested = standings
        .outcomes()
        // An old guess doesn't take the user's own word out of a brief.
        .filter(|item| match standings.of(item) {
            Standing::Doubted(doubts) => !doubts.iter().all(Doubt::is_guess),
            _ => standings.caveat(item).is_some(),
        })
        .map(|item| item.id.clone())
        .collect();
    Ok(contested)
}

impl<'a> Standings<'a> {
    pub(super) fn new(known: &'a Known, project: &'a ProjectRef, lists: &'a [TaskList]) -> Self {
        let mut standings = Self {
            known,
            project,
            tasks: Vec::new(),
            by_id: HashMap::new(),
            by_name: HashMap::new(),
            raised: Raised::new(project, &[], &[], &[]),
        };
        // Without a confirmed outcome there is nothing to compare.
        if standings.outcomes().next().is_none() {
            return standings;
        }
        for (lists, hidden) in [(lists, false), (&known.hidden[..], true)] {
            for list in lists.iter().filter(|list| list.project_id == project.id) {
                standings.tasks.extend(list.tasks.iter().map(|task| Listed {
                    list,
                    task,
                    words: full_words(&task.title),
                    hidden,
                }));
            }
        }
        for (place, it) in standings.tasks.iter().enumerate() {
            standings.by_id.insert(&it.task.id, place);
            let named = standings.by_name.entry(it.words.clone()).or_default();
            named.push(place);
        }
        let hidden = known.hidden_items.get(&project.id);
        standings.raised = Raised::new(
            project,
            known.items(&project.id),
            hidden.map_or(&[], Vec::as_slice),
            &known.reports,
        );
        standings
    }

    /// Outcomes the user confirmed, here or in project memory.
    fn outcomes(&self) -> impl Iterator<Item = &'a MemoryItem> {
        self.known.items(&self.project.id).iter().filter(|item| {
            item.kind == MemoryKind::Completed
                && item.status == "recorded"
                && item.provenance == Provenance::UserConfirmed
        })
    }

    /// Listed tasks that count as finished because the user said so. While
    /// something disagrees with an outcome, or memory still has it as open,
    /// none of those it closed does.
    pub(super) fn closed(&self) -> HashSet<&str> {
        let mut closed = HashSet::new();
        let mut held = HashSet::new();
        let items = self.known.items(&self.project.id);
        for item in self.outcomes() {
            let open = || self.raised.left_open(&full_words(&item.text), items);
            match self.of(item) {
                Standing::Holds(task) => closed.extend(task.map(|it| it.task.id.as_str())),
                Standing::Doubted(_) => {
                    held.insert(item.id.as_str());
                }
                // Unlike a task left unticked, which says nothing of the rest.
                Standing::LeftOpen if open().is_some() => {
                    held.insert(item.id.as_str());
                }
                _ => {}
            }
        }
        let ticked = self.tasks.iter().map(|listed| listed.task).filter(|task| {
            let mut closing = self.known.closing(task);
            closing.any(|item| !held.contains(item))
        });
        closed.extend(ticked.map(|task| task.id.as_str()));
        closed
    }

    /// What to add wherever this confirmed outcome is shown, while something
    /// is held against it.
    pub(super) fn caveat(&self, item: &MemoryItem) -> Option<&'static str> {
        match self.of(item) {
            Standing::Doubted(_) => Some("but something newer disagrees"),
            Standing::Unrecognised(_) => Some("but the status of its task is not recognised"),
            _ => None,
        }
    }

    pub(super) fn verdict(&self, item_id: &str) -> Verdict<'_> {
        let held = |why| Verdict::Hold {
            why,
            private: "not settled yet",
        };
        let Some(item) = self.outcomes().find(|item| item.id == item_id) else {
            return held("no longer confirmed");
        };
        match self.of(item) {
            Standing::Holds(task) => Verdict::Propose(task.map(|it| (it.list, it.task))),
            Standing::Settled => Verdict::Skip,
            Standing::LeftOpen => held("its task is still open"),
            Standing::Unrecognised(_) => held("the status of its task is not recognised"),
            Standing::Ambiguous => held("it may be about more than one task"),
            Standing::Doubted(_) => Verdict::Hold {
                why: "newer evidence disagrees",
                private: "newer evidence disagrees",
            },
        }
    }

    /// The tasks linked to an outcome and those of its name, as listed.
    fn related(&self, links: &Links, words: &[String]) -> Vec<&Listed<'a>> {
        let linked = links.about.iter().chain(&links.ticked);
        let mut places = linked
            .filter_map(|id| self.by_id.get(id))
            .chain(self.by_name.get(words).into_iter().flatten())
            .copied()
            .collect::<Vec<_>>();
        places.sort_unstable();
        places.dedup();
        places.into_iter().map(|at| &self.tasks[at]).collect()
    }

    fn of(&self, item: &MemoryItem) -> Standing<'_> {
        let at = self.known.authorised_at(item);
        let links = Links::of(&self.known.rows, &item.id);
        let words = full_words(&item.text);
        let related = self.related(&links, &words);
        let linked = |it: &Listed| links.has(&it.task.id);
        let itself = |it: &Listed| {
            links.about.contains(it.task.id.as_str()) || (linked(it) && it.words == words)
        };
        let own_lists = related
            .iter()
            .filter(|it| itself(it))
            .map(|it| it.list.source.as_str())
            .collect::<HashSet<_>>();
        let namesake = |it: &Listed| {
            !linked(it) && it.words == words && !own_lists.contains(it.list.source.as_str())
        };

        let mut doubts = Vec::new();
        // From a task the newest list left out, or that is gone altogether.
        let mut past = Vec::new();
        for &it in related.iter().filter(|it| {
            it.task.state.is_unfinished()
                && it.task.state_since > at
                && (linked(it) || namesake(it))
                && !self.known.closed(it.task)
        }) {
            let doubt = Doubt {
                at: it.task.state_since,
                against: Against::Task(it),
            };
            if it.task.in_latest {
                doubts.push(doubt);
            } else {
                past.push(doubt);
            }
        }
        // The user stating the outcome again is enough against a guess.
        let restated = |doubt: &Doubt| doubt.is_guess() && doubt.at <= item.updated_at;
        doubts.extend(self.raised.against(item, &words, at));
        doubts.retain(|doubt| !restated(doubt));

        let subject = subject(&related, &links, &words);
        let over =
            |tasks: &[&Listed]| !tasks.is_empty() && tasks.iter().all(|it| it.task.state.is_over());
        let ours = related
            .iter()
            .copied()
            .filter(|it| linked(it))
            .collect::<Vec<_>>();
        let alike = related
            .iter()
            .copied()
            .filter(|it| it.task.in_latest && !linked(it) && it.words == words)
            .collect::<Vec<_>>();
        let settled = over(&subject) || (subject.is_empty() && (over(&ours) || over(&alike)));
        if !settled {
            doubts.append(&mut past);
            for (guessed, against) in [(false, Against::Withheld), (true, Against::Guess)] {
                let since = self.known.withheld_since(&item.id, guessed);
                doubts.extend(since.map(|at| Doubt { at, against }));
            }
        }
        if !doubts.is_empty() {
            doubts.sort_by_key(|doubt| std::cmp::Reverse(doubt.at));
            return Standing::Doubted(doubts);
        }
        if settled {
            return Standing::Settled;
        }
        let items = self.known.items(&self.project.id);
        if self.raised.left_open(&words, items).is_some() {
            return Standing::LeftOpen;
        }
        if links.is_empty() && (links.unsure || subject.len() > 1) {
            return Standing::Ambiguous;
        }
        // A status nobody can read is taken for open once the user said so.
        let finished = |it: &&&Listed| {
            (links.is_empty() && it.task.state.is_unfinished())
                || (!it.task.state.is_over() && self.known.closed(it.task))
        };
        if let Some(task) = subject.iter().find(finished) {
            return Standing::Holds(Some(*task).filter(|it| !it.hidden));
        }
        // Gone from the lists, a task the user left unticked is still that.
        if subject.is_empty() && !links.about.is_empty() && links.ticked.is_empty() {
            return Standing::LeftOpen;
        }
        // Without a task of its own, any of its name would be taken for it.
        let rest = if subject.is_empty() {
            ours.iter()
                .filter(|it| itself(it) && it.task.state == TaskState::Unknown)
                .chain(&alike)
                .copied()
                .collect()
        } else {
            subject
        };
        let unread = rest
            .iter()
            .filter(|it| it.task.state == TaskState::Unknown && !self.known.closed(it.task))
            .max_by_key(|it| it.task.state_since);
        if let Some(&it) = unread {
            Standing::Unrecognised(Doubt {
                at: it.task.state_since,
                against: Against::Task(it),
            })
        } else if rest
            .iter()
            .any(|it| it.task.state.is_unfinished() && !self.known.closed(it.task))
        {
            Standing::LeftOpen
        } else {
            Standing::Holds(None)
        }
    }

    /// Tasks that a "still finished" settles: those it was about, or the only
    /// one of its name when they are gone. An approval that was ticked along
    /// is only closed again when it is ticked again.
    fn resolved_by_yes(&self, item: &MemoryItem, doubts: &[Doubt]) -> Vec<String> {
        let links = Links::of(&self.known.rows, &item.id);
        let words = full_words(&item.text);
        let related = self.related(&links, &words);
        let gone = !related.iter().any(|it| links.has(&it.task.id));
        let only = gone && related.iter().filter(|it| it.task.in_latest).count() == 1;
        let doubted = |it: &Listed| {
            doubts.iter().any(|doubt| match doubt.against {
                Against::Task(other) => other.task.id == it.task.id,
                _ => false,
            })
        };
        related
            .iter()
            // While something is in doubt, a status nobody can read is not
            // asked about by itself.
            .filter(|it| it.task.state == TaskState::Unknown || doubted(it))
            .filter(|it| {
                links.about.contains(it.task.id.as_str())
                    || (links.has(&it.task.id) && !hands_over(&it.task.title))
                    || (only && it.task.in_latest)
            })
            .map(|it| it.task.id.clone())
            .collect()
    }
}

/// The task an outcome would be marked done for, in the newest lists: the
/// one the question was about, or a ticked one. By its name only if no
/// task was ever linked to it.
fn subject<'a>(related: &[&'a Listed<'a>], links: &Links, words: &[String]) -> Vec<&'a Listed<'a>> {
    let among = |test: &dyn Fn(&Listed) -> bool| {
        related
            .iter()
            .copied()
            .filter(|it| it.task.in_latest && test(it))
            .collect::<Vec<_>>()
    };
    if links.is_empty() {
        return among(&|it| it.words == words);
    }
    let about = among(&|it| links.about.contains(it.task.id.as_str()));
    if !about.is_empty() {
        return about;
    }
    let ticked = |it: &Listed| links.ticked.contains(it.task.id.as_str());
    let named = among(&|it| ticked(it) && it.words == words);
    if !named.is_empty() || !links.about.is_empty() {
        return named;
    }
    // It may have been renamed since; an approval ticked along is not it.
    let mut other = among(&|it| ticked(it) && !hands_over(&it.task.title));
    if other.len() > 1 {
        other.clear();
    }
    other
}

// ------------------------------------------------------------ questions

/// A question with what storing its answer needs.
struct Found {
    candidate: ReviewCandidate,
    /// Every key of its project, current name first.
    keys: Vec<String>,
    subject_key: String,
    evidence_key: String,
    /// The completed item it is about: a guess, or the outcome to recheck.
    item_id: Option<String>,
    /// The imported task it is about.
    task_id: Option<String>,
    /// Tasks a Yes settles, whether or not they are ticked.
    settles: Vec<String>,
    /// Activity that supports a Yes, and when it happened.
    events: Vec<i64>,
}

fn subject_key(secret: &str, words: &[String]) -> String {
    keyed_id("subject", secret, &[&words.join(" ")])
}

fn recheck_key(secret: &str, subject_key: &str) -> String {
    keyed_id("recheck", secret, &[subject_key])
}

/// Work this long on a task has to come before its file.
const MIN_WORK_SECONDS: i64 = 10 * 60;
/// What was dismissed is asked about again once it is still said this much later.
const QUIET_SECONDS: i64 = 7 * 86_400;
/// The file was seen this recently.
const RECENT_SECONDS: i64 = 14 * 86_400;

/// Everything worth asking now, newest first.
fn look(db: &Database, now: i64) -> AppResult<Vec<Found>> {
    let projects = active(db)?;
    let known = Known::load(db, &projects)?;
    let lists = tasks::lists(db, None)?;
    look_at(db, &projects, &known, &lists, now)
}

fn look_at(
    db: &Database,
    projects: &[ProjectRef],
    known: &Known,
    lists: &[TaskList],
    now: i64,
) -> AppResult<Vec<Found>> {
    let secret = memory_store::tombstone_secret(&db.conn())?;
    let looks = looks(projects, known, lists, &secret, now);
    // Time is only measured when there is a task it could be about.
    let measure = looks.iter().any(|look| look.askable().next().is_some());
    // Whatever range is on screen, evidence is looked for in all of it.
    let report = measure
        .then(|| time::shared(db, PeriodKey::Month, now))
        .transpose()?;
    Ok(ask(&looks, report.as_deref()))
}

fn active(db: &Database) -> AppResult<Vec<ProjectRef>> {
    let mut projects = super::projects_in(&db.conn())?;
    projects.retain(|project| project.lifecycle == "active");
    Ok(projects)
}

fn looks<'a>(
    projects: &'a [ProjectRef],
    known: &'a Known,
    lists: &'a [TaskList],
    secret: &'a str,
    now: i64,
) -> Vec<Look<'a>> {
    projects
        .iter()
        .map(|project| {
            let standings = Standings::new(known, project, lists);
            Look {
                project,
                known,
                secret,
                own: project_words(project),
                open: facts::open_items(project, known, &standings.closed(), lists, now),
                standings,
                now,
            }
        })
        .collect()
}

fn ask(looks: &[Look], report: Option<&TimeReport>) -> Vec<Found> {
    let mut all = Vec::new();
    for look in looks {
        let mut found = look.rechecks();
        if let Some(report) = report {
            found.extend(look.finished(report));
        }
        // A Yes makes a guess that it is finished the user's own.
        for other in found.iter_mut().filter(|other| other.item_id.is_none()) {
            other.item_id = look.guessed(&other.subject_key).map(|it| it.id.clone());
        }
        all.extend(found);
    }
    all.sort_by(|left, right| {
        (right.candidate.at, &left.candidate.id).cmp(&(left.candidate.at, &right.candidate.id))
    });
    all
}

/// What an agent reported as open, per project key, with when and which report.
struct ReportedOpen {
    project_key: String,
    report_id: String,
    agent: String,
    at: i64,
    text: String,
    /// It names an exclusion: it may not be shown, only counted.
    hidden: bool,
}

fn open_items_of(payload: &str) -> Vec<String> {
    let report = serde_json::from_str::<memory_store::AgentReport>(payload);
    report.unwrap_or_default().open_items
}

fn agent_open_items(conn: &Connection, rules: &Exclusions) -> AppResult<Vec<ReportedOpen>> {
    let mut statement = conn.prepare(
        "SELECT project_key,id,client_name,received_at,payload_json FROM agent_project_reports
         WHERE status='active' ORDER BY received_at DESC,id",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .flat_map(|(project_key, report_id, agent, at, payload)| {
            open_items_of(&payload)
                .into_iter()
                .map(move |text| ReportedOpen {
                    project_key: project_key.clone(),
                    report_id: report_id.clone(),
                    agent: memory_store::agent_display_name(&agent),
                    at,
                    hidden: rules.mentions_excluded(&text),
                    text,
                })
        })
        .collect())
}

/// A file as seen in the activity of one project.
struct Artifact<'a> {
    name: String,
    first: &'a Slice,
    slices: Vec<&'a Slice>,
}

/// File types that are only looked at: having one open is not work on it.
const EXPORTED: &[&str] = &[
    "pdf", "png", "jpg", "jpeg", "svg", "gif", "webp", "zip", "mp4", "mov", "epub",
];
/// File types that are exported to, but also written in.
const EXPORTED_OR_WRITTEN: &[&str] = &["key", "pptx", "ppt", "docx", "doc", "xlsx", "csv"];

fn extension(file: &str) -> Option<String> {
    file.rsplit_once('.')
        .map(|(_, ending)| ending.trim().to_lowercase())
}

/// The same file, also as a second download or copy of it.
fn artifact_name(file: &str) -> String {
    let lower = file
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let Some((stem, ending)) = lower.rsplit_once('.') else {
        return lower;
    };
    let mut stem = stem.trim();
    if let Some((rest, number)) = stem.strip_suffix(')').and_then(|s| s.rsplit_once(" (")) {
        if number.chars().all(|c| c.is_ascii_digit()) {
            stem = rest;
        }
    }
    let stem = stem.strip_suffix(" copy").unwrap_or(stem);
    format!("{stem}.{ending}")
}

fn slice_words(slice: &Slice) -> Vec<String> {
    stems(&format!(
        "{} {}",
        slice.title.as_deref().unwrap_or_default(),
        slice.file_name.as_deref().unwrap_or_default()
    ))
}

fn is_work(slice: &Slice) -> bool {
    !matches!(
        slice.work_type,
        WorkType::Communication | WorkType::Unclassified
    ) && !slice
        .file_name
        .as_deref()
        .and_then(extension)
        .is_some_and(|ending| EXPORTED.contains(&ending.as_str()))
}

fn seen_as(slice: &Slice) -> &str {
    slice
        .title
        .as_deref()
        .or(slice.file_name.as_deref())
        .unwrap_or(&slice.app)
}

fn link(slice: &Slice) -> EvidenceLink {
    EvidenceLink {
        label: format!("{} · {}", slice.app, seen_as(slice)),
        at: slice.start,
    }
}

struct Look<'a> {
    project: &'a ProjectRef,
    known: &'a Known,
    standings: Standings<'a>,
    secret: &'a str,
    /// Words of the project's own names.
    own: HashSet<String>,
    open: Vec<Open>,
    now: i64,
}

impl Look<'_> {
    #[allow(clippy::too_many_arguments)]
    fn found(
        &self,
        kind: CandidateKind,
        subject_key: String,
        evidence_key: String,
        words: (String, String, String),
        source: FactSource,
        at: i64,
        evidence: Vec<EvidenceLink>,
        closes: Vec<Closable>,
    ) -> Found {
        let (question, text, why) = words;
        let kind_name = match kind {
            CandidateKind::Finished => "finished",
            CandidateKind::Recheck => "recheck",
        };
        Found {
            candidate: ReviewCandidate {
                id: keyed_id(
                    "review",
                    self.secret,
                    &[&self.project.id, kind_name, &subject_key, &evidence_key],
                ),
                project_id: self.project.id.clone(),
                kind,
                question,
                text,
                why,
                source,
                at,
                evidence,
                closes,
            },
            keys: self.project.keys.clone(),
            subject_key,
            evidence_key,
            item_id: None,
            task_id: None,
            settles: Vec::new(),
            events: Vec::new(),
        }
    }

    fn evidence_key(&self, kind: &str, parts: &[&str]) -> String {
        let mut all = vec![kind];
        all.extend(parts);
        keyed_id("evidence", self.secret, &all)
    }

    /// Open tasks that finishing could be asked about.
    fn askable(&self) -> impl Iterator<Item = &Open> {
        self.open.iter().filter(|open| {
            !hands_over(&open.item.text)
                && !open.item.text.trim_end().ends_with(['?', '？'])
                && open.item.kind != "blocker"
                && (open.item.kind != "waiting" || open.list.is_some())
                && !specific_words(&open.item.text, &self.own).is_empty()
        })
    }

    /// How many open tasks of the same list go by this one's name.
    fn of_its_name(&self, open: &Open) -> usize {
        let words = full_words(&open.item.text);
        self.open
            .iter()
            .filter(|other| other.source() == open.source() && other.source().is_some())
            .filter(|other| full_words(&other.item.text) == words)
            .count()
    }

    /// A task's name, with its id where the list has two of that name.
    fn called(&self, open: &Open) -> String {
        match &open.source_id {
            Some(id) if self.of_its_name(open) > 1 => format!("{} ({id})", open.item.text),
            _ => open.item.text.clone(),
        }
    }

    /// Open items about the same thing. Only the very task is ticked, `asked`
    /// if it is known: a second one of its name in a list is another task.
    /// What hands it over or approves it never is.
    fn closes(&self, text: &str, asked: &[String]) -> Vec<Closable> {
        let subject = specific_words(text, &self.own);
        let words = full_words(text);
        let asked = |open: &Open| {
            let task = open.item.id.strip_prefix("task:");
            task.is_some_and(|id| asked.iter().any(|other| other == id))
        };
        self.open
            .iter()
            .filter_map(|open| {
                let other = full_words(&open.item.text);
                let alone = || {
                    let mut others = self.open.iter().filter(|it| asked(it));
                    self.of_its_name(open) <= 1 && !others.any(|it| it.source() == open.source())
                };
                let same_task =
                    asked(open) || (other == words && !hands_over(&open.item.text) && alone());
                (same_task || other == words || about(&subject, &other)).then(|| Closable {
                    id: open.item.id.clone(),
                    text: self.called(open),
                    same_task,
                })
            })
            .collect()
    }

    /// A known task, enough work on it, and after that work its file.
    fn finished(&self, report: &TimeReport) -> Vec<Found> {
        let slices = report
            .slices
            .iter()
            .filter(|slice| slice.project_id.as_deref() == Some(self.project.id.as_str()))
            .map(|slice| (slice, slice_words(slice)))
            .collect::<Vec<_>>();
        let consumed = self
            .known
            .rows
            .iter()
            .filter(|row| row.project_id == self.project.id)
            .flat_map(|row| {
                row.saved
                    .evidence
                    .iter()
                    .map(move |key| (key.as_str(), row.subject_key.as_str()))
            })
            .collect::<Vec<_>>();
        let confirmed = self
            .standings
            .outcomes()
            .map(|item| full_words(&item.text))
            .collect::<HashSet<_>>();
        // By artifact: the question about the task that fits it best.
        let mut best: HashMap<String, (f64, bool, Found)> = HashMap::new();
        for open in self.askable() {
            let title = open.item.text.as_str();
            let subject = specific_words(title, &self.own);
            let key = subject_key(self.secret, &full_words(title));
            let row = self.known.row(&self.project.id, &key);
            if confirmed.contains(&full_words(title))
                || row.is_some_and(|row| row.decision == Decision::Confirmed)
            {
                continue;
            }
            let ours = slices
                .iter()
                .filter(|(_, words)| about(&subject, words))
                .collect::<Vec<_>>();
            let slices = ours.iter().map(|(slice, _)| *slice).collect::<Vec<_>>();
            let Some(artifact) = newest_artifact(&slices) else {
                continue;
            };
            if artifact
                .slices
                .iter()
                .all(|slice| slice.end < self.now - RECENT_SECONDS)
            {
                continue;
            }
            let evidence_key = self.evidence_key("file", &[&artifact.name]);
            // Work since the last answer, when this file was answered before.
            let mut since = i64::MIN;
            let mut shown = artifact.first;
            let mut answered = consumed.iter().filter(|(used, _)| *used == evidence_key);
            if let Some((_, first)) = answered.next() {
                // After a merge another task can have been asked about a file of
                // this name too: this task's own answer is the one that counts.
                let own = *first == key || answered.any(|(_, subject)| *subject == key);
                let Some(row) = row.filter(|row| own && row.decision == Decision::StillWorking)
                else {
                    continue;
                };
                since = row.decided_at;
                let again = artifact.slices.iter().copied().find(|slice| {
                    slice.start > since
                        && work_seconds(&work_before(&slices, &artifact, since, slice.start))
                            >= MIN_WORK_SECONDS
                });
                let Some(again) = again else { continue };
                shown = again;
            } else if row.is_some_and(|row| artifact.first.start <= row.decided_at) {
                // Seen before the last answer, only not asked about then.
                continue;
            }
            let work = work_before(&slices, &artifact, since, shown.start);
            let seconds = work_seconds(&work);
            let Some(longest) = work
                .iter()
                .copied()
                .max_by_key(|slice| slice.end - slice.start)
            else {
                continue;
            };
            let same_app = extension(&artifact.name)
                .is_some_and(|ending| EXPORTED_OR_WRITTEN.contains(&ending.as_str()))
                && longest.app == shown.app;
            if seconds < MIN_WORK_SECONDS || same_app {
                continue;
            }
            let file = shown.file_name.as_deref().unwrap_or(&artifact.name);
            let known_from = match &open.list {
                Some((list, _)) => {
                    format!("“{}” is on your list {list}.", self.called(open))
                }
                None => format!("“{title}” is open in this project."),
            };
            let (question, text) = finished_words(title, self.project);
            let task = open.item.id.strip_prefix("task:").map(str::to_string);
            let mut found = self.found(
                CandidateKind::Finished,
                key,
                evidence_key.clone(),
                (
                    question,
                    text,
                    format!(
                        "{known_from} After {} in {} ({}), {file} was open in {}.",
                        spoken(seconds),
                        seen_as(longest),
                        longest.app,
                        shown.app
                    ),
                ),
                FactSource::Observed,
                shown.start,
                vec![link(longest), link(shown)],
                self.closes(title, task.as_slice()),
            );
            found.task_id = task;
            let mut longest_first = work;
            longest_first.sort_by_key(|slice| std::cmp::Reverse(slice.end - slice.start));
            found.events = std::iter::once(shown.event_id)
                .chain(longest_first.iter().map(|slice| slice.event_id))
                .take(10)
                .collect();
            found.events.sort_unstable();
            found.events.dedup();
            let fit = alike(&full_words(title), &{
                let mut words = slice_words(shown);
                words.extend(slice_words(longest));
                words.sort();
                words.dedup();
                words
            });
            let rank = (fit, open.list.is_some());
            let better = best
                .get(&evidence_key)
                .is_none_or(|(other, listed, _)| rank > (*other, *listed));
            if better {
                best.insert(evidence_key, (rank.0, rank.1, found));
            }
        }
        best.into_values().map(|(.., found)| found).collect()
    }

    /// A completion Memoprism inferred for the same subject. It asks nothing
    /// and claims nothing by itself.
    fn guessed(&self, subject: &str) -> Option<&MemoryItem> {
        let items = self.known.items(&self.project.id);
        items.iter().find(|item| {
            item.kind == MemoryKind::Completed
                && item.status == "recorded"
                && matches!(item.provenance, Provenance::Inferred | Provenance::Observed)
                && !facts::disputed(item, items)
                && subject_key(self.secret, &full_words(&item.text)) == subject
        })
    }

    /// Outcomes the user confirmed that something newer disagrees with, or
    /// whose task nobody can read any more. The decision stands until they
    /// answer.
    fn rechecks(&self) -> Vec<Found> {
        self.standings
            .outcomes()
            .filter_map(|item| self.recheck(item))
            .collect()
    }

    fn recheck(&self, item: &MemoryItem) -> Option<Found> {
        let doubts = match self.standings.of(item) {
            Standing::Doubted(mut doubts) => {
                doubts.retain(|doubt| !doubt.is_guess());
                doubts
            }
            Standing::Unrecognised(doubt) => vec![doubt],
            _ => return None,
        };
        let rows = || {
            self.known
                .rows
                .iter()
                .filter(|row| row.project_id == self.project.id)
        };
        let recheck_of = |key: &str| recheck_key(self.secret, key);
        // The answers that confirmed it; an outcome confirmed elsewhere has
        // none. Several can say the same: the newest names the subject.
        let confirming = rows()
            .filter(|row| row.saved.confirms() == Some(item.id.as_str()))
            .filter(|row| !rows().any(|main| recheck_of(&main.subject_key) == row.subject_key))
            .collect::<Vec<_>>();
        let key = confirming
            .iter()
            .max_by_key(|row| row.saved.decided_at)
            .map_or_else(
                || subject_key(self.secret, &full_words(&item.text)),
                |row| row.subject_key.clone(),
            );
        // What was said about earlier doubts, whichever answer they were about.
        let keys = confirming
            .iter()
            .map(|row| recheck_of(&row.subject_key))
            .chain([recheck_of(&key)])
            .collect::<HashSet<_>>();
        let settled = rows()
            .filter(|row| keys.contains(&row.subject_key))
            .map(|row| &row.saved)
            .collect::<Vec<_>>();
        // All that may be said of what is hidden or gone is when, so the
        // newest speaks for the rest.
        let unread = |doubt: &&Doubt| matches!(doubt.against, Against::Withheld);
        let newest = doubts.iter().find(unread).map(|doubt| doubt.at);
        let mut asking = doubts
            .iter()
            .filter(|doubt| !unread(doubt) || Some(doubt.at) == newest);
        let (doubt, evidence_key) = asking.find_map(|doubt| {
            let key = self.doubt_key(item, doubt);
            let answered = settled.iter().any(|saved| {
                // A dismissal was about what could be read then. Once that is
                // gone nothing else can settle it, so it is asked once more.
                let unread = saved.decision == Decision::Dismissed
                    && matches!(doubt.against, Against::Withheld);
                (doubt.at <= saved.decided_at && !unread)
                    || (saved.evidence.contains(&key)
                        && match doubt.against {
                            // The same thing said again may be news by now.
                            Against::Item(_) | Against::Report(_) => {
                                saved.decision == Decision::Dismissed
                                    && doubt.at < saved.decided_at + QUIET_SECONDS
                            }
                            _ => true,
                        })
            });
            (!answered).then_some((doubt, key))
        })?;
        let (said, source) = self.said(doubt);
        let mut settles = self.standings.resolved_by_yes(item, &doubts);
        let links = Links::of(&self.known.rows, &item.id);
        let mut closes = self.closes(&item.text, &settles);
        // What the user left open before stays their choice.
        for open in closes.iter_mut().filter(|open| open.same_task) {
            open.same_task = match open.id.split_once(':') {
                Some(("task", id)) => {
                    (links.is_empty() && !links.unsure)
                        || links.ticked.contains(id)
                        || settles.iter().any(|other| other == id)
                }
                Some(("item", id)) => doubts
                    .iter()
                    .any(|doubt| matches!(doubt.against, Against::Item(it) if it.id == id)),
                _ => true,
            };
        }
        // The question says that these count as done, so a yes is enough.
        for open in closes.iter().filter(|open| open.same_task) {
            if let Some(("task", id)) = open.id.split_once(':') {
                if !settles.iter().any(|other| other == id) {
                    settles.push(id.to_string());
                }
            }
        }
        let text = item.text.clone();
        let mut found = self.found(
            CandidateKind::Recheck,
            key,
            evidence_key,
            (
                recheck_question(&text, self.project),
                text,
                format!(
                    "You confirmed this on {}. On {}, {said}.",
                    short_date(self.known.authorised_at(item)),
                    short_date(doubt.at)
                ),
            ),
            source,
            doubt.at,
            facts::links(item),
            closes,
        );
        found.item_id = Some(item.id.clone());
        found.settles = settles;
        Some(found)
    }

    fn doubt_key(&self, item: &MemoryItem, doubt: &Doubt) -> String {
        let at = doubt.at.to_string();
        match &doubt.against {
            Against::Task(it) => self.evidence_key("task", &[&it.task.id, &at]),
            // What is said, by whomever and however often.
            Against::Item(MemoryItem { text, .. }) | Against::Report(ReportedOpen { text, .. }) => {
                self.evidence_key("said", &[&full_words(text).join(" ")])
            }
            Against::Withheld | Against::Guess => self.evidence_key("withheld", &[&item.id, &at]),
        }
    }

    /// Who disagreed, in words that fit "On Dec 22, …".
    fn said(&self, doubt: &Doubt) -> (String, FactSource) {
        match &doubt.against {
            Against::Task(it) if !it.hidden => {
                let (list, title) = (&it.list.source, &it.task.title);
                let said = match (&it.task.status, it.task.state) {
                    (Some(status), TaskState::Unknown) => format!(
                        "your list {list} gave “{title}” a status Memoprism does not know: “{status}”"
                    ),
                    (None, TaskState::Unknown) => {
                        format!("your list {list} gave “{title}” a status that is not kept")
                    }
                    (status, _) => {
                        let status = status.as_deref().unwrap_or("open");
                        format!("your list {list} said “{title}” is “{status}”")
                    }
                };
                (said, FactSource::TaskList)
            }
            Against::Task(_) | Against::Withheld | Against::Guess => (
                "something disagreed that is no longer shown here".into(),
                FactSource::TaskList,
            ),
            Against::Item(open) => {
                let (source, _) = facts::source_of(open);
                let who = match source {
                    FactSource::AgentReported => format!(
                        "{} reported",
                        memory_store::agent_display_name(
                            open.source_agent_name.as_deref().unwrap_or_default()
                        )
                    ),
                    FactSource::UserConfirmed => "you noted".into(),
                    _ => "your activity suggested".into(),
                };
                let text = facts::shown(open).unwrap_or_default();
                (format!("{who} “{text}”"), source)
            }
            Against::Report(report) => (
                format!("{} reported “{}”", report.agent, report.text),
                FactSource::AgentReported,
            ),
        }
    }
}

fn reopened(text: &str) -> bool {
    let words = format!(" {} ", normalized_words(text));
    [
        " reopened ",
        " reopen ",
        " re opened ",
        " redo ",
        " not done ",
        " not finished ",
        " unfinished ",
        " incomplete ",
        " still needs ",
        " again ",
        " rejected ",
        " reverted ",
    ]
    .iter()
    .any(|phrase| words.contains(phrase))
}

/// The file seen for the first time last, among files that can be exports.
fn newest_artifact<'a>(slices: &[&'a Slice]) -> Option<Artifact<'a>> {
    let mut artifacts: Vec<Artifact<'a>> = Vec::new();
    for &slice in slices {
        let Some(file) = slice.file_name.as_deref().filter(|file| {
            extension(file).is_some_and(|ending| {
                EXPORTED.contains(&ending.as_str())
                    || EXPORTED_OR_WRITTEN.contains(&ending.as_str())
            })
        }) else {
            continue;
        };
        let name = artifact_name(file);
        match artifacts.iter_mut().find(|other| other.name == name) {
            Some(artifact) => artifact.slices.push(slice),
            None => artifacts.push(Artifact {
                name,
                first: slice,
                slices: vec![slice],
            }),
        }
    }
    artifacts
        .into_iter()
        .max_by_key(|artifact| artifact.first.start)
}

/// Work on the subject in `[from, until]`, without the file itself.
fn work_before<'a>(
    slices: &[&'a Slice],
    artifact: &Artifact,
    from: i64,
    until: i64,
) -> Vec<&'a Slice> {
    slices
        .iter()
        .copied()
        .filter(|slice| slice.start >= from && slice.end <= until && is_work(slice))
        .filter(|slice| {
            slice
                .file_name
                .as_deref()
                .is_none_or(|file| artifact_name(file) != artifact.name)
        })
        .collect()
}

fn work_seconds(slices: &[&Slice]) -> i64 {
    slices.iter().map(|slice| slice.end - slice.start).sum()
}

/// The thing a task title names, when the title is a plain noun phrase or
/// starts with a verb for making it: "Finish the pricing draft" → "pricing draft".
fn thing<'a>(title: &'a str, project: &ProjectRef) -> Option<String> {
    const MAKING: &[&str] = &[
        "finish",
        "complete",
        "write",
        "create",
        "make",
        "prepare",
        "build",
        "design",
        "draft",
        "develop",
        "implement",
        "produce",
    ];
    const OTHER_VERBS: &[&str] = &[
        "fix",
        "update",
        "review",
        "check",
        "add",
        "remove",
        "set",
        "get",
        "find",
        "ask",
        "call",
        "email",
        "send",
        "test",
        "decide",
        "discuss",
        "research",
        "plan",
        "read",
        "try",
        "use",
        "move",
        "clean",
        "improve",
        "change",
        "investigate",
        "look",
        "talk",
        "meet",
        "book",
        "schedule",
        "refactor",
        "migrate",
        "configure",
        "install",
        "learn",
        "figure",
        "revise",
        "polish",
        "edit",
    ];
    let mut words = title.split_whitespace().collect::<Vec<&'a str>>();
    if title.chars().count() > 60
        || title.contains([':', '?', '!', '“', '"', ',', ';', '(', '/'])
        || words.is_empty()
        || !title
            .chars()
            .all(|c| c.is_ascii() || matches!(c, '\u{c0}'..='\u{24f}'))
    {
        return None;
    }
    let first = words[0].to_lowercase();
    if words.len() > 1 && MAKING.contains(&first.as_str()) {
        words.remove(0);
    } else if OTHER_VERBS.contains(&first.as_str()) {
        return None;
    }
    if words.len() > 1 && matches!(words[0].to_lowercase().as_str(), "the" | "a" | "an" | "our") {
        words.remove(0);
    }
    let mut text = words.join(" ").trim_end_matches('.').to_string();
    // A name keeps its capital; an ordinary first word does not start a sentence here.
    let first = words[0];
    let names_project = stems(first)
        .iter()
        .any(|word| project_words(project).contains(word));
    let plain = first
        .chars()
        .skip(1)
        .all(|c| !c.is_uppercase() && !c.is_ascii_digit());
    if plain && !names_project && first.chars().count() > 1 {
        let mut chars = text.chars();
        text = chars
            .next()
            .map(|c| c.to_lowercase().chain(chars).collect())
            .unwrap_or_default();
    }
    Some(text)
}

fn is_or_are(thing: &str) -> &'static str {
    let plural = thing.ends_with('s')
        && !["ss", "us", "is"]
            .iter()
            .any(|ending| thing.ends_with(ending));
    if plural {
        "Are"
    } else {
        "Is"
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The question about a task and the outcome a Yes records.
fn finished_words(title: &str, project: &ProjectRef) -> (String, String) {
    match thing(title, project) {
        Some(thing) => (
            format!("{} the {thing} finished?", is_or_are(&thing)),
            format!("{} finished", capitalized(&thing)),
        ),
        None => (
            format!("Is this finished: “{title}”?"),
            format!("Finished: {title}"),
        ),
    }
}

fn recheck_question(text: &str, project: &ProjectRef) -> String {
    match text
        .strip_suffix(" finished")
        .and_then(|subject| thing(subject, project))
    {
        Some(thing) => format!("{} the {thing} still finished?", is_or_are(&thing)),
        None => format!("Is this still right: “{text}”?"),
    }
}

// ------------------------------------------------------------ answering

fn store(
    db: &Database,
    found: &Found,
    answer: &ReviewAnswer,
    now: i64,
) -> AppResult<ReviewDecision> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let candidate = &found.candidate;
    let recheck = candidate.kind == CandidateKind::Recheck;
    if let Some(unknown) = answer
        .close
        .iter()
        .find(|id| !candidate.closes.iter().any(|open| open.id == **id))
    {
        return Err(AppError::InvalidInput(format!(
            "“{unknown}” is not an open item of this question."
        )));
    }
    let mut conn = db.conn();
    let tx = conn.transaction()?;
    let secret = memory_store::tombstone_secret(&tx)?;
    // "Still finished" leaves the first answer as it is and is stored beside it.
    let subject_key = if recheck && answer.decision != Decision::StillWorking {
        recheck_key(&secret, &found.subject_key)
    } else {
        found.subject_key.clone()
    };
    // The user saw the lists as they are: imports can be dated a little ahead.
    let imported: Option<i64> = tx.query_row(
        "SELECT MAX(imported_at) FROM project_tasks WHERE project_id=?1",
        [&candidate.project_id],
        |row| row.get(0),
    )?;
    let doubted = recheck.then_some(candidate.at);
    let decided_at = now.max(imported.unwrap_or(now)).max(doubted.unwrap_or(now));
    let mut prior = Prior {
        place: next_place(&rows_in(&tx)?),
        ..Default::default()
    };
    let mut text = None;
    let mut item_id = None;
    if answer.decision == Decision::Confirmed {
        let mut close = Vec::new();
        for id in &answer.close {
            match id.split_once(':') {
                Some(("item", id)) => close.push(id.to_string()),
                Some(("task", id)) => prior.tasks.push(id.to_string()),
                _ => {}
            }
        }
        let at = match &found.item_id {
            // Still true: nothing newer supports it than did before.
            Some(id) if recheck => tx
                .query_row(
                    "SELECT last_supported_at FROM project_memory_items WHERE id=?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or(candidate.at),
            _ => candidate.at,
        };
        let (stored, undo) = memory_store::confirm_outcome(
            &tx,
            &rules,
            &Outcome {
                keys: &found.keys,
                text: answer.text.as_deref().unwrap_or(&candidate.text),
                item_id: found.item_id.as_deref(),
                events: &found.events,
                at,
                close: &close,
            },
            now,
        )?;
        item_id = Some(undo.item_id.clone());
        text = Some(stored);
        prior.outcome = Some(undo);
        prior.about = found.task_id.clone();
        prior.unsure = tasks::of_name(
            &tx,
            &candidate.project_id,
            &full_words(text.as_deref().unwrap_or_default()),
        )? > 1;
        for id in &found.settles {
            if !prior.tasks.contains(id) {
                prior.tasks.push(id.clone());
            }
        }
    } else if let Some(id) = found
        .item_id
        .as_deref()
        // A dismissed doubt changes nothing about what the user confirmed.
        .filter(|_| !(recheck && answer.decision == Decision::Dismissed))
    {
        prior.outcome = Some(memory_store::withdraw_outcome(&tx, id, now)?);
        item_id = Some(id.to_string());
    }
    let existing = rows_in(&tx)?
        .into_iter()
        .find(|row| row.project_id == candidate.project_id && row.subject_key == subject_key)
        .map(|row| row.saved);
    let mut evidence = vec![found.evidence_key.clone()];
    if let Some(mut existing) = existing {
        evidence.extend(
            existing
                .evidence
                .iter()
                .filter(|key| **key != found.evidence_key)
                .cloned(),
        );
        evidence.truncate(MAX_EVIDENCE_KEYS);
        tx.execute("DELETE FROM progress_reviews WHERE id=?1", [&existing.id])?;
        forget_oldest(&mut existing, MAX_PREVIOUS);
        prior.previous = Some(Box::new(existing));
    }
    let saved = Saved {
        id: format!("answer-{}", Uuid::new_v4().simple()),
        evidence,
        decision: answer.decision,
        text,
        item_id,
        prior: Some(prior),
        decided_at,
    };
    insert(&tx, &candidate.project_id, &subject_key, &saved)?;
    tx.commit()?;
    Ok(Row {
        project_id: candidate.project_id.clone(),
        subject_key,
        saved,
        stands: true,
        current: None,
    }
    .decision(&rules))
}

fn forget_oldest(saved: &mut Saved, left: usize) {
    let Some(prior) = saved.prior.as_mut() else {
        return;
    };
    match prior.previous.as_mut() {
        Some(_) if left <= 1 => prior.previous = None,
        Some(previous) => forget_oldest(previous, left - 1),
        None => {}
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::{
        intelligence::memory_store::{
            add_user_item, apply_agent_report, apply_user_action, delete_agent_report,
            AgentIdentity, AgentReport, UserAction,
        },
        progress::{
            tasks::{import, TaskRow},
            tests::focus,
            time::{Comparison, Coverage, ProjectTime, WorkTypeTime},
            Period,
        },
        project_registry::{create_project, delete_project, merge_projects},
    };

    pub(crate) const HOUR: i64 = 3_600;

    pub(crate) fn now() -> i64 {
        chrono::Utc::now().timestamp()
    }

    /// A stored event and the time it was measured as.
    pub(crate) fn worked(
        db: &Database,
        project: Option<&str>,
        app: &str,
        title: &str,
        kind: WorkType,
        (start, seconds): (i64, i64),
    ) -> Slice {
        let ending = title.rsplit_once('.').map(|(_, ending)| ending);
        Slice {
            event_id: focus(db, app, title, start, seconds),
            session_id: None,
            project_id: project.map(str::to_string),
            start,
            end: start + seconds,
            app: app.into(),
            title: Some(title.into()),
            file_name: ending
                .filter(|ending| ending.len() <= 4 && !ending.contains(' '))
                .map(|_| title.into()),
            work_type: kind,
            deliverable_id: None,
            corrected: false,
        }
    }

    /// What measuring exactly these slices gives.
    pub(crate) fn measured(range: PeriodKey, slices: Vec<Slice>, now: i64) -> TimeReport {
        let period = Period::local(range, now);
        let mut projects: BTreeMap<String, ProjectTime> = BTreeMap::new();
        let mut unassigned_seconds = 0;
        let mut slices = slices
            .into_iter()
            .filter(|slice| slice.start >= period.start)
            .collect::<Vec<_>>();
        slices.sort_by_key(|slice| slice.start);
        for slice in &slices {
            let seconds = slice.end - slice.start;
            let Some(project) = &slice.project_id else {
                unassigned_seconds += seconds;
                continue;
            };
            let time = projects.entry(project.clone()).or_default();
            time.seconds += seconds;
            time.last_at = time.last_at.max(Some(slice.end));
            match time
                .work_types
                .iter_mut()
                .find(|part| part.work_type == slice.work_type)
            {
                Some(part) => part.seconds += seconds,
                None => time.work_types.push(WorkTypeTime {
                    work_type: slice.work_type,
                    seconds,
                    previous_seconds: 0,
                }),
            }
        }
        TimeReport {
            period,
            projects,
            unassigned_seconds,
            previous_unassigned_seconds: 0,
            slices,
            coverage: Coverage {
                recorded_since: Some(period.start),
                collection_enabled: true,
                paused_seconds: 0,
                previous_paused_seconds: 0,
                empty_days: Vec::new(),
                comparison: Comparison::Full,
                comparison_note: None,
                titles_missing: false,
                untitled_browsers: Vec::new(),
            },
        }
    }

    /// The questions these slices raise.
    pub(crate) fn questions(db: &Database, slices: &[Slice], now: i64) -> Vec<ReviewCandidate> {
        asked(db, slices, now)
            .into_iter()
            .map(|found| found.candidate)
            .collect()
    }

    fn asked(db: &Database, slices: &[Slice], now: i64) -> Vec<Found> {
        let projects = active(db).unwrap();
        let known = Known::load(db, &projects).unwrap();
        let lists = tasks::lists(db, None).unwrap();
        let report = measured(PeriodKey::Month, slices.to_vec(), now);
        let secret = memory_store::tombstone_secret(&db.conn()).unwrap();
        ask(
            &looks(&projects, &known, &lists, &secret, now),
            Some(&report),
        )
    }

    /// Answers the only question there is.
    pub(crate) fn reply(
        db: &Database,
        slices: &[Slice],
        decision: Decision,
        text: Option<&str>,
        close: &[&str],
        now: i64,
    ) -> ReviewDecision {
        let mut found = asked(db, slices, now);
        assert_eq!(found.len(), 1);
        let answer = ReviewAnswer {
            decision,
            text: text.map(str::to_string),
            close: close.iter().map(|id| id.to_string()).collect(),
        };
        store(db, &found.remove(0), &answer, now).unwrap()
    }

    pub(crate) fn task(title: &str, status: &str) -> TaskRow {
        TaskRow {
            title: title.into(),
            status: Some(status.into()),
            ..Default::default()
        }
    }

    pub(crate) fn agent_says(
        db: &Database,
        request: &str,
        report: AgentReport,
        now: i64,
    ) -> String {
        let agent = AgentIdentity {
            client_id: "client-1".into(),
            client_name: "Claude Code".into(),
        };
        apply_agent_report(db, &agent, "Acme", &report, request, now)
            .unwrap()
            .report_id
    }

    pub(crate) struct Acme {
        pub id: String,
        pub task: String,
        pub approval: String,
        pub work: Slice,
        pub file: Slice,
    }

    /// Acme with a pricing draft in progress, client approval open, 90
    /// minutes of design and then the exported file.
    pub(crate) fn acme(db: &Database, now: i64) -> Acme {
        let id = create_project(db, "Acme", None).unwrap().id;
        let list = import(
            db,
            &id,
            "Client plan",
            &[task("Pricing draft", "In progress")],
            now - 100 * HOUR,
        )
        .unwrap();
        let approval = add_user_item(
            db,
            "Acme",
            MemoryKind::OpenQuestion,
            "Client approval of the pricing draft",
            now - 90 * HOUR,
        )
        .unwrap();
        let slice = |app, title, kind, when| worked(db, Some(&id), app, title, kind, when);
        Acme {
            task: format!("task:{}", list.tasks[0].id),
            approval: format!("item:{}", approval.id),
            work: slice(
                "Figma",
                "Pricing v3",
                WorkType::Design,
                (now - 30 * HOUR, 5_400),
            ),
            file: slice(
                "Preview",
                "Pricing v4.pdf",
                WorkType::Research,
                (now - 28 * HOUR, 120),
            ),
            id,
        }
    }

    fn memory(db: &Database) -> Vec<String> {
        let conn = db.conn();
        let mut statement = conn
            .prepare(
                "SELECT i.id||'|'||i.project_key||'|'||kind||'|'||text||'|'||dedupe_key||'|'||provenance||'|'||status
                   ||'|'||certainty||'|'||COALESCE(source_agent,'')||'|'||COALESCE(resolved_by,'')||'|'
                   ||COALESCE(conflicts_with,'')||'|'||last_supported_at||'|'||user_edited||'|'||
                   (SELECT COUNT(*) FROM project_memory_evidence e WHERE e.item_id=i.id)
                 FROM project_memory_items i
                 UNION ALL SELECT 'tombstone|'||project_key||'|'||dedupe_key||'|'||created_at
                 FROM project_memory_tombstones ORDER BY 1",
            )
            .unwrap();
        let rows = statement.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    }

    fn status_of(db: &Database, id: &str) -> String {
        db.conn()
            .query_row(
                "SELECT status FROM project_memory_items WHERE id=?1",
                [id.trim_start_matches("item:")],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// An inferred item citing `event`.
    pub(crate) fn guess(db: &Database, kind: &str, text: &str, event: i64, at: i64) -> String {
        let id = format!("mem-{}", Uuid::new_v4());
        let conn = db.conn();
        conn.execute(
            "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,status,
               certainty,created_at,last_supported_at,updated_at)
             VALUES(?1,'acme',?2,?3,?4,'inferred',?5,'medium',?6,?6,?6)",
            params![
                id,
                kind,
                text,
                memory_store::dedupe_key(text),
                MemoryKind::parse(kind).unwrap().default_status(),
                at
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_memory_evidence(item_id,ref_kind,ref_id,model_derived)
             VALUES(?1,'event',?2,0)",
            params![id, event.to_string()],
        )
        .unwrap();
        id
    }

    #[test]
    fn a_question_needs_the_task_the_work_and_then_its_file() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = acme(&db, now);
        let ask = |slices: &[Slice]| questions(&db, slices, now);
        assert!(
            ask(std::slice::from_ref(&acme.file)).is_empty(),
            "a PDF alone"
        );
        assert!(
            ask(std::slice::from_ref(&acme.work)).is_empty(),
            "work alone"
        );
        let mut early = acme.file.clone();
        early.start = acme.work.start - 600;
        early.end = early.start + 60;
        assert!(
            ask(&[early, acme.work.clone()]).is_empty(),
            "a file from before"
        );
        let mut short = acme.work.clone();
        short.end = short.start + 500;
        assert!(
            ask(&[short, acme.file.clone()]).is_empty(),
            "too little work"
        );
        let mut chat = acme.work.clone();
        chat.work_type = WorkType::Communication;
        assert!(
            ask(&[chat, acme.file.clone()]).is_empty(),
            "talking about it"
        );
        let mut other = acme.work.clone();
        other.title = Some("Homepage v2".into());
        assert!(ask(&[other, acme.file.clone()]).is_empty(), "other work");
        let mut elsewhere = acme.file.clone();
        elsewhere.project_id = Some("other".into());
        assert!(ask(&[acme.work.clone(), elsewhere]).is_empty());

        let found = ask(&[acme.work.clone(), acme.file.clone()]);
        let [question] = &found[..] else {
            panic!("{found:?}")
        };
        assert_eq!(question.question, "Is the pricing draft finished?");
        assert_eq!(question.text, "Pricing draft finished");
        assert_eq!(
            question.why,
            "“Pricing draft” is on your list Client plan. After 1h 30m in Pricing v3 (Figma), Pricing v4.pdf was open in Preview."
        );
        assert_eq!(question.at, acme.file.start);
        assert_eq!(question.evidence.len(), 2);
        let closes = question
            .closes
            .iter()
            .map(|open| (open.id.clone(), open.same_task))
            .collect::<HashSet<_>>();
        assert_eq!(
            closes,
            HashSet::from([(acme.task.clone(), true), (acme.approval.clone(), false)])
        );
    }

    #[test]
    fn generic_names_approvals_and_the_edited_file_itself_raise_no_question() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let id = create_project(&db, "Acme", None).unwrap().id;
        import(
            &db,
            &id,
            "Plan",
            &[
                task("Final draft", "To do"),
                task("Acme design", "To do"),
                task("Client approval of invoice layout", "To do"),
                task("Launch newsletter", "To do"),
                task("Contract", "To do"),
                task("Roadmap", "Done"),
            ],
            now - 100 * HOUR,
        )
        .unwrap();
        let mut slices = Vec::new();
        for (index, (title, file)) in [
            ("Final draft design Acme", "Final draft Acme.pdf"),
            (
                "Invoice layout approval",
                "Client approval invoice layout.pdf",
            ),
            ("Newsletter launch", "Launch newsletter.pdf"),
            ("Contract v1.docx", "Contract v2.docx"),
            ("Roadmap board", "Roadmap.pdf"),
        ]
        .into_iter()
        .enumerate()
        {
            let at = now - (40 - 4 * index as i64) * HOUR;
            let viewer = if file.ends_with("docx") {
                "Word"
            } else {
                "Preview"
            };
            let app = if file.ends_with("docx") {
                "Word"
            } else {
                "Figma"
            };
            slices.push(worked(
                &db,
                Some(&id),
                app,
                title,
                WorkType::Design,
                (at, HOUR),
            ));
            slices.push(worked(
                &db,
                Some(&id),
                viewer,
                file,
                WorkType::Unclassified,
                (at + 2 * HOUR, 60),
            ));
        }
        assert_eq!(questions(&db, &slices, now), []);
    }

    #[test]
    fn a_yes_closes_only_what_was_ticked_and_undo_brings_everything_back() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("memoprism.sqlite3");
        let now = now();
        let (acme, before, decision, slices);
        {
            let db = Database::open(&path).unwrap();
            acme = self::acme(&db, now);
            slices = [acme.work.clone(), acme.file.clone()];
            before = memory(&db);
            decision = reply(&db, &slices, Decision::Confirmed, None, &[&acme.task], now);
            assert_eq!(decision.text.as_deref(), Some("Pricing draft finished"));
            assert_eq!(status_of(&db, &acme.approval), "open");
            // The tracker's snapshot still says what the tracker said.
            let task = &tasks::lists(&db, None).unwrap()[0].tasks[0];
            assert_eq!(task.state, TaskState::InProgress);
            let known = Known::load(&db, &active(&db).unwrap()).unwrap();
            assert!(known.closed(task));
            let done = known
                .items(&acme.id)
                .iter()
                .find(|item| item.text == "Pricing draft finished");
            let done = done.unwrap();
            assert_eq!(done.provenance, Provenance::UserConfirmed);
            assert_eq!(done.last_supported_at, acme.file.start);
            assert_eq!(done.evidence.len(), 2);
        }
        let db = Database::open(&path).unwrap();
        assert!(questions(&db, &slices, now).is_empty());
        assert_eq!(
            decisions_since(&db, now - 60).unwrap(),
            std::slice::from_ref(&decision)
        );
        undo(&db, &decision.id, now + 5).unwrap();
        assert_eq!(memory(&db), before);
        assert!(decisions_since(&db, 0).unwrap().is_empty());
        assert_eq!(questions(&db, &slices, now).len(), 1);
        assert!(undo(&db, &decision.id, now).is_err());
    }

    #[test]
    fn a_confirmed_outcome_reaches_the_project_brief_until_it_is_taken_back() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = acme(&db, now);
        let slices = [acme.work.clone(), acme.file.clone()];
        let brief = || {
            use crate::intelligence::understanding::{
                project_understanding, render_brief, Purpose,
            };
            let rules = Exclusions::from_settings(&db.settings().unwrap());
            let known = project_understanding(&db, &rules, &acme.id, now, Purpose::Brief);
            render_brief(&known.unwrap().unwrap(), None, 4_000).markdown
        };
        assert!(!brief().contains("Pricing draft finished"));
        let decision = reply(&db, &slices, Decision::Confirmed, None, &[&acme.task], now);
        assert!(brief().contains("Pricing draft finished"));
        assert!(brief().contains("Client approval of the pricing draft"));
        undo(&db, &decision.id, now + 1).unwrap();
        assert!(!brief().contains("Pricing draft finished"));
    }

    #[test]
    fn older_evidence_seen_later_never_closes_what_the_user_left_open() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = acme(&db, now);
        let slices = [acme.work.clone(), acme.file.clone()];
        reply(&db, &slices, Decision::Confirmed, None, &[&acme.task], now);
        agent_says(
            &db,
            "late",
            AgentReport {
                open_items: vec!["Board approval of the pricing draft layout".into()],
                ..Default::default()
            },
            acme.file.start - 60,
        );
        let open = Known::load(&db, &active(&db).unwrap()).unwrap();
        let late = open
            .items(&acme.id)
            .iter()
            .find(|item| item.text.contains("Board"))
            .unwrap();
        assert_eq!(late.status, "open");
    }

    #[test]
    fn edited_wording_is_checked_and_an_edit_made_since_is_never_overwritten() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = acme(&db, now);
        let slices = [acme.work.clone(), acme.file.clone()];
        let mut settings = db.settings().unwrap();
        settings.excluded_domains = vec!["bank.example".into()];
        db.save_settings(&settings).unwrap();
        let mut answer = ReviewAnswer {
            decision: Decision::Confirmed,
            ..Default::default()
        };
        let found = asked(&db, &slices, now).remove(0);
        for refused in [
            "",
            "password=hunter2-hunter2",
            "Sent to bank.example",
            &"x".repeat(301),
        ] {
            answer.text = Some(refused.into());
            assert!(store(&db, &found, &answer, now).is_err(), "{refused}");
        }
        answer.text = Some("Second pricing draft is ready".into());
        answer.close = vec!["item:unrelated".into()];
        assert!(store(&db, &found, &answer, now).is_err());
        assert!(decisions_since(&db, 0).unwrap().is_empty());
        answer.close = vec![acme.approval.clone()];
        let decision = store(&db, &found, &answer, now).unwrap();
        assert_eq!(
            decision.text.as_deref(),
            Some("Second pricing draft is ready")
        );
        assert_eq!(status_of(&db, &acme.approval), "resolved");
        let item = Known::load(&db, &active(&db).unwrap())
            .unwrap()
            .items(&acme.id)
            .iter()
            .find(|item| item.kind == MemoryKind::Completed)
            .unwrap()
            .id
            .clone();
        apply_user_action(
            &db,
            &item,
            UserAction::Edit("Pricing v2 is ready".into()),
            now + 1,
        )
        .unwrap();
        let edited = memory(&db);
        assert!(undo(&db, &decision.id, now + 2).is_err());
        assert_eq!(memory(&db), edited);
        assert_eq!(decisions_since(&db, 0).unwrap().len(), 1);
    }

    #[test]
    fn a_dismissed_file_is_never_asked_about_again_but_a_new_one_is() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("memoprism.sqlite3");
        let now = now();
        let db = Database::open(&path).unwrap();
        let acme = acme(&db, now);
        let mut slices = vec![acme.work.clone(), acme.file.clone()];
        let first = reply(&db, &slices, Decision::Dismissed, None, &[], now);
        assert_eq!(first.text, None);
        drop(db);
        let db = Database::open(&path).unwrap();
        let slice = |app: &str, title: &str, kind, when| {
            worked(&db, Some(&acme.id), app, title, kind, when)
        };
        // More work and the same file again, also as a second download.
        slices.push(slice(
            "Figma",
            "Pricing v3",
            WorkType::Design,
            (now + 60, 1_200),
        ));
        slices.push(slice(
            "Preview",
            "Pricing v4 (1).pdf",
            WorkType::Research,
            (now + 1_500, 60),
        ));
        assert!(questions(&db, &slices, now + 2_000).is_empty());
        slices.push(slice(
            "Preview",
            "Pricing v5.pdf",
            WorkType::Research,
            (now + 1_800, 60),
        ));
        let again = reply(&db, &slices, Decision::Dismissed, None, &[], now + 2_000);
        assert!(questions(&db, &slices, now + 2_100).is_empty());
        // Without the newer file the older one is still answered.
        assert!(questions(&db, &slices[..2], now + 2_100).is_empty());
        undo(&db, &again.id, now + 2_200).unwrap();
        assert_eq!(decisions_since(&db, 0).unwrap(), [first]);
        assert_eq!(questions(&db, &slices, now + 2_300).len(), 1);
    }

    #[test]
    fn still_working_is_asked_again_only_after_new_work_and_a_new_export() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = acme(&db, now);
        let mut slices = vec![acme.work.clone(), acme.file.clone()];
        reply(&db, &slices, Decision::StillWorking, None, &[], now);
        let slice = |app: &str, title: &str, kind, when| {
            worked(&db, Some(&acme.id), app, title, kind, when)
        };
        slices.push(slice(
            "Preview",
            "Pricing v4.pdf",
            WorkType::Research,
            (now + 60, 60),
        ));
        assert!(
            questions(&db, &slices, now + 200).is_empty(),
            "looked at again"
        );
        slices.push(slice(
            "Figma",
            "Pricing v3",
            WorkType::Design,
            (now + 300, 900),
        ));
        assert!(questions(&db, &slices, now + 1_300).is_empty(), "only work");
        slices.push(slice(
            "Preview",
            "Pricing v4.pdf",
            WorkType::Research,
            (now + 1_400, 60),
        ));
        assert_eq!(questions(&db, &slices, now + 1_500).len(), 1);
    }

    /// Confirms the guess saying `text`, as an answer to the question there
    /// once was about every guess. Those answers are still stored.
    pub(crate) fn confirm_guess(
        db: &Database,
        project: &str,
        text: &str,
        wording: Option<&str>,
        ticked: impl Fn(&Closable) -> bool,
        now: i64,
    ) -> String {
        let projects = active(db).unwrap();
        let known = Known::load(db, &projects).unwrap();
        let lists = tasks::lists(db, None).unwrap();
        let secret = memory_store::tombstone_secret(&db.conn()).unwrap();
        let looks = looks(&projects, &known, &lists, &secret, now);
        let look = looks.iter().find(|look| look.project.id == project);
        let look = look.unwrap();
        let item = known.items(project).iter().find(|item| {
            item.kind == MemoryKind::Completed
                && item.provenance == Provenance::Inferred
                && item.text == text
        });
        let item = item.unwrap();
        let mut found = look.found(
            CandidateKind::Finished,
            subject_key(&secret, &full_words(text)),
            look.evidence_key("guess", &[&item.id]),
            (String::new(), text.into(), String::new()),
            FactSource::Inferred,
            item.last_supported_at,
            facts::links(item),
            look.closes(text, &[]),
        );
        found.item_id = Some(item.id.clone());
        let same = found.candidate.closes.iter().filter(|open| open.same_task);
        let tasks = same
            .filter_map(|open| open.id.strip_prefix("task:"))
            .collect::<Vec<_>>();
        if let [task] = tasks[..] {
            found.task_id = Some(task.into());
        }
        let ticked = found.candidate.closes.iter().filter(|open| ticked(open));
        let answer = ReviewAnswer {
            decision: Decision::Confirmed,
            text: wording.map(str::to_string),
            close: ticked.map(|open| open.id.clone()).collect(),
        };
        store(db, &found, &answer, now).unwrap().id
    }

    #[test]
    fn a_guess_alone_asks_nothing_and_claims_nothing() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let event = focus(&db, "Figma", "Acme homepage", now - HOUR, 600);
        let guesses = [
            ("completed", "Homepage copy shipped"),
            ("blocker", "Homepage photos missing"),
            ("open_question", "Which homepage headline?"),
        ];
        for (kind, text) in guesses {
            guess(&db, kind, text, event, now - HOUR);
        }
        assert_eq!(questions(&db, &[], now), []);
        let detail = crate::progress::overview::detail(&db, &acme, PeriodKey::Week, now).unwrap();
        assert!(detail.reviews.is_empty() && detail.open.is_empty());
        assert_eq!(
            (detail.project.open_count, &detail.project.next),
            (0, &None)
        );
        let state = detail.project.state.as_ref().unwrap();
        assert_eq!(state.label, "Recorded work");
        assert_eq!(state.detail, None);
        let shown = serde_json::to_string(&(&detail.outcomes, &detail.project)).unwrap();
        for (_, text) in guesses {
            assert!(!shown.contains(text), "{shown}");
        }
    }

    #[test]
    fn an_inferred_question_and_an_export_ask_nothing() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let id = create_project(&db, "Acme", None).unwrap().id;
        let slices = [
            worked(
                &db,
                Some(&id),
                "Figma",
                "Pricing v3",
                WorkType::Design,
                (now - 30 * HOUR, 5_400),
            ),
            worked(
                &db,
                Some(&id),
                "Preview",
                "Pricing v4.pdf",
                WorkType::Research,
                (now - 28 * HOUR, 120),
            ),
        ];
        guess(
            &db,
            "open_question",
            "Pricing draft",
            slices[0].event_id,
            now - 40 * HOUR,
        );
        assert_eq!(questions(&db, &slices, now), []);
        // The same thing noted by the user or an agent does ask.
        for by_agent in [true, false] {
            if by_agent {
                let report = AgentReport {
                    open_items: vec!["Draft the pricing".into()],
                    ..Default::default()
                };
                agent_says(&db, "1", report, now - 35 * HOUR);
            } else {
                let kind = MemoryKind::OpenQuestion;
                add_user_item(&db, "Acme", kind, "Pricing draft", now - 34 * HOUR).unwrap();
            }
            let [question] = &questions(&db, &slices, now)[..] else {
                panic!("{by_agent}")
            };
            assert_eq!(question.kind, CandidateKind::Finished);
        }
    }

    #[test]
    fn an_answer_about_a_task_settles_what_was_guessed_about_it() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = acme(&db, now);
        let slices = [acme.work.clone(), acme.file.clone()];
        let event = acme.work.event_id;
        let item = guess(&db, "completed", "Pricing draft done", event, now - HOUR);
        let blocker = guess(&db, "blocker", "Pricing missing", event, now - 2 * HOUR);
        db.conn()
            .execute(
                "UPDATE project_memory_items SET status='resolved',resolved_by=?2 WHERE id=?1",
                [&blocker, &item],
            )
            .unwrap();
        let before = memory(&db);
        let [question] = &questions(&db, &slices, now)[..] else {
            panic!()
        };
        assert_eq!(question.kind, CandidateKind::Finished);
        assert_eq!(question.source, FactSource::Observed);
        assert!(!question.why.contains("done"), "{question:?}");
        let no = reply(&db, &slices, Decision::StillWorking, None, &[], now);
        assert_eq!(status_of(&db, &item), "disputed");
        assert_eq!(status_of(&db, &blocker), "open");
        assert!(questions(&db, &slices, now + 1).is_empty());
        undo(&db, &no.id, now + 2).unwrap();
        assert_eq!(memory(&db), before);
        let yes = reply(
            &db,
            &slices,
            Decision::Confirmed,
            Some("Pricing is live"),
            &[],
            now + 3,
        );
        let live = memory(&db);
        let live = live.iter().find(|row| row.starts_with(&item)).unwrap();
        assert!(live.contains("Pricing is live") && live.contains("user_confirmed"));
        assert_eq!(
            memory(&db)
                .iter()
                .filter(|row| row.contains("tombstone"))
                .count(),
            1
        );
        undo(&db, &yes.id, now + 5).unwrap();
        assert_eq!(memory(&db), before);
    }

    #[test]
    fn a_later_report_against_a_confirmed_outcome_asks_and_changes_nothing() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = acme(&db, now);
        let slices = [acme.work.clone(), acme.file.clone()];
        let confirmed = reply(&db, &slices, Decision::Confirmed, None, &[&acme.task], now);
        let open = |text: &str| AgentReport {
            open_items: vec![text.into()],
            ..Default::default()
        };
        agent_says(
            &db,
            "1",
            open("Should pricing have annual billing?"),
            now + 10,
        );
        assert!(
            questions(&db, &slices, now + 11).is_empty(),
            "only a new question"
        );
        agent_says(
            &db,
            "2",
            open("Pricing draft failed the accessibility check"),
            now + 20,
        );
        let [question] = &questions(&db, &slices, now + 21)[..] else {
            panic!()
        };
        assert_eq!(question.kind, CandidateKind::Recheck);
        assert_eq!(question.source, FactSource::AgentReported);
        assert_eq!(question.question, "Is the pricing draft still finished?");
        assert!(question
            .why
            .contains("Claude Code reported “Pricing draft failed"));
        assert_eq!(
            decisions_since(&db, 0).unwrap(),
            std::slice::from_ref(&confirmed)
        );
        // Still finished: the same report is not brought up again.
        let after = memory(&db);
        let still = reply(&db, &slices, Decision::Dismissed, None, &[], now + 30);
        assert!(questions(&db, &slices, now + 31).is_empty());
        assert_eq!(memory(&db), after);
        undo(&db, &still.id, now + 32).unwrap();
        // Open again: the outcome is withdrawn, its task is back.
        let reopened = reply(&db, &slices, Decision::StillWorking, None, &[], now + 40);
        let state = || {
            let known = Known::load(&db, &active(&db).unwrap()).unwrap();
            let done = known
                .items(&acme.id)
                .iter()
                .find(|item| item.text == "Pricing draft finished")
                .map(|item| item.status.clone());
            (
                done,
                known.closed(&tasks::lists(&db, None).unwrap()[0].tasks[0]),
            )
        };
        assert_eq!(state(), (Some("disputed".into()), false));
        assert!(
            questions(&db, &slices, now + 41).is_empty(),
            "the same file"
        );
        undo(&db, &reopened.id, now + 42).unwrap();
        assert_eq!(state(), (Some("recorded".into()), true));
        assert_eq!(questions(&db, &slices, now + 43).len(), 1);
        // Taking back the first answer takes all of it back.
        reply(
            &db,
            &slices,
            Decision::Confirmed,
            Some("Pricing draft v4 finished"),
            &[],
            now + 44,
        );
        undo(&db, &confirmed.id, now + 45).unwrap();
        assert!(decisions_since(&db, 0).unwrap().is_empty());
        assert_eq!(state(), (None, false));
    }

    #[test]
    fn a_task_open_again_in_a_later_import_asks_about_the_confirmed_outcome() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = acme(&db, now);
        let slices = [acme.work.clone(), acme.file.clone()];
        reply(&db, &slices, Decision::Confirmed, None, &[&acme.task], now);
        let again = |status: &str, at: i64| {
            import(
                &db,
                &acme.id,
                "Client plan",
                &[task("Pricing draft", status)],
                at,
            )
            .unwrap()
        };
        again("In progress", now + 10);
        assert!(
            questions(&db, &slices, now + 11).is_empty(),
            "the list says nothing new"
        );
        again("Done", now + 20);
        assert!(questions(&db, &slices, now + 21).is_empty());
        again("In progress", now + 30);
        let [question] = &questions(&db, &slices, now + 31)[..] else {
            panic!()
        };
        assert_eq!(question.kind, CandidateKind::Recheck);
        assert_eq!(question.source, FactSource::TaskList);
        assert!(question
            .closes
            .iter()
            .any(|open| open.id == acme.task && open.same_task));
        // Still finished here: closed again until the list says something else.
        reply(
            &db,
            &slices,
            Decision::Confirmed,
            None,
            &[&acme.task],
            now + 40,
        );
        assert!(questions(&db, &slices, now + 41).is_empty());
        let known = Known::load(&db, &active(&db).unwrap()).unwrap();
        assert!(known.closed(&tasks::lists(&db, None).unwrap()[0].tasks[0]));
    }

    #[test]
    fn answers_move_with_a_merge_and_end_with_the_project() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = acme(&db, now);
        let slices = [acme.work.clone(), acme.file.clone()];
        let decision = reply(&db, &slices, Decision::Confirmed, None, &[&acme.task], now);
        let orion = create_project(&db, "Orion", None).unwrap().id;
        merge_projects(&db, &acme.id, &orion).unwrap();
        let moved = slices.clone().map(|slice| Slice {
            project_id: Some(orion.clone()),
            ..slice
        });
        assert!(questions(&db, &moved, now + 1).is_empty());
        let kept = decisions_since(&db, 0).unwrap();
        assert_eq!(
            (kept.len(), kept[0].project_id.as_str()),
            (1, orion.as_str())
        );
        undo(&db, &decision.id, now + 2).unwrap();
        assert_eq!(questions(&db, &moved, now + 3).len(), 1);
        assert!(memory(&db).iter().all(|row| !row.contains("|completed|")));
        reply(&db, &moved, Decision::Dismissed, None, &[], now + 4);
        delete_project(&db, &orion, false).unwrap();
        assert!(decisions_since(&db, 0).unwrap().is_empty());
        assert!(tasks::lists(&db, None).unwrap().is_empty());
    }

    fn stored_words(db: &Database) -> String {
        db.conn()
            .query_row(
                "SELECT COALESCE(GROUP_CONCAT(COALESCE(text,'')||COALESCE(prior_json,'')),'')
                 FROM progress_reviews",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn what_a_guess_said_is_forgotten_with_its_activity() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let old = now - (crate::intelligence::dates::ACTIVITY_DAYS + 1) * 86_400;
        let event = focus(&db, "Figma", "Acme homepage", old, 600);
        let said = "Homepage copy for the wombat launch";
        guess(&db, "completed", said, event, old);
        let wording = Some("Homepage copy finished");
        let yes = confirm_guess(&db, &acme, said, wording, |_| false, now);
        assert!(stored_words(&db).contains("wombat"));
        db.purge_expired(now, true).unwrap();
        assert!(!stored_words(&db).contains("wombat"));
        // The user's own words stay; taking them back leaves nothing behind.
        let kept = decisions_since(&db, 0).unwrap();
        assert_eq!(kept[0].text.as_deref(), wording);
        undo(&db, &yes, now + 1).unwrap();
        assert!(memory(&db).iter().all(|row| row.starts_with("tombstone")));
    }

    #[test]
    fn deleting_a_report_or_an_item_forgets_the_words_but_not_the_answer() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = acme(&db, now);
        let slices = [acme.work.clone(), acme.file.clone()];
        let report = agent_says(
            &db,
            "1",
            AgentReport {
                completed: vec!["Wombat pricing draft".into()],
                ..Default::default()
            },
            now - 1,
        );
        // The user confirms the same thing in the agent's place.
        let found = asked(&db, &slices, now).remove(0);
        let answer = ReviewAnswer {
            decision: Decision::Confirmed,
            text: Some("Pricing draft, wombat, finished".into()),
            close: Vec::new(),
        };
        store(&db, &found, &answer, now).unwrap();
        delete_agent_report(&db, &report).unwrap();
        let item = Known::load(&db, &active(&db).unwrap())
            .unwrap()
            .items(&acme.id)
            .iter()
            .find(|item| {
                item.provenance == Provenance::UserConfirmed && item.kind == MemoryKind::Completed
            })
            .unwrap()
            .id
            .clone();
        apply_user_action(&db, &item, UserAction::Forget, now + 1).unwrap();
        assert!(!stored_words(&db).to_lowercase().contains("wombat"));
        assert_eq!(decisions_since(&db, 0).unwrap()[0].text, None);
        assert!(questions(&db, &slices, now + 2).is_empty());
    }

    #[test]
    fn a_purge_removes_the_words_that_name_the_site() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let id = create_project(&db, "Acme", None).unwrap().id;
        import(
            &db,
            &id,
            "Plan",
            &[
                task("Moneyhouse onboarding", "Doing"),
                task("Homepage", "Doing"),
            ],
            now,
        )
        .unwrap();
        let event = focus(&db, "Figma", "Acme homepage", now - HOUR, 600);
        let said = "Moneyhouse onboarding shipped";
        guess(&db, "completed", said, event, now - HOUR);
        let wording = Some("Onboarding finished");
        confirm_guess(&db, &id, said, wording, |_| false, now);
        assert!(stored_words(&db).contains("Moneyhouse"));
        let mut settings = db.settings().unwrap();
        settings.excluded_domains = vec!["moneyhouse.com".into()];
        db.save_settings(&settings).unwrap();
        // Hidden at once, deleted with the purge.
        assert_eq!(tasks::lists(&db, None).unwrap()[0].tasks.len(), 1);
        db.purge_excluded_data(&Exclusions::from_settings(&settings))
            .unwrap();
        assert!(!stored_words(&db).contains("Moneyhouse"));
        let left: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM project_tasks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 1);
    }
}
