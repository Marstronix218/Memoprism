//! Imported task lists: private, dated snapshots of a tracker's export.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::review::{self, alike, full_words};
use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    work_threads::normalized_words,
};

/// Rows one import may hold.
pub(crate) const MAX_ROWS: usize = 500;
pub(crate) const MAX_TITLE_CHARS: usize = 300;
const MAX_LISTS: usize = 20;
const MAX_SOURCE_CHARS: usize = 80;
const MAX_ID_CHARS: usize = 80;
const MAX_STATUS_CHARS: usize = 60;
/// Two names this similar may be one renamed task.
const CLOSE_TITLES: f64 = 0.75;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TaskState {
    Open,
    InProgress,
    Waiting,
    Testing,
    Done,
    Cancelled,
    /// The list has a status Memoprism does not know; shown as written.
    Unknown,
}

impl TaskState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::InProgress => "in_progress",
            Self::Waiting => "waiting",
            Self::Testing => "testing",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }

    fn parse(value: &str) -> Self {
        [
            Self::Open,
            Self::InProgress,
            Self::Waiting,
            Self::Testing,
            Self::Done,
            Self::Cancelled,
        ]
        .into_iter()
        .find(|state| state.as_str() == value)
        .unwrap_or(Self::Unknown)
    }

    /// The list says it is not finished. An unknown status says neither.
    pub(crate) fn is_unfinished(self) -> bool {
        matches!(
            self,
            Self::Open | Self::InProgress | Self::Waiting | Self::Testing
        )
    }

    /// Nothing is left to do about it in the list.
    pub(crate) fn is_over(self) -> bool {
        matches!(self, Self::Done | Self::Cancelled)
    }
}

/// One row the interface read from a pasted list or table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct TaskRow {
    pub title: String,
    /// The tracker's own id ("ACM-12"), when the list has one.
    pub source_id: Option<String>,
    pub status: Option<String>,
    /// As written in the list; only an unambiguous date is kept.
    pub due: Option<String>,
    /// For an ambiguous row, the stored task the user says it is; empty
    /// text says it is a new one.
    pub same_as: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RowMatch {
    New,
    Updated,
    Unchanged,
    /// Could be more than one stored task: the user decides.
    Ambiguous,
    /// Repeats an earlier row of this same list.
    Duplicate,
    /// No title, or text that may not be stored (a password, an excluded site).
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskChoice {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskPreviewRow {
    pub title: String,
    pub source_id: Option<String>,
    pub status: Option<String>,
    pub state: TaskState,
    pub due_on: Option<String>,
    /// Why the due date or row was not taken, if it wasn't.
    pub note: Option<String>,
    #[serde(rename = "match")]
    pub matched: RowMatch,
    /// What an updated row was called before, if it was renamed.
    pub previous_title: Option<String>,
    /// What an updated row had before ("In progress").
    pub previous_status: Option<String>,
    pub candidates: Vec<TaskChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskImportPreview {
    pub rows: Vec<TaskPreviewRow>,
    /// Stored tasks of this list that the new version no longer has.
    pub missing: Vec<TaskChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectTask {
    pub id: String,
    pub title: String,
    pub source_id: Option<String>,
    pub status: Option<String>,
    pub state: TaskState,
    pub due_on: Option<String>,
    /// The newest import still had it.
    pub in_latest: bool,
    /// When an import first showed the present state, or, while it is not
    /// over, the present status text ("To do", then "Reopened").
    pub state_since: i64,
    /// What an earlier import showed before that; `None` if it never changed.
    #[serde(skip)]
    pub previous_state: Option<TaskState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskList {
    pub project_id: String,
    /// The name the user gave the list.
    pub source: String,
    /// The snapshot's age: when it was last imported.
    pub imported_at: i64,
    pub tasks: Vec<ProjectTask>,
}

/// What importing `rows` as `source` would do. Stores nothing.
pub(crate) fn preview(
    db: &Database,
    project_id: &str,
    source: &str,
    rows: &[TaskRow],
) -> AppResult<TaskImportPreview> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let plan = plan(&db.conn(), &rules, project_id, source, rows)?;
    Ok(TaskImportPreview {
        rows: plan.rows.into_iter().map(|row| row.preview).collect(),
        missing: plan
            .missing
            .iter()
            .filter(|task| allowed(&rules, &task.task))
            .map(choice)
            .collect(),
    })
}

/// Stores `rows` as the newest version of the list. Tasks it no longer has
/// stay, marked as not in it: that says nothing about whether they are done.
pub(crate) fn import(
    db: &Database,
    project_id: &str,
    source: &str,
    rows: &[TaskRow],
    now: i64,
) -> AppResult<TaskList> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let source = {
        let mut conn = db.conn();
        let tx = conn.transaction()?;
        let plan = plan(&tx, &rules, project_id, source, rows)?;
        if plan.rows.iter().all(|row| row.target == Target::Leave) {
            return Err(AppError::InvalidInput(
                "None of these tasks can be imported as they are.".into(),
            ));
        }
        // Later than the last version and than what the user last answered,
        // even within one second: this list is news to both.
        let answered = review::last_answer_in(&tx, project_id)?;
        let at = [plan.imported_at, answered]
            .into_iter()
            .flatten()
            .fold(now, |at, last| at.max(last + 1));
        let before = grouped(stored(&tx, Some(project_id), None)?);
        let mut unsettled = Vec::new();
        let mut keys = plan.keys;
        if plan.by_name {
            // None of the stored numbers names its task any more.
            tx.execute(
                "UPDATE project_tasks SET source_id=NULL WHERE project_id=?1 AND source=?2",
                [project_id, plan.source.as_str()],
            )?;
        }
        for row in &plan.rows {
            let task = &row.preview;
            match &row.target {
                Target::Leave => {
                    // It may be one of these, so none of them is missing.
                    for candidate in &task.candidates {
                        tx.execute(
                            "UPDATE project_tasks SET imported_at=?2 WHERE id=?1 AND imported_at=?3",
                            params![candidate.id, at, plan.imported_at],
                        )?;
                    }
                    unsettled.extend(may_disagree(row, &before, &plan.source, at));
                }
                Target::Create => {
                    let key = free_key(&mut keys, &task.title, task.source_id.as_deref());
                    tx.execute(
                        "INSERT INTO project_tasks(id,project_id,source,task_key,source_id,title,status,
                           state,due_on,state_since,imported_at)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10)",
                        params![
                            format!("task-{}", Uuid::new_v4().simple()),
                            project_id,
                            plan.source,
                            key,
                            task.source_id,
                            task.title,
                            task.status,
                            task.state.as_str(),
                            task.due_on,
                            at
                        ],
                    )?;
                }
                Target::Update { id, moved } => {
                    tx.execute(
                        "UPDATE project_tasks SET title=?2,
                           source_id=COALESCE(?3,source_id),status=?4,
                           previous_state=CASE WHEN ?8 THEN state ELSE previous_state END,
                           state_since=CASE WHEN ?8 THEN ?7 ELSE state_since END,
                           state=?5,due_on=?6,imported_at=?7 WHERE id=?1",
                        params![
                            id,
                            task.title,
                            task.source_id,
                            task.status,
                            task.state.as_str(),
                            task.due_on,
                            at,
                            moved
                        ],
                    )?;
                }
            }
        }
        review::withhold_in(&tx, project_id, &before, &unsettled)?;
        tx.commit()?;
        plan.source
    };
    lists(db, Some(project_id))?
        .into_iter()
        .find(|list| list.source == source)
        .ok_or_else(|| AppError::InvalidInput("The list could not be stored.".into()))
}

/// The lists of one project, or of all, newest import first.
pub(crate) fn lists(db: &Database, project_id: Option<&str>) -> AppResult<Vec<TaskList>> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let mut lists = grouped(stored(&db.conn(), project_id, None)?);
    lists.retain(|list| !rules.mentions_excluded_site(&list.source));
    for list in &mut lists {
        list.tasks.retain(|task| allowed(&rules, task));
    }
    Ok(lists)
}

