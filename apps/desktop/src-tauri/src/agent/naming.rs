//! Names mined workflows with the local model, in the background.
//!
//! Mining stays deterministic: the model only adds a readable title and a
//! one-line summary on top of the rule-based title, and only when it is
//! ready. A title the user typed is never replaced, and a workflow is only
//! sent again when what it is (its steps, thread or rough timing) changes.
//! Workflows with sensitive steps (banking, password managers) never reach
//! the model.

use sha2::{Digest, Sha256};

use super::store::StoredWorkflow;
use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    model::{
        is_ready,
        tasks::{name_workflow, WorkflowNameInput},
        ModelProvider,
    },
    prediction::sanitize_text,
};

/// At most this many model calls per scheduler tick, so naming never holds
/// the model for long.
pub const WORKFLOW_NAMES_PER_TICK: usize = 3;

/// Bump when the prompt or payload changes meaning, to rename everything once.
const NAMING_VERSION: &str = "workflow-name-v1";
/// Typical hours are compared in blocks this wide, so a routine that drifts
/// from 9 to 10 o'clock keeps its name.
const HOUR_BUCKET: u32 = 3;

/// The exact payload the model sees for a workflow.
pub(crate) fn naming_input(workflow: &StoredWorkflow) -> WorkflowNameInput {
    WorkflowNameInput {
        steps: workflow
            .steps
            .iter()
            .map(|step| sanitize_text(&step.title, 80))
            .collect(),
        thread: workflow
            .stats
            .thread
            .as_deref()
            .map(|thread| sanitize_text(thread, 60)),
        typical_weekday: workflow.stats.typical_weekday.clone(),
        typical_hour: workflow.stats.typical_hour,
        per_week: workflow.stats.per_week,
    }
}

/// What decides whether a workflow needs a new name. `per_week` and the exact
/// hour drift with every day of activity, so they are left out or coarsened;
/// hashing them would rename stable workflows every few days.
fn input_hash(input: &WorkflowNameInput) -> AppResult<String> {
    let encoded = serde_json::to_string(&(
        &input.steps,
        &input.thread,
        &input.typical_weekday,
        input.typical_hour.map(|hour| hour / HOUR_BUCKET),
    ))?;
    let digest = Sha256::digest(format!("{NAMING_VERSION}\u{1f}{encoded}").as_bytes());
    Ok(format!("{digest:x}"))
}

/// Excluded apps or sites added after mining must not reach the model.
fn mentions_exclusion(workflow: &StoredWorkflow, rules: &Exclusions) -> bool {
    workflow.steps.iter().any(|step| {
        rules.mentions_excluded(&step.label)
            || rules.mentions_excluded(&step.title)
            || step
                .resource
                .as_deref()
                .is_some_and(|resource| rules.excludes_url(resource))
    }) || workflow
        .stats
        .thread
        .as_deref()
        .is_some_and(|thread| rules.mentions_excluded(thread))
}

