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
    tasks::{self, TaskList, TaskState},
    time::{self, Slice, TimeReport},
    EvidenceLink, FactSource, Period, PeriodKey, ProjectRef, WorkType,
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
    /// Project memory holds a guessed completion nobody confirmed.
    Guessed,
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

/// Every open question, newest evidence first. Independent of the period on
/// screen, which shows [`MAX_CANDIDATES`].
pub(crate) fn candidates(db: &Database, now: i64) -> AppResult<Vec<ReviewCandidate>> {
    Ok(look(db, now)?
        .into_iter()
        .map(|found| found.candidate)
        .collect())
}

pub(crate) const MAX_CANDIDATES: usize = 12;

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
    /// The answer on the same subject that this one replaced.
    previous: Option<Box<Saved>>,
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
    rows: Vec<Row>,
}

impl Known {
    pub(super) fn load(db: &Database, projects: &[ProjectRef]) -> AppResult<Self> {
        let by_key = projects
            .iter()
            .flat_map(|project| project.keys.iter().map(|key| (key.as_str(), &project.id)))
            .collect::<HashMap<_, _>>();
        let keys = by_key.keys().map(|key| key.to_string()).collect::<Vec<_>>();
        let mut items: HashMap<String, Vec<MemoryItem>> = HashMap::new();
        for item in memory_store::items_for_projects(db, &keys, true)? {
            if let Some(project) = by_key.get(item.project_key.as_str()) {
                items.entry((*project).clone()).or_default().push(item);
            }
        }
        Ok(Self {
            rules: Exclusions::from_settings(&db.settings()?),
            items,
            rows: rows_in(&db.conn())?,
        })
    }

    pub(super) fn items(&self, project: &str) -> &[MemoryItem] {
        self.items.get(project).map_or(&[], Vec::as_slice)
    }

    /// Whether the user's confirmation closed this task, and the list has
    /// not said something else since.
    pub(super) fn closed(&self, task: &tasks::ProjectTask) -> bool {
        self.rows
            .iter()
            .filter(|row| row.saved.decision == Decision::Confirmed && row.stands)
            .filter(|row| {
                row.saved
                    .prior
                    .as_ref()
                    .is_some_and(|prior| prior.tasks.contains(&task.id))
            })
            .any(|row| task.state_since <= row.saved.decided_at)
    }

    /// When the user confirmed the outcome in a review.
    pub(super) fn confirmed_at(&self, item_id: &str) -> Option<i64> {
        self.rows
            .iter()
            .filter(|row| row.saved.decision == Decision::Confirmed)
            .find(|row| row.saved.item_id.as_deref() == Some(item_id))
            .map(|row| row.saved.decided_at)
    }

    /// The imported task a confirmed outcome was matched to.
    pub(super) fn task_of(&self, item_id: &str) -> Option<&str> {
        self.rows
            .iter()
            .filter(|row| row.saved.item_id.as_deref() == Some(item_id))
            .filter_map(|row| row.saved.prior.as_ref())
            .find_map(|prior| prior.about.as_deref())
    }

