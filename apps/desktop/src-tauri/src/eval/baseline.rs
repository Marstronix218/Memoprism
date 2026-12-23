//! The current implementation as a [`Pipeline`]: only existing production code.
//!
//! - attribution: `commands::dashboard_threads` (the Now/Threads grouping over
//!   `work_threads::build_threads`, with the same topic preparation and
//!   exclusion/Hushprism-app filtering as `dashboard_to_ui`),
//! - sessions: `agent::normalize::normalize_events` + `split_sessions`
//!   (20-minute gap, cross-project); events map to the session whose time span
//!   contains them because steps carry no event ids,
//! - project context: the project's dashboard thread JSON (what Now receives)
//!   plus MCP `get_projects` and `search_context(project)` payloads,
//! - search: `commands::search_work_local` (no project scope, no `since`),
//! - agent payload: MCP payloads through `consent::evaluate` + `serve::serve_at`,
//! - agent reports and briefs: unsupported (no ingestion path, brief is TS-only).

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use crate::{
    agent::normalize::{normalize_events, split_sessions},
    exclusions::Exclusions,
    mcp::{
        catalog::{Range, ToolName},
        consent::{evaluate, CallAsk, Verdict},
        serve::serve_at,
    },
    models::{ActivityEvent, HistoryRequest},
};

use super::{
    harness::{AgentReport, Pipeline, PipelineResult, World},
    metrics::ProjectContext,
};

const WINDOW_SECONDS: i64 = 30 * 86_400;

pub(crate) struct BaselinePipeline;

fn error(value: impl std::fmt::Display) -> String {
    value.to_string()
}

/// String leaves of a JSON value, in document order.
fn strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| strings(item, out)),
        Value::Object(map) => map.values().for_each(|item| strings(item, out)),
        _ => {}
    }
}

fn flatten(value: &Value) -> String {
    let mut out = Vec::new();
    strings(value, &mut out);
    out.join("\n")
}

fn same_name(left: &str, right: &str) -> bool {
    left.trim().eq_ignore_ascii_case(right.trim())
}

impl BaselinePipeline {
    /// The 30-day history Now's longer dashboard reads, newest first.
    fn history(world: &World) -> PipelineResult<Vec<ActivityEvent>> {
        let mut events = Vec::new();
        loop {
            let page = world
                .db
                .history(&HistoryRequest {
                    start_at: world.now - WINDOW_SECONDS,
                    end_at: world.now,
                    search: None,
                    source: None,
                    limit: Some(1_000),
                    offset: Some(events.len() as u32),
                })
                .map_err(error)?;
            let done = page.len() < 1_000;
            events.extend(page);
            if done {
                return Ok(events);
            }
        }
    }

    /// `dashboard_to_ui`'s thread computation for the 30-day range at `now`.
    fn threads(world: &World) -> PipelineResult<Vec<Value>> {
        let settings = world.db.settings().map_err(error)?;
        let rules = Exclusions::from_settings(&settings);
        let history = Self::history(world)?
            .into_iter()
            .filter(|event| {
                !rules.matches_event(event)
                    && !crate::platform::is_hushprism_app(&event.app_name, None)
            })
            .collect::<Vec<_>>();
        let recommendations = world.db.recommendations(false).map_err(error)?;
        // No editor workspace scan: it reads the host machine's editors.
        crate::commands::dashboard_threads(
            &world.db,
            &settings,
            &rules,
            world.now,
            &history,
            &HashMap::new(),
            &recommendations,
        )
        .map_err(error)
    }

    /// MCP payload for one tool, after the same consent check the hub runs.
    fn mcp(world: &World, tool: ToolName, query: Option<&str>) -> PipelineResult<Option<Value>> {
        let ranged = matches!(
            tool,
            ToolName::GetRecentActivity | ToolName::SearchContext | ToolName::GetRawActivity
        );
        let ask = CallAsk {
            tool,
            scope: tool.scope(),
            range: ranged.then_some(Range::D30),
            query: query.map(str::to_string),
            limit: 200,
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
        let served = serve_at(
            &world.db,
            &ask,
            search_queries,
            &world.client,
            &world.grants,
            world.now,
        )
        .map_err(error)?;
        Ok(Some(served.content))
    }
}

impl Pipeline for BaselinePipeline {
    fn name(&self) -> &'static str {
        "baseline"
    }

