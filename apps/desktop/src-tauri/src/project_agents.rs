//! Agent access seen from one project: who can read it and report on it,
//! turning read access on or off for one agent, and a preview of exactly
//! what an agent would receive from `get_project_context`.
//!
//! There is no second permission system here. Read access is the agent's
//! approval, its `projects` and `recent_activity` rules (managed on the
//! Agents page) and its project allowlist (the same one the Agents page
//! edits). Reporting is the client-specific `project_updates` rule. The
//! preview runs [`crate::mcp::hub::prepare_call`], the code path every MCP
//! call goes through, and stops before anything is written or sent.

use chrono::Utc;
use serde::Serialize;
use serde_json::{json, Value};

use crate::{
    db::Database,
    error::{AppError, AppResult},
    mcp::{
        catalog::{parse_arguments, Range, Scope, ToolName},
        consent::{evaluate, CallAsk, ClientView, GrantView, RequestView, Verdict},
        hub::{call_ask, prepare_call},
        serve::CONTEXT_BUDGET_TOKENS,
        wire::WireOutcome,
    },
    projects::project_key,
};

/// What one agent may do with one project.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectAgentAccess {
    pub client_id: String,
    pub label: String,
    pub kind: String,
    /// `pending`, `approved` or `revoked`.
    pub status: String,
    /// Approved, `projects` and `recent_activity` allowed (not expired, not
    /// denied), the allowlist covers the project and the project is active.
    pub can_read: bool,
    /// `can_read` and a `project_updates` rule the user made for this agent.
    pub can_report: bool,
    /// `all` (no allowlist), `listed` or `notListed`.
    pub allowlist: &'static str,
    /// Last `get_project_context` or `report_project_update` call about
    /// this project, from the audit log.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_requested_at: Option<i64>,
    /// Why the agent cannot read: `notApproved`, `sharingPaused`,
    /// `archived`, `notActive`, `notListed` or `needsPermission` (a rule
    /// is missing; it is managed on the Agents page).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_blocked_by: Option<&'static str>,
    /// Why the agent cannot report, when it can read: `needsPermission`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report_blocked_by: Option<&'static str>,
    /// The widest range the agent may read without asking.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_range: Option<Range>,
    /// This agent's approval requests waiting for the user.
    pub pending_requests: Vec<RequestView>,
}

/// What an agent would receive from `get_project_context` for one project.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentContextPreview {
    pub client_id: String,
    pub project_id: String,
    pub allowed: bool,
    /// Why the call would not be served (the MCP reason code).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub range: String,
    pub budget_tokens: usize,
    /// The exact text the agent would receive; empty when not allowed.
    pub text: String,
    pub included: Vec<String>,
    pub excluded: Vec<String>,
}

// ------------------------------------------------------------ references

/// The name of the active project whose registry id is `reference`, so an
/// agent may name a project by the id get_projects lists.
pub(crate) fn active_name_of_id(db: &Database, reference: &str) -> AppResult<Option<String>> {
    let reference = reference.trim();
    if !reference.starts_with("prj_") {
        return Ok(None);
    }
    Ok(crate::projects::resolved(db)?
        .active
        .into_iter()
        .find(|project| project.id == reference)
        .map(|project| project.name))
}

/// The id of the active project `reference` names (id, name or earlier
/// name) when `allowlist` (`None` = every project) covers it.
pub(crate) fn active_id_of_ref(
    db: &Database,
    reference: &str,
    allowlist: Option<&[String]>,
) -> AppResult<Option<String>> {
    let reference = reference.trim();
    let key = project_key(reference);
    Ok(crate::projects::resolved(db)?
        .active
        .into_iter()
        .find(|project| {
            project.id == reference
                || (!key.is_empty()
                    && std::iter::once(&project.name)
                        .chain(&project.aliases)
                        .any(|name| project_key(name) == key))
        })
        .filter(|project| crate::projects::allowlist_covers(allowlist, project))
        .map(|project| project.id))
}

// ------------------------------------------------------------ access

fn ask(tool: ToolName, range: Option<Range>) -> CallAsk {
    CallAsk {
        tool,
        scope: tool.scope(),
        range,
        query: None,
        limit: 0,
    }
}

/// The consent policy as it stands: rules, requests, pause, time.
struct Policy {
    grants: Vec<GrantView>,
    requests: Vec<RequestView>,
    paused: bool,
    now: i64,
}

impl Policy {
    fn read(db: &Database, now: i64) -> AppResult<Self> {
        Ok(Self {
            grants: db.mcp_grants()?,
            requests: db.mcp_requests()?,
            paused: db.settings()?.agent_sharing_paused,
            now,
        })
    }

    /// Whether `client` is allowed `ask` by a standing rule (a one-time
    /// approval does not count).
    fn standing(&self, client: &ClientView, ask: &CallAsk) -> bool {
        matches!(
            evaluate(
                Some(client),
                client.approved_name.as_deref().unwrap_or(""),
                ask,
                &self.grants,
                &self.requests,
                self.paused,
                self.now,
            ),
            Verdict::Allow { once: None, .. }
        )
    }

    /// The widest `get_project_context` range `client` may read without
    /// asking.
    fn widest_range(&self, client: &ClientView) -> Option<Range> {
        [Range::D30, Range::D7, Range::H24]
            .into_iter()
            .find(|range| self.standing(client, &ask(ToolName::GetProjectContext, Some(*range))))
    }
}

fn project_status(db: &Database, project_id: &str) -> AppResult<String> {
    db.conn()
        .query_row(
            "SELECT status FROM projects WHERE id=?1",
            [project_id],
            |row| row.get::<_, String>(0),
        )
        .map_err(|_| AppError::InvalidInput("That project no longer exists.".into()))
}

