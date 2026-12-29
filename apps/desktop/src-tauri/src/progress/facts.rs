//! What changed in each project and where it stands, from supported sources.

use std::collections::{HashMap, HashSet};

use chrono::{Local, TimeZone};
use rusqlite::params;

use super::{
    report::short_date,
    review::{
        about, alike, full_words, hands_over, project_words, same_words, specific_words,
        CandidateKind, Known, ReviewCandidate, Standings,
    },
    tasks::{TaskList, TaskState},
    time::TimeReport,
    EvidenceLink, FactSource, Milestones, OpenItem, Period, ProgressFact, ProjectFacts, ProjectRef,
    ProjectState, WorkState,
};
use crate::{
    db::Database,
    error::AppResult,
    intelligence::{
        evidence::clean_text,
        memory_store::{self, MemoryItem, MemoryKind, Provenance},
        summary::has_failure_marker,
        understanding::clean,
    },
    work_threads::normalized_words,
};

const TEXT_MAX_CHARS: usize = 300;
const LABEL_MAX_CHARS: usize = 160;
/// A task due this soon comes before blockers.
const DUE_SOON_DAYS: i64 = 7;
pub(super) const SEEN: &str = "Seen in your activity";

/// Facts of every project in `projects`, by id, with one batch of queries.
pub(super) fn load(
    db: &Database,
    known: &Known,
    projects: &[ProjectRef],
    report: &TimeReport,
    candidates: &[ReviewCandidate],
    lists: &[TaskList],
    now: i64,
) -> AppResult<HashMap<String, ProjectFacts>> {
    let mut merged = merges(db, known, projects, &report.period)?;
    let last = last_work(db, projects)?;
    Ok(projects
        .iter()
        .map(|project| {
            let standings = Standings::new(known, project, lists);
            let closed = standings.closed();
            let mut outcomes = outcomes(project, known, &standings, lists, report);
            outcomes.extend(merged.remove(&project.id).unwrap_or_default());
            outcomes.sort_by(|left, right| (right.at, &left.text).cmp(&(left.at, &right.text)));
            let open = open_items(project, known, &closed, lists, now);
            let state = state(
                candidates
                    .iter()
                    .filter(|candidate| {
                        candidate.project_id == project.id
                            && candidate.kind == CandidateKind::Recheck
                    })
                    .max_by_key(|candidate| candidate.at),
                &open,
                last.get(&project.id).copied().max(
                    report
                        .projects
                        .get(&project.id)
                        .and_then(|time| time.last_at),
                ),
            );
            let facts = ProjectFacts {
                confirmed: confirmed(project, known, &standings),
                change: outcomes
                    .first()
                    .cloned()
                    .or_else(|| worked_in(project, report)),
                outcomes,
                state: Some(state),
                milestones: milestones(project, &closed, lists),
                open: without_repeats(open),
            };
            (project.id.clone(), facts)
        })
        .collect())
}

// ------------------------------------------------------------ memory items

/// The item's text for display, without anything passing itself off as
/// confirmed. Items naming an exclusion never get here.
pub(super) fn shown(item: &MemoryItem) -> Option<String> {
    let text = clean_text(&item.text, TEXT_MAX_CHARS)?;
    let text = if item.provenance == Provenance::UserConfirmed {
        text
    } else {
        memory_store::without_provenance_labels(&text)
    };
    text.chars().any(char::is_alphanumeric).then_some(text)
}

pub(super) fn source_of(item: &MemoryItem) -> (FactSource, String) {
    match item.provenance {
        Provenance::UserConfirmed => (FactSource::UserConfirmed, "Confirmed by you".into()),
        Provenance::AgentReported => (
            FactSource::AgentReported,
            format!(
                "Reported by {}",
                memory_store::agent_display_name(item.source_agent_name.as_deref().unwrap_or(""))
            ),
        ),
        Provenance::Inferred => (FactSource::Inferred, "Guessed from your activity".into()),
        Provenance::Observed => (FactSource::Observed, SEEN.into()),
    }
}

/// Supporting activity the app can open. The store leaves out what the
/// current exclusions hide.
pub(super) fn links(item: &MemoryItem) -> Vec<EvidenceLink> {
    let mut links: Vec<EvidenceLink> = Vec::new();
    for reference in &item.evidence {
        if let (Some(label), Some(at)) = (&reference.label, reference.at) {
            if !links.iter().any(|link| link.label == *label) {
                links.push(EvidenceLink {
                    label: label.clone(),
                    at,
                });
            }
        }
    }
    links.truncate(3);
    links
}

/// Whether the item disagrees with another one that still holds.
pub(super) fn disputed(item: &MemoryItem, items: &[MemoryItem]) -> bool {
    item.conflicts_with.as_ref().is_some_and(|id| {
        items.iter().any(|other| {
            other.id == *id
                && matches!(
                    other.status.as_str(),
                    "current" | "open" | "recorded" | "stale"
                )
        })
    })
}