    fn refresh(&mut self, _world: &World) -> PipelineResult<()> {
        Ok(())
    }

    fn attribute(&self, world: &World) -> PipelineResult<BTreeMap<String, Option<String>>> {
        let mut attribution = world
            .event_ids
            .values()
            .map(|id| (id.clone(), None))
            .collect::<BTreeMap<_, _>>();
        for thread in Self::threads(world)? {
            let title = thread["title"].as_str().unwrap_or_default().to_string();
            for event in thread["events"].as_array().into_iter().flatten() {
                let row = event["id"].as_str().and_then(|id| id.parse::<i64>().ok());
                if let Some(id) = world.scenario_id(row) {
                    attribution.insert(id.to_string(), Some(title.clone()));
                }
            }
        }
        Ok(attribution)
    }

    fn sessions(&self, world: &World) -> PipelineResult<Vec<Vec<String>>> {
        let settings = world.db.settings().map_err(error)?;
        let history = Self::history(world)?;
        let spans = split_sessions(normalize_events(&history, &settings))
            .into_iter()
            .filter_map(|steps| {
                let start = steps.iter().map(|step| step.started_at).min()?;
                let end = steps.iter().map(|step| step.ended_at).max()?;
                Some((start, end))
            })
            .collect::<Vec<_>>();
        let mut groups = vec![Vec::new(); spans.len()];
        for event in &history {
            let Some(id) = world.scenario_id(event.id) else {
                continue;
            };
            if let Some(index) = spans
                .iter()
                .position(|(start, end)| *start <= event.occurred_at && event.occurred_at <= *end)
            {
                groups[index].push(id.to_string());
            }
        }
        groups.retain(|group| !group.is_empty());
        Ok(groups)
    }

    fn project_context(&self, world: &World, project: &str) -> PipelineResult<ProjectContext> {
        let mut context = ProjectContext::default();
        if let Some(thread) = Self::threads(world)?.into_iter().find(|thread| {
            thread["title"]
                .as_str()
                .is_some_and(|t| same_name(t, project))
        }) {
            context.statements = ["title", "status", "summary", "nextMove"]
                .iter()
                .filter_map(|key| thread[*key].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            context.evidence = flatten(&thread["events"]);
        }
        for payload in [
            Self::mcp(world, ToolName::GetProjects, None)?,
            Self::mcp(world, ToolName::SearchContext, Some(project))?,
        ]
        .into_iter()
        .flatten()
        {
            context.evidence.push('\n');
            context.evidence.push_str(&flatten(&payload));
        }
        Ok(context)
    }

    fn search(
        &self,
        world: &World,
        query: &str,
        _project: Option<&str>,
        _since: Option<i64>,
    ) -> PipelineResult<String> {
        let result =
            crate::commands::search_work_local(&world.db, query, world.today_start, world.now)
                .map_err(error)?;
        Ok(result
            .hits
            .iter()
            .map(|hit| {
                [
                    Some(hit.title.as_str()),
                    hit.detail.as_deref(),
                    hit.url.as_deref(),
                    hit.app_name.as_deref(),
                ]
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
                (ToolName::GetRecentActivity, None),
            ],
            Some(project) => vec![(ToolName::SearchContext, Some(project))],
        };
        let mut out = Vec::new();
        for (tool, query) in calls {
            if let Some(payload) = Self::mcp(world, tool, query)? {
                out.push(payload.to_string());
            }
        }
        Ok(out.join("\n"))
    }

    fn apply_agent_report(
        &mut self,
        _world: &World,
        _report: &AgentReport,
    ) -> PipelineResult<bool> {
        // No ingestion path exists: MCP is read-only.
        Ok(false)
    }

    fn brief(
        &self,
        _world: &World,
        _project: &str,
        _sections: &[String],
        _budget_tokens: usize,
    ) -> PipelineResult<Option<String>> {
        // The brief is built in TypeScript (lib/workRecap.ts); Rust has none.
        Ok(None)
    }
}