fn access_of(
    db: &Database,
    client: &ClientView,
    project_id: &str,
    status: &str,
    policy: &Policy,
) -> AppResult<ProjectAgentAccess> {
    let allowlist = match &client.project_allowlist {
        None => "all",
        Some(ids) if ids.iter().any(|id| id == project_id) => "listed",
        Some(_) => "notListed",
    };
    let max_range = policy.widest_range(client);
    let permitted =
        max_range.is_some() && policy.standing(client, &ask(ToolName::GetProjects, None));
    let read_blocked_by = if client.status != "approved" {
        Some("notApproved")
    } else if policy.paused {
        Some("sharingPaused")
    } else if status == "archived" {
        Some("archived")
    } else if status != "active" {
        Some("notActive")
    } else if allowlist == "notListed" {
        Some("notListed")
    } else if !permitted {
        Some("needsPermission")
    } else {
        None
    };
    let can_read = read_blocked_by.is_none();
    let reports = policy.standing(client, &ask(ToolName::ReportProjectUpdate, None));
    Ok(ProjectAgentAccess {
        client_id: client.id.clone(),
        label: client
            .approved_name
            .clone()
            .or_else(|| client.reported_name.clone())
            // One on another's key has a name that says so.
            .filter(|_| client.shares_key_with.is_none())
            .filter(|name| !name.trim().is_empty())
            .map(|name| crate::intelligence::memory_store::agent_display_name(&name))
            .unwrap_or_else(|| client.label.clone()),
        kind: client.kind.clone(),
        status: client.status.clone(),
        can_read,
        can_report: can_read && reports,
        allowlist,
        last_requested_at: db.mcp_last_project_request(&client.id, project_id)?,
        read_blocked_by,
        report_blocked_by: (can_read && !reports).then_some("needsPermission"),
        max_range,
        pending_requests: policy
            .requests
            .iter()
            .filter(|request| {
                request.client_id == client.id
                    && request.status == "pending"
                    && request.expires_at > policy.now
            })
            .cloned()
            .collect(),
    })
}

/// Every agent that is not revoked, with what it may do with the project.
pub(crate) fn agent_access(db: &Database, project_id: &str) -> AppResult<Vec<ProjectAgentAccess>> {
    let status = project_status(db, project_id)?;
    if status == "ignored" || status == "merged" {
        return Err(AppError::InvalidInput(
            "That project no longer exists.".into(),
        ));
    }
    let policy = Policy::read(db, Utc::now().timestamp())?;
    db.mcp_clients()?
        .iter()
        .filter(|client| client.status != "revoked")
        .map(|client| access_of(db, client, project_id, &status, &policy))
        .collect()
}