/// What [`lists`] leaves out: tasks that name an excluded site, until they are
/// deleted. Only for whether they disagree with a confirmation, never shown.
pub(super) fn hidden(db: &Database, rules: &Exclusions) -> AppResult<Vec<TaskList>> {
    if rules.domains().is_empty() {
        return Ok(Vec::new());
    }
    let mut lists = grouped(stored(&db.conn(), None, None)?);
    for list in &mut lists {
        if !rules.mentions_excluded_site(&list.source) {
            list.tasks.retain(|task| !allowed(rules, task));
        }
    }
    lists.retain(|list| !list.tasks.is_empty());
    Ok(lists)
}

/// How many tasks of this name the newest lists of a project have that may
/// still be open, shown or not.
pub(super) fn of_name(conn: &Connection, project_id: &str, words: &[String]) -> AppResult<usize> {
    Ok(grouped(stored(conn, Some(project_id), None)?)
        .iter()
        .flat_map(|list| &list.tasks)
        .filter(|task| task.in_latest && !task.state.is_over())
        .filter(|task| full_words(&task.title) == words)
        .count())
}

/// Stored tasks as their lists, whatever is excluded.
fn grouped(rows: Vec<Stored>) -> Vec<TaskList> {
    let mut lists: Vec<TaskList> = Vec::new();
    let mut at = HashMap::new();
    let mut seen = Vec::with_capacity(rows.len());
    for row in rows {
        let index = *at
            .entry((row.project_id.clone(), row.source.clone()))
            .or_insert_with(|| {
                lists.push(TaskList {
                    project_id: row.project_id,
                    source: row.source,
                    imported_at: 0,
                    tasks: Vec::new(),
                });
                lists.len() - 1
            });
        lists[index].imported_at = lists[index].imported_at.max(row.imported_at);
        seen.push((index, row.imported_at, row.task));
    }
    for (index, imported_at, task) in seen {
        let list = &mut lists[index];
        list.tasks.push(ProjectTask {
            in_latest: imported_at == list.imported_at,
            ..task
        });
    }
    for list in &mut lists {
        list.tasks.sort_by_key(|task| !task.in_latest);
    }
    lists.sort_by_key(|list| std::cmp::Reverse(list.imported_at));
    lists
}

/// Removes a list. Questions about its tasks end with it; an outcome the
/// user confirmed is their own statement and stays, as doubtful as it was.
pub(crate) fn remove(db: &Database, project_id: &str, source: &str) -> AppResult<()> {
    remove_in(&mut db.conn(), project_id, source)?;
    db.progress().forget();
    Ok(())
}

fn remove_in(conn: &mut Connection, project_id: &str, source: &str) -> AppResult<()> {
    let tx = conn.transaction()?;
    let source = source.trim();
    let lists = grouped(stored(&tx, Some(project_id), None)?);
    let gone = lists
        .iter()
        .filter(|list| list.source == source)
        .flat_map(|list| list.tasks.iter().map(|task| (source, task.clone())))
        .collect::<Vec<_>>();
    review::withhold_in(&tx, project_id, &lists, &gone)?;
    tx.execute(
        "DELETE FROM project_tasks WHERE project_id=?1 AND source=?2",
        [project_id, source],
    )?;
    tx.commit()?;
    Ok(())
}

/// Deletes the tasks and lists that name an excluded site. As in the user's
/// own notes, an excluded app's name is an ordinary word here.
pub(crate) fn purge_in(conn: &Connection, exclusions: &Exclusions) -> AppResult<()> {
    if exclusions.domains().is_empty() {
        return Ok(());
    }
    let mut projects: HashMap<String, Vec<TaskList>> = HashMap::new();
    for list in grouped(stored(conn, None, None)?) {
        let project = projects.entry(list.project_id.clone()).or_default();
        project.push(list);
    }
    for (project, lists) in &projects {
        let gone = lists
            .iter()
            .flat_map(|list| {
                let all = exclusions.mentions_excluded_site(&list.source);
                list.tasks
                    .iter()
                    .filter(move |task| all || !allowed(exclusions, task))
                    .map(|task| (list.source.as_str(), task.clone()))
            })
            .collect::<Vec<_>>();
        review::withhold_in(conn, project, lists, &gone)?;
        for (_, task) in &gone {
            conn.execute("DELETE FROM project_tasks WHERE id=?1", [&task.id])?;
        }
    }
    Ok(())
}