// ------------------------------------------------------------ outcomes

/// A recorded completion as a fact of the day `at`.
fn recorded(item: &MemoryItem, at: i64, standings: &Standings) -> Option<ProgressFact> {
    let (source, mut source_label) = source_of(item);
    if at != item.last_supported_at {
        source_label = format!(
            "{source_label}, for work from {}",
            short_date(item.last_supported_at)
        );
    }
    // What the user said stays, with what became of it.
    if source == FactSource::UserConfirmed {
        if let Some(caveat) = standings.caveat(item) {
            source_label.push_str(&format!(", {caveat}"));
        }
    }
    Some(ProgressFact {
        text: shown(item)?,
        source,
        source_label,
        at,
        evidence: links(item),
        item_id: Some(item.id.clone()),
    })
}

/// Everything the user confirmed as finished, whenever that was.
fn confirmed(project: &ProjectRef, known: &Known, standings: &Standings) -> Vec<ProgressFact> {
    let mut facts = known
        .items(&project.id)
        .iter()
        .filter(|item| {
            item.kind == MemoryKind::Completed
                && item.status == "recorded"
                && item.provenance == Provenance::UserConfirmed
        })
        .filter_map(|item| {
            let worked = item.last_supported_at;
            let answered = known
                .confirmed_at(&item.id)
                .filter(|at| short_date(*at) != short_date(worked));
            recorded(item, answered.unwrap_or(worked), standings)
        })
        .collect::<Vec<_>>();
    facts.sort_by(|left, right| (right.at, &left.text).cmp(&(left.at, &right.text)));
    facts
}

fn outcomes(
    project: &ProjectRef,
    known: &Known,
    standings: &Standings,
    lists: &[TaskList],
    report: &TimeReport,
) -> Vec<ProgressFact> {
    let inside = |at: i64| (report.period.start..=report.period.end).contains(&at);
    let items = known.items(&project.id);
    let own = project_words(project);
    let failed_later = |item: &MemoryItem| {
        let subject = specific_words(&item.text, &own);
        let newer_item = items.iter().any(|open| {
            matches!(open.kind, MemoryKind::Blocker | MemoryKind::OpenQuestion)
                && matches!(open.status.as_str(), "open" | "stale")
                && open.last_supported_at > item.last_supported_at
                && (open.kind == MemoryKind::Blocker || same_words(&open.text, &item.text))
                && about(&subject, &full_words(&open.text))
        });
        newer_item
            || report.slices.iter().any(|slice| {
                slice.project_id.as_deref() == Some(project.id.as_str())
                    && slice.start > item.last_supported_at
                    && slice.title.as_deref().is_some_and(|title| {
                        has_failure_marker(title) && about(&subject, &full_words(title))
                    })
            })
    };
    let mut facts = items
        .iter()
        .filter(|item| item.kind == MemoryKind::Completed && item.status == "recorded")
        .filter_map(|item| {
            // An answer about earlier work counts on the day it was given.
            let worked = item.last_supported_at;
            let answered = known
                .confirmed_at(&item.id)
                .filter(|at| inside(*at) && short_date(*at) != short_date(worked));
            Some((item, answered.or(inside(worked).then_some(worked))?))
        })
        .filter(|(item, _)| match item.provenance {
            // Newer evidence against it is asked about, not decided here.
            Provenance::UserConfirmed => true,
            Provenance::AgentReported => !disputed(item, items) && !failed_later(item),
            Provenance::Inferred | Provenance::Observed => false,
        })
        .filter_map(|(item, at)| recorded(item, at, standings))
        .collect::<Vec<_>>();
    // Only what a later import newly shows as done happened in between; what
    // the first one already had as done has no known date.
    for list in of(project, lists) {
        for task in list.tasks.iter().filter(|task| {
            task.in_latest
                && task.state == TaskState::Done
                && task
                    .previous_state
                    .is_some_and(|before| before != TaskState::Done)
                && inside(task.state_since)
        }) {
            let confirmed = facts.iter().any(|fact| {
                fact.source == FactSource::UserConfirmed && same_words(&fact.text, &task.title)
            });
            if !confirmed {
                facts.push(ProgressFact {
                    text: format!("“{}” is marked done", task.title),
                    source: FactSource::TaskList,
                    source_label: list_label(list),
                    at: task.state_since,
                    evidence: Vec::new(),
                    item_id: None,
                });
            }
        }
    }
    facts
}

fn of<'a>(project: &'a ProjectRef, lists: &'a [TaskList]) -> impl Iterator<Item = &'a TaskList> {
    lists.iter().filter(|list| list.project_id == project.id)
}

fn list_label(list: &TaskList) -> String {
    format!("Task list · {}", list.source)
}

