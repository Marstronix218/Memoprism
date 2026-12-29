//! Local workflow mining and context inference.
use serde::{Deserialize, Serialize};
mod goals;
mod models;
mod naming;
pub(crate) mod normalize;
mod store;
mod workflows;
use crate::{
    db::Database,
    error::{AppError, AppResult},
    models::Settings,
    prediction::sanitize_text,
};
use goals::{confirmed_goals, match_progress, GOAL_LOOKBACK_DAYS};
#[cfg(test)]
pub use models::WorkflowStep;
pub use models::{ContextOverview, Workflow, WorkflowProgress};
use models::{StateResource, StateStep, UnresolvedItem, WorkState};
pub use naming::{name_workflows_tick, WORKFLOW_NAMES_PER_TICK};
use normalize::{normalize_events, split_sessions, step_title, SemanticStep};
use std::collections::{HashMap, HashSet};
use workflows::mine_workflows;
const MINING_LOOKBACK_DAYS: i64 = 30;
const MINING_INTERVAL_SECONDS: i64 = 30 * 60;
const PROGRESS_RECENCY_SECONDS: i64 = 30 * 60;
const MINING_STATE_KEY: &str = "agent_mining_state";
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MiningState {
    last_mined_at: i64,
    mined_activity_at: i64,
}
pub fn refresh_workflows(db: &Database, settings: &Settings, now: i64) -> AppResult<Vec<Workflow>> {
    let events = db.agent_events(now - MINING_LOOKBACK_DAYS * 86_400, now)?;
    let sessions = split_sessions(normalize_events(&events, settings));
    db.store_mined_workflows(&mine_workflows(&sessions), now)?;
    let mut mining = mining_state(db)?;
    mining.last_mined_at = now;
    mining.mined_activity_at = db.latest_activity_at()?.unwrap_or(0);
    db.set_setting(MINING_STATE_KEY, &mining)?;
    workflows(db)
}

pub fn workflows(db: &Database) -> AppResult<Vec<Workflow>> {
    let mut workflows = db
        .stored_workflows()?
        .into_iter()
        .map(|stored| {
            let (title, title_source) = match (&stored.user_title, &stored.model_title) {
                (Some(user), _) => (user.clone(), "user"),
                (None, Some(model)) => (model.clone(), "model"),
                (None, None) => (stored.generated_title.clone(), "rule"),
            };
            Workflow {
                title,
                title_source: title_source.into(),
                summary: stored.model_summary.clone(),
                id: stored.id,
                generated_title: stored.generated_title,
                status: stored.status,
                active: stored.active,
                steps: stored.steps,
                stats: stored.stats,
                evidence: stored.evidence,
                first_seen_at: stored.first_seen_at,
                last_seen_at: stored.last_seen_at,
                updated_at: stored.updated_at,
            }
        })
        .collect::<Vec<_>>();
    workflows.sort_by(|left, right| {
        (right.status != "dismissed")
            .cmp(&(left.status != "dismissed"))
            .then_with(|| right.stats.occurrences.cmp(&left.stats.occurrences))
    });
    tell_apart(&mut workflows);
    Ok(workflows)
}