/// A row nobody placed yet may be any of its candidates, and a repeated one is
/// about the task of the first. Where it says one is not finished, in other
/// words than the stored ones, that counts against what the user confirmed
/// about it.
fn may_disagree<'a>(
    planned: &Planned,
    lists: &[TaskList],
    source: &'a str,
    at: i64,
) -> Vec<(&'a str, ProjectTask)> {
    let Planned { preview: row, .. } = planned;
    let silent = row.status.is_none() && row.state == TaskState::Open;
    if silent || row.state.is_over() {
        return Vec::new();
    }
    lists
        .iter()
        .filter(|list| list.source == source)
        .flat_map(|list| &list.tasks)
        .filter(|task| planned.may_be.contains(&task.id))
        .filter(|task| moves(task, row.state, row.status.as_deref()))
        .map(|task| {
            let task = ProjectTask {
                state: row.state,
                state_since: at,
                ..task.clone()
            };
            (source, task)
        })
        .collect()
}

/// Whether this status is a change. Any other word is, while the task is not
/// over: "To do" and "Reopened" are both open. "Done" and "Closed" are one.
fn moves(task: &ProjectTask, state: TaskState, status: Option<&str>) -> bool {
    let plain = |status: Option<&str>| {
        let status = status.unwrap_or_default();
        let words = normal(status).to_lowercase();
        words.split_whitespace().collect::<String>()
    };
    task.state != state || (!state.is_over() && plain(task.status.as_deref()) != plain(status))
}