/// Pull requests merged and numbered commits made in the period, from commits
/// recorded in each project's own repositories. A merge is a merge: not a
/// release, not an approval.
fn merges(
    db: &Database,
    known: &Known,
    projects: &[ProjectRef],
    period: &Period,
) -> AppResult<HashMap<String, Vec<ProgressFact>>> {
    let by_key = by_key(projects);
    let conn = db.conn();
    let mut statement = conn.prepare(
        "SELECT a.id,a.occurred_at,a.ended_at,a.duration_seconds,a.app_name,a.window_title,a.url,
                a.page_title,a.search_query,a.browser_profile_id,a.source,a.is_bootstrap,
                s.project_key
         FROM activity_events a
         JOIN work_session_events e ON e.event_id=a.id AND e.attribution='direct'
         JOIN work_sessions s ON s.id=e.session_id
         WHERE a.source='git_commit' AND a.occurred_at BETWEEN ?1 AND ?2
           AND s.project_key IS NOT NULL
         ORDER BY a.occurred_at,a.id",
    )?;
    let rows = statement
        .query_map(params![period.start, period.end], |row| {
            Ok((crate::db::map_activity(row)?, row.get::<_, String>(12)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut found: HashMap<String, Vec<ProgressFact>> = HashMap::new();
    for (event, key) in rows {
        let Some(project) = by_key.get(key.as_str()) else {
            continue;
        };
        if known.rules.matches_event(&event) {
            continue;
        }
        let subject = event.page_title.as_deref().unwrap_or_default();
        let (text, source_label) = if let Some(number) = merged_pull_request(subject) {
            (format!("Pull request #{number} merged"), "Git merge commit")
        } else if let Some(subject) = numbered(subject)
            .then(|| clean(&known.rules, subject, LABEL_MAX_CHARS))
            .flatten()
        {
            (format!("Committed “{subject}”"), "Git commit")
        } else {
            continue;
        };
        let facts = found.entry(project.to_string()).or_default();
        if facts.iter().any(|fact| fact.text == text) {
            continue;
        }
        facts.push(ProgressFact {
            text,
            source: FactSource::External,
            source_label: source_label.into(),
            at: event.occurred_at,
            evidence: clean(&known.rules, subject, LABEL_MAX_CHARS)
                .map(|label| EvidenceLink {
                    label,
                    at: event.occurred_at,
                })
                .into_iter()
                .collect(),
            item_id: None,
        });
    }
    Ok(found)
}

/// The number in "Merge pull request #84 from …".
fn merged_pull_request(subject: &str) -> Option<u32> {
    let rest = subject.trim().strip_prefix("Merge pull request #")?;
    rest.split_once(" from ")?.0.parse().ok()
}

/// Whether a commit names its pull request or issue, as in "Fix the login
/// (#84)". Which of the two, and whether it was merged, it does not say.
fn numbered(subject: &str) -> bool {
    let number = subject
        .trim()
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" (#"));
    number.is_some_and(|(_, number)| number.parse::<u32>().is_ok())
}

fn by_key(projects: &[ProjectRef]) -> HashMap<&str, &str> {
    projects
        .iter()
        .flat_map(|project| {
            project
                .keys
                .iter()
                .map(|key| (key.as_str(), project.id.as_str()))
        })
        .collect()
}

/// What the project's latest recorded work was in: seen, not an outcome.
fn worked_in(project: &ProjectRef, report: &TimeReport) -> Option<ProgressFact> {
    let own = || {
        report
            .slices
            .iter()
            .filter(|slice| slice.project_id.as_deref() == Some(project.id.as_str()))
    };
    let named = |slice: &&super::time::Slice| slice.title.is_some() || slice.file_name.is_some();
    // A glance at the end says less than the window before it.
    let slice = own()
        .filter(named)
        .filter(|slice| slice.end - slice.start >= 60)
        .max_by_key(|slice| slice.end)
        .or_else(|| own().filter(named).max_by_key(|slice| slice.end))
        .or_else(|| own().max_by_key(|slice| slice.end))?;
    let title = slice.title.as_deref().or(slice.file_name.as_deref());
    Some(ProgressFact {
        text: match title {
            Some(title) => format!("Viewed {title} ({})", slice.app),
            None => format!("Used {}", slice.app),
        },
        source: FactSource::Observed,
        source_label: SEEN.into(),
        at: slice.end,
        evidence: vec![EvidenceLink {
            label: format!("{} · {}", slice.app, title.unwrap_or(&slice.app)),
            at: slice.start,
        }],
        item_id: None,
    })
}

// ------------------------------------------------------------ open items

/// An open item with what ranking and asking about it need.
#[derive(Debug, Clone)]
pub(super) struct Open {
    pub item: OpenItem,
    /// From an imported list: its name and the task's status as written.
    pub list: Option<(String, Option<String>)>,
    /// The list's own id for it.
    pub source_id: Option<String>,
    state: Option<TaskState>,
    /// Nothing has supported it for three weeks.
    stale: bool,
}

impl Open {
    pub(super) fn source(&self) -> Option<&str> {
        self.list.as_ref().map(|(list, _)| list.as_str())
    }
}

fn awaits_someone(text: &str) -> bool {
    let words = normalized_words(text);
    words.split(' ').any(|word| {
        matches!(
            word,
            "waiting" | "awaiting" | "pending" | "approval" | "approve" | "approves" | "signoff"
        )
    }) || words.contains("sign off")
}

fn today(now: i64) -> chrono::NaiveDate {
    Local
        .timestamp_opt(now, 0)
        .earliest()
        .unwrap_or_else(Local::now)
        .date_naive()
}

/// What memory alone has as open, for a draft that says nothing of the lists.
pub(super) fn open_in_memory(project: &ProjectRef, known: &Known, now: i64) -> Vec<OpenItem> {
    without_repeats(open_items(project, known, &HashSet::new(), &[], now))
}

/// Everything unresolved in the project, the next one first, without what is
/// only guessed and the tasks the user `closed`. The same thing may be there twice, from memory
/// and from a list ([`without_repeats`]).
pub(super) fn open_items(
    project: &ProjectRef,
    known: &Known,
    closed: &HashSet<&str>,
    lists: &[TaskList],
    now: i64,
) -> Vec<Open> {
    let today = today(now);
    let items = known.items(&project.id);
    let mut open = items
        .iter()
        .filter(|item| {
            matches!(item.kind, MemoryKind::Blocker | MemoryKind::OpenQuestion)
                && matches!(item.status.as_str(), "open" | "stale")
                && !item.is_retired_guess()
                && !disputed(item, items)
        })
        .filter_map(|item| {
            let text = shown(item)?;
            let (source, mut source_label) = source_of(item);
            if source == FactSource::UserConfirmed {
                // "Confirmed" would read as if the open thing were settled.
                source_label = "Noted by you".into();
            }
            Some(Open {
                item: OpenItem {
                    id: format!("item:{}", item.id),
                    kind: if item.kind == MemoryKind::Blocker {
                        "blocker"
                    } else if awaits_someone(&text) {
                        "waiting"
                    } else {
                        "question"
                    },
                    text,
                    source,
                    source_label,
                    at: item.last_supported_at,
                    due_on: None,
                    overdue: false,
                    also: Vec::new(),
                },
                list: None,
                source_id: None,
                state: None,
                stale: item.status == "stale",
            })
        })
        .collect::<Vec<_>>();
    for list in of(project, lists) {
        for task in list.tasks.iter().filter(|task| {
            task.in_latest && task.state.is_unfinished() && !closed.contains(task.id.as_str())
        }) {
            let due = task
                .due_on
                .as_deref()
                .and_then(|due| chrono::NaiveDate::parse_from_str(due, "%Y-%m-%d").ok());
            open.push(Open {
                item: OpenItem {
                    id: format!("task:{}", task.id),
                    text: task.title.clone(),
                    kind: match task.state {
                        TaskState::Waiting => "waiting",
                        TaskState::Testing => "testing",
                        _ if awaits_someone(&task.title) => "waiting",
                        _ => "task",
                    },
                    source: FactSource::TaskList,
                    source_label: list_label(list),
                    at: list.imported_at,
                    due_on: task.due_on.clone(),
                    overdue: due.is_some_and(|due| due < today),
                    also: Vec::new(),
                },
                list: Some((list.source.clone(), task.status.clone())),
                source_id: task.source_id.clone(),
                state: Some(task.state),
                stale: false,
            });
        }
    }
    let soon = (today + chrono::Duration::days(DUE_SOON_DAYS))
        .format("%Y-%m-%d")
        .to_string();
    let rank = |open: &Open| {
        let due_soon = open.item.due_on.as_ref().is_some_and(|due| *due <= soon);
        if open.stale {
            8
        } else if open.item.overdue {
            0
        } else if due_soon {
            1
        } else {
            match (open.item.kind, open.state) {
                ("blocker", _) => 2,
                ("waiting", _) => 3,
                ("testing", _) => 4,
                ("question", _) => 5,
                (_, Some(TaskState::InProgress)) => 6,
                _ => 7,
            }
        }
    };
    open.sort_by_cached_key(|open| {
        (
            rank(open),
            // Dates sort as text; a task without one comes after them.
            open.item.due_on.is_none(),
            open.item.due_on.clone(),
            std::cmp::Reverse(open.item.at),
        )
    });
    open
}

/// One entry per thing: a task the list and memory both have is shown from
/// the list, which has its status and date, as a blocker if memory says so.
fn without_repeats(open: Vec<Open>) -> Vec<OpenItem> {
    let words = open
        .iter()
        .map(|open| full_words(&open.item.text))
        .collect::<Vec<_>>();
    let mut dropped = HashSet::new();
    let mut blocked = HashSet::new();
    let mut also: HashMap<usize, Vec<String>> = HashMap::new();
    for left in 0..open.len() {
        for right in left + 1..open.len() {
            if dropped.contains(&left) || dropped.contains(&right) {
                continue;
            }
            let (a, b) = (&open[left], &open[right]);
            // Two tasks of one list are two tasks, whatever they are called.
            if a.source() == b.source() && a.list.is_some() {
                continue;
            }
            let same = words[left] == words[right]
                || (a.list.is_some() != b.list.is_some()
                    && alike(&words[left], &words[right]) >= 0.6
                    && hands_over(&a.item.text) == hands_over(&b.item.text));
            if !same {
                continue;
            }
            // The better ranked one comes first, so between two lists it stays.
            let (keep, drop) = if a.list.is_none() && b.list.is_some() {
                (right, left)
            } else {
                (left, right)
            };
            if open[drop].item.kind == "blocker" {
                blocked.insert(keep);
            }
            dropped.insert(drop);
            let mut same = also.remove(&drop).unwrap_or_default();
            same.push(open[drop].item.id.clone());
            also.entry(keep).or_default().append(&mut same);
        }
    }
    open.into_iter()
        .enumerate()
        .filter(|(index, _)| !dropped.contains(index))
        .map(|(index, open)| {
            let mut item = open.item;
            if blocked.contains(&index) {
                item.kind = "blocker";
            }
            item.also = also.remove(&index).unwrap_or_default();
            item
        })
        .collect()
}

// ------------------------------------------------------------ state

/// `question` is one about a confirmed outcome that something disagrees with.
/// What that is, the question itself says.
fn state(
    question: Option<&ReviewCandidate>,
    open: &[Open],
    last_work: Option<i64>,
) -> ProjectState {
    if let Some(question) = question {
        return ProjectState {
            kind: WorkState::ReviewNeeded,
            label: "Sources disagree".into(),
            detail: None,
            source: Some(question.source),
            source_label: Some(match question.source {
                FactSource::AgentReported => "Reported by an agent".into(),
                FactSource::TaskList => "Task list".into(),
                _ => "Not confirmed".into(),
            }),
            at: Some(question.at),
        };
    }
    let from = |kind, label: &str, open: &Open| ProjectState {
        kind,
        label: label.into(),
        detail: Some(open.item.text.clone()),
        source: Some(open.item.source),
        source_label: Some(match &open.list {
            // The list's own word for it.
            Some((_, Some(status))) => format!("{}: “{status}”", open.item.source_label),
            _ => open.item.source_label.clone(),
        }),
        at: Some(open.item.at),
    };
    let first = |test: &dyn Fn(&Open) -> bool| open.iter().find(|open| !open.stale && test(open));
    if let Some(open) = first(&|open| open.item.kind == "blocker") {
        return from(WorkState::Blocked, "Blocked", open);
    }
    if let Some(open) = first(&|open| open.item.kind == "waiting") {
        return from(WorkState::Waiting, "Waiting", open);
    }
    if let Some(open) = first(&|open| open.item.kind == "testing") {
        return from(WorkState::Testing, "In testing or review", open);
    }
    if let Some(open) = first(&|open| open.state == Some(TaskState::InProgress)) {
        return from(WorkState::InProgress, "In progress", open);
    }
    if let Some(open) = open.first() {
        return from(WorkState::OpenItems, "Pending work", open);
    }
    match last_work {
        Some(at) => ProjectState {
            kind: WorkState::Recorded,
            label: "Recorded work".into(),
            detail: None,
            source: Some(FactSource::Observed),
            source_label: Some(SEEN.into()),
            at: Some(at),
        },
        None => ProjectState {
            kind: WorkState::NoActivity,
            label: "No recorded activity".into(),
            detail: None,
            source: None,
            source_label: None,
            at: None,
        },
    }
}

/// End of the last work session of each project, by id.
fn last_work(db: &Database, projects: &[ProjectRef]) -> AppResult<HashMap<String, i64>> {
    let by_key = by_key(projects);
    let conn = db.conn();
    let mut statement = conn.prepare(
        "SELECT project_key,MAX(ended_at) FROM work_sessions
         WHERE project_key IS NOT NULL AND active_seconds>0 GROUP BY project_key",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    let mut last: HashMap<String, i64> = HashMap::new();
    for row in rows {
        let (key, at) = row?;
        if let Some(project) = by_key.get(key.as_str()) {
            let known = last.entry(project.to_string()).or_insert(at);
            *known = (*known).max(at);
        }
    }
    Ok(last)
}

/// Finished tasks of the imported lists, and what that is a count of.
fn milestones(
    project: &ProjectRef,
    closed: &HashSet<&str>,
    lists: &[TaskList],
) -> Option<Milestones> {
    let (mut done, mut total, mut confirmed) = (0, 0, 0);
    let mut names = Vec::new();
    for list in of(project, lists) {
        let counted = list
            .tasks
            .iter()
            .filter(|task| task.in_latest && task.state != TaskState::Cancelled)
            .collect::<Vec<_>>();
        if counted.is_empty() {
            continue;
        }
        total += counted.len();
        for task in counted {
            if task.state == TaskState::Done {
                done += 1;
            } else if closed.contains(task.id.as_str()) {
                done += 1;
                confirmed += 1;
            }
        }
        names.push(format!(
            "{}, imported {}",
            list.source,
            short_date(list.imported_at)
        ));
    }
    let mut basis = format!("tasks done in {}", names.join("; "));
    if confirmed > 0 {
        basis.push_str(&format!(" ({confirmed} by your confirmation)"));
    }
    (total > 0).then_some(Milestones { done, total, basis })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        intelligence::{memory_store::AgentReport, refresh_sessions},
        models::{ActivityEvent, ActivitySource},
        progress::{
            review::{
                tests::{
                    acme, agent_says, guess, measured, now, questions, reply, task, worked, HOUR,
                },
                Decision,
            },
            tasks::{import, lists, TaskRow},
            time::Slice,
            PeriodKey, WorkType,
        },
        project_registry::create_project,
    };

    fn facts(
        db: &Database,
        slices: &[Slice],
        range: PeriodKey,
        now: i64,
    ) -> HashMap<String, ProjectFacts> {
        let projects = crate::progress::projects_in(&db.conn()).unwrap();
        load(
            db,
            &Known::load(db, &projects).unwrap(),
            &projects,
            &measured(range, slices.to_vec(), now),
            &questions(db, slices, now),
            &lists(db, None).unwrap(),
            now,
        )
        .unwrap()
    }

    fn commit(db: &Database, title: &str, at: i64) {
        let event = ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: None,
            duration_seconds: 0,
            app_name: "Git".into(),
            window_title: Some("acme".into()),
            url: None,
            page_title: Some(title.into()),
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::GitCommit,
            is_bootstrap: false,
        };
        assert!(db.insert_event(&event, title).unwrap());
    }

    #[test]
    fn work_alone_is_only_seen_and_a_question_changes_no_state() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let acme = acme(&db, now);
        let quiet = create_project(&db, "Orion", None).unwrap().id;
        let work = [acme.work.clone()];
        let found = facts(&db, &work, PeriodKey::Week, now);
        let change = found[&acme.id].change.clone().unwrap();
        assert_eq!(change.text, "Viewed Pricing v3 (Figma)");
        assert_eq!(change.source, FactSource::Observed);
        assert!(found[&acme.id].outcomes.is_empty());
        let state = found[&acme.id].state.clone().unwrap();
        assert_eq!(state.kind, WorkState::Waiting);
        assert_eq!(
            state.detail.as_deref(),
            Some("Client approval of the pricing draft")
        );
        let state = found[&quiet].state.clone().unwrap();
        assert_eq!(
            (state.kind, state.label.as_str()),
            (WorkState::NoActivity, "No recorded activity")
        );
        assert_eq!(found[&quiet].change, None);

        let slices = [acme.work.clone(), acme.file.clone()];
        let asked = facts(&db, &slices, PeriodKey::Week, now);
        let state = asked[&acme.id].state.clone().unwrap();
        // Something that may be finished is no conflict: nothing changes yet.
        assert_eq!(state, found[&acme.id].state.clone().unwrap());

        reply(&db, &slices, Decision::Confirmed, None, &[&acme.task], now);
        let done = facts(&db, &slices, PeriodKey::Week, now);
        let done = &done[&acme.id];
        let change = done.change.clone().unwrap();
        assert_eq!(change.text, "Pricing draft finished");
        assert_eq!(
            change.source_label,
            format!(
                "Confirmed by you, for work from {}",
                short_date(acme.file.start)
            )
        );
        assert_eq!(change.at, now);
        assert_eq!(change.evidence.len(), 2);
        assert_eq!(done.state.as_ref().unwrap().kind, WorkState::Waiting);
        assert_eq!(done.open.len(), 1);
        let milestones = done.milestones.clone().unwrap();
        assert_eq!((milestones.done, milestones.total), (1, 1));
        assert!(milestones.basis.contains("Client plan, imported "));
        assert!(milestones.basis.contains("(1 by your confirmation)"));
        // The state does not depend on the period; what changed does.
        let today = facts(&db, &slices, PeriodKey::Today, now);
        // The answer was given today, about earlier work, and says both.
        let [answered] = &today[&acme.id].outcomes[..] else {
            panic!("{:?}", today[&acme.id].outcomes)
        };
        assert_eq!(answered.text, "Pricing draft finished");
        assert_eq!(answered.at, now);
        assert_eq!(
            answered.source_label,
            format!(
                "Confirmed by you, for work from {}",
                short_date(acme.file.start)
            )
        );
        assert_eq!(today[&acme.id].state, done.state);
    }

    #[test]
    fn a_list_newly_showing_done_is_a_dated_fact_and_the_first_import_is_not() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let id = create_project(&db, "Acme", None).unwrap().id;
        let rows = |status: &str| {
            [
                task("Homepage", status),
                task("Logo", "Done"),
                task("Blog", "Cancelled"),
                task("Shop", "To do"),
            ]
        };
        import(&db, &id, "Plan", &rows("Doing"), now - 2 * HOUR).unwrap();
        let before = facts(&db, &[], PeriodKey::Week, now);
        assert!(before[&id].outcomes.is_empty());
        import(&db, &id, "Plan", &rows("Done")[..3], now - 60).unwrap();
        let after = facts(&db, &[], PeriodKey::Week, now);
        let [fact] = &after[&id].outcomes[..] else {
            panic!()
        };
        assert_eq!(fact.text, "“Homepage” is marked done");
        assert_eq!(fact.source, FactSource::TaskList);
        assert_eq!(fact.source_label, "Task list · Plan");
        // Cancelled and no longer listed tasks are not in the total.
        let milestones = after[&id].milestones.clone().unwrap();
        assert_eq!((milestones.done, milestones.total), (2, 2));
        assert!(after[&id].open.is_empty());
    }

    #[test]
    fn overdue_needs_a_passed_date_and_an_unfinished_status() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let id = create_project(&db, "Acme", None).unwrap().id;
        let day = |days: i64| {
            (today(now) + chrono::Duration::days(days))
                .format("%Y-%m-%d")
                .to_string()
        };
        let row = |title: &str, status: &str, due: Option<String>| TaskRow {
            due,
            ..task(title, status)
        };
        import(
            &db,
            &id,
            "Plan",
            &[
                row("No date", "Doing", None),
                row("Far", "To do", Some(day(30))),
                row("Finished late", "Done", Some(day(-3))),
                row("Unclear", "Icebox", Some(day(-3))),
                row("Today", "To do", Some(day(0))),
                row("Late", "To do", Some(day(-1))),
                row("Client feedback", "Waiting", None),
            ],
            now - 60,
        )
        .unwrap();
        let open = facts(&db, &[], PeriodKey::Week, now)[&id].open.clone();
        let names = open
            .iter()
            .map(|item| item.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            ["Late", "Today", "Client feedback", "No date", "Far"]
        );
        let overdue = open.iter().filter(|item| item.overdue).collect::<Vec<_>>();
        assert_eq!(overdue.len(), 1);
        assert_eq!(overdue[0].text, "Late");
    }

    #[test]
    fn a_report_of_completion_gives_way_to_a_later_conflict() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let id = create_project(&db, "Acme", None).unwrap().id;
        let report = |completed: &[&str], open: &[&str]| AgentReport {
            completed: completed.iter().map(|text| text.to_string()).collect(),
            open_items: open.iter().map(|text| text.to_string()).collect(),
            ..Default::default()
        };
        agent_says(&db, "1", report(&["Login page shipped"], &[]), now - 500);
        let found = facts(&db, &[], PeriodKey::Week, now);
        let [fact] = &found[&id].outcomes[..] else {
            panic!()
        };
        assert_eq!(fact.source, FactSource::AgentReported);
        assert_eq!(fact.source_label, "Reported by Claude Code");
        agent_says(
            &db,
            "2",
            report(&[], &["Login page tests failed on Safari"]),
            now - 100,
        );
        let found = facts(&db, &[], PeriodKey::Week, now);
        assert!(found[&id].outcomes.is_empty());
        assert_eq!(found[&id].state.as_ref().unwrap().kind, WorkState::Blocked);
        // A guess is a question, never an outcome.
        let event = crate::progress::tests::focus(&db, "Figma", "Acme logo", now - 90, 60);
        guess(&db, "completed", "Logo artwork delivered", event, now - 90);
        let found = facts(&db, &[], PeriodKey::Week, now);
        assert!(found[&id].outcomes.is_empty());
    }

    #[test]
    fn a_merge_is_an_external_fact_with_its_number_only() {
        assert_eq!(
            merged_pull_request("Merge pull request #84 from acme/login"),
            Some(84)
        );
        assert!(numbered("Fix the login (#84)"));
        for other in [
            "Fix the login (#84)",
            "Fix #84",
            "Revert (#x)",
            "Merge branch 'main'",
            "Merge pull request #",
            "(#)",
        ] {
            assert_eq!(merged_pull_request(other), None, "{other}");
            assert_eq!(numbered(other), other == "Fix the login (#84)", "{other}");
        }
        let db = Database::in_memory().unwrap();
        let now = now();
        let id = create_project(&db, "Acme", None).unwrap().id;
        crate::progress::tests::focus(&db, "Code", "Acme login", now - 3 * HOUR, 600);
        commit(
            &db,
            "Merge pull request #84 from acme/login",
            now - 2 * HOUR,
        );
        commit(&db, "Update the login", now - 2 * HOUR + 60);
        refresh_sessions(&db, now).unwrap();
        let found = facts(&db, &[], PeriodKey::Week, now);
        let [fact] = &found[&id].outcomes[..] else {
            panic!("{:?}", found[&id].outcomes)
        };
        assert_eq!(fact.text, "Pull request #84 merged");
        assert_eq!(fact.source, FactSource::External);
        assert_eq!(found[&id].change.as_ref(), Some(fact));

        // The number may be an issue's, so this claims no merge.
        commit(&db, "Fix the login (#85)", now - HOUR);
        refresh_sessions(&db, now).unwrap();
        let found = facts(&db, &[], PeriodKey::Week, now);
        let change = found[&id].change.as_ref().unwrap();
        assert_eq!(change.text, "Committed “Fix the login (#85)”");
        assert_eq!(change.source_label, "Git commit");
    }

    #[test]
    fn a_thing_in_both_the_list_and_memory_is_listed_once() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let id = create_project(&db, "Acme", None).unwrap().id;
        memory_store::add_user_item(
            &db,
            "Acme",
            MemoryKind::Blocker,
            "Homepage hero copy",
            now - 50,
        )
        .unwrap();
        import(
            &db,
            &id,
            "Plan",
            &[
                task("Homepage hero copy", "Doing"),
                task("Invoice layout", "Doing"),
            ],
            now - 60,
        )
        .unwrap();
        let open = facts(&db, &[], PeriodKey::Week, now)[&id].open.clone();
        assert_eq!(open.len(), 2);
        assert_eq!(
            (open[0].text.as_str(), open[0].kind),
            ("Homepage hero copy", "blocker")
        );
        assert_eq!(open[0].source, FactSource::TaskList);
        assert!(matches!(&open[0].also[..], [id] if id.starts_with("item:")));
        assert!(open[1].also.is_empty());
    }

    /// The next thing to do may be due sooner than what holds the project up.
    #[test]
    fn the_state_names_its_own_item_not_the_next_one() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let id = create_project(&db, "Acme", None).unwrap().id;
        memory_store::add_user_item(&db, "Acme", MemoryKind::Blocker, "No logo yet", now - 50)
            .unwrap();
        let due = (today(now) - chrono::Duration::days(3)).to_string();
        let rows = [TaskRow {
            due: Some(due),
            ..task("Send the invoice", "Doing")
        }];
        import(&db, &id, "Plan", &rows, now - 60).unwrap();
        let found = &facts(&db, &[], PeriodKey::Week, now)[&id];
        let state = found.state.as_ref().unwrap();
        assert_eq!(state.kind, WorkState::Blocked);
        assert_eq!(state.detail.as_deref(), Some("No logo yet"));
        assert_eq!(state.source_label.as_deref(), Some("Noted by you"));
        assert_eq!(found.open[0].text, "Send the invoice");
        assert!(found.open[0].overdue);
    }

    /// Statements that ran on this database, counted by SQLite itself.
    fn statements(db: &Database, run: impl FnOnce()) -> usize {
        use std::{
            os::raw::{c_int, c_uint, c_void},
            sync::atomic::{AtomicUsize, Ordering},
        };
        unsafe extern "C" fn count(
            _: c_uint,
            context: *mut c_void,
            _: *mut c_void,
            _: *mut c_void,
        ) -> c_int {
            (*(context as *const AtomicUsize)).fetch_add(1, Ordering::Relaxed);
            0
        }
        let counter = AtomicUsize::new(0);
        let trace = |mask: c_uint| unsafe {
            rusqlite::ffi::sqlite3_trace_v2(
                db.conn().handle(),
                mask,
                Some(count),
                &counter as *const AtomicUsize as *mut c_void,
            )
        };
        trace(rusqlite::ffi::SQLITE_TRACE_STMT as c_uint);
        run();
        trace(0);
        counter.load(Ordering::Relaxed)
    }

    #[test]
    fn more_projects_take_no_more_queries() {
        let db = Database::in_memory().unwrap();
        let now = now();
        let mut slices = Vec::new();
        let mut add = |name: &str| {
            let id = create_project(&db, name, None).unwrap().id;
            import(
                &db,
                &id,
                "Plan",
                &[task("Pricing draft", "Doing")],
                now - 90 * HOUR,
            )
            .unwrap();
            memory_store::add_user_item(&db, name, MemoryKind::Blocker, "No logo yet", now - 9)
                .unwrap();
            let work = (now - 9 * HOUR, 1_200);
            slices.push(worked(
                &db,
                Some(&id),
                "Figma",
                &format!("{name} pricing"),
                WorkType::Design,
                work,
            ));
            let file = (now - 8 * HOUR, 60);
            slices.push(worked(
                &db,
                Some(&id),
                "Preview",
                &format!("{name} pricing.pdf"),
                WorkType::Research,
                file,
            ));
            slices.clone()
        };
        add("Acme");
        let few = add("Atlas");
        let count = |slices: &[Slice]| {
            statements(&db, || {
                assert_eq!(
                    facts(&db, slices, PeriodKey::Week, now).len() * 2,
                    slices.len()
                );
            })
        };
        let before = count(&few);
        assert!(before > 0);
        let mut all = few;
        for name in [
            "Birch", "Cedar", "Dune", "Ember", "Fjord", "Grove", "Harbor", "Iris",
        ] {
            all = add(name);
        }
        assert_eq!(count(&all), before);
    }
}
