//! The comparison the Projects page shows, and one project's detail: both
//! built from the same measurement, facts and questions.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use serde::Serialize;

use super::{
    facts,
    review::{self, Known, ReviewCandidate, ReviewDecision},
    snapshot::{self, Snapshot},
    tasks::{self, TaskList},
    time::{self, Coverage, DeliverableTime, ProjectTime, TimeBlock, TimeReport, WorkTypeTime},
    Milestones, OpenItem, Period, PeriodKey, ProgressFact, ProjectFacts, ProjectRef, ProjectState,
};
use crate::{
    db::Database,
    error::{AppError, AppResult},
    intelligence::artifact::{last_artifacts, LastArtifact},
};

/// Answers stay listed, with Undo, for this long.
const DECISIONS_SECONDS: i64 = 14 * 86_400;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Totals {
    /// Time of active projects: what the comparison adds up to.
    pub assigned_seconds: i64,
    pub previous_assigned_seconds: i64,
    pub unassigned_seconds: i64,
    pub previous_unassigned_seconds: i64,
    /// Time in projects nobody accepted yet, and in archived ones.
    pub suggested_seconds: i64,
    pub archived_seconds: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeliverableRow {
    #[serde(flatten)]
    pub time: DeliverableTime,
    pub change: Option<ProgressFact>,
    pub open_issue: Option<OpenItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectRow {
    pub project_id: String,
    pub name: String,
    /// `active`, `suggested` or `archived`: not the state of the work.
    pub lifecycle: String,
    pub seconds: i64,
    pub previous_seconds: i64,
    pub work_types: Vec<WorkTypeTime>,
    pub deliverables: Vec<DeliverableRow>,
    pub last_at: Option<i64>,
    pub change: Option<ProgressFact>,
    pub state: Option<ProjectState>,
    pub next: Option<OpenItem>,
    pub open_count: usize,
    pub milestones: Option<Milestones>,
    /// The last thing worked on, in whatever period.
    pub last: Option<LastArtifact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectsProgress {
    pub period: Period,
    pub coverage: Coverage,
    pub totals: Totals,
    /// Every active, suggested and archived project, with or without time.
    pub projects: Vec<ProjectRow>,
    pub reviews: Vec<ReviewCandidate>,
    pub decisions: Vec<ReviewDecision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectDetail {
    pub period: Period,
    pub coverage: Coverage,
    pub project: ProjectRow,
    /// Recorded work in the period, newest first.
    pub blocks: Vec<TimeBlock>,
    pub outcomes: Vec<ProgressFact>,
    /// Confirmed by the user, from any period.
    pub confirmed: Vec<ProgressFact>,
    pub open: Vec<OpenItem>,
    pub reviews: Vec<ReviewCandidate>,
    pub decisions: Vec<ReviewDecision>,
    pub task_lists: Vec<TaskList>,
}

/// Everything the views and the review need, all from one state of the
/// database.
pub(super) struct Loaded {
    pub projects: Vec<ProjectRef>,
    /// Project memory and answers the rest was built from.
    pub known: Known,
    pub report: Arc<TimeReport>,
    pub reviews: Vec<ReviewCandidate>,
    pub decisions: Vec<ReviewDecision>,
    pub lists: Vec<TaskList>,
    pub facts: HashMap<String, ProjectFacts>,
    /// By project id; the same for every range.
    pub last: Arc<HashMap<String, LastArtifact>>,
}

/// Shared by the list, every detail, the review and the hand-off until
/// something is written.
pub(super) fn shared(db: &Database, range: PeriodKey, now: i64) -> AppResult<Arc<Loaded>> {
    snapshot::view(db, range, now, |snapshot| derive(db, snapshot, range))
}

fn derive(db: &Database, snapshot: &Snapshot, range: PeriodKey) -> AppResult<Loaded> {
    let now = snapshot.now;
    let report = snapshot.report(range);
    let projects = super::projects_in(&db.conn())?;
    let known = Known::load(db, &projects)?;
    // Questions look at the whole month whatever is shown, and the last thing
    // worked on at everything, so the view of another range already has them.
    let (decisions, lists, reviews, last) = match snapshot.any_view() {
        Some(other) => (
            other.decisions.clone(),
            other.lists.clone(),
            other.reviews.clone(),
            other.last.clone(),
        ),
        None => {
            let lists = tasks::lists(db, None)?;
            let reviews = review::candidates(db, &projects, &known, &lists, now)?;
            let decisions = review::decisions_since(db, now - DECISIONS_SECONDS)?;
            let keys = projects
                .iter()
                .map(|project| (project.id.clone(), project.keys.clone()))
                .collect::<Vec<_>>();
            let last = Arc::new(last_artifacts(db, &keys)?);
            (decisions, lists, reviews, last)
        }
    };
    let facts = facts::load(db, &known, &projects, &report, &reviews, &lists, now)?;
    Ok(Loaded {
        projects,
        known,
        report,
        reviews,
        decisions,
        lists,
        facts,
        last,
    })
}

pub(crate) fn load(db: &Database, range: PeriodKey, now: i64) -> AppResult<ProjectsProgress> {
    let loaded = shared(db, range, now)?;
    let nothing = ProjectFacts::default();
    let mut totals = Totals {
        unassigned_seconds: loaded.report.unassigned_seconds,
        previous_unassigned_seconds: loaded.report.previous_unassigned_seconds,
        ..Default::default()
    };
    let mut rows = Vec::with_capacity(loaded.projects.len());
    for project in &loaded.projects {
        let time = loaded
            .report
            .projects
            .get(&project.id)
            .cloned()
            .unwrap_or_default();
        match project.lifecycle.as_str() {
            "active" => {
                totals.assigned_seconds += time.seconds;
                totals.previous_assigned_seconds += time.previous_seconds;
            }
            "suggested" => totals.suggested_seconds += time.seconds,
            _ => totals.archived_seconds += time.seconds,
        }
        let facts = loaded.facts.get(&project.id).unwrap_or(&nothing);
        rows.push(row(&loaded, project, time, facts));
    }
    Ok(ProjectsProgress {
        period: loaded.report.period,
        coverage: loaded.report.coverage.clone(),
        totals,
        projects: rows,
        reviews: loaded.reviews.clone(),
        decisions: loaded.decisions.clone(),
    })
}

pub(crate) fn detail(
    db: &Database,
    project_id: &str,
    range: PeriodKey,
    now: i64,
) -> AppResult<ProjectDetail> {
    let loaded = shared(db, range, now)?;
    let project = loaded
        .projects
        .iter()
        .find(|project| project.id == project_id)
        .ok_or_else(|| AppError::InvalidInput("That project no longer exists.".into()))?;
    let blocks = time::blocks(&loaded.report, Some(project_id));
    let time = loaded
        .report
        .projects
        .get(project_id)
        .cloned()
        .unwrap_or_default();
    let facts = loaded.facts.get(project_id).cloned().unwrap_or_default();
    Ok(ProjectDetail {
        period: loaded.report.period,
        coverage: loaded.report.coverage.clone(),
        project: row(&loaded, project, time, &facts),
        blocks,
        outcomes: facts.outcomes,
        confirmed: facts.confirmed,
        open: facts.open,
        reviews: loaded
            .reviews
            .iter()
            .filter(|review| review.project_id == project_id)
            .cloned()
            .collect(),
        decisions: loaded
            .decisions
            .iter()
            .filter(|decision| decision.project_id == project_id)
            .cloned()
            .collect(),
        task_lists: loaded
            .lists
            .iter()
            .filter(|list| list.project_id == project_id)
            .cloned()
            .collect(),
    })
}

/// Recorded work that belongs to no project, newest first.
pub(crate) fn unassigned(db: &Database, range: PeriodKey, now: i64) -> AppResult<Vec<TimeBlock>> {
    let report = snapshot::matched(db, now)?.report(range);
    Ok(time::blocks(&report, None))
}

fn row(
    loaded: &Loaded,
    project: &ProjectRef,
    time: ProjectTime,
    facts: &ProjectFacts,
) -> ProjectRow {
    let deliverables = time
        .deliverables
        .into_iter()
        .map(|time| {
            let about = |text: &str| time.id.is_some() && mentions(text, &time.name);
            DeliverableRow {
                change: facts
                    .outcomes
                    .iter()
                    .find(|fact| about(&fact.text))
                    .cloned(),
                open_issue: facts.open.iter().find(|item| about(&item.text)).cloned(),
                time,
            }
        })
        .collect();
    ProjectRow {
        project_id: project.id.clone(),
        name: project.name.clone(),
        lifecycle: project.lifecycle.clone(),
        seconds: time.seconds,
        previous_seconds: time.previous_seconds,
        work_types: time.work_types,
        deliverables,
        last_at: time.last_at,
        change: facts.change.clone(),
        state: facts.state.clone(),
        next: facts.open.first().cloned(),
        open_count: facts.open.len(),
        milestones: facts.milestones.clone(),
        last: loaded.last.get(&project.id).cloned(),
    }
}

/// Whether `text` names the deliverable: every distinctive word of its name.
fn mentions(text: &str, name: &str) -> bool {
    let words = |value: &str| {
        crate::work_threads::distinctive_words(value)
            .iter()
            .map(|word| crate::intelligence::sessions::stem(word))
            .collect::<HashSet<_>>()
    };
    let name = words(name);
    !name.is_empty() && name.is_subset(&words(text))
}
