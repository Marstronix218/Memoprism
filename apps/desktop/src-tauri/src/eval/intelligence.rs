//! The `crate::intelligence` pipeline as a [`Pipeline`], built only from the
//! production entry points the app, the scheduler and MCP use:
//!
//! - refresh: `intelligence::refresh_sessions` then `summarize_tick`, both
//!   exactly as the scheduler tick runs them, with the model **unavailable**
//!   (`UnavailableModel`). No scenario sets `model_available: true`
//!   explicitly, so no model-backed variant is part of the numbers.
//! - attribution: stored `work_session_events`. `direct` and `contextual`
//!   members get the session's project; `interruption` members and members of
//!   unassigned (residual) sessions get none; events in no session get none.
//! - sessions: each stored session's direct and contextual members (the
//!   evidence production counts as the session's work). Interruptions are
//!   recorded but not attributed, so they are left out of the group and score
//!   as singletons.
//! - project context: `understanding::project_understanding(.., Purpose::Ui)`
//!   (what Now/Memory render). Every claim Memoprism states (recap, narrative,
//!   objective, decisions, open/stale items, progress, history, uncertainties)
//!   is a statement; session views and resources are evidence; objective,
//!   decisions, open, stale, history and completed progress are items.
//! - search: the Tauri `search_work` path (`commands::search_work_project`
//!   with a project, `search_work_local` without). An explicit `since` goes
//!   through `understanding::search_project_since`, the function
//!   `search_work_project` wraps.
//! - agent payload: `consent::evaluate` then `serve::serve_project_at` for
//!   `get_project_context` (plus `get_profile` and `get_projects` for the
//!   unfocused call), the hub's read path at a fixed time.
//! - agent reports: the hub's `report_project_update` path at the report's
//!   time: wire argument validation (`catalog::parse_arguments`),
//!   `consent::evaluate` on scope `project_updates`, then
//!   `memory_store::apply_agent_report` with the identity the hub derives.
//!   The agent holds a client-specific `project_updates` allow rule (what the
//!   user sets in Edit sharing); revocation is decided by the real consent
//!   check, never by the scenario's `expect_accepted`.
//! - brief: `project_understanding(.., Purpose::Brief)` + `render_brief`, as
//!   the Tauri `get_project_brief` command (budget clamped the same way).
//!
//! The hub itself is not driven: it stamps everything with the wall clock,
//! which would break the fixed-time evaluation. Its authorization and storage
//! steps are called directly at the scenario's time instead.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::{
    exclusions::Exclusions,
    intelligence::{
        self,
        memory_store::{
            apply_agent_report, AgentIdentity, AgentReport as StoredReport, Provenance,
        },
        sessions::{session_members, sessions_between, Attribution},
        understanding::{
            project_understanding, render_brief, search_project_since, ProjectUnderstanding,
            Purpose, UnderstandingItem,
        },
    },
    mcp::{
        catalog::{parse_arguments, Range, Scope, ToolName},
        consent::{evaluate, CallAsk, GrantView, Verdict},
        serve::serve_project_at,
    },
    model::UnavailableModel,
};

use super::{
    harness::{AgentReport, Pipeline, PipelineResult, World},
    metrics::{ContextItem, ProjectContext},
};

pub(crate) struct IntelligencePipeline;

/// Same bounds as `commands::get_project_brief`.
const MIN_BRIEF_BUDGET_TOKENS: usize = 150;
const MAX_BRIEF_BUDGET_TOKENS: usize = 8_000;

fn error(value: impl std::fmt::Display) -> String {
    value.to_string()
}

fn rules(world: &World) -> PipelineResult<Exclusions> {
    Ok(Exclusions::from_settings(
        &world.db.settings().map_err(error)?,
    ))
}

/// The rule the user creates in Edit sharing to let this agent write project
/// updates: client-specific, rangeless, not from the setup wizard.
fn project_updates_grant(world: &World) -> GrantView {
    GrantView {
        id: "eval-project_updates".into(),
        client_id: Some(world.client.id.clone()),
        scope: Scope::ProjectUpdates,
        mode: "allow".into(),
        max_range: None,
        include_search_queries: false,
        source: "user".into(),
        created_at: world.now - 60 * 86_400,
        expires_at: None,
        revoked_at: None,
    }
}