/// Moves a project's lists to the one it is merged into. Two lists of one name
/// stay two: as one, the older would look as if its tasks had gone missing.
pub(crate) fn merge_in(conn: &Connection, from: &str, name: &str, into: &str) -> AppResult<()> {
    let sources = |project: &str| -> AppResult<Vec<String>> {
        let mut statement =
            conn.prepare("SELECT DISTINCT source FROM project_tasks WHERE project_id=?1")?;
        let rows = statement.query_map([project], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    };
    let mut lists = grouped(stored(conn, Some(from), None)?);
    lists.extend(grouped(stored(conn, Some(into), None)?));
    review::keep_apart(conn, &lists, (from, into))?;
    let own = sources(from)?;
    let mut taken = sources(into)?
        .iter()
        .map(|source| source.to_lowercase())
        .collect::<HashSet<_>>();
    for source in own {
        let mut label = source.clone();
        let mut count = 1;
        while !taken.insert(label.to_lowercase()) {
            let suffix = match count {
                1 => format!(" · {name}"),
                _ => format!(" · {name} {count}"),
            };
            let suffix = suffix
                .chars()
                .take(MAX_SOURCE_CHARS / 2)
                .collect::<String>();
            let room = MAX_SOURCE_CHARS - suffix.chars().count();
            label = source.chars().take(room).chain(suffix.chars()).collect();
            count += 1;
            if count > MAX_LISTS + 2 {
                label = format!("Task list {}", Uuid::new_v4().simple());
            }
        }
        conn.execute(
            "UPDATE project_tasks SET project_id=?3,source=?4 WHERE project_id=?1 AND source=?2",
            params![from, source, into, label],
        )?;
    }
    Ok(())
}

// ------------------------------------------------------------ matching

/// A stored task, with what only the import needs.
struct Stored {
    project_id: String,
    source: String,
    key: String,
    imported_at: i64,
    task: ProjectTask,
}

fn stored(
    conn: &Connection,
    project_id: Option<&str>,
    source: Option<&str>,
) -> AppResult<Vec<Stored>> {
    let mut statement = conn.prepare(
        "SELECT project_id,source,task_key,imported_at,id,title,source_id,status,state,due_on,
                state_since,previous_state FROM project_tasks
         WHERE (?1 IS NULL OR project_id=?1) AND (?2 IS NULL OR source=?2) ORDER BY rowid",
    )?;
    let rows = statement.query_map(params![project_id, source], |row| {
        Ok(Stored {
            project_id: row.get(0)?,
            source: row.get(1)?,
            key: row.get(2)?,
            imported_at: row.get(3)?,
            task: ProjectTask {
                id: row.get(4)?,
                title: row.get(5)?,
                source_id: row.get(6)?,
                status: row.get(7)?,
                state: TaskState::parse(&row.get::<_, String>(8)?),
                due_on: row.get(9)?,
                in_latest: true,
                state_since: row.get(10)?,
                previous_state: row
                    .get::<_, Option<String>>(11)?
                    .map(|state| TaskState::parse(&state)),
            },
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn allowed(rules: &Exclusions, task: &ProjectTask) -> bool {
    [
        Some(&task.title),
        task.source_id.as_ref(),
        task.status.as_ref(),
    ]
    .into_iter()
    .flatten()
    .all(|text| !rules.mentions_excluded_site(text))
}

fn choice(task: &Stored) -> TaskChoice {
    TaskChoice {
        id: task.task.id.clone(),
        title: task.task.title.clone(),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Target {
    Create,
    Update {
        id: String,
        /// The row says something else about it than the last one did.
        moved: bool,
    },
    /// Ambiguous, repeated or not storable: nothing is written.
    Leave,
}

struct Planned {
    preview: TaskPreviewRow,
    target: Target,
    /// Stored tasks a row that is left out may be about.
    may_be: Vec<String>,
}

struct Plan {
    /// The list's name, as stored when it exists.
    source: String,
    /// When its last version was imported.
    imported_at: Option<i64>,
    /// The ids turned out to be positions, so names decided.
    by_name: bool,
    rows: Vec<Planned>,
    missing: Vec<Stored>,
    keys: HashSet<String>,
}

fn plan(
    conn: &Connection,
    rules: &Exclusions,
    project_id: &str,
    source: &str,
    rows: &[TaskRow],
) -> AppResult<Plan> {
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM projects WHERE id=?1",
            [project_id],
            |row| row.get(0),
        )
        .optional()?;
    if status.as_deref() != Some("active") {
        return Err(AppError::InvalidInput(
            "Tasks can only be imported into an active project.".into(),
        ));
    }
    let source = one_line(source);
    if source.is_empty() {
        return Err(AppError::InvalidInput("Give the list a name.".into()));
    }
    if source.chars().count() > MAX_SOURCE_CHARS {
        return Err(AppError::InvalidInput(format!(
            "Keep the list's name under {MAX_SOURCE_CHARS} characters."
        )));
    }
    if not_storable(rules, &source).is_some() {
        return Err(AppError::InvalidInput(
            "The list's name holds a password or names an excluded site.".into(),
        ));
    }
    if rows.is_empty() {
        return Err(AppError::InvalidInput("That list has no tasks.".into()));
    }
    if rows.len() > MAX_ROWS {
        return Err(AppError::InvalidInput(format!(
            "A list can have up to {MAX_ROWS} tasks. Import a smaller part."
        )));
    }
    let names = {
        let mut statement =
            conn.prepare("SELECT DISTINCT source FROM project_tasks WHERE project_id=?1")?;
        let rows = statement.query_map([project_id], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let known = names
        .iter()
        .find(|name| name.to_lowercase() == source.to_lowercase());
    if known.is_none() && names.len() >= MAX_LISTS {
        return Err(AppError::InvalidInput(format!(
            "This project already has {MAX_LISTS} lists. Remove one first."
        )));
    }
    let source = known.cloned().unwrap_or(source);
    let old = stored(conn, Some(project_id), Some(&source))?;
    let imported_at = old.iter().map(|task| task.imported_at).max();

    let by_name = ids_are_positions(&old, rows, rules);
    let source_id = |row: &TaskRow| source_id(rules, row).filter(|_| !by_name);
    let ids = rows
        .iter()
        .filter_map(source_id)
        .map(|id| id.to_lowercase())
        .collect::<HashSet<_>>();
    let pairs = rows
        .iter()
        .filter_map(|row| Some((source_id(row)?.to_lowercase(), normal(&row.title))))
        .collect::<HashSet<_>>();
    let titles = rows
        .iter()
        .map(|row| normal(&row.title))
        .collect::<HashSet<_>>();
    let mut taken: HashSet<String> = HashSet::new();
    // Id and name of each row so far, and the stored tasks it may be.
    let mut seen: Vec<(Option<String>, String, Vec<String>)> = Vec::new();
    let mut unclear: HashSet<String> = HashSet::new();
    let mut planned = Vec::with_capacity(rows.len());
    for row in rows {
        let title = one_line(&row.title);
        let id = source_id(row);
        let said = row
            .status
            .as_deref()
            .map(one_line)
            .filter(|status| !status.is_empty());
        let status = said
            .as_deref()
            .filter(|status| not_storable(rules, status).is_none())
            .map(|status| status.chars().take(MAX_STATUS_CHARS).collect::<String>());
        let (due_on, note) = match row
            .due
            .as_deref()
            .map(one_line)
            .filter(|due| !due.is_empty())
        {
            Some(due) => match due_date(&due) {
                Ok(date) => (Some(date.format("%Y-%m-%d").to_string()), None),
                Err(reason) => (None, Some(reason)),
            },
            None => (None, None),
        };
        let mut preview = TaskPreviewRow {
            state: match (&said, &status) {
                // There is one, but it may not be stored: nothing to claim.
                (Some(_), None) => TaskState::Unknown,
                _ => task_state(status.as_deref()),
            },
            title,
            source_id: id,
            status,
            due_on,
            note,
            matched: RowMatch::New,
            previous_title: None,
            previous_status: None,
            candidates: Vec::new(),
        };
        let refused = if preview.title.is_empty() {
            Some("No task name.".to_string())
        } else if preview.title.chars().count() > MAX_TITLE_CHARS {
            Some(format!(
                "The name is longer than {MAX_TITLE_CHARS} characters."
            ))
        } else {
            not_storable(rules, &preview.title).map(str::to_string)
        };
        if let Some(reason) = refused {
            preview.title = preview.title.chars().take(MAX_TITLE_CHARS).collect();
            preview.matched = RowMatch::Skipped;
            preview.note = Some(reason);
            planned.push(Planned {
                preview,
                target: Target::Leave,
                may_be: Vec::new(),
            });
            continue;
        }
        let name = normal(&preview.title);
        let own_id = preview.source_id.as_ref().map(|id| id.to_lowercase());
        let repeated = seen.iter().find(|(id, title, _)| match (id, &own_id) {
            (Some(left), Some(right)) => left == right,
            // Told apart by nothing but a row number: the user says which is which.
            _ => *title == name && !by_name,
        });
        if let Some((.., first)) = repeated.filter(|_| row.same_as.is_none()) {
            preview.matched = RowMatch::Duplicate;
            planned.push(Planned {
                preview,
                target: Target::Leave,
                may_be: first.clone(),
            });
            continue;
        }
        let free = || old.iter().filter(|task| !taken.contains(&task.task.id));
        let found = match row.same_as.as_deref().map(str::trim) {
            Some("") => Found::New,
            Some(chosen) => match free().find(|task| task.task.id == chosen) {
                Some(task) => Found::Same(task),
                None => Found::Unclear(Vec::new()),
            },
            None => find(
                &free().collect::<Vec<_>>(),
                own_id.as_deref(),
                &name,
                &ids,
                &pairs,
                &titles,
            ),
        };
        let target = match found {
            Found::New => Target::Create,
            Found::Same(task) => {
                let old = &task.task;
                if said.is_none() {
                    // A row without a status says nothing new about it.
                    preview.status = old.status.clone();
                    preview.state = old.state;
                }
                let moved = moves(old, preview.state, preview.status.as_deref());
                let same = !moved
                    && old.title == preview.title
                    && old.status == preview.status
                    && old.due_on == preview.due_on
                    && (preview.source_id.is_none() || old.source_id == preview.source_id);
                preview.matched = if same {
                    RowMatch::Unchanged
                } else {
                    preview.previous_title =
                        (old.title != preview.title).then(|| old.title.clone());
                    preview.previous_status = old.status.clone();
                    RowMatch::Updated
                };
                taken.insert(old.id.clone());
                Target::Update {
                    id: old.id.clone(),
                    moved,
                }
            }
            Found::Unclear(candidates) => {
                preview.matched = RowMatch::Ambiguous;
                preview.note = Some(if candidates.is_empty() {
                    "The task you chose is not in this list any more. This row is left out.".into()
                } else {
                    "Say which task this is. Until then this row is left out.".into()
                });
                unclear.extend(candidates.iter().map(|task| task.task.id.clone()));
                preview.candidates = candidates.into_iter().map(choice).collect();
                Target::Leave
            }
        };
        let may_be = match &target {
            Target::Update { id, .. } => vec![id.clone()],
            _ => preview.candidates.iter().map(|it| it.id.clone()).collect(),
        };
        seen.push((own_id, name, may_be.clone()));
        planned.push(Planned {
            preview,
            target,
            may_be,
        });
    }
    Ok(Plan {
        source,
        imported_at,
        by_name,
        rows: planned,
        keys: old.iter().map(|task| task.key.clone()).collect(),
        missing: old
            .into_iter()
            .filter(|task| !taken.contains(&task.task.id) && !unclear.contains(&task.task.id))
            .collect(),
    })
}

/// An id that may only count rows: "3", "3.", "3)".
fn row_number(id: &str) -> Option<u64> {
    id.trim_end_matches(['.', ')']).parse().ok()
}

/// Whether the ids are row numbers: they count up from 1, rows left out aside,
/// and a stored task is in the import under another task's number. After
/// sorting a sheet or adding a row on top, "1" is a different task, and an
/// answer about the old one must not follow the number. Names tell the tasks
/// apart then. Issue numbers seldom start at 1; those are asked about.
fn ids_are_positions(old: &[Stored], rows: &[TaskRow], rules: &Exclusions) -> bool {
    let numbers = rows
        .iter()
        .filter_map(|row| source_id(rules, row))
        .map(|id| row_number(&id))
        .collect::<Vec<_>>();
    let first = numbers.contains(&Some(1))
        || old
            .iter()
            .any(|task| id_of(task).is_some_and(|id| row_number(&id) == Some(1)));
    let counts = numbers.windows(2).all(|pair| pair[0] < pair[1]);
    if !first || !counts || numbers.contains(&None) {
        return false;
    }
    let rows = rows
        .iter()
        .filter_map(|row| Some((source_id(rules, row)?.to_lowercase(), normal(&row.title))))
        .collect::<Vec<_>>();
    let stored = old
        .iter()
        .filter_map(|task| Some((id_of(task)?, normal(&task.task.title))))
        .collect::<Vec<_>>();
    stored.iter().any(|(id, title)| {
        !rows.contains(&(id.clone(), title.clone()))
            && rows.iter().any(|(new, name)| {
                name == title
                    && (stored
                        .iter()
                        .any(|(other, name)| other == new && name != title)
                        || rows
                            .iter()
                            .any(|(other, name)| other == id && name != title))
            })
    })
}

fn id_of(task: &Stored) -> Option<String> {
    task.task.source_id.as_ref().map(|id| id.to_lowercase())
}

enum Found<'a> {
    New,
    Same(&'a Stored),
    Unclear(Vec<&'a Stored>),
}

/// The stored task a row is: by the tracker's id, then by its name. `ids`,
/// `titles` and `pairs` of both are those of the whole import, so a task
/// another row names is never offered for this one.
fn find<'a>(
    old: &[&'a Stored],
    id: Option<&str>,
    name: &str,
    ids: &HashSet<String>,
    pairs: &HashSet<(String, String)>,
    titles: &HashSet<String>,
) -> Found<'a> {
    let named = old
        .iter()
        .copied()
        .filter(|task| normal(&task.task.title) == name)
        .collect::<Vec<_>>();
    // A bare number says less than the name: the row with that very number and
    // name aside, a task of this name may be the one meant.
    let bare = id.is_some_and(|id| row_number(id).is_some());
    let others = |task: &Stored| {
        id_of(task).is_some_and(|own| {
            if bare {
                pairs.contains(&(own, name.to_string()))
            } else {
                ids.contains(&own)
            }
        })
    };
    if let Some(id) = id {
        let numbered = || old.iter().filter(|task| id_of(task).as_deref() == Some(id));
        // The user may have kept two tasks of one number apart.
        if let Some(task) = numbered()
            .find(|task| normal(&task.task.title) == name)
            .or_else(|| numbered().next())
        {
            // The id says one task and the name says another.
            let other = named
                .iter()
                .find(|other| other.task.id != task.task.id && id_of(other).is_none());
            return match other {
                Some(other) if normal(&task.task.title) != name => {
                    Found::Unclear(vec![task, other])
                }
                // It may count rows, so under another name it is asked about.
                _ if bare && full_words(name) != full_words(&task.task.title) => {
                    let also = named.iter().copied().filter(|other| !others(other));
                    Found::Unclear([*task].into_iter().chain(also).collect())
                }
                _ => Found::Same(task),
            };
        }
    }
    // A task whose own id is in this import is that other row.
    let named = named
        .into_iter()
        .filter(|task| id.is_none() || !others(task))
        .collect::<Vec<_>>();
    match named[..] {
        [task] if id.is_none() || id_of(task).is_none() => return Found::Same(task),
        [] => {}
        _ => return Found::Unclear(named),
    }
    let words = full_words(name);
    let close = old
        .iter()
        .copied()
        .filter(|task| id.is_none() || id_of(task).is_none())
        .filter(|task| !titles.contains(&normal(&task.task.title)))
        .filter(|task| alike(&words, &full_words(&task.task.title)) >= CLOSE_TITLES)
        .collect::<Vec<_>>();
    if close.len() > 1 {
        Found::Unclear(close)
    } else {
        Found::New
    }
}

/// A key no other task of the list has: a second task may share a name.
fn free_key(keys: &mut HashSet<String>, title: &str, id: Option<&str>) -> String {
    let base = match id {
        Some(id) => format!("id:{}", id.to_lowercase()),
        None => format!("name:{}", normal(title)),
    };
    let mut key = base.clone();
    let mut count = 1;
    while !keys.insert(key.clone()) {
        count += 1;
        key = format!("{base}#{count}");
    }
    key
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normal(title: &str) -> String {
    let words = normalized_words(title);
    if words.is_empty() {
        one_line(title)
    } else {
        words
    }
}

fn source_id(rules: &Exclusions, row: &TaskRow) -> Option<String> {
    row.source_id
        .as_deref()
        .map(one_line)
        .filter(|id| !id.is_empty() && id.chars().count() <= MAX_ID_CHARS)
        .filter(|id| not_storable(rules, id).is_none())
}

/// Why `text` may not be stored, if it may not.
fn not_storable(rules: &Exclusions, text: &str) -> Option<&'static str> {
    let lower = text.to_lowercase();
    if rules.mentions_excluded_site(text) {
        Some("It names a site you excluded.")
    } else if crate::project_resources::secret_in(text).is_some()
        || [
            "password:",
            "password=",
            "token:",
            "token=",
            "secret:",
            "secret=",
            "bearer ",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        Some("It looks like it holds a password or key.")
    } else {
        None
    }
}

/// Status words of common trackers, longest match first.
const STATES: &[(TaskState, &[&str])] = &[
    (
        TaskState::Open,
        &[
            "to do",
            "todo",
            "open",
            "backlog",
            "not started",
            "not done",
            "not complete",
            "not completed",
            "incomplete",
            "unstarted",
            "new",
            "planned",
            "next",
            "next up",
            "up next",
            "queued",
            "triage",
            "ready",
            "ready for development",
            "ready for dev",
            "selected for development",
            "reopened",
            "re opened",
            "later",
            "to be done",
        ],
    ),
    (
        TaskState::InProgress,
        &[
            "in progress",
            "inprogress",
            "doing",
            "started",
            "active",
            "working",
            "working on it",
            "wip",
            "ongoing",
            "in development",
            "in dev",
            "underway",
            "work in progress",
        ],
    ),
    (
        TaskState::Waiting,
        &[
            "waiting",
            "waiting on",
            "waiting for",
            "waiting for approval",
            "awaiting",
            "awaiting approval",
            "pending",
            "pending approval",
            "needs approval",
            "blocked",
            "on hold",
            "hold",
            "paused",
            "stuck",
        ],
    ),
    (
        TaskState::Testing,
        &[
            "testing",
            "in testing",
            "test",
            "in test",
            "ready for testing",
            "ready for qa",
            "qa",
            "in qa",
            "review",
            "in review",
            "ready for review",
            "needs review",
            "code review",
            "under review",
            "verifying",
            "staging",
        ],
    ),
    (
        TaskState::Done,
        &[
            "done",
            "complete",
            "completed",
            "closed",
            "finished",
            "resolved",
            "shipped",
            "merged",
            "released",
            "deployed",
            "x",
        ],
    ),
    (
        TaskState::Cancelled,
        &[
            "cancelled",
            "canceled",
            "won t do",
            "wont do",
            "won t fix",
            "wontfix",
            "not planned",
            "duplicate",
            "dropped",
            "abandoned",
            "declined",
        ],
    ),
];

/// The state a list's own status word stands for. A row without one is a
/// task still to do; a status that fits none, or several, stays unknown.
fn task_state(status: Option<&str>) -> TaskState {
    let Some(status) = status else {
        return TaskState::Open;
    };
    match status.trim() {
        "[ ]" | "[]" | "☐" => return TaskState::Open,
        "[x]" | "[X]" | "✓" | "✔" | "✔️" | "✅" | "☑" | "☑️" => {
            return TaskState::Done
        }
        _ => {}
    }
    let mut left = format!(" {} ", normalized_words(status));
    let mut phrases = STATES
        .iter()
        .flat_map(|(state, phrases)| phrases.iter().map(move |phrase| (phrase, *state)))
        .collect::<Vec<_>>();
    phrases.sort_by_key(|(phrase, _)| std::cmp::Reverse(phrase.len()));
    let mut found: Option<TaskState> = None;
    for (phrase, state) in phrases {
        let phrase = format!(" {phrase} ");
        if left.contains(&phrase) {
            if found.is_some_and(|other| other != state) {
                return TaskState::Unknown;
            }
            found = Some(state);
            left = left.replace(&phrase, " | ");
        }
    }
    let negated = left.split_whitespace().any(|word| {
        matches!(
            word,
            "not" | "no" | "never" | "almost" | "nearly" | "partly"
        )
    });
    found.filter(|_| !negated).unwrap_or(TaskState::Unknown)
}

/// `text` as a date, or why it is not taken: only one that can be read in
/// one way, with its year.
fn due_date(text: &str) -> Result<NaiveDate, String> {
    let unreadable = || {
        format!(
            "“{}” is not a full date Memoprism can be sure of, so no due date is kept.",
            text.chars().take(40).collect::<String>()
        )
    };
    let date = |year: u32, month: u32, day: u32| {
        (2000..2100)
            .contains(&year)
            .then(|| NaiveDate::from_ymd_opt(year as i32, month, day))
            .flatten()
    };
    let lower = text.to_lowercase();
    // "2026-12-30T17:00:00Z", "2026-12-30 17:00": the day is all that counts.
    if let Some(day) = lower.get(..10).filter(|_| {
        lower[10.min(lower.len())..]
            .chars()
            .next()
            .is_none_or(|next| next == 't' || next == ' ')
            && lower.get(10..).is_none_or(|rest| {
                rest.is_empty() || rest[1..].starts_with(|c: char| c.is_ascii_digit())
            })
    }) {
        if let Ok(day) = NaiveDate::parse_from_str(day, "%Y-%m-%d") {
            return date(
                chrono::Datelike::year(&day).max(0) as u32,
                chrono::Datelike::month(&day),
                chrono::Datelike::day(&day),
            )
            .ok_or_else(unreadable);
        }
    }
    let numbers = |separator: char| {
        let parts = lower.split(separator).collect::<Vec<_>>();
        let numbers = parts
            .iter()
            .filter_map(|part| part.trim().parse::<u32>().ok())
            .collect::<Vec<_>>();
        (parts.len() == 3 && numbers.len() == 3).then(|| (numbers[0], numbers[1], numbers[2]))
    };
    if let Some((first, second, third)) = numbers('/').or_else(|| numbers('.')) {
        if first >= 1000 {
            return date(first, second, third).ok_or_else(unreadable);
        }
        return match (date(third, first, second), date(third, second, first)) {
            (Some(left), Some(right)) if left != right => Err(format!(
                "“{text}” could be {} or {}, so no due date is kept.",
                left.format("%B %-d"),
                right.format("%B %-d")
            )),
            (Some(day), _) | (None, Some(day)) => Ok(day),
            (None, None) => Err(unreadable()),
        };
    }
    let mut words = lower
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(|word| word.trim_end_matches('.'))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    if words.len() == 4 && WEEKDAYS.iter().any(|day| words[0].starts_with(day)) {
        words.remove(0);
    }
    let &[first, second, year] = &words[..] else {
        return Err(unreadable());
    };
    let month = |word: &str| {
        const MONTHS: [&str; 12] = [
            "january",
            "february",
            "march",
            "april",
            "may",
            "june",
            "july",
            "august",
            "september",
            "october",
            "november",
            "december",
        ];
        MONTHS
            .iter()
            .position(|month| {
                word == *month || word == &month[..3] || word == "sept" && *month == "september"
            })
            .map(|index| index as u32 + 1)
    };
    let day = |word: &str| {
        word.trim_end_matches(|c: char| c.is_ascii_alphabetic())
            .parse::<u32>()
            .ok()
    };
    match (month(first), month(second), year.parse::<u32>()) {
        (Some(month), None, Ok(year)) => day(second).and_then(|day| date(year, month, day)),
        (None, Some(month), Ok(year)) => day(first).and_then(|day| date(year, month, day)),
        _ => None,
    }
    .ok_or_else(unreadable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_registry::{create_project, delete_project};

    fn row(title: &str, id: &str, status: &str, due: &str) -> TaskRow {
        let some = |text: &str| (!text.is_empty()).then(|| text.to_string());
        TaskRow {
            title: title.into(),
            source_id: some(id),
            status: some(status),
            due: some(due),
            same_as: None,
        }
    }

    fn acme() -> (Database, String) {
        let db = Database::in_memory().unwrap();
        let id = create_project(&db, "Acme", None).unwrap().id;
        (db, id)
    }

    fn matches(preview: &TaskImportPreview) -> Vec<RowMatch> {
        preview.rows.iter().map(|row| row.matched).collect()
    }

    #[test]
    fn status_words_are_only_read_when_they_are_clear() {
        for (status, state) in [
            ("To Do", TaskState::Open),
            ("not started", TaskState::Open),
            ("Not done", TaskState::Open),
            ("In Progress", TaskState::InProgress),
            ("Waiting for client", TaskState::Waiting),
            ("Blocked", TaskState::Waiting),
            ("In Review", TaskState::Testing),
            ("QA", TaskState::Testing),
            ("✅ Done", TaskState::Done),
            ("[x]", TaskState::Done),
            ("Won't do", TaskState::Cancelled),
            ("Almost done", TaskState::Unknown),
            ("Done, waiting for approval", TaskState::Unknown),
            ("Icebox 7", TaskState::Unknown),
        ] {
            assert_eq!(task_state(Some(status)), state, "{status}");
        }
        assert_eq!(task_state(None), TaskState::Open);
        let (db, id) = acme();
        let list = import(&db, &id, "Plan", &[row("Homepage", "", "Icebox 7", "")], 10).unwrap();
        assert_eq!(list.tasks[0].status.as_deref(), Some("Icebox 7"));
        assert!(!list.tasks[0].state.is_unfinished());
    }

    #[test]
    fn only_a_date_with_one_reading_is_kept() {
        for (due, kept) in [
            ("2026-12-24", Some("2026-12-24")),
            ("Dec 24, 2026", Some("2026-12-24")),
            ("24 December 2026", Some("2026-12-24")),
            ("12/24/2026", Some("2026-12-24")),
            ("03/04/2026", None),
            ("Friday", None),
            ("Dec 24", None),
            ("2026-02-30", None),
        ] {
            let found = due_date(due).ok().map(|date| date.to_string());
            assert_eq!(found.as_deref(), kept, "{due}");
        }
        let (db, id) = acme();
        let preview = preview(&db, &id, "Plan", &[row("Homepage", "", "", "03/04/2026")]).unwrap();
        assert_eq!(preview.rows[0].due_on, None);
        assert!(preview.rows[0].note.is_some());
    }

    #[test]
    fn importing_again_updates_and_never_repeats() {
        let (db, id) = acme();
        let first = [
            row("Pricing draft", "ACM-1", "In progress", "2026-12-24"),
            row("Homepage copy", "", "To do", ""),
            row("Old contract", "ACM-3", "To do", ""),
        ];
        assert_eq!(
            matches(&preview(&db, &id, "Client plan", &first).unwrap()),
            [RowMatch::New; 3]
        );
        assert!(
            lists(&db, None).unwrap().is_empty(),
            "a preview stores nothing"
        );
        let one = import(&db, &id, " Client  plan ", &first, 100).unwrap();
        let same = import(&db, &id, "client plan", &first, 200).unwrap();
        assert_eq!(same.source, "Client plan");
        assert_eq!(same.imported_at, 200);
        assert_eq!(same.tasks, one.tasks);

        // Renamed under its id, finished, and one row gone.
        let second = [
            row("Pricing draft v2", "acm-1", "Done", "2026-12-24"),
            row("Homepage  Copy", "", "To do", ""),
        ];
        let plan = preview(&db, &id, "Client plan", &second).unwrap();
        assert_eq!(matches(&plan)[0], RowMatch::Updated);
        assert_eq!(plan.rows[0].previous_status.as_deref(), Some("In progress"));
        assert_eq!(plan.missing.len(), 1);
        assert_eq!(plan.missing[0].title, "Old contract");
        let list = import(&db, &id, "Client plan", &second, 300).unwrap();
        assert_eq!(list.tasks.len(), 3);
        let find = |list: &TaskList, title: &str| {
            let task = list.tasks.iter().find(|task| task.title == title);
            task.unwrap().clone()
        };
        let pricing = find(&list, "Pricing draft v2");
        assert_eq!(pricing.id, one.tasks[0].id);
        assert_eq!(pricing.state_since, 300);
        assert_eq!(pricing.previous_state, Some(TaskState::InProgress));
        assert_eq!(find(&list, "Homepage Copy").state_since, 100);
        let gone = find(&list, "Old contract");
        assert!(!gone.in_latest);
        assert_eq!(gone.state, TaskState::Open, "missing is not done");
        // Back in the next version, as the same task.
        let back = import(&db, &id, "Client plan", &first, 300).unwrap();
        assert_eq!(find(&back, "Old contract").id, gone.id);
        assert_eq!(find(&back, "Old contract").state_since, 100);
        assert!(back.tasks.iter().all(|task| task.in_latest));
        assert!(back.imported_at > 300);
        assert_eq!(back.tasks.len(), 3);
    }

    /// When a status was first seen decides what an answer was about.
    #[test]
    fn a_state_is_dated_by_its_words_until_the_task_is_over() {
        use TaskState::*;
        for (before, after, moved, state) in [
            ("To do", "Reopened", true, Open),
            ("Waiting", "Blocked", true, Waiting),
            ("Icebox 7", "Icebox 8", true, Unknown),
            ("Done", "Reopened", true, Open),
            ("To do", " to  DO ", false, Open),
            ("To do", "todo", false, Open),
            ("Done", "Closed", false, Done),
            ("Cancelled", "Won't do", false, Cancelled),
            // No status is no news; one that may not be stored is unknown.
            ("Done", "", false, Done),
            ("Blocked", "", false, Waiting),
            ("To do", "Ask for password=hunter2-hunter2", true, Unknown),
        ] {
            let (db, id) = acme();
            let status = |status: &str| [row("Homepage", "A-1", status, "")];
            import(&db, &id, "Plan", &status(before), 100).unwrap();
            let shown = preview(&db, &id, "Plan", &status(after)).unwrap();
            assert_eq!(shown.rows[0].state, state, "{before} → {after}");
            let list = import(&db, &id, "Plan", &status(after), 200).unwrap();
            let task = &list.tasks[0];
            assert_eq!(task.state, state, "{before} → {after}");
            assert_eq!(task.state_since, if moved { 200 } else { 100 }, "{after}");
            let previous = moved.then(|| task_state(Some(before)));
            assert_eq!(task.previous_state, previous, "{before} → {after}");
            assert!(!format!("{list:?}{shown:?}").contains("hunter2"));
            if after.is_empty() {
                assert_eq!(task.status.as_deref(), Some(before));
                assert_eq!(shown.rows[0].matched, RowMatch::Unchanged);
            }
        }
    }

    #[test]
    fn a_row_that_could_be_two_tasks_waits_for_the_user() {
        let (db, id) = acme();
        let list = import(
            &db,
            &id,
            "Plan",
            &[
                row("Homepage copy", "A-1", "To do", ""),
                row("Homepage copy", "A-2", "Doing", ""),
            ],
            100,
        )
        .unwrap();
        assert_eq!(list.tasks.len(), 2, "two ids are two tasks");
        let mut rows = [
            row("Homepage copy", "", "Done", ""),
            row("Something else", "", "", ""),
        ];
        let plan = preview(&db, &id, "Plan", &rows).unwrap();
        assert_eq!(matches(&plan), [RowMatch::Ambiguous, RowMatch::New]);
        assert_eq!(plan.rows[0].candidates.len(), 2);
        assert!(plan.missing.is_empty(), "either may be the missing one");
        let left = import(&db, &id, "Plan", &rows, 200).unwrap();
        assert_eq!(left.tasks.len(), 3);
        assert!(left.tasks.iter().all(|task| task.state != TaskState::Done));
        rows[0].same_as = Some(list.tasks[1].id.clone());
        let chosen = import(&db, &id, "Plan", &rows, 300).unwrap();
        let done = chosen
            .tasks
            .iter()
            .filter(|task| task.state == TaskState::Done)
            .collect::<Vec<_>>();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].id, list.tasks[1].id);
        rows[0].same_as = Some(String::new());
        let new = import(&db, &id, "Plan", &rows, 400).unwrap();
        assert_eq!(new.tasks.len(), 4);
        rows[0].same_as = Some("task-of-another-list".into());
        assert_eq!(
            matches(&preview(&db, &id, "Plan", &rows).unwrap())[0],
            RowMatch::Ambiguous
        );
    }

    #[test]
    fn repeated_unnamed_and_secret_rows_are_left_out() {
        let (db, id) = acme();
        let mut settings = db.settings().unwrap();
        settings.excluded_domains = vec!["moneyhouse.com".into()];
        db.save_settings(&settings).unwrap();
        let rows = [
            row("Homepage", "", "", ""),
            row("homepage", "", "Done", ""),
            row("  ", "", "", ""),
            row("Rotate key password=hunter2-hunter2", "", "", ""),
            row("Moneyhouse login", "", "", ""),
            row(&"x".repeat(MAX_TITLE_CHARS + 1), "", "", ""),
        ];
        let plan = preview(&db, &id, "Plan", &rows).unwrap();
        assert_eq!(
            matches(&plan),
            [
                RowMatch::New,
                RowMatch::Duplicate,
                RowMatch::Skipped,
                RowMatch::Skipped,
                RowMatch::Skipped,
                RowMatch::Skipped
            ]
        );
        assert!(plan.rows[2..].iter().all(|row| row.note.is_some()));
        assert_eq!(import(&db, &id, "Plan", &rows, 1).unwrap().tasks.len(), 1);
        assert!(import(&db, &id, "Other", &rows[2..], 1).is_err());
        assert!(import(&db, &id, "Moneyhouse", &rows, 1).is_err());
    }

    #[test]
    fn imports_have_limits_and_end_with_their_project() {
        let (db, id) = acme();
        let one = [row("Homepage", "", "", "")];
        let many = (0..=MAX_ROWS)
            .map(|index| row(&format!("Task {index}"), "", "", ""))
            .collect::<Vec<_>>();
        assert!(import(&db, &id, "Plan", &many, 1).is_err());
        assert_eq!(
            import(&db, &id, "Plan", &many[1..], 1).unwrap().tasks.len(),
            MAX_ROWS
        );
        for name in ["", &"x".repeat(MAX_SOURCE_CHARS + 1)] {
            assert!(import(&db, &id, name, &one, 1).is_err());
        }
        assert!(import(&db, &id, "Plan", &[], 1).is_err());
        assert!(import(&db, "project-none", "Plan", &one, 1).is_err());
        db.conn()
            .execute("UPDATE projects SET status='archived' WHERE id=?1", [&id])
            .unwrap();
        assert!(import(&db, &id, "Plan", &one, 1).is_err());
        assert!(preview(&db, &id, "Plan", &one).is_err());
        db.conn()
            .execute("UPDATE projects SET status='active' WHERE id=?1", [&id])
            .unwrap();
        import(&db, &id, "Second", &one, 2).unwrap();
        remove(&db, &id, "Plan").unwrap();
        let left = lists(&db, Some(&id)).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].source, "Second");
        delete_project(&db, &id, false).unwrap();
        assert!(lists(&db, None).unwrap().is_empty());
    }
}