/// Lets `client_id` read the project or not, by editing the same allowlist
/// the Agents page edits. Never grants a rule: an agent without the
/// `projects` rule keeps `readBlockedBy: needsPermission`.
///
/// - On, with no allowlist (every project): nothing to do.
/// - Off, with no allowlist: the allowlist becomes every *currently* active
///   project except this one, so nothing widens; projects created later are
///   not shared with this agent until the user adds them.
///
/// Call under the MCP policy lock (`ConsentHub::with_policy_write`).
pub(crate) fn set_agent_read(
    db: &Database,
    project_id: &str,
    client_id: &str,
    allowed: bool,
) -> AppResult<ProjectAgentAccess> {
    let status = project_status(db, project_id)?;
    if !matches!(status.as_str(), "active" | "archived") {
        return Err(AppError::InvalidInput(
            "Only your projects can be shared with AI apps.".into(),
        ));
    }
    // Ids of deleted or merged projects grant nothing; drop them first so
    // the list below only holds current projects.
    db.mcp_prune_project_allowlists()?;
    let client = db
        .mcp_client(client_id)?
        .filter(|client| client.status != "revoked")
        .ok_or_else(|| AppError::InvalidInput("That AI app is no longer connected.".into()))?;
    let next = match (client.project_allowlist.clone(), allowed) {
        (None, true) => None,
        (None, false) => {
            let active = {
                let conn = db.conn();
                let mut statement =
                    conn.prepare("SELECT id FROM projects WHERE status='active' ORDER BY rowid")?;
                let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            Some(
                active
                    .into_iter()
                    .filter(|id| id != project_id)
                    .collect::<Vec<_>>(),
            )
        }
        (Some(ids), true) if ids.iter().any(|id| id == project_id) => None,
        (Some(mut ids), true) => {
            ids.push(project_id.to_string());
            Some(ids)
        }
        (Some(ids), false) if !ids.iter().any(|id| id == project_id) => None,
        (Some(ids), false) => Some(ids.into_iter().filter(|id| id != project_id).collect()),
    };
    if let Some(ids) = next {
        db.mcp_set_project_allowlist(client_id, Some(&ids), Utc::now().timestamp())?;
    }
    agent_access(db, project_id)?
        .into_iter()
        .find(|access| access.client_id == client_id)
        .ok_or_else(|| AppError::InvalidInput("That AI app is no longer connected.".into()))
}

// ------------------------------------------------------------ preview

/// Labels of what a served `get_project_context` package holds.
fn included_of(data: &Value, range: Range) -> Vec<String> {
    let has = |pointer: &str| {
        data.pointer(pointer).is_some_and(|value| match value {
            Value::Array(list) => !list.is_empty(),
            Value::Null => false,
            _ => true,
        })
    };
    let mut included = vec!["Project name and id".to_string()];
    if has("/about") {
        included.push("Your description of the project (user-authored)".into());
    }
    if has("/instructions") {
        included.push(
            "Your project instructions (user-authored, marked as not overriding the app's rules or permissions)"
                .into(),
        );
    }
    if has("/objective") {
        included.push("Current objective".into());
    }
    if has("/decisions") {
        included.push("Decisions and constraints, each with its provenance".into());
    }
    if has("/openItems") {
        included.push("Pending work and blockers".into());
    }
    if has("/lastSession")
        || has("/currentWork")
        || has("/recentProgress")
        || has("/changesSince/sessions")
    {
        included.push(format!(
            "Summaries of recent work within the last {}",
            range.as_str()
        ));
    }
    if has("/attachedResources/items") {
        included.push("Resources you chose to share with AI apps".into());
    }
    if has("/resources") {
        included.push("Labels of resources seen in this project's work".into());
    }
    if has("/uncertainties") {
        included.push("Uncertainties Memoprism flagged".into());
    }
    if has("/matches") {
        included.push("Items matching the task".into());
    }
    if has("/otherRecentProjects") {
        included.push("Names of other recently active projects this app may see".into());
    }
    included
}

fn excluded_of(data: &Value, search_queries: bool, truncated: bool) -> Vec<String> {
    let mut excluded = vec![
        "Raw activity (individual windows, pages and events)".to_string(),
        "Projects this app cannot see, and text naming them".into(),
        "Resources and notes you have not shared".into(),
        "Anything naming an excluded app or site".into(),
    ];
    if !search_queries {
        excluded.push("Searches and screen summaries (not allowed for this app)".into());
    }
    if truncated || data.get("truncated").is_some_and(|value| value == true) {
        excluded.push("Lower-priority items that did not fit the budget".into());
    }
    excluded
}

/// What `client_id` would receive from `get_project_context` for the project
/// right now, at the widest range it may read without asking (7d when it
/// may read none), with `task` if given. Uses [`prepare_call`], exactly as
/// an MCP call does, and stops there: no audit row, no one-time approval
/// used, no last-seen update, nothing sent.
pub(crate) fn preview_context(
    db: &Database,
    project_id: &str,
    client_id: &str,
    task: Option<&str>,
) -> AppResult<AgentContextPreview> {
    preview_context_at(db, project_id, client_id, task, Utc::now().timestamp())
}

pub(crate) fn preview_context_at(
    db: &Database,
    project_id: &str,
    client_id: &str,
    task: Option<&str>,
    now: i64,
) -> AppResult<AgentContextPreview> {
    project_status(db, project_id)?;
    let client = db
        .mcp_client(client_id)?
        .ok_or_else(|| AppError::InvalidInput("That AI app is no longer connected.".into()))?;
    let range = Policy::read(db, now)?
        .widest_range(&client)
        .unwrap_or(Range::D7);
    let mut arguments = json!({"project": project_id, "range": range.as_str()});
    if let Some(task) = task.map(str::trim).filter(|task| !task.is_empty()) {
        arguments["task"] = json!(task);
    }
    let args =
        parse_arguments(ToolName::GetProjectContext, &arguments).map_err(AppError::InvalidInput)?;
    let ask = call_ask(ToolName::GetProjectContext, &args);
    let prepared = prepare_call(
        db,
        Some(&client),
        client.approved_name.as_deref().unwrap_or(""),
        &ask,
        Some(&args),
        now,
    )?;
    let mut preview = AgentContextPreview {
        client_id: client.id.clone(),
        project_id: project_id.to_string(),
        allowed: false,
        reason: None,
        range: range.as_str().into(),
        budget_tokens: CONTEXT_BUDGET_TOKENS,
        text: String::new(),
        included: Vec::new(),
        excluded: Vec::new(),
    };
    let search_queries = match prepared.verdict {
        Verdict::Deny { reason } | Verdict::Pending { reason, .. } => {
            preview.reason = Some(reason.as_str().into());
            return Ok(preview);
        }
        Verdict::Allow { search_queries, .. } => search_queries,
    };
    match prepared.outcome {
        Some(WireOutcome::Ok {
            content, truncated, ..
        }) => {
            let data = &content["data"];
            if data
                .get("omitted")
                .and_then(Value::as_array)
                .is_some_and(|omitted| {
                    omitted
                        .iter()
                        .any(|scope| scope == Scope::Projects.as_str())
                })
            {
                // The call succeeds but carries no project content.
                preview.reason = Some("projects_not_granted".into());
                return Ok(preview);
            }
            preview.allowed = true;
            preview.included = included_of(data, range);
            preview.excluded = excluded_of(data, search_queries, truncated);
            preview.text = serde_json::to_string_pretty(&content)?;
        }
        // Archived, outside the allowlist, or unknown: refused alike.
        Some(WireOutcome::Error { .. }) => preview.reason = Some("project_not_shared".into()),
        _ => preview.reason = Some("unavailable".into()),
    }
    Ok(preview)
}

/// What an agent would receive from `get_profile` for one topic.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentProfilePreview {
    pub client_id: String,
    pub allowed: bool,
    /// Why the call would not be served (the MCP reason code).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The exact text the agent would receive; empty when not allowed.
    pub text: String,
}

/// What `client_id` would receive from `get_profile` right now, asking about
/// `topic` (or nothing in particular). Like [`preview_context`], it runs the
/// real call up to the answer and sends, records and uses up nothing.
pub(crate) fn preview_profile(
    db: &Database,
    client_id: &str,
    topic: Option<&str>,
) -> AppResult<AgentProfilePreview> {
    let client = db
        .mcp_client(client_id)?
        .ok_or_else(|| AppError::InvalidInput("That AI app is no longer connected.".into()))?;
    let mut arguments = json!({});
    if let Some(topic) = topic.map(str::trim).filter(|topic| !topic.is_empty()) {
        if !(2..=200).contains(&topic.chars().count()) {
            return Err(AppError::InvalidInput(
                "Write a topic of 2 to 200 characters.".into(),
            ));
        }
        arguments["query"] = json!(topic);
    }
    let args = parse_arguments(ToolName::GetProfile, &arguments).map_err(AppError::InvalidInput)?;
    let prepared = prepare_call(
        db,
        Some(&client),
        client.approved_name.as_deref().unwrap_or(""),
        &call_ask(ToolName::GetProfile, &args),
        Some(&args),
        Utc::now().timestamp(),
    )?;
    let mut preview = AgentProfilePreview {
        client_id: client.id,
        allowed: false,
        reason: None,
        text: String::new(),
    };
    match (prepared.verdict, prepared.outcome) {
        (Verdict::Deny { reason } | Verdict::Pending { reason, .. }, _) => {
            preview.reason = Some(reason.as_str().into());
        }
        (_, Some(WireOutcome::Ok { content, .. })) => {
            preview.allowed = true;
            preview.text = serde_json::to_string_pretty(&content)?;
        }
        _ => preview.reason = Some("unavailable".into()),
    }
    Ok(preview)
}