fn item_line(item: &UnderstandingItem) -> String {
    format!(
        "{} ({}, {}): {}",
        item.kind.as_str(),
        item.status,
        item.provenance.as_str(),
        item.text
    )
}

fn context_item(item: &UnderstandingItem) -> ContextItem {
    ContextItem {
        kind: item.kind.as_str().into(),
        status: item.status.clone(),
        text: item.text.clone(),
    }
}

/// What Now/Memory show for a project, split into claims, evidence and items.
fn render_context(u: &ProjectUnderstanding) -> ProjectContext {
    let mut statements = Vec::new();
    statements.extend(u.recap.iter().map(|s| s.text.clone()));
    statements.extend(u.narrative.iter().map(|s| s.text.clone()));
    for item in u
        .objective
        .iter()
        .chain(&u.decisions)
        .chain(&u.open)
        .chain(&u.stale)
        .chain(&u.history)
    {
        statements.push(item_line(item));
    }
    for progress in &u.progress {
        let by = match (progress.provenance, &progress.source_agent_name) {
            (Provenance::AgentReported, Some(agent)) => format!(" (reported by {agent})"),
            (provenance, _) => format!(" ({})", provenance.as_str()),
        };
        statements.push(format!("{}{by}", progress.text));
    }
    statements.extend(u.uncertainties.iter().cloned());

    let mut evidence = Vec::new();
    for session in &u.sessions {
        evidence.push(session.headline.clone());
        evidence.extend(session.narrative.iter().cloned());
        evidence.extend(session.files.iter().cloned());
        evidence.extend(session.pages.iter().cloned());
        evidence.extend(session.searches.iter().cloned());
    }
    for resource in &u.resources {
        evidence.extend(
            [
                Some(resource.label.clone()),
                resource.detail.clone(),
                resource.url.clone(),
            ]
            .into_iter()
            .flatten(),
        );
    }
    evidence.extend(u.based_on.samples.iter().cloned());

    let mut items = u
        .objective
        .iter()
        .chain(&u.decisions)
        .chain(&u.open)
        .chain(&u.stale)
        .chain(&u.history)
        .map(context_item)
        .collect::<Vec<_>>();
    // Completed memory items surface as progress entries with their item id.
    items.extend(
        u.progress
            .iter()
            .filter(|progress| progress.item_id.is_some())
            .map(|progress| ContextItem {
                kind: "completed".into(),
                status: "recorded".into(),
                text: progress.text.clone(),
            }),
    );
    ProjectContext {
        statements: statements.join("\n"),
        evidence: evidence.join("\n"),
        items: Some(items),
    }
}

/// Brief section names as a user would pick them → `render_brief` ids.
fn brief_section_id(name: &str) -> Option<&'static str> {
    match name.trim().to_lowercase().as_str() {
        "current focus" | "where you left off" | "current work" => Some("current_work"),
        "open items" => Some("outstanding"),
        "recently resolved" | "recent progress" => Some("recent_progress"),
        "sources" | "files and sources" | "resources" => Some("resources"),
        "decisions" => Some("decisions"),
        "objective" => Some("objective"),
        "uncertainties" => Some("uncertainties"),
        _ => None,
    }
}

