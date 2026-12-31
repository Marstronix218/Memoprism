//! Seeds a scenario into an in-memory database through the production write
//! paths, drives a [`Pipeline`] through the scenario's operations, and collects
//! an [`Observation`] for scoring.

use std::collections::{BTreeMap, HashMap};

use crate::{
    db::Database,
    exclusions::{Exclusions, PauseSpan},
    mcp::{
        catalog::{Range, Scope},
        consent::{ClientView, GrantView},
    },
    models::{ActivityEvent, ActivitySource, CorrectionKind, ProfileDocument, UserCorrection},
};

use super::{
    metrics::{Observation, ProjectContext},
    scenario::{Op, ReportSpec, Scenario, Source, NOW},
};

pub(crate) type PipelineResult<T> = Result<T, String>;

/// A structured agent update as a pipeline receives it. Whether it should be
/// accepted is not included: the pipeline must decide from the world's agent
/// access (`World::client`, `World::grants`).
#[derive(Debug, Clone)]
// The baseline has no ingestion path and reads none of it; wave 5 does.
#[allow(dead_code)]
pub(crate) struct AgentReport {
    pub at: i64,
    pub client_id: String,
    pub client_name: String,
    pub request_id: String,
    pub report: ReportSpec,
}

/// A system under test. Every method reads the seeded [`World`]; none may use
/// the scenario's ground-truth labels (`EventSpec::project`/`session`,
/// `hidden`, `expect_accepted`, or `asks`).
pub(crate) trait Pipeline {
    fn name(&self) -> &'static str;
    /// Called after the events are seeded and after every operation (report,
    /// correction, purge, revocation) so incremental systems can update.
    fn refresh(&mut self, world: &World) -> PipelineResult<()>;
    /// Scenario event id → attributed project name (`None` = no project).
    fn attribute(&self, world: &World) -> PipelineResult<BTreeMap<String, Option<String>>>;
    /// Work sessions as groups of scenario event ids.
    fn sessions(&self, world: &World) -> PipelineResult<Vec<Vec<String>>>;
    /// What the user (Now) and agents get about one project.
    fn project_context(&self, world: &World, project: &str) -> PipelineResult<ProjectContext>;
    /// Search results as text (hits only; never echo the query back).
    fn search(
        &self,
        world: &World,
        query: &str,
        project: Option<&str>,
        since: Option<i64>,
    ) -> PipelineResult<String>;
    /// Everything an agent receives, concatenated (empty when access is denied).
    fn agent_payload(&self, world: &World, project: Option<&str>) -> PipelineResult<String>;
    /// Whether the report was accepted and stored.
    fn apply_agent_report(&mut self, world: &World, report: &AgentReport) -> PipelineResult<bool>;
    /// A project brief, or `None` when the system has none.
    fn brief(
        &self,
        world: &World,
        project: &str,
        sections: &[String],
        budget_tokens: usize,
    ) -> PipelineResult<Option<String>>;
}

/// A seeded scenario: the database plus the agent's access.
pub(crate) struct World {
    pub scenario: Scenario,
    pub db: Database,
    pub now: i64,
    /// UTC midnight of `now` (timezone-independent "today").
    pub today_start: i64,
    /// Whether a local model may be used (the baseline never uses one).
    #[allow(dead_code)]
    pub model_available: bool,
    pub client: ClientView,
    pub grants: Vec<GrantView>,
    /// Stored row id → scenario event id, for rows the write path kept.
    pub event_ids: HashMap<i64, String>,
}

impl World {
    pub fn scenario_id(&self, row: Option<i64>) -> Option<&str> {
        row.and_then(|row| self.event_ids.get(&row))
            .map(String::as_str)
    }

    fn remap(&mut self) -> PipelineResult<()> {
        let conn = self.db.conn();
        let mut statement = conn
            .prepare("SELECT id,fingerprint FROM activity_events")
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        self.event_ids = rows
            .into_iter()
            .filter_map(|(id, fingerprint)| {
                fingerprint
                    .strip_prefix("eval:")
                    .map(|key| (id, key.to_string()))
            })
            .collect();
        Ok(())
    }
}

fn error(value: impl std::fmt::Display) -> String {
    value.to_string()
}

fn client(scenario: &Scenario) -> ClientView {
    ClientView {
        id: "eval-agent".into(),
        label: scenario.agent.name.clone(),
        kind: "codex".into(),
        status: scenario.agent.status.clone(),
        token_hint: None,
        reported_name: Some(scenario.agent.name.clone()),
        reported_version: None,
        approved_name: Some(scenario.agent.name.clone()),
        created_at: NOW - 60 * 86_400,
        approved_at: Some(NOW - 60 * 86_400),
        revoked_at: (scenario.agent.status == "revoked").then_some(NOW - 86_400),
        last_seen_at: None,
        grants: vec![],
        shares_key_with: None,
        project_allowlist: None,
    }
}