#[cfg(test)]
mod tests {
    //! Scenarios F and J: per-project agent access through the real MCP
    //! handler (`ConsentHub::handle`) and the in-app preview.
    use super::*;
    use crate::mcp::{
        consent::RequestKind,
        hub::{ApprovalNotifier, ConsentHub, UNKNOWN_PROJECT},
        store::{AuditFilter, GrantInput},
        wire::{ClientInfoWire, WireErrorCode, WireOp, WireRequest, WIRE_VERSION},
    };
    use crate::project_registry::{self as registry, ContextPatch, ProjectPatch};
    use std::{sync::Arc, time::Duration};

    struct Quiet;
    impl ApprovalNotifier for Quiet {
        fn request_created(&self, _: &RequestView) {}
    }

    struct Agent {
        id: String,
        token: String,
        name: &'static str,
    }

    fn hub() -> Arc<ConsentHub> {
        let db = Arc::new(Database::in_memory().unwrap());
        Arc::new(ConsentHub::new(db, Arc::new(Quiet)).with_wait(Duration::ZERO))
    }

    fn rule(scope: Scope, mode: &str, max_range: Option<Range>) -> GrantInput {
        GrantInput {
            scope,
            mode: mode.into(),
            max_range,
            include_search_queries: false,
            expires_at: None,
        }
    }

    #[test]
    fn a_profile_preview_is_the_exact_answer_and_uses_nothing_up() {
        let hub = hub();
        let claude = connect(&hub, "claude_code", "claude-code");
        let now = Utc::now().timestamp();
        for (text, category) in [
            ("Planning a trip to Tokyo", "plan"),
            ("Learning watercolor painting", "skill"),
        ] {
            crate::intelligence::personal_facts::insert_for_test(
                &hub.db,
                text,
                category,
                "confirmed",
                now,
            );
        }
        crate::intelligence::personal_facts::insert_for_test(
            &hub.db,
            "Collecting maps of Tokyo",
            "interest",
            "suggested",
            now,
        );

        // No permission for the profile: the preview says so and shows nothing.
        let denied = preview_profile(&hub.db, &claude.id, Some("Tokyo hotels")).unwrap();
        assert!(!denied.allowed && denied.text.is_empty());
        assert!(denied.reason.is_some());
        assert!(hub
            .db
            .mcp_requests()
            .unwrap()
            .iter()
            .all(|request| request.status != "pending"));

        hub.set_grant(Some(&claude.id), &rule(Scope::Profile, "allow", None))
            .unwrap();
        for topic in [Some("Tokyo hotels"), None] {
            let audited = allowed_rows(&hub, &claude.id);
            let preview = preview_profile(&hub.db, &claude.id, topic).unwrap();
            assert!(preview.allowed);
            assert_eq!(allowed_rows(&hub, &claude.id), audited);
            assert!(!preview.text.contains("Collecting maps"));
            assert!(!preview.text.contains("watercolor"));
            assert_eq!(preview.text.contains("trip to Tokyo"), topic.is_some());
            let arguments = topic.map_or(json!({}), |topic| json!({"query": topic}));
            let served = ok(call(&hub, &claude, "get_profile", arguments));
            assert_eq!(serde_json::to_string_pretty(&served).unwrap(), preview.text);
        }
        assert!(preview_profile(&hub.db, &claude.id, Some("x")).is_err());
        assert!(preview_profile(&hub.db, "nobody", None).is_err());
    }

    /// An approved agent with `projects`, `recent_activity` (7d) and
    /// `search` (7d) rules of its own.
    fn connect(hub: &ConsentHub, kind: &str, name: &'static str) -> Agent {
        let now = Utc::now().timestamp();
        let (client, token) = hub.create_client(kind, name, None, &[]).unwrap();
        hub.db.mcp_touch_client(&client.id, name, "1", now).unwrap();
        let (pending, _) = hub
            .db
            .mcp_pending_request(
                &client.id,
                RequestKind::Connect,
                &ask(ToolName::GetCapabilities, None),
                now,
            )
            .unwrap();
        hub.decide_request(&pending.id, "allow").unwrap();
        for (scope, range) in [
            (Scope::Projects, None),
            (Scope::RecentActivity, Some(Range::D7)),
            (Scope::Search, Some(Range::D7)),
        ] {
            hub.set_grant(Some(&client.id), &rule(scope, "allow", range))
                .unwrap();
        }
        Agent {
            id: client.id,
            token,
            name,
        }
    }

    fn call(hub: &ConsentHub, agent: &Agent, tool: &str, arguments: Value) -> WireOutcome {
        hub.handle(WireRequest {
            v: WIRE_VERSION,
            id: uuid::Uuid::new_v4().to_string(),
            token: Some(agent.token.clone()),
            client: ClientInfoWire {
                name: agent.name.into(),
                version: "1".into(),
                instance: "test".into(),
            },
            op: WireOp::Call {
                tool: tool.into(),
                arguments,
            },
        })
        .outcome
    }

    fn ok(outcome: WireOutcome) -> Value {
        match outcome {
            WireOutcome::Ok { content, .. } => content,
            other => panic!("expected ok, got {other:?}"),
        }
    }