impl IntelligencePipeline {
    /// One MCP read through the hub's consent check and serve path.
    fn mcp(world: &World, tool: ToolName, project: Option<&str>) -> PipelineResult<Option<Value>> {
        let mut arguments = serde_json::Map::new();
        if tool == ToolName::GetProjectContext {
            arguments.insert("range".into(), json!(Range::D30));
            if let Some(project) = project {
                arguments.insert("project".into(), json!(project));
            }
        }
        let args = parse_arguments(tool, &Value::Object(arguments))?;
        let ask = CallAsk {
            tool,
            scope: tool.scope(),
            range: args.range,
            query: args.query.clone(),
            limit: args.limit,
        };
        let settings = world.db.settings().map_err(error)?;
        let verdict = evaluate(
            Some(&world.client),
            world.client.approved_name.as_deref().unwrap_or(""),
            &ask,
            &world.grants,
            &world.db.mcp_requests().map_err(error)?,
            settings.agent_sharing_paused,
            world.now,
        );
        let Verdict::Allow { search_queries, .. } = verdict else {
            return Ok(None);
        };
        let served = serve_project_at(
            &world.db,
            &ask,
            args.project.as_deref(),
            search_queries,
            &world.client,
            &world.grants,
            world.now,
        )
        .map_err(error)?;
        Ok(Some(served.content))
    }
}