/// Generated names describe a kind of work, so different step sequences can
/// share one. Those get the steps only they have added, or their whole
/// sequence when that is not enough. A title the user typed stays as typed.
fn tell_apart(workflows: &mut [Workflow]) {
    let mut groups = HashMap::<String, Vec<usize>>::new();
    for (index, workflow) in workflows.iter().enumerate() {
        let title = workflow.title.to_lowercase();
        groups.entry(title).or_default().push(index);
    }
    for group in groups.into_values().filter(|group| group.len() > 1) {
        let labels = group
            .iter()
            .map(|index| {
                let steps = &workflows[*index].steps;
                steps.iter().map(|s| s.label.clone()).collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut details = labels
            .iter()
            .map(|own| {
                let mut seen = HashSet::new();
                own.iter()
                    .filter(|label| !labels.iter().all(|other| other.contains(label)))
                    .filter(|label| seen.insert(*label))
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .collect::<Vec<_>>();
        let distinct = details.iter().collect::<HashSet<_>>().len() == details.len();
        if !distinct || details.iter().any(String::is_empty) {
            details = labels.iter().map(|own| own.join(" → ")).collect();
        }
        for (index, detail) in group.into_iter().zip(details) {
            let workflow = &mut workflows[index];
            if workflow.title_source != "user" {
                workflow.title = format!("{} ({detail})", workflow.title);
            }
        }
    }
}

pub fn review_workflow(
    db: &Database,
    id: &str,
    status: &str,
    title: Option<&str>,
    now: i64,
) -> AppResult<Workflow> {
    if !matches!(status, "discovered" | "confirmed" | "dismissed") {
        return Err(AppError::InvalidInput(
            "Unsupported workflow review.".into(),
        ));
    }
    let title = title.map(|value| sanitize_text(value, 80));
    if !db.set_workflow_review(id, status, title.as_deref(), now)? {
        return Err(AppError::InvalidInput(
            "That workflow no longer exists.".into(),
        ));
    }
    find_workflow(db, id)
}

fn find_workflow(db: &Database, id: &str) -> AppResult<Workflow> {
    workflows(db)?
        .into_iter()
        .find(|workflow| workflow.id == id)
        .ok_or_else(|| AppError::InvalidInput("That workflow no longer exists.".into()))
}

fn mining_state(db: &Database) -> AppResult<MiningState> {
    Ok(db.get_setting(MINING_STATE_KEY)?.unwrap_or_default())
}

fn observe(
    db: &Database,
    settings: &Settings,
    now: i64,
    seconds: i64,
) -> AppResult<Vec<SemanticStep>> {
    let events = db.agent_events(now - seconds, now)?;
    Ok(normalize_events(&events, settings))
}

pub fn work_state(db: &Database, settings: &Settings, now: i64) -> AppResult<WorkState> {
    let steps = observe(db, settings, now, GOAL_LOOKBACK_DAYS * 86_400)?;
    build_state(db, steps, now)
}

fn build_state(db: &Database, steps: Vec<SemanticStep>, now: i64) -> AppResult<WorkState> {
    let goals = confirmed_goals(&steps, &db.goal_reviews()?);
    let session = split_sessions(steps).pop().unwrap_or_default();
    let active_thread = session.iter().rev().find_map(|step| step.thread.clone());
    let goal = active_thread
        .as_deref()
        .and_then(|thread| goals.iter().find(|goal| goal.topic == thread))
        .or_else(|| goals.first())
        .cloned();
    let recent_steps = session
        .iter()
        .rev()
        .take(6)
        .rev()
        .map(|step| StateStep {
            label: step.label.clone(),
            title: step_title(step.category, &step.label),
            category: step.category.into(),
            at: step.started_at,
            seconds: step.seconds,
        })
        .collect::<Vec<_>>();
    let mut seen = std::collections::HashSet::new();
    let open_resources = session
        .iter()
        .rev()
        .filter(|step| step.kind != "search" && step.category != "sensitive")
        .filter(|step| seen.insert(step.locator.clone().unwrap_or_else(|| step.key.clone())))
        .take(6)
        .map(|step| StateResource {
            label: step
                .locator
                .as_deref()
                .map(|url| {
                    sanitize_text(
                        url.trim_start_matches("https://")
                            .trim_start_matches("http://")
                            .trim_end_matches('/'),
                        90,
                    )
                })
                .unwrap_or_else(|| step.label.clone()),
            kind: step.kind.into(),
            locator: step.locator.clone(),
            at: step.started_at,
        })
        .collect::<Vec<_>>();
    let in_progress = session
        .last()
        .is_some_and(|step| now - step.ended_at.max(step.started_at) <= PROGRESS_RECENCY_SECONDS);
    let workflow_progress = if in_progress {
        match_progress(&session, &workflows(db)?)
    } else {
        None
    };

    let mut unresolved = Vec::new();
    if let Some(progress) = &workflow_progress {
        unresolved.push(UnresolvedItem {
            kind: "workflow_in_progress".into(),
            title: format!("Unfinished: {}", progress.title),
            detail: format!(
                "Step {} of {} done; next is “{}”.",
                progress.matched_steps, progress.total_steps, progress.next_step.title
            ),
            at: now,
        });
    }
    Ok(WorkState {
        generated_at: now,
        active_thread,
        goal,
        goals,
        recent_steps,
        open_resources,
        workflow_progress,
        unresolved,
    })
}

pub fn overview(db: &Database, settings: &Settings, now: i64) -> AppResult<ContextOverview> {
    Ok(ContextOverview {
        state: work_state(db, settings, now)?,
        workflow_count: workflows(db)?
            .iter()
            .filter(|workflow| workflow.status != "dismissed" && workflow.active)
            .count() as i64,
    })
}
pub fn review_goal(
    db: &Database,
    settings: &Settings,
    id: &str,
    status: &str,
    title: Option<&str>,
    now: i64,
) -> AppResult<ContextOverview> {
    if !id.starts_with("goal-")
        || !matches!(status, "confirmed" | "dismissed" | "completed" | "inferred")
    {
        return Err(AppError::InvalidInput("Unsupported goal review.".into()));
    }
    let title = title.map(|value| sanitize_text(value, 100));
    db.set_goal_review(id, status, title.as_deref(), now)?;
    overview(db, settings, now)
}

pub fn mining_tick(db: &Database, now: i64) -> AppResult<()> {
    let settings = db.settings()?;
    let latest_activity = db.latest_activity_at()?.unwrap_or(0);
    let mining = mining_state(db)?;
    if now - mining.last_mined_at >= MINING_INTERVAL_SECONDS
        && latest_activity > mining.mined_activity_at
    {
        refresh_workflows(db, &settings, now)?;
    }
    Ok(())
}

/// Agent context attached to every prediction batch: the confirmed goal (the
/// top of the prediction hierarchy) and, when the user is mid-workflow, the
/// grounded next step for the `workflow` prediction source.
pub(crate) struct PredictionContext {
    pub goal: Option<String>,
    pub progress: Option<WorkflowProgress>,
    pub workflow_thread: Option<String>,
}

pub(crate) fn prediction_context(
    db: &Database,
    settings: &Settings,
    now: i64,
) -> AppResult<PredictionContext> {
    let state = work_state(db, settings, now)?;
    let workflow_thread = match &state.workflow_progress {
        Some(progress) => workflows(db)?
            .into_iter()
            .find(|workflow| workflow.id == progress.workflow_id)
            .and_then(|workflow| workflow.stats.thread),
        None => None,
    };
    Ok(PredictionContext {
        goal: state.goal.map(|goal| goal.title),
        progress: state.workflow_progress,
        workflow_thread,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::models::WorkflowStats,
        agent::normalize::tests::{focus, visit},
        models::ActivityEvent,
    };
    use chrono::Utc;

    fn seed_developer_days(db: &Database, days: i64, now: i64) {
        let mut index = 0;
        for day in 0..days {
            let base = now - (days - day) * 86_400;
            let events: Vec<ActivityEvent> = vec![
                visit(0, base, "https://github.com/acme/memoprism/issues/12"),
                focus(0, base + 120, "Code", 900),
                focus(0, base + 1_100, "Terminal", 240),
            ];
            for mut event in events {
                index += 1;
                event.id = None;
                db.insert_event(&event, &format!("seed-{index}")).unwrap();
            }
        }
    }

    #[test]
    fn mining_persists_workflows_and_preserves_reviews_across_rescans() {
        let db = Database::in_memory().unwrap();
        let now = 1_800_000_000;
        seed_developer_days(&db, 4, now);
        let settings = Settings::default();
        let mined = refresh_workflows(&db, &settings, now).unwrap();
        assert_eq!(mined.len(), 1);
        let workflow = &mined[0];
        assert_eq!(workflow.steps.len(), 3);
        assert_eq!(workflow.status, "discovered");

        review_workflow(&db, &workflow.id, "confirmed", Some("Issue triage"), now).unwrap();
        let rescanned = refresh_workflows(&db, &settings, now + 60).unwrap();
        assert_eq!(rescanned[0].title, "Issue triage");
        assert_eq!(rescanned[0].status, "confirmed");

        // A confirmed workflow that stops recurring keeps its review but loses evidence.
        db.conn()
            .execute("DELETE FROM activity_events", [])
            .unwrap();
        let gone = refresh_workflows(&db, &settings, now + 120).unwrap();
        assert_eq!(gone.len(), 1);
        assert!(!gone[0].active);
        assert!(gone[0].evidence.is_empty());
    }

    fn insert_workflow(
        db: &Database,
        id: &str,
        title: &str,
        user_title: Option<&str>,
        apps: &[&str],
    ) {
        let steps = apps
            .iter()
            .map(|app| {
                serde_json::json!({"key":format!("app:{app}"),"kind":"app","category":"code",
                    "label":app,"title":app,"averageSeconds":60})
            })
            .collect::<Vec<_>>();
        db.conn()
            .execute(
                "INSERT INTO workflows(id,generated_title,user_title,steps_json,stats_json,evidence_json,first_seen_at,last_seen_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,'[]',1,1,1)",
                rusqlite::params![
                    id,
                    title,
                    user_title,
                    serde_json::to_string(&steps).unwrap(),
                    serde_json::to_string(&WorkflowStats::default()).unwrap()
                ],
            )
            .unwrap();
    }

    fn titles(db: &Database) -> HashMap<String, String> {
        workflows(db)
            .unwrap()
            .into_iter()
            .map(|workflow| (workflow.id, workflow.title))
            .collect()
    }

    #[test]
    fn workflows_sharing_a_generated_name_are_told_apart_by_their_steps() {
        let db = Database::in_memory().unwrap();
        insert_workflow(
            &db,
            "a",
            "Build and test",
            None,
            &["Code", "Terminal", "Slack"],
        );
        insert_workflow(
            &db,
            "b",
            "Build and test",
            None,
            &["Code", "Terminal", "Notes"],
        );
        // The same apps in another order need the whole sequence.
        insert_workflow(
            &db,
            "c",
            "Research loop",
            None,
            &["Search", "Docs", "Video"],
        );
        insert_workflow(
            &db,
            "d",
            "Research loop",
            None,
            &["Docs", "Search", "Video"],
        );
        insert_workflow(&db, "e", "Planning", None, &["Linear"]);
        // The user's own wording is never changed.
        insert_workflow(&db, "f", "Design review", Some("Mine"), &["Figma"]);
        insert_workflow(&db, "g", "Other", Some("Mine"), &["Sketch"]);
        let titles = titles(&db);
        assert_eq!(titles["a"], "Build and test (Slack)");
        assert_eq!(titles["b"], "Build and test (Notes)");
        assert_eq!(titles["c"], "Research loop (Search → Docs → Video)");
        assert_eq!(titles["d"], "Research loop (Docs → Search → Video)");
        assert_eq!(titles["e"], "Planning");
        assert_eq!((&*titles["f"], &*titles["g"]), ("Mine", "Mine"));
    }

    #[test]
    fn an_unreadable_workflow_does_not_hide_the_others() {
        let db = Database::in_memory().unwrap();
        insert_workflow(&db, "good", "Planning", None, &["Linear"]);
        insert_workflow(&db, "bad", "Planning", None, &["Linear"]);
        db.conn()
            .execute("UPDATE workflows SET stats_json='{}' WHERE id='bad'", [])
            .unwrap();
        let titles = titles(&db);
        assert_eq!(titles.len(), 1);
        assert_eq!(titles["good"], "Planning");
    }

    #[test]
    fn state_reports_goals_and_progress() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        seed_developer_days(&db, 4, now);
        let settings = Settings {
            collection_enabled: true,
            ..Settings::default()
        };
        db.save_settings(&settings).unwrap();
        refresh_workflows(&db, &settings, now).unwrap();
        // Start the workflow again right now.
        db.insert_event(
            &visit(
                0,
                now - 300,
                "https://github.com/acme/memoprism/issues/13?token=abc",
            ),
            "live-1",
        )
        .unwrap();
        db.insert_event(&focus(0, now - 200, "Code", 120), "live-2")
            .unwrap();
        let state = work_state(&db, &settings, now).unwrap();
        assert!(state.goals.is_empty() && state.goal.is_none(), "guessed");
        let progress = state
            .workflow_progress
            .clone()
            .expect("workflow in progress");
        assert_eq!(progress.matched_steps, 2);
        assert_eq!(progress.next_step.label, "Terminal");
        assert!(state
            .unresolved
            .iter()
            .any(|item| item.kind == "workflow_in_progress"));
        assert!(state.open_resources.iter().all(|resource| resource
            .locator
            .as_deref()
            .is_none_or(|locator| !locator.contains("token"))));

        let context = prediction_context(&db, &settings, now).unwrap();
        assert_eq!(
            context.progress.expect("prediction").next_step.label,
            "Terminal"
        );
        assert_eq!(context.goal, None);

        mining_tick(&db, now).unwrap();
    }
}