    fn refused(outcome: WireOutcome) -> String {
        match outcome {
            WireOutcome::Error {
                code: WireErrorCode::InvalidArguments,
                message,
            } => message,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn listed(hub: &ConsentHub, agent: &Agent) -> Vec<String> {
        ok(call(hub, agent, "get_projects", json!({})))["data"]["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|project| project["id"].as_str().unwrap().to_string())
            .collect()
    }

    fn context(hub: &ConsentHub, agent: &Agent, project: &str) -> WireOutcome {
        call(
            hub,
            agent,
            "get_project_context",
            json!({ "project": project }),
        )
    }

    fn set_context(db: &Database, id: &str, about: &str, instructions: &str) {
        let current = registry::get_user_context(db, id).unwrap();
        registry::save_user_context(
            db,
            id,
            &ContextPatch {
                about: Some(about.into()),
                instructions: Some(instructions.into()),
                ..Default::default()
            },
            current.updated_at,
        )
        .unwrap();
    }

    /// Projects Atlas and Borealis, each with user context, one work session
    /// and activity naming it.
    fn world(hub: &ConsentHub) -> (String, String) {
        let db = &hub.db;
        let atlas = registry::create_project(db, "Atlas", None).unwrap().id;
        let borealis = registry::create_project(db, "Borealis", None).unwrap().id;
        set_context(
            db,
            &atlas,
            "Atlas is a typed configuration parser.",
            "Run cargo fmt before every commit.",
        );
        set_context(
            db,
            &borealis,
            "Borealis holds the confidential launch roadmap.",
            "Never mention the Borealis launch date.",
        );
        let now = Utc::now().timestamp();
        for (index, (app, title)) in [
            ("Code", "parser.rs — atlas"),
            ("Keynote", "Borealis launch roadmap"),
        ]
        .iter()
        .enumerate()
        {
            let event = crate::models::ActivityEvent {
                id: None,
                occurred_at: now - 500 + index as i64 * 100,
                ended_at: None,
                duration_seconds: 60,
                app_name: (*app).into(),
                window_title: Some((*title).into()),
                url: None,
                page_title: None,
                search_query: None,
                browser_profile_id: None,
                source: crate::models::ActivitySource::AppFocus,
                is_bootstrap: false,
            };
            db.insert_event(&event, &index.to_string()).unwrap();
        }
        let event_id = |app: &str| -> i64 {
            db.conn()
                .query_row(
                    "SELECT id FROM activity_events WHERE app_name=?1",
                    [app],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let (code, keynote) = (event_id("Code"), event_id("Keynote"));
        db.conn()
            .execute_batch(&format!(
                "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
                   facts_json,input_hash,updated_at)
                 VALUES('a','atlas','Atlas',{s},{e},'{{}}','h',1),
                       ('b','borealis','Borealis',{s},{e},'{{}}','h',1);
                 INSERT INTO work_session_events(session_id,event_id,attribution) VALUES
                   ('a',{code},'direct'),('b',{keynote},'direct');",
                s = now - 600,
                e = now - 50,
                code = code,
                keynote = keynote,
            ))
            .unwrap();
        (atlas, borealis)
    }

    fn allowed_rows(hub: &ConsentHub, client_id: &str) -> usize {
        hub.db
            .mcp_audit(&AuditFilter {
                client_id: Some(client_id.into()),
                decision: Some("allowed".into()),
                ..Default::default()
            })
            .unwrap()
            .len()
    }

    #[test]
    fn each_agent_receives_only_its_allowlisted_project() {
        let hub = hub();
        let (atlas, borealis) = world(&hub);
        let claude = connect(&hub, "claude_code", "Claude Code");
        let codex = connect(&hub, "codex", "Codex");
        hub.set_project_allowlist(&claude.id, Some(std::slice::from_ref(&atlas)))
            .unwrap();
        hub.set_project_allowlist(&codex.id, Some(std::slice::from_ref(&borealis)))
            .unwrap();

        assert_eq!(listed(&hub, &claude), vec![atlas.clone()]);
        assert_eq!(listed(&hub, &codex), vec![borealis.clone()]);

        // By id, by name, and without naming a project.
        for reference in [atlas.as_str(), "Atlas"] {
            let content = ok(context(&hub, &claude, reference));
            assert_eq!(content["data"]["project"]["projectId"], json!(atlas));
            assert!(!content.to_string().contains("Borealis"), "{content}");
        }
        let content = ok(call(&hub, &claude, "get_project_context", json!({})));
        assert_eq!(content["data"]["project"]["name"], "Atlas");
        let content = ok(context(&hub, &codex, &borealis));
        assert_eq!(content["data"]["project"]["name"], "Borealis");
        assert!(!content.to_string().contains("Atlas"), "{content}");

        // Another agent's project is refused like an unknown one.
        assert_eq!(refused(context(&hub, &claude, &borealis)), UNKNOWN_PROJECT);
        assert_eq!(refused(context(&hub, &claude, "Borealis")), UNKNOWN_PROJECT);
        assert_eq!(refused(context(&hub, &claude, "Nowhere")), UNKNOWN_PROJECT);

        // Search returns no Borealis activity to the Atlas agent.
        for query in ["Borealis", "roadmap", "launch"] {
            let content = ok(call(
                &hub,
                &claude,
                "search_context",
                json!({"query": query, "range": "7d"}),
            ));
            let text = content.to_string();
            assert!(
                !text.contains("Borealis") && !text.contains("Keynote"),
                "{text}"
            );
            assert_eq!(content["data"]["matchedEvents"], 0, "{text}");
        }
        let content = ok(call(
            &hub,
            &codex,
            "search_context",
            json!({"query": "roadmap", "range": "7d"}),
        ));
        assert_eq!(content["data"]["matchedEvents"], 1, "{content}");

        // Audit rows record the project the call was about, never a hidden one.
        let access = agent_access(&hub.db, &atlas).unwrap();
        let claude_access = access.iter().find(|a| a.client_id == claude.id).unwrap();
        let codex_access = access.iter().find(|a| a.client_id == codex.id).unwrap();
        assert!(claude_access.can_read && claude_access.last_requested_at.is_some());
        assert_eq!(claude_access.allowlist, "listed");
        assert!(!codex_access.can_read);
        assert_eq!(codex_access.read_blocked_by, Some("notListed"));
        assert_eq!(codex_access.last_requested_at, None);
        assert_eq!(
            agent_access(&hub.db, &borealis)
                .unwrap()
                .iter()
                .find(|a| a.client_id == claude.id)
                .unwrap()
                .last_requested_at,
            None
        );
    }

    #[test]
    fn preview_is_the_served_payload_without_side_effects() {
        let hub = hub();
        let (atlas, _) = world(&hub);
        let claude = connect(&hub, "claude_code", "Claude Code");
        hub.set_project_allowlist(&claude.id, Some(std::slice::from_ref(&atlas)))
            .unwrap();
        let task = "Refactor the parser error messages";
        // Both build at "now"; retry if a second boundary falls between them.
        let mut matched = false;
        for _ in 0..5 {
            let audited = allowed_rows(&hub, &claude.id);
            let seen = hub.db.mcp_client(&claude.id).unwrap().unwrap().last_seen_at;
            let preview = preview_context(&hub.db, &atlas, &claude.id, Some(task)).unwrap();
            assert!(preview.allowed, "{preview:?}");
            assert_eq!(preview.range, "7d");
            assert_eq!(preview.budget_tokens, CONTEXT_BUDGET_TOKENS);
            assert_eq!(allowed_rows(&hub, &claude.id), audited);
            assert_eq!(
                hub.db.mcp_client(&claude.id).unwrap().unwrap().last_seen_at,
                seen
            );
            let served = ok(call(
                &hub,
                &claude,
                "get_project_context",
                json!({"project": atlas, "range": "7d", "task": task}),
            ));
            if serde_json::to_string_pretty(&served).unwrap() == preview.text {
                matched = true;
                assert!(preview
                    .included
                    .iter()
                    .any(|label| label.contains("instructions")));
                assert!(preview
                    .excluded
                    .iter()
                    .any(|label| label.contains("not shared")));
                break;
            }
        }
        assert!(matched, "the preview never matched the served payload");

        // A one-time approval is shown as allowed but never used by a preview.
        hub.set_grant(
            Some(&claude.id),
            &rule(Scope::RecentActivity, "ask", Some(Range::D7)),
        )
        .unwrap();
        assert!(matches!(
            context(&hub, &claude, &atlas),
            WireOutcome::Pending { .. }
        ));
        let once = hub
            .db
            .mcp_requests()
            .unwrap()
            .into_iter()
            .find(|r| r.client_id == claude.id && r.status == "pending")
            .unwrap();
        hub.decide_request(&once.id, "allow_once").unwrap();
        let audited = allowed_rows(&hub, &claude.id);
        // No standing range, so the preview asks at the default 7d, which
        // the one-time approval covers.
        let preview = preview_context(&hub.db, &atlas, &claude.id, None).unwrap();
        assert!(preview.allowed, "{preview:?}");
        assert_eq!(allowed_rows(&hub, &claude.id), audited);
        let unused = |hub: &ConsentHub| {
            hub.db
                .mcp_requests()
                .unwrap()
                .into_iter()
                .find(|r| r.id == once.id)
                .unwrap()
                .consumed_at
                .is_none()
        };
        assert!(unused(&hub));
        ok(context(&hub, &claude, &atlas));
        assert!(!unused(&hub));

        // Not authorized: the MCP reason, and no text.
        let preview = preview_context(&hub.db, &atlas, &claude.id, None).unwrap();
        assert!(!preview.allowed);
        assert_eq!(preview.reason.as_deref(), Some("ask_each_time"));
        assert!(preview.text.is_empty() && preview.included.is_empty());
    }

    #[test]
    fn preview_leaves_a_stale_allowlist_untouched() {
        let hub = hub();
        let (atlas, _) = world(&hub);
        let claude = connect(&hub, "claude_code", "Claude Code");
        let stale = vec![atlas.clone(), "prj_deleted".to_string()];
        hub.db
            .conn()
            .execute(
                "UPDATE mcp_clients SET project_allowlist=?2 WHERE id=?1",
                rusqlite::params![claude.id, serde_json::to_string(&stale).unwrap()],
            )
            .unwrap();
        let preview = preview_context(&hub.db, &atlas, &claude.id, None).unwrap();
        assert!(preview.allowed, "{preview:?}");
        assert_eq!(
            hub.db
                .mcp_client(&claude.id)
                .unwrap()
                .unwrap()
                .project_allowlist,
            Some(stale)
        );
    }

    #[test]
    fn revoking_a_rule_or_the_allowlist_applies_on_the_next_call() {
        let hub = hub();
        let (atlas, _) = world(&hub);
        let claude = connect(&hub, "claude_code", "Claude Code");
        hub.set_project_allowlist(&claude.id, Some(std::slice::from_ref(&atlas)))
            .unwrap();
        ok(context(&hub, &claude, &atlas));

        hub.set_project_allowlist(&claude.id, Some(&[])).unwrap();
        assert_eq!(refused(context(&hub, &claude, &atlas)), UNKNOWN_PROJECT);
        assert!(listed(&hub, &claude).is_empty());

        // Through the project page: the same allowlist.
        let access = set_agent_read(&hub.db, &atlas, &claude.id, true).unwrap();
        assert!(access.can_read);
        ok(context(&hub, &claude, &atlas));
        set_agent_read(&hub.db, &atlas, &claude.id, false).unwrap();
        assert_eq!(refused(context(&hub, &claude, &atlas)), UNKNOWN_PROJECT);
        set_agent_read(&hub.db, &atlas, &claude.id, true).unwrap();
        ok(context(&hub, &claude, &atlas));

        // Revoking the projects rule: no project content on the next call.
        let projects_rule = hub
            .db
            .mcp_grants()
            .unwrap()
            .into_iter()
            .find(|g| g.client_id.as_deref() == Some(&claude.id) && g.scope == Scope::Projects)
            .unwrap();
        hub.revoke_grant(&projects_rule.id).unwrap();
        let content = ok(context(&hub, &claude, &atlas));
        assert_eq!(content["data"], json!({"omitted": ["projects"]}));
        assert!(matches!(
            call(&hub, &claude, "get_projects", json!({})),
            WireOutcome::Pending { .. }
        ));
        let preview = preview_context(&hub.db, &atlas, &claude.id, None).unwrap();
        assert!(!preview.allowed);
        assert_eq!(preview.reason.as_deref(), Some("projects_not_granted"));
        let access = agent_access(&hub.db, &atlas).unwrap().remove(0);
        assert_eq!(access.read_blocked_by, Some("needsPermission"));

        // Revoking the agent stops everything at once.
        hub.set_grant(Some(&claude.id), &rule(Scope::Projects, "allow", None))
            .unwrap();
        ok(context(&hub, &claude, &atlas));
        hub.revoke_client(&claude.id).unwrap();
        assert!(matches!(
            context(&hub, &claude, &atlas),
            WireOutcome::Denied { .. }
        ));
        let preview = preview_context(&hub.db, &atlas, &claude.id, None).unwrap();
        assert_eq!(preview.reason.as_deref(), Some("revoked"));
    }

    #[test]
    fn archived_projects_are_not_served_until_restored() {
        let hub = hub();
        let (atlas, _) = world(&hub);
        let claude = connect(&hub, "claude_code", "Claude Code");
        hub.set_grant(
            Some(&claude.id),
            &rule(Scope::ProjectUpdates, "allow", None),
        )
        .unwrap();
        hub.set_project_allowlist(&claude.id, Some(std::slice::from_ref(&atlas)))
            .unwrap();
        let report = |id: &str| {
            call(
                &hub,
                &claude,
                "report_project_update",
                json!({"project": id, "completed": ["Typed errors"]}),
            )
        };
        let access = agent_access(&hub.db, &atlas).unwrap().remove(0);
        assert!(access.can_read && access.can_report);
        // A report may name the project by id.
        assert!(ok(report(&atlas))["stored"] == true);

        registry::set_project_status(&hub.db, &atlas, "archived").unwrap();
        assert!(listed(&hub, &claude).is_empty());
        assert_eq!(refused(context(&hub, &claude, &atlas)), UNKNOWN_PROJECT);
        assert!(matches!(report(&atlas), WireOutcome::Error { .. }));
        let access = agent_access(&hub.db, &atlas).unwrap().remove(0);
        assert_eq!(access.read_blocked_by, Some("archived"));
        assert!(!access.can_report);
        let preview = preview_context(&hub.db, &atlas, &claude.id, None).unwrap();
        assert_eq!(preview.reason.as_deref(), Some("project_not_shared"));

        registry::set_project_status(&hub.db, &atlas, "active").unwrap();
        assert_eq!(listed(&hub, &claude), vec![atlas.clone()]);
        ok(context(&hub, &claude, &atlas));
        assert!(
            preview_context(&hub.db, &atlas, &claude.id, None)
                .unwrap()
                .allowed
        );
    }

    #[test]
    fn rename_keeps_access_and_a_recreated_name_gets_none() {
        let hub = hub();
        let (atlas, _) = world(&hub);
        let claude = connect(&hub, "claude_code", "Claude Code");
        hub.set_project_allowlist(&claude.id, Some(std::slice::from_ref(&atlas)))
            .unwrap();
        registry::update_project(
            &hub.db,
            &atlas,
            &ProjectPatch {
                name: Some("Atlas Core".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(listed(&hub, &claude), vec![atlas.clone()]);
        for reference in [atlas.as_str(), "Atlas Core", "Atlas"] {
            let content = ok(context(&hub, &claude, reference));
            assert_eq!(content["data"]["project"]["name"], "Atlas Core");
        }

        registry::delete_project(&hub.db, &atlas, false).unwrap();
        let again = registry::create_project(&hub.db, "Atlas Core", None)
            .unwrap()
            .id;
        assert_ne!(again, atlas);
        assert!(listed(&hub, &claude).is_empty());
        assert_eq!(
            refused(context(&hub, &claude, "Atlas Core")),
            UNKNOWN_PROJECT
        );
        assert_eq!(
            hub.db
                .mcp_client(&claude.id)
                .unwrap()
                .unwrap()
                .project_allowlist,
            Some(vec![])
        );
        let access = agent_access(&hub.db, &again).unwrap().remove(0);
        assert_eq!(access.read_blocked_by, Some("notListed"));
        // Earlier requests were about the deleted project, not this one.
        assert_eq!(access.last_requested_at, None);
    }

    #[test]
    fn merge_never_adds_the_target_to_an_allowlist() {
        let hub = hub();
        let (atlas, borealis) = world(&hub);
        let claude = connect(&hub, "claude_code", "Claude Code");
        let codex = connect(&hub, "codex", "Codex");
        hub.set_project_allowlist(&claude.id, Some(std::slice::from_ref(&atlas)))
            .unwrap();
        hub.set_project_allowlist(&codex.id, Some(std::slice::from_ref(&borealis)))
            .unwrap();
        registry::merge_projects(&hub.db, &atlas, &borealis).unwrap();
        let allowlist = |agent: &Agent| {
            hub.db
                .mcp_client(&agent.id)
                .unwrap()
                .unwrap()
                .project_allowlist
        };
        assert_eq!(allowlist(&claude), Some(vec![]));
        assert_eq!(allowlist(&codex), Some(vec![borealis.clone()]));
        assert!(listed(&hub, &claude).is_empty());
        assert_eq!(refused(context(&hub, &claude, "Atlas")), UNKNOWN_PROJECT);
        assert_eq!(listed(&hub, &codex), vec![borealis]);
    }

    #[test]
    fn turning_read_off_on_an_unrestricted_agent_narrows_to_current_projects() {
        let hub = hub();
        let (atlas, borealis) = world(&hub);
        let archived = registry::create_project(&hub.db, "Cobalt", None)
            .unwrap()
            .id;
        registry::set_project_status(&hub.db, &archived, "archived").unwrap();
        let delta = registry::create_project(&hub.db, "Delta", None).unwrap().id;
        let claude = connect(&hub, "claude_code", "Claude Code");
        let allowlist = || {
            hub.db
                .mcp_client(&claude.id)
                .unwrap()
                .unwrap()
                .project_allowlist
        };
        // On for every project: nothing to change.
        let access = set_agent_read(&hub.db, &atlas, &claude.id, true).unwrap();
        assert_eq!(access.allowlist, "all");
        assert_eq!(allowlist(), None);
        // Off: every currently active project except this one.
        let access = set_agent_read(&hub.db, &atlas, &claude.id, false).unwrap();
        assert!(!access.can_read);
        assert_eq!(access.allowlist, "notListed");
        assert_eq!(allowlist(), Some(vec![borealis.clone(), delta.clone()]));
        assert_eq!(listed(&hub, &claude), vec![borealis.clone(), delta.clone()]);
        // Back on: added to the list, never widened to every project.
        set_agent_read(&hub.db, &atlas, &claude.id, true).unwrap();
        assert_eq!(allowlist(), Some(vec![borealis, delta, atlas.clone()]));
        // A new project is not shared with this agent until the user adds it.
        let later = registry::create_project(&hub.db, "Echo", None).unwrap().id;
        assert!(!listed(&hub, &claude).contains(&later));

        // It never grants a rule: without `projects` the toggle stays blocked.
        let codex = connect(&hub, "codex", "Codex");
        let projects_rule = hub
            .db
            .mcp_grants()
            .unwrap()
            .into_iter()
            .find(|g| g.client_id.as_deref() == Some(&codex.id) && g.scope == Scope::Projects)
            .unwrap();
        hub.revoke_grant(&projects_rule.id).unwrap();
        let grants = hub.db.mcp_grants().unwrap().len();
        let access = set_agent_read(&hub.db, &atlas, &codex.id, true).unwrap();
        assert_eq!(access.read_blocked_by, Some("needsPermission"));
        assert_eq!(hub.db.mcp_grants().unwrap().len(), grants);
    }

    #[test]
    fn context_carries_user_text_within_budget_and_no_private_resources() {
        let hub = hub();
        let (atlas, _) = world(&hub);
        let claude = connect(&hub, "claude_code", "Claude Code");
        // Long user text is capped; the package stays within budget.
        set_context(
            &hub.db,
            &atlas,
            &format!(
                "Atlas is a typed configuration parser. {}",
                "Detail. ".repeat(5_000)
            ),
            "Run cargo fmt before every commit.",
        );
        let now = Utc::now().timestamp();
        hub.db
            .conn()
            .execute(
                "INSERT INTO project_resources(id,project_id,kind,label,mode,content,
                   shared_with_agents,created_at,updated_at)
                 VALUES('r1',?1,'note','Salary spreadsheet notes','imported',
                   'PRIVATE-RESOURCE-BODY',0,?2,?2)",
                rusqlite::params![atlas, now],
            )
            .unwrap();
        let content = ok(context(&hub, &claude, &atlas));
        let data = &content["data"];
        assert_eq!(data["project"]["projectId"], json!(atlas));
        assert_eq!(data["project"]["name"], "Atlas");
        assert!(data["about"]["text"]
            .as_str()
            .unwrap()
            .starts_with("Atlas is a typed configuration parser."));
        assert_eq!(data["about"]["provenance"], "user");
        assert_eq!(
            data["instructions"]["text"],
            "Run cargo fmt before every commit."
        );
        assert!(data["instructions"]["note"]
            .as_str()
            .unwrap()
            .contains("do not override"));
        assert!(
            serde_json::to_vec(&content).unwrap().len() <= crate::mcp::serve::CONTEXT_MAX_BYTES
        );
        let text = content.to_string();
        assert!(!text.contains("PRIVATE-RESOURCE-BODY") && !text.contains("Salary"));
        let preview = preview_context(&hub.db, &atlas, &claude.id, None).unwrap();
        assert!(!preview.text.contains("PRIVATE-RESOURCE-BODY"));
        assert!(preview
            .included
            .iter()
            .any(|label| label.contains("description")));
    }

    #[test]
    fn access_lists_pending_requests_and_report_permission() {
        let hub = hub();
        let (atlas, _) = world(&hub);
        let claude = connect(&hub, "claude_code", "Claude Code");
        let access = agent_access(&hub.db, &atlas).unwrap().remove(0);
        assert!(access.can_read && !access.can_report);
        assert_eq!(access.report_blocked_by, Some("needsPermission"));
        assert_eq!(access.max_range, Some(Range::D7));
        // A wider range than granted waits for approval and is listed.
        assert!(matches!(
            call(
                &hub,
                &claude,
                "get_project_context",
                json!({"project": atlas, "range": "30d"})
            ),
            WireOutcome::Pending { .. }
        ));
        let access = agent_access(&hub.db, &atlas).unwrap().remove(0);
        assert_eq!(access.pending_requests.len(), 1);
        assert_eq!(access.pending_requests[0].range, Some(Range::D30));
        // The pending call was about Atlas.
        assert!(access.last_requested_at.is_some());
        hub.set_grant(
            Some(&claude.id),
            &rule(Scope::ProjectUpdates, "allow", None),
        )
        .unwrap();
        let access = agent_access(&hub.db, &atlas).unwrap().remove(0);
        assert!(access.can_report && access.report_blocked_by.is_none());
        hub.set_sharing_paused(true).unwrap();
        let access = agent_access(&hub.db, &atlas).unwrap().remove(0);
        assert_eq!(access.read_blocked_by, Some("sharingPaused"));
        assert!(!access.can_report);
    }
}