/// Names up to `max` workflows that need it; returns how many were tried.
/// Does nothing when the model is not ready or setup has not finished.
pub fn name_workflows_tick(
    db: &Database,
    model: &dyn ModelProvider,
    max: usize,
) -> AppResult<usize> {
    if max == 0 || !is_ready(model) {
        return Ok(0);
    }
    let settings = db.settings()?;
    // Like profile work, no model processing before setup has finished.
    if !settings.initial_profile_completed {
        return Ok(0);
    }
    let rules = Exclusions::from_settings(&settings);
    let mut due = Vec::new();
    for workflow in db.stored_workflows()? {
        if !workflow.active
            || workflow.status == "dismissed"
            || workflow.user_title.is_some()
            || workflow.steps.is_empty()
            || workflow
                .steps
                .iter()
                .any(|step| step.category == "sensitive")
            || mentions_exclusion(&workflow, &rules)
        {
            continue;
        }
        let input = naming_input(&workflow);
        let hash = input_hash(&input)?;
        if workflow.model_input.as_deref() != Some(hash.as_str()) {
            due.push((workflow, input, hash));
        }
    }
    // Confirmed workflows first, then the ones seen most often.
    due.sort_by(|(left, ..), (right, ..)| {
        (right.status == "confirmed")
            .cmp(&(left.status == "confirmed"))
            .then_with(|| right.stats.occurrences.cmp(&left.stats.occurrences))
            .then_with(|| left.id.cmp(&right.id))
    });
    let mut sent = 0;
    for (workflow, input, hash) in due.into_iter().take(max) {
        // A request the gate refuses (too large, not on-device) would be
        // refused again, so it counts as rejected output. Any other provider
        // error stops this tick and the workflow is retried later.
        let name = match name_workflow(model, &input) {
            Ok(name) => name,
            Err(AppError::InvalidInput(_)) => None,
            Err(error) => return Err(error),
        };
        sent += 1;
        db.set_workflow_model_name(
            &workflow.id,
            name.as_ref()
                .map(|name| (name.title.as_str(), name.summary.as_deref())),
            &hash,
        )?;
    }
    Ok(sent)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::{
        agent::{
            normalize::tests::{focus, visit},
            refresh_workflows, review_workflow, workflows,
        },
        error::AppError,
        model::{Completion, CompletionRequest, Locality, ModelAccess, ModelStatus},
        models::{ActivityEvent, Settings},
    };

    struct FakeModel {
        replies: Mutex<Vec<AppResult<String>>>,
        requests: Mutex<Vec<CompletionRequest>>,
        status: ModelStatus,
        window: u32,
    }

    impl FakeModel {
        fn replying(replies: Vec<AppResult<String>>) -> Self {
            Self {
                replies: Mutex::new(replies),
                requests: Mutex::new(Vec::new()),
                status: ModelStatus::Ready,
                window: 8_192,
            }
        }

        fn calls(&self) -> usize {
            self.requests.lock().unwrap().len()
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
            self.window
        }
        fn complete(&self, req: CompletionRequest, _access: ModelAccess) -> AppResult<Completion> {
            self.requests.lock().unwrap().push(req);
            let mut replies = self.replies.lock().unwrap();
            let reply = if replies.is_empty() {
                Ok(r#"{"title":"Ship a fix","summary":""}"#.into())
            } else {
                replies.remove(0)
            };
            reply.map(|text| Completion {
                text,
                input_tokens: None,
                output_tokens: None,
                model: "fake".into(),
            })
        }
    }

    const NAMED: &str = r#"{"title":"Fix an issue end to end.","summary":"Reads an issue, edits code, then runs it."}"#;

    fn mined_db(now: i64) -> (Database, Settings) {
        let db = Database::in_memory().unwrap();
        let mut index = 0;
        for day in 0..4 {
            let base = now - (4 - day) * 86_400;
            let events: Vec<ActivityEvent> = vec![
                visit(
                    0,
                    base,
                    "https://github.com/acme/memoprism/issues/12?token=abc",
                ),
                focus(0, base + 120, "Code", 900),
                focus(0, base + 1_100, "Terminal", 240),
            ];
            for mut event in events {
                index += 1;
                event.id = None;
                db.insert_event(&event, &format!("seed-{index}")).unwrap();
            }
        }
        let settings = Settings {
            initial_profile_completed: true,
            ..Settings::default()
        };
        db.save_settings(&settings).unwrap();
        assert_eq!(refresh_workflows(&db, &settings, now).unwrap().len(), 1);
        (db, settings)
    }

    #[test]
    fn names_a_workflow_once_and_keeps_the_name_across_rescans() {
        let now = 1_800_000_000;
        let (db, settings) = mined_db(now);
        let model = FakeModel::replying(vec![Ok(NAMED.into())]);

        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 1);
        let named = &workflows(&db).unwrap()[0];
        assert_eq!(named.title, "Fix an issue end to end");
        assert_eq!(named.title_source, "model");
        assert_eq!(
            named.summary.as_deref(),
            Some("Reads an issue, edits code, then runs it.")
        );
        assert!(named.generated_title.starts_with("Build and test"));

        // Same payload: no second call. Re-mining keeps the name.
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 0);
        let rescanned = refresh_workflows(&db, &settings, now + 60).unwrap();
        assert_eq!(rescanned[0].title, "Fix an issue end to end");
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 0);
        assert_eq!(model.calls(), 1);
    }

    #[test]
    fn the_payload_has_only_step_titles_thread_and_timing() {
        let now = 1_800_000_000;
        let (db, _) = mined_db(now);
        let model = FakeModel::replying(vec![Ok(NAMED.into())]);
        name_workflows_tick(&db, &model, 3).unwrap();
        let requests = model.requests.lock().unwrap();
        let prompt = &requests[0].messages[0].content;
        assert!(prompt.contains("Edit code in Visual Studio Code"));
        assert!(prompt.contains("Review on github.com"));
        assert!(!prompt.contains("acme"));
        assert!(!prompt.contains("token"));
        assert!(!prompt.contains("issues/12"));
        assert!(!prompt.contains("evidence"));
        assert!(!prompt.contains("details"));
        assert!(requests[0].json_schema.is_some());
    }

    #[test]
    fn user_titles_win_and_are_never_sent_for_renaming() {
        let now = 1_800_000_000;
        let (db, _) = mined_db(now);
        let id = workflows(&db).unwrap()[0].id.clone();
        let model = FakeModel::replying(vec![Ok(NAMED.into())]);
        name_workflows_tick(&db, &model, 3).unwrap();

        let renamed = review_workflow(&db, &id, "confirmed", Some("Issue triage"), now).unwrap();
        assert_eq!(renamed.title, "Issue triage");
        assert_eq!(renamed.title_source, "user");
        // A changed payload still does not rename a user-titled workflow.
        db.conn()
            .execute("UPDATE workflows SET model_input='stale'", [])
            .unwrap();
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 0);
        assert_eq!(model.calls(), 1);
    }

    #[test]
    fn a_changed_payload_is_named_again() {
        let now = 1_800_000_000;
        let (db, _) = mined_db(now);
        let model = FakeModel::replying(vec![
            Ok(NAMED.into()),
            Ok(r#"{"title":"Issue fixing","summary":""}"#.into()),
        ]);
        name_workflows_tick(&db, &model, 3).unwrap();
        db.conn()
            .execute("UPDATE workflows SET model_input='stale'", [])
            .unwrap();
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 1);
        let named = &workflows(&db).unwrap()[0];
        assert_eq!(named.title, "Issue fixing");
        assert_eq!(named.summary, None);
    }

    #[test]
    fn rejected_output_keeps_the_rule_title_and_is_not_retried() {
        let now = 1_800_000_000;
        let (db, _) = mined_db(now);
        let long = format!(r#"{{"title":"{}","summary":""}}"#, "word ".repeat(20));
        for reply in [
            "not json".to_string(),
            r#"{"title":"Unproductive browsing","summary":""}"#.into(),
            r#"{"title":"Banking errands","summary":""}"#.into(),
            r#"{"title":"Fix","summary":"Opens /Users/me/secret.txt"}"#.into(),
            long,
        ] {
            db.conn()
                .execute("UPDATE workflows SET model_input=NULL,model_title=NULL", [])
                .unwrap();
            let model = FakeModel::replying(vec![Ok(reply.clone())]);
            assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 1, "{reply}");
            let workflow = &workflows(&db).unwrap()[0];
            assert_eq!(workflow.title_source, "rule", "{reply}");
            assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 0, "{reply}");
        }
    }

    #[test]
    fn provider_errors_and_unready_models_leave_the_workflow_due() {
        let now = 1_800_000_000;
        let (db, _) = mined_db(now);
        let mut unready = FakeModel::replying(vec![]);
        unready.status = ModelStatus::NotInstalled;
        assert_eq!(name_workflows_tick(&db, &unready, 3).unwrap(), 0);
        assert_eq!(unready.calls(), 0);

        let failing = FakeModel::replying(vec![Err(AppError::Model("busy".into()))]);
        assert!(name_workflows_tick(&db, &failing, 3).is_err());
        let model = FakeModel::replying(vec![Ok(NAMED.into())]);
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 1);
    }

    #[test]
    fn dismissed_and_excluded_workflows_are_skipped() {
        let now = 1_800_000_000;
        let (db, settings) = mined_db(now);
        let id = workflows(&db).unwrap()[0].id.clone();
        let model = FakeModel::replying(vec![]);

        db.save_settings(&Settings {
            excluded_apps: vec!["Terminal".into()],
            ..settings.clone()
        })
        .unwrap();
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 0);

        db.save_settings(&settings).unwrap();
        review_workflow(&db, &id, "dismissed", None, now).unwrap();
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 0);
        assert_eq!(model.calls(), 0);
    }

    fn set_stats(db: &Database, path: &str, value: &str) {
        db.conn()
            .execute(
                &format!(
                    "UPDATE workflows SET stats_json=json_set(stats_json,'$.{path}',json(?1))"
                ),
                [value],
            )
            .unwrap();
    }

    #[test]
    fn drifting_frequency_and_hour_do_not_rename_but_a_new_weekday_does() {
        let now = 1_800_000_000;
        let (db, _) = mined_db(now);
        set_stats(&db, "typicalHour", "9");
        let model = FakeModel::replying(vec![
            Ok(NAMED.into()),
            Ok(r#"{"title":"Monday fixes","summary":""}"#.into()),
        ]);
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 1);

        set_stats(&db, "perWeek", "2.7");
        set_stats(&db, "typicalHour", "10");
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 0);

        set_stats(&db, "typicalWeekday", "\"Monday\"");
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 1);
        assert_eq!(workflows(&db).unwrap()[0].title, "Monday fixes");
    }

    #[test]
    fn workflows_with_sensitive_steps_never_reach_the_model() {
        let now = 1_800_000_000;
        let (db, _) = mined_db(now);
        db.conn()
            .execute(
                "UPDATE workflows SET steps_json=json_set(steps_json,'$[0].category','sensitive')",
                [],
            )
            .unwrap();
        let model = FakeModel::replying(vec![]);
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 0);
        assert_eq!(model.calls(), 0);
    }

    #[test]
    fn nothing_is_named_before_setup_finishes() {
        let now = 1_800_000_000;
        let (db, settings) = mined_db(now);
        db.save_settings(&Settings {
            initial_profile_completed: false,
            ..settings
        })
        .unwrap();
        let model = FakeModel::replying(vec![]);
        assert_eq!(name_workflows_tick(&db, &model, 3).unwrap(), 0);
        assert_eq!(model.calls(), 0);
    }

    #[test]
    fn a_request_the_gate_refuses_does_not_block_the_queue() {
        let now = 1_800_000_000;
        let (db, _) = mined_db(now);
        let mut tiny = FakeModel::replying(vec![]);
        tiny.window = 64;
        assert_eq!(name_workflows_tick(&db, &tiny, 3).unwrap(), 1);
        assert_eq!(tiny.calls(), 0, "the gate refuses before the provider");
        assert_eq!(workflows(&db).unwrap()[0].title_source, "rule");
        assert_eq!(name_workflows_tick(&db, &tiny, 3).unwrap(), 0);
    }

    #[test]
    fn a_rejected_rename_falls_back_to_the_rule_title() {
        let now = 1_800_000_000;
        let (db, _) = mined_db(now);
        let model = FakeModel::replying(vec![Ok(NAMED.into()), Ok("not json".into())]);
        name_workflows_tick(&db, &model, 3).unwrap();
        db.conn()
            .execute("UPDATE workflows SET model_input='stale'", [])
            .unwrap();
        name_workflows_tick(&db, &model, 3).unwrap();
        let workflow = &workflows(&db).unwrap()[0];
        assert_eq!(workflow.title_source, "rule");
        assert_eq!(workflow.summary, None);
    }
}