impl Pipeline for IntelligencePipeline {
    fn name(&self) -> &'static str {
        "intelligence"
    }

    fn refresh(&mut self, world: &World) -> PipelineResult<()> {
        intelligence::refresh_sessions(&world.db, world.now).map_err(error)?;
        intelligence::summarize_tick(
            &world.db,
            &UnavailableModel,
            world.now,
            intelligence::SESSION_SUMMARIES_PER_TICK,
        )
        .map_err(error)?;
        Ok(())
    }

    fn attribute(&self, world: &World) -> PipelineResult<BTreeMap<String, Option<String>>> {
        let mut attribution = world
            .event_ids
            .values()
            .map(|id| (id.clone(), None))
            .collect::<BTreeMap<_, _>>();
        for session in sessions_between(&world.db, 0, world.now).map_err(error)? {
            let project = session
                .project_key
                .as_ref()
                .and(session.project_name.clone());
            for member in session_members(&world.db, &session.id).map_err(error)? {
                let Some(id) = world.scenario_id(Some(member.event_id)) else {
                    continue;
                };
                let attributed = match member.attribution {
                    Attribution::Direct | Attribution::Contextual => project.clone(),
                    Attribution::Interruption => None,
                };
                attribution.insert(id.to_string(), attributed);
            }
        }
        Ok(attribution)
    }

    fn sessions(&self, world: &World) -> PipelineResult<Vec<Vec<String>>> {
        let mut groups = Vec::new();
        for session in sessions_between(&world.db, 0, world.now).map_err(error)? {
            let group = session_members(&world.db, &session.id)
                .map_err(error)?
                .into_iter()
                .filter(|member| member.attribution != Attribution::Interruption)
                .filter_map(|member| world.scenario_id(Some(member.event_id)))
                .map(str::to_string)
                .collect::<Vec<_>>();
            if !group.is_empty() {
                groups.push(group);
            }
        }
        Ok(groups)
    }

    fn project_context(&self, world: &World, project: &str) -> PipelineResult<ProjectContext> {
        let rules = rules(world)?;
        Ok(
            project_understanding(&world.db, &rules, project, world.now, Purpose::Ui)
                .map_err(error)?
                .map(|understanding| render_context(&understanding))
                .unwrap_or_default(),
        )
    }

    fn search(
        &self,
        world: &World,
        query: &str,
        project: Option<&str>,
        since: Option<i64>,
    ) -> PipelineResult<String> {
        let lines = match (project, since) {
            (None, _) => {
                crate::commands::search_work_local(&world.db, query, world.today_start, world.now)
                    .map_err(error)?
                    .hits
                    .into_iter()
                    .map(|hit| (hit.title, hit.detail, hit.url, hit.app_name))
                    .collect::<Vec<_>>()
            }
            (Some(project), None) => {
                crate::commands::search_work_project(&world.db, query, project, world.now)
                    .map_err(error)?
                    .hits
                    .into_iter()
                    .map(|hit| (hit.title, hit.detail, hit.url, hit.app_name))
                    .collect()
            }
            (Some(project), Some(since)) => {
                let rules = rules(world)?;
                search_project_since(&world.db, &rules, project, query, Some(since), world.now)
                    .map_err(error)?
                    .ok_or_else(|| format!("unknown project {project}"))?
                    .hits
                    .into_iter()
                    .map(|hit| (hit.title, hit.detail, hit.url, hit.app_name))
                    .collect()
            }
        };
        Ok(lines
            .into_iter()
            .map(|(title, detail, url, app)| {
                [Some(title), detail, url, app]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" | ")
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }

    fn agent_payload(&self, world: &World, project: Option<&str>) -> PipelineResult<String> {
        let calls = match project {
            None => vec![
                (ToolName::GetProfile, None),
                (ToolName::GetProjects, None),
                (ToolName::GetProjectContext, None),
            ],
            Some(project) => vec![(ToolName::GetProjectContext, Some(project))],
        };
        let mut out = Vec::new();
        for (tool, project) in calls {
            if let Some(payload) = Self::mcp(world, tool, project)? {
                out.push(payload.to_string());
            }
        }
        Ok(out.join("\n"))
    }

    fn apply_agent_report(&mut self, world: &World, report: &AgentReport) -> PipelineResult<bool> {
        let spec = &report.report;
        let mut arguments = serde_json::Map::new();
        arguments.insert("project".into(), json!(spec.project));
        if let Some(summary) = &spec.summary {
            arguments.insert("summary".into(), json!(summary));
        }
        for (key, list) in [
            ("completed", &spec.completed),
            ("decisions", &spec.decisions),
            ("open_items", &spec.open_items),
            ("resolved", &spec.resolved),
        ] {
            if !list.is_empty() {
                arguments.insert(key.into(), json!(list));
            }
        }
        let tool = ToolName::ReportProjectUpdate;
        let args = parse_arguments(tool, &Value::Object(arguments))?;
        let ask = CallAsk {
            tool,
            scope: tool.scope(),
            range: args.range,
            query: args.query.clone(),
            limit: args.limit,
        };
        let mut grants = world.grants.clone();
        grants.push(project_updates_grant(world));
        let settings = world.db.settings().map_err(error)?;
        let verdict = evaluate(
            Some(&world.client),
            world.client.approved_name.as_deref().unwrap_or(""),
            &ask,
            &grants,
            &world.db.mcp_requests().map_err(error)?,
            settings.agent_sharing_paused,
            report.at,
        );
        if !matches!(verdict, Verdict::Allow { .. }) {
            return Ok(false);
        }
        let Some(body) = args.report else {
            return Err("validated report missing".into());
        };
        // `ConsentHub::store_report`: identity from the approved client only.
        let agent = AgentIdentity {
            client_id: world.client.id.clone(),
            client_name: crate::redaction::external_text(
                world
                    .client
                    .approved_name
                    .as_deref()
                    .unwrap_or(&world.client.label),
                120,
            ),
        };
        let stored = StoredReport {
            summary: body.summary,
            completed: body.completed,
            decisions: body.decisions,
            open_items: body.open_items,
            resolved: body.resolved,
            constraints: body.constraints,
        };
        match apply_agent_report(
            &world.db,
            &agent,
            &body.project,
            &stored,
            &report.request_id,
            report.at,
        ) {
            Ok(outcome) => Ok(!outcome.duplicate),
            // The hub answers InvalidArguments: nothing is stored.
            Err(crate::error::AppError::InvalidInput(_)) => Ok(false),
            Err(other) => Err(other.to_string()),
        }
    }

    fn brief(
        &self,
        world: &World,
        project: &str,
        sections: &[String],
        budget_tokens: usize,
    ) -> PipelineResult<Option<String>> {
        let rules = rules(world)?;
        let mut ids = vec!["project".to_string()];
        for id in sections.iter().filter_map(|name| brief_section_id(name)) {
            if !ids.iter().any(|known| known == id) {
                ids.push(id.into());
            }
        }
        let budget = budget_tokens.clamp(MIN_BRIEF_BUDGET_TOKENS, MAX_BRIEF_BUDGET_TOKENS);
        Ok(
            project_understanding(&world.db, &rules, project, world.now, Purpose::Brief)
                .map_err(error)?
                .map(|understanding| render_brief(&understanding, Some(&ids), budget).markdown),
        )
    }
}