    fn row(&self, project: &str, subject_key: &str) -> Option<&Saved> {
        self.rows
            .iter()
            .find(|row| row.project_id == project && row.subject_key == subject_key)
            .map(|row| &row.saved)
    }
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
/// The file was seen this recently.
const RECENT_SECONDS: i64 = 14 * 86_400;

/// Everything worth asking now, newest first.
fn look(db: &Database, now: i64) -> AppResult<Vec<Found>> {
    let projects = active(db)?;
    let known = Known::load(db, &projects)?;
    let lists = tasks::lists(db, None)?;
    // Time is only measured when there is a task it could be about.
    let measure = projects
        .iter()
        .any(|project| !askable(project, &known, &lists, now).is_empty());
    let report = measure
        .then(|| time::measure(db, &Period::local(PeriodKey::Month, now), now))
        .transpose()?;
    look_in(db, &projects, &known, &lists, report.as_ref(), now)
}

fn active(db: &Database) -> AppResult<Vec<ProjectRef>> {
    let mut projects = super::projects_in(&db.conn())?;
    projects.retain(|project| project.lifecycle == "active");
    Ok(projects)
}

fn look_in(
    db: &Database,
    projects: &[ProjectRef],
    known: &Known,
    lists: &[TaskList],
    report: Option<&TimeReport>,
    now: i64,
) -> AppResult<Vec<Found>> {
    let secret = memory_store::tombstone_secret(&db.conn())?;
    let reports = agent_open_items(db, &known.rules)?;
    let mut all = Vec::new();
    for project in projects {
        let look = Look {
            project,
            known,
            lists,
            secret: &secret,
            own: project_words(project),
            open: facts::open_items(project, known, lists, now),
            now,
        };
        let mut found = look.rechecks(&reports);
        if let Some(report) = report {
            found.extend(look.finished(report));
        }
        for guess in look.guesses() {
            match found
                .iter_mut()
                .find(|other| other.subject_key == guess.subject_key)
            {
                // One question; a Yes makes the guess the user's own.
                Some(other) => other.item_id = other.item_id.take().or(guess.item_id),
                None => found.push(guess),
            }
        }
        all.extend(found);
    }
    all.sort_by(|left, right| {
        (right.candidate.at, &left.candidate.id).cmp(&(left.candidate.at, &right.candidate.id))
    });
    Ok(all)
}

/// Open tasks that finishing could be asked about.
fn askable(project: &ProjectRef, known: &Known, lists: &[TaskList], now: i64) -> Vec<Open> {
    let own = project_words(project);
    facts::open_items(project, known, lists, now)
        .into_iter()
        .filter(|open| {
            !hands_over(&open.item.text)
                && !open.item.text.trim_end().ends_with(['?', '？'])
                && open.item.kind != "blocker"
                && (open.item.kind != "waiting" || open.list.is_some())
                && !specific_words(&open.item.text, &own).is_empty()
        })
        .collect()
}

/// What an agent reported as open, per project key, with when and which report.
struct ReportedOpen {
    project_key: String,
    report_id: String,
    agent: String,
    at: i64,
    text: String,
}

fn agent_open_items(db: &Database, rules: &Exclusions) -> AppResult<Vec<ReportedOpen>> {
    let conn = db.conn();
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
            serde_json::from_str::<memory_store::AgentReport>(&payload)
                .unwrap_or_default()
                .open_items
                .into_iter()
                .filter(|text| !rules.mentions_excluded(text))
                .map(move |text| ReportedOpen {
                    project_key: project_key.clone(),
                    report_id: report_id.clone(),
                    agent: memory_store::agent_display_name(&agent),
                    at,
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
    lists: &'a [TaskList],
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
            CandidateKind::Guessed => "guessed",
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
            events: Vec::new(),
        }
    }

    fn evidence_key(&self, kind: &str, parts: &[&str]) -> String {
        let mut all = vec![kind];
        all.extend(parts);
        keyed_id("evidence", self.secret, &all)
    }

    /// Open items about the same thing. Only the very task is ticked; what
    /// hands it over or approves it never is.
    fn closes(&self, text: &str) -> Vec<Closable> {
        let subject = specific_words(text, &self.own);
        let words = full_words(text);
        self.open
            .iter()
            .filter_map(|open| {
                let other = full_words(&open.item.text);
                let same_task = other == words && !hands_over(&open.item.text);
                (same_task || about(&subject, &other)).then(|| Closable {
                    id: open.item.id.clone(),
                    text: open.item.text.clone(),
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
        // By artifact: the question about the task that fits it best.
        let mut best: HashMap<String, (f64, bool, Found)> = HashMap::new();
        for open in askable(self.project, self.known, self.lists, self.now) {
            let title = open.item.text.as_str();
            let subject = specific_words(title, &self.own);
            let key = subject_key(self.secret, &full_words(title));
            let row = self.known.row(&self.project.id, &key);
            let confirmed = self.known.items(&self.project.id).iter().any(|item| {
                item.kind == MemoryKind::Completed
                    && item.status == "recorded"
                    && item.provenance == Provenance::UserConfirmed
                    && same_words(&item.text, title)
            });
            if confirmed || row.is_some_and(|row| row.decision == Decision::Confirmed) {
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
                Some((list, _)) => format!("“{title}” is on your list {list}."),
                None => format!("“{title}” is open in this project."),
            };
            let (question, text) = finished_words(title, self.project);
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
                self.closes(title),
            );
            found.task_id = open.item.id.strip_prefix("task:").map(str::to_string);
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

    /// Completions Memoprism inferred that nobody confirmed.
    fn guesses(&self) -> Vec<Found> {
        let items = self.known.items(&self.project.id);
        items
            .iter()
            .filter(|item| {
                item.kind == MemoryKind::Completed
                    && item.status == "recorded"
                    && matches!(
                        item.provenance,
                        Provenance::Inferred | Provenance::Observed
                    )
                    && !facts::disputed(item, items)
            })
            .filter_map(|item| {
                let words = full_words(&item.text);
                let key = subject_key(self.secret, &words);
                let evidence_key = self.evidence_key("guess", &[&item.id]);
                let answered = self
                    .known
                    .row(&self.project.id, &key)
                    .is_some_and(|row| {
                        row.decision == Decision::Confirmed
                            || row.evidence.contains(&evidence_key)
                            || row.decided_at >= item.last_supported_at
                    });
                let confirmed = items.iter().any(|other| {
                    other.kind == MemoryKind::Completed
                        && other.status == "recorded"
                        && other.provenance == Provenance::UserConfirmed
                        && full_words(&other.text) == words
                });
                if answered || confirmed {
                    return None;
                }
                let text = facts::shown(item)?;
                let mut found = self.found(
                    CandidateKind::Guessed,
                    key,
                    evidence_key,
                    (
                        format!("Is this finished: “{text}”?"),
                        text.clone(),
                        format!(
                            "Memoprism guessed this from your activity on {}. Nobody has confirmed it.",
                            short_date(item.last_supported_at)
                        ),
                    ),
                    FactSource::Inferred,
                    item.last_supported_at,
                    facts::links(item),
                    self.closes(&text),
                );
                found.item_id = Some(item.id.clone());
                Some(found)
            })
            .collect()
    }

    /// Outcomes the user confirmed that something newer disagrees with. The
    /// decision stands until they answer.
    fn rechecks(&self, reports: &[ReportedOpen]) -> Vec<Found> {
        let items = self.known.items(&self.project.id);
        items
            .iter()
            .filter(|item| {
                item.kind == MemoryKind::Completed
                    && item.status == "recorded"
                    && item.provenance == Provenance::UserConfirmed
            })
            .filter_map(|item| self.recheck(item, items, reports))
            .collect()
    }

    fn recheck(
        &self,
        item: &MemoryItem,
        items: &[MemoryItem],
        reports: &[ReportedOpen],
    ) -> Option<Found> {
        let rows = || {
            self.known
                .rows
                .iter()
                .filter(|row| row.project_id == self.project.id)
        };
        let recheck_of = |key: &str| recheck_key(self.secret, key);
        // The answer that confirmed it; an outcome confirmed elsewhere has none.
        // Several can say the same: the newest counts, and all they closed.
        let confirming = || {
            rows().filter(|row| {
                row.saved.decision == Decision::Confirmed
                    && row.saved.item_id.as_deref() == Some(item.id.as_str())
                    && !rows().any(|main| recheck_of(&main.subject_key) == row.subject_key)
            })
        };
        let own = confirming().max_by_key(|row| row.saved.decided_at);
        let words = full_words(&item.text);
        let key = own.map_or_else(
            || subject_key(self.secret, &words),
            |row| row.subject_key.clone(),
        );
        let settled = self.known.row(&self.project.id, &recheck_of(&key));
        let since = own
            .map_or(item.updated_at, |row| row.saved.decided_at)
            .max(settled.map_or(i64::MIN, |row| row.decided_at));
        let closed = confirming()
            .filter_map(|row| row.saved.prior.as_ref())
            .flat_map(|prior| &prior.tasks)
            .collect::<HashSet<_>>();
        let subject = specific_words(&item.text, &self.own);
        // An open item disagrees when it names the same thing and says it is
        // broken, or is that very task. A new question about it does not.
        let disagrees = |text: &str, blocker: bool| {
            if hands_over(text) && !hands_over(&item.text) {
                return false;
            }
            let other = full_words(text);
            let trouble = blocker || has_failure_marker(text) || reopened(text);
            other == words
                || (trouble && about(&subject, &other))
                || (!text.trim_end().ends_with(['?', '？'])
                    && !subject.is_empty()
                    && alike(&words, &other) >= 0.6)
        };
        let mut newest: Option<Found> = None;
        let mut offer = |at: i64, evidence_key: String, make: &dyn Fn() -> (String, FactSource)| {
            if at <= since
                || settled.is_some_and(|row| row.evidence.contains(&evidence_key))
                || newest
                    .as_ref()
                    .is_some_and(|other| other.candidate.at >= at)
            {
                return;
            }
            let (said, source) = make();
            let text = item.text.clone();
            let mut found = self.found(
                CandidateKind::Recheck,
                key.clone(),
                evidence_key,
                (
                    recheck_question(&text, self.project),
                    text,
                    format!(
                        "You confirmed this on {}. On {}, {said}.",
                        short_date(own.map_or(item.updated_at, |row| row.saved.decided_at)),
                        short_date(at)
                    ),
                ),
                source,
                at,
                facts::links(item),
                Vec::new(),
            );
            found.item_id = Some(item.id.clone());
            newest = Some(found);
        };
        for list in self
            .lists
            .iter()
            .filter(|list| list.project_id == self.project.id)
        {
            for task in list.tasks.iter().filter(|task| {
                task.in_latest
                    && matches!(task.state, TaskState::Open | TaskState::InProgress)
                    && (closed.contains(&task.id) || full_words(&task.title) == words)
            }) {
                offer(
                    task.state_since,
                    self.evidence_key("task", &[&task.id, &task.state_since.to_string()]),
                    &|| {
                        let status = task.status.as_deref().unwrap_or("open");
                        (
                            format!(
                                "your list {} said “{}” is “{status}”",
                                list.source, task.title
                            ),
                            FactSource::TaskList,
                        )
                    },
                );
            }
        }
        for open in items.iter().filter(|open| {
            matches!(open.kind, MemoryKind::Blocker | MemoryKind::OpenQuestion)
                && (open.status == "open" || open.resolved_by.as_deref() == Some(item.id.as_str()))
                && disagrees(&open.text, open.kind == MemoryKind::Blocker)
        }) {
            let Some(text) = facts::shown(open) else {
                continue;
            };
            offer(
                open.last_supported_at,
                self.evidence_key("item", &[&open.id]),
                &|| {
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
                    (format!("{who} “{text}”"), source)
                },
            );
        }
        for report in reports.iter().filter(|report| {
            self.project.keys.contains(&report.project_key) && disagrees(&report.text, false)
        }) {
            offer(
                report.at,
                self.evidence_key("report", &[&report.report_id, &report.text]),
                &|| {
                    (
                        format!("{} reported “{}”", report.agent, report.text),
                        FactSource::AgentReported,
                    )
                },
            );
        }
        let mut found = newest?;
        found.candidate.closes = self.closes(&item.text);
        Some(found)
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
        decided_at: now,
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
        look_in(db, &projects, &known, &lists, Some(&report), now).unwrap()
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

    #[test]
    fn a_guess_is_asked_about_once_and_a_no_hides_it_until_undone() {
        let db = Database::in_memory().unwrap();
        let now = now();
        create_project(&db, "Acme", None).unwrap();
        let event = focus(&db, "Figma", "Acme homepage", now - HOUR, 600);
        let item = guess(&db, "completed", "Homepage copy shipped", event, now - HOUR);
        let blocker = guess(
            &db,
            "blocker",
            "Homepage copy missing",
            event,
            now - 2 * HOUR,
        );
        db.conn()
            .execute(
                "UPDATE project_memory_items SET status='resolved',resolved_by=?2 WHERE id=?1",
                [&blocker, &item],
            )
            .unwrap();
        let before = memory(&db);
        let [question] = &questions(&db, &[], now)[..] else {
            panic!()
        };
        assert_eq!(question.kind, CandidateKind::Guessed);
        assert_eq!(question.source, FactSource::Inferred);
        let no = reply(&db, &[], Decision::StillWorking, None, &[], now);
        assert_eq!(status_of(&db, &item), "disputed");
        assert_eq!(status_of(&db, &blocker), "open");
        assert!(questions(&db, &[], now + 1).is_empty());
        undo(&db, &no.id, now + 2).unwrap();
        assert_eq!(memory(&db), before);
        let yes = reply(
            &db,
            &[],
            Decision::Confirmed,
            Some("Homepage copy is live"),
            &[],
            now + 3,
        );
        assert_eq!(
            memory(&db)
                .iter()
                .filter(|row| row.contains("tombstone"))
                .count(),
            1
        );
        assert!(questions(&db, &[], now + 4).is_empty());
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
        create_project(&db, "Acme", None).unwrap();
        let old = now - (crate::intelligence::dates::ACTIVITY_DAYS + 1) * 86_400;
        let event = focus(&db, "Figma", "Acme homepage", old, 600);
        guess(
            &db,
            "completed",
            "Homepage copy for the wombat launch",
            event,
            old,
        );
        let yes = reply(
            &db,
            &[],
            Decision::Confirmed,
            Some("Homepage copy finished"),
            &[],
            now,
        );
        assert!(stored_words(&db).contains("wombat"));
        db.purge_expired(now, true).unwrap();
        assert!(!stored_words(&db).contains("wombat"));
        // The user's own words stay; taking them back leaves nothing behind.
        assert_eq!(decisions_since(&db, 0).unwrap()[0].text, yes.text);
        undo(&db, &yes.id, now + 1).unwrap();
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
        guess(
            &db,
            "completed",
            "Moneyhouse onboarding shipped",
            event,
            now - HOUR,
        );
        reply(
            &db,
            &[],
            Decision::Confirmed,
            Some("Onboarding finished"),
            &[],
            now,
        );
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