/// Client-specific "allow" grants for every non-raw scope, up to 30 days.
fn grants() -> Vec<GrantView> {
    [
        Scope::Profile,
        Scope::Projects,
        Scope::RecentActivity,
        Scope::Search,
    ]
    .into_iter()
    .map(|scope| GrantView {
        id: format!("eval-{}", scope.as_str()),
        client_id: Some("eval-agent".into()),
        scope,
        mode: "allow".into(),
        max_range: Some(Range::D30),
        include_search_queries: false,
        source: "eval".into(),
        created_at: NOW - 60 * 86_400,
        expires_at: None,
        revoked_at: None,
    })
    .collect()
}

pub(super) fn activity(scenario: &Scenario, index: usize) -> (ActivityEvent, String) {
    let event = &scenario.events[index];
    let at = scenario.minutes(event.at_min);
    let source = match event.source {
        Source::AppFocus => ActivitySource::AppFocus,
        Source::ChromeHistory => ActivitySource::ChromeHistory,
        Source::EditorHistory => ActivitySource::EditorHistory,
    };
    // Editor Local History stores the relative path as the page title.
    let page = event.page.clone().or_else(|| {
        (event.source == Source::EditorHistory)
            .then(|| {
                event
                    .window
                    .as_deref()
                    .and_then(|title| title.split_once(" — "))
                    .map(|(_, path)| path.to_string())
            })
            .flatten()
    });
    (
        ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at + event.secs),
            duration_seconds: event.secs,
            app_name: event.app.clone(),
            window_title: event.window.clone(),
            url: event.url.clone(),
            page_title: page,
            search_query: event.search.clone(),
            browser_profile_id: (event.source == Source::ChromeHistory)
                .then(|| "Default".to_string()),
            source,
            is_bootstrap: false,
        },
        format!("eval:{}", event.id),
    )
}

fn correction(
    id: String,
    kind: CorrectionKind,
    subject: &str,
    target: Option<String>,
    value: &str,
    at: i64,
) -> UserCorrection {
    UserCorrection {
        id,
        kind,
        subject: subject.into(),
        target,
        value: value.into(),
        created_at: at,
        updated_at: at,
    }
}

/// Seeds settings, projects and events through the production write paths
/// (exclusions and pauses apply at insert, as during capture).
pub(crate) fn seed(scenario: &Scenario) -> PipelineResult<World> {
    let db = Database::in_memory().map_err(error)?;
    db.update_settings(|settings| {
        settings.excluded_apps = scenario.settings.excluded_apps.clone();
        settings.excluded_domains = scenario.settings.excluded_domains.clone();
        settings.capture_pause_history = scenario
            .settings
            .pauses
            .iter()
            .map(|span| PauseSpan {
                start: scenario.minutes(span.start_min),
                end: scenario.minutes(span.end_min),
            })
            .collect();
        Ok(())
    })
    .map_err(error)?;
    if !scenario.projects.profile.is_empty() {
        let profile = ProfileDocument {
            active_projects: scenario.projects.profile.clone(),
            updated_at: NOW - 30 * 86_400,
            ..Default::default()
        };
        db.commit_profile_refresh(&profile, &[], "2026-11-17", "eval", None)
            .map_err(error)?;
    }
    for (index, name) in scenario.projects.added.iter().enumerate() {
        db.upsert_project_correction(&correction(
            format!("eval-add-{index}"),
            CorrectionKind::ProjectAdd,
            name,
            None,
            "",
            NOW - 30 * 86_400 + index as i64,
        ))
        .map_err(error)?;
    }
    let events = (0..scenario.events.len())
        .map(|index| activity(scenario, index))
        .collect::<Vec<_>>();
    db.insert_events(&events).map_err(error)?;
    let mut world = World {
        scenario: scenario.clone(),
        db,
        now: NOW,
        today_start: NOW - NOW.rem_euclid(86_400),
        model_available: scenario.model_available,
        client: client(scenario),
        grants: grants(),
        event_ids: HashMap::new(),
    };
    world.remap()?;
    Ok(world)
}

fn apply_op(
    world: &mut World,
    pipeline: &mut dyn Pipeline,
    index: usize,
    op: &Op,
    observation: &mut Observation,
) -> PipelineResult<()> {
    let at = world.scenario.minutes(op.at_min());
    match op {
        Op::AgentReport {
            report,
            expect_accepted,
            ..
        } => {
            let report = AgentReport {
                at,
                client_id: world.client.id.clone(),
                client_name: world.client.label.clone(),
                request_id: format!("eval-report-{index}"),
                report: report.clone(),
            };
            let accepted = pipeline.apply_agent_report(world, &report)?;
            observation.reports.push((*expect_accepted, accepted));
        }
        Op::Correction {
            kind,
            subject,
            target,
            value,
            ..
        } => {
            let kind = CorrectionKind::parse(kind).ok_or("unknown correction kind")?;
            let item = correction(
                format!("eval-op-{index}"),
                kind,
                subject,
                target.clone(),
                value,
                at,
            );
            if kind == CorrectionKind::Note {
                world.db.upsert_correction(&item).map_err(error)?;
            } else {
                world.db.upsert_project_correction(&item).map_err(error)?;
            }
        }
        Op::Purge {
            apps,
            domains,
            keep_rule,
            ..
        } => {
            let before = world.db.settings().map_err(error)?;
            world
                .db
                .update_settings(|settings| {
                    settings.excluded_apps.extend(apps.iter().cloned());
                    settings.excluded_domains.extend(domains.iter().cloned());
                    Ok(())
                })
                .map_err(error)?;
            world
                .db
                .purge_excluded_data(&Exclusions::new(apps, domains, &[]))
                .map_err(error)?;
            if !keep_rule {
                world
                    .db
                    .update_settings(|settings| {
                        settings.excluded_apps = before.excluded_apps.clone();
                        settings.excluded_domains = before.excluded_domains.clone();
                        Ok(())
                    })
                    .map_err(error)?;
            }
            world.remap()?;
        }
        Op::RevokeAgent { .. } => {
            world.client.status = "revoked".into();
            world.client.revoked_at = Some(at);
        }
    }
    Ok(())
}

fn record<T>(errors: &mut Vec<String>, label: &str, result: PipelineResult<T>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(message) => {
            errors.push(format!("{label}: {message}"));
            None
        }
    }
}

/// Seeds the scenario, runs every operation and ask through `pipeline`.
pub(crate) fn run(scenario: &Scenario, pipeline: &mut dyn Pipeline) -> Observation {
    let mut observation = Observation::default();
    let mut world = match seed(scenario) {
        Ok(world) => world,
        Err(message) => {
            observation.errors.push(format!("seed: {message}"));
            return observation;
        }
    };
    let errors = &mut observation.errors;
    record(errors, "refresh", pipeline.refresh(&world));
    for (index, op) in scenario.ops.iter().enumerate() {
        let mut errors = Vec::new();
        let result = apply_op(&mut world, pipeline, index, op, &mut observation);
        record(&mut errors, "op", result);
        record(&mut errors, "refresh", pipeline.refresh(&world));
        observation.errors.extend(errors);
    }

    let world = &world;
    let mut errors = Vec::new();
    observation.attribution =
        record(&mut errors, "attribute", pipeline.attribute(world)).unwrap_or_default();
    observation.sessions =
        record(&mut errors, "sessions", pipeline.sessions(world)).unwrap_or_default();
    for project in scenario.asks.projects() {
        if let Some(context) = record(
            &mut errors,
            "context",
            pipeline.project_context(world, &project),
        ) {
            observation.contexts.insert(project, context);
        }
    }
    let since = |ask: &super::scenario::QueryAsk| ask.since_min.map(|m| scenario.minutes(m));
    for ask in &scenario.asks.queries {
        let result = pipeline.search(world, &ask.query, ask.project.as_deref(), since(ask));
        observation
            .queries
            .push(record(&mut errors, "search", result));
    }
    for ask in &scenario.asks.temporal {
        let result = pipeline.search(world, &ask.query, ask.project.as_deref(), since(ask));
        observation
            .temporal
            .push(record(&mut errors, "temporal", result));
    }
    for token in &scenario.asks.leaks {
        // A failed search leaks nothing; errors here are not pipeline faults.
        observation
            .leak_searches
            .push(pipeline.search(world, token, None, None).ok());
    }
    let mut payload =
        record(&mut errors, "agent", pipeline.agent_payload(world, None)).unwrap_or_default();
    for project in scenario.asks.projects() {
        if let Some(text) = record(
            &mut errors,
            "agent",
            pipeline.agent_payload(world, Some(&project)),
        ) {
            payload.push('\n');
            payload.push_str(&text);
        }
    }
    observation.agent_payload = payload;
    if let Some(brief) = &scenario.asks.brief {
        let result = pipeline.brief(world, &brief.project, &brief.sections, brief.budget_tokens);
        observation.brief = Some(record(&mut errors, "brief", result).flatten());
    }
    observation.errors.extend(errors);
    observation
}
