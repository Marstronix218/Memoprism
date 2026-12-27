//! Locally persisted interviews. Model output is a proposal; user edits are authoritative.
use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    model::{
        ensure_ready,
        tasks::{interview_fits, interview_turn, parse_json_response},
        ModelProvider,
    },
    models::{HistoryRequest, ThreadContext, ThreadContextEvent},
};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;
#[path = "discovery/graph.rs"]
pub mod graph;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowEvidence {
    pub source: String,
    pub detail: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowStep {
    pub id: String,
    pub name: String,
    pub description: String,
    pub actor: String,
    pub application: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub depends_on: Vec<String>,
    pub decision: Option<String>,
    pub requires_approval: bool,
    pub evidence: Vec<String>,
    pub confidence: f64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowDocument {
    pub id: String,
    pub session_id: String,
    pub name: String,
    pub description: String,
    pub business_goal: String,
    pub trigger: String,
    pub actors: Vec<String>,
    pub steps: Vec<WorkflowStep>,
    pub applications: Vec<String>,
    pub resources: Vec<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub decisions: Vec<String>,
    pub dependencies: Vec<String>,
    pub approvals: Vec<String>,
    pub exceptions: Vec<String>,
    pub bottlenecks: Vec<String>,
    pub frequency: String,
    pub estimated_minutes: Option<f64>,
    pub desired_outcome: String,
    pub automation_opportunities: Vec<String>,
    pub evidence: Vec<WorkflowEvidence>,
    pub confidence: f64,
    pub confirmed: bool,
    pub updated_at: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterviewMessage {
    pub role: String,
    pub content: String,
    pub created_at: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterviewSession {
    pub id: String,
    pub status: String,
    pub thread_context: Option<ThreadContext>,
    pub messages: Vec<InterviewMessage>,
    pub workflow: WorkflowDocument,
    pub missing_information: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub revision: i64,
    #[serde(default)]
    pub user_edit_fields: Vec<String>,
    #[serde(default)]
    pub observation_policy: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InterviewResponse {
    workflow: WorkflowDocument,
    question: Option<String>,
    missing_information: Vec<String>,
    complete: bool,
}
fn invalid(message: &str) -> AppError {
    AppError::InvalidInput(message.into())
}
pub fn initialize_schema(conn: &Connection) -> AppResult<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS discovery_sessions(id TEXT PRIMARY KEY,status TEXT NOT NULL,document TEXT NOT NULL,revision INTEGER NOT NULL,updated_at INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS discovered_workflows(id TEXT PRIMARY KEY,session_id TEXT NOT NULL UNIQUE REFERENCES discovery_sessions(id) ON DELETE CASCADE,document TEXT NOT NULL,updated_at INTEGER NOT NULL);")?;
    graph::initialize_schema(conn)
}
pub fn validate_workflow(doc: &WorkflowDocument) -> AppResult<()> {
    if doc.id.is_empty()
        || doc.session_id.is_empty()
        || doc.name.trim().is_empty()
        || doc.name.chars().count() > 160
        || serde_json::to_vec(doc)?.len() > 80_000
    {
        return Err(invalid("Workflow identity, name, or size is invalid."));
    }
    if !doc.confidence.is_finite()
        || !(0.0..=1.0).contains(&doc.confidence)
        || doc
            .estimated_minutes
            .is_some_and(|v| !v.is_finite() || !(0.0..=525600.0).contains(&v))
    {
        return Err(invalid("Workflow confidence or duration is invalid."));
    }
    if doc.steps.len() > 100 || doc.evidence.len() > 200 {
        return Err(invalid("Workflow has too many steps or evidence items."));
    }
    let ids = doc
        .steps
        .iter()
        .map(|s| s.id.as_str())
        .collect::<std::collections::HashSet<_>>();
    if ids.len() != doc.steps.len() {
        return Err(invalid("Workflow step IDs must be unique."));
    }
    for (index, step) in doc.steps.iter().enumerate() {
        if step.id.trim().is_empty()
            || step.name.trim().is_empty()
            || !step.confidence.is_finite()
            || !(0.0..=1.0).contains(&step.confidence)
            || step.depends_on.iter().any(|dependency| {
                !doc.steps[..index]
                    .iter()
                    .any(|prior| &prior.id == dependency)
            })
        {
            return Err(invalid(
                "Steps require names, valid confidence, and dependencies on preceding steps.",
            ));
        }
    }
    if doc.evidence.iter().any(|e| {
        !matches!(
            e.source.as_str(),
            "observed" | "user_reported" | "hypothesis" | "user_confirmed"
        ) || e.detail.trim().is_empty()
            || e.detail.len() > 4000
    }) {
        return Err(invalid(
            "Workflow evidence requires a supported source and bounded detail.",
        ));
    }
    Ok(())
}
/// Reads a stored document whose workflow sits at `workflow` (a JSON pointer).
/// Builds with revenue features added a `commercialContext` to it, which the
/// strict [`WorkflowDocument`] would reject. `None` is one of their sandbox
/// interviews: sample data, never the user's own work.
fn stored_document<T: serde::de::DeserializeOwned>(
    raw: &str,
    workflow: &str,
) -> AppResult<Option<T>> {
    let mut document: serde_json::Value = serde_json::from_str(raw)?;
    let retired = document
        .pointer_mut(workflow)
        .and_then(serde_json::Value::as_object_mut)
        .and_then(|fields| fields.remove("commercialContext"));
    if retired.is_some_and(|context| context["demo"] == true) {
        return Ok(None);
    }
    Ok(Some(serde_json::from_value(document)?))
}
/// Every readable document `sql` selects as (id, document). An unreadable row
/// is logged and left in place, so it cannot hide the others.
fn stored_documents<T: serde::de::DeserializeOwned>(
    db: &Database,
    sql: &str,
    workflow: &str,
) -> AppResult<Vec<T>> {
    let conn = db.conn();
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1))))?;
    let mut documents = Vec::new();
    for row in rows {
        let (id, raw) = row?;
        match raw
            .map_err(AppError::from)
            .and_then(|raw| stored_document(&raw, workflow))
        {
            Ok(document) => documents.extend(document),
            Err(error) => eprintln!("saved interview data {id} could not be read: {error}"),
        }
    }
    Ok(documents)
}
pub fn sessions(db: &Database) -> AppResult<Vec<InterviewSession>> {
    stored_documents(
        db,
        "SELECT id,document FROM discovery_sessions ORDER BY updated_at DESC,id",
        "/workflow",
    )
}
pub fn session(db: &Database, id: &str) -> AppResult<InterviewSession> {
    let raw: Option<String> = db
        .conn()
        .query_row(
            "SELECT document FROM discovery_sessions WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let missing = || invalid("Interview not found.");
    stored_document(&raw.ok_or_else(missing)?, "/workflow")?.ok_or_else(missing)
}
fn persist(db: &Database, session: &mut InterviewSession, expected: Option<i64>) -> AppResult<()> {
    validate_workflow(&session.workflow)?;
    session.updated_at = Utc::now()
        .timestamp()
        .max(session.updated_at + i64::from(expected.is_some()));
    session.workflow.updated_at = session.updated_at;
    session.revision = expected.map_or(0, |r| r + 1);
    let mut conn = db.conn();
    let tx = conn.transaction()?;
    let changed = if let Some(revision) = expected {
        tx.execute("UPDATE discovery_sessions SET status=?2,document=?3,revision=?4,updated_at=?5 WHERE id=?1 AND revision=?6",params![session.id,session.status,serde_json::to_string(session)?,session.revision,session.updated_at,revision])?
    } else {
        tx.execute("INSERT INTO discovery_sessions(id,status,document,revision,updated_at) VALUES(?1,?2,?3,?4,?5)",params![session.id,session.status,serde_json::to_string(session)?,session.revision,session.updated_at])?
    };
    if changed != 1 {
        return Err(invalid(
            "Interview changed while this request was running. Reload and retry.",
        ));
    }
    tx.execute("INSERT INTO discovered_workflows(id,session_id,document,updated_at) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET document=excluded.document,updated_at=excluded.updated_at",params![session.workflow.id,session.id,serde_json::to_string(&session.workflow)?,session.updated_at])?;
    graph::replace_document(
        &tx,
        &session.id,
        &session.workflow,
        &session.updated_at.to_string(),
    )?;
    tx.commit()?;
    Ok(())
}
fn context_question(context: &Option<ThreadContext>) -> String {
    match context { Some(c) if !c.apps.is_empty() => format!("You selected ‘{}’, with recorded use of {}. Are those activities part of one workflow?",c.subject,c.apps.join(", ")), Some(c) => format!("For your selected thread ‘{}’, what workflow would you like to understand?", c.subject), None => "What outcome should this workflow achieve?".into() }
}
fn information_gaps(doc: &WorkflowDocument) -> Vec<String> {
    let mut gaps = Vec::new();
    for (missing, label) in [
        (doc.business_goal.trim().is_empty(), "Business goal"),
        (doc.trigger.trim().is_empty(), "Trigger"),
        (doc.actors.is_empty(), "Actors"),
        (doc.steps.is_empty(), "Ordered steps"),
        (doc.inputs.is_empty(), "Inputs"),
        (doc.outputs.is_empty(), "Outputs"),
        (doc.desired_outcome.trim().is_empty(), "Success criteria"),
        (doc.frequency.trim().is_empty(), "Frequency"),
    ] {
        if missing {
            gaps.push(label.into());
        }
    }
    for step in &doc.steps {
        for (missing, label) in [
            (step.actor.trim().is_empty(), "actor"),
            (
                step.description.trim().is_empty()
                    || step.description.split_whitespace().count() < 4,
                "concrete action example",
            ),
            (step.inputs.is_empty(), "inputs"),
            (step.outputs.is_empty(), "outputs"),
            (
                step.decision.as_ref().is_some_and(|decision| {
                    decision.trim().is_empty() || decision.split_whitespace().count() < 4
                }),
                "decision rule",
            ),
            (
                step.requires_approval && doc.approvals.is_empty(),
                "approval owner",
            ),
            (step.evidence.is_empty(), "supporting example"),
        ] {
            if missing && gaps.len() < 40 {
                gaps.push(format!("{} for step ‘{}’", label, step.name));
            }
        }
    }
    gaps
}
fn observation_policy(db: &Database) -> AppResult<String> {
    let settings = db.settings()?;
    Ok(serde_json::to_string(
        &json!({"excludedApps":settings.excluded_apps,"excludedDomains":settings.excluded_domains,"excludedTimeWindows":settings.excluded_time_windows,"capturePauseHistory":settings.capture_pause_history,"capturePausedAt":settings.capture_paused_at,"capturePausedUntil":settings.capture_paused_until,"selectedChromeProfiles":settings.selected_chrome_profiles}),
    )?)
}
fn provider_view(
    db: &Database,
    s: &InterviewSession,
) -> AppResult<(WorkflowDocument, Option<ThreadContext>)> {
    let mut workflow = s.workflow.clone();
    let mut context = s.thread_context.clone();
    if s.observation_policy != observation_policy(db)? {
        if !workflow.confirmed {
            let original = serde_json::to_value(&workflow)?;
            let mut reduced = original.clone();
            for (key, value) in reduced.as_object_mut().unwrap() {
                if matches!(key.as_str(), "id" | "sessionId" | "updatedAt" | "confirmed")
                    || s.user_edit_fields.contains(key)
                {
                    continue;
                }
                *value = match value {
                    serde_json::Value::String(_) => json!(""),
                    serde_json::Value::Array(_) => json!([]),
                    serde_json::Value::Number(_) => json!(0.0),
                    _ => serde_json::Value::Null,
                };
            }
            if !s.user_edit_fields.iter().any(|field| field == "name") {
                reduced["name"] = json!("Untitled workflow");
            }
            if !s
                .user_edit_fields
                .iter()
                .any(|field| field == "description")
            {
                reduced["description"] = json!(s
                    .messages
                    .iter()
                    .find(|m| m.role == "user")
                    .map(|m| m.content.clone())
                    .unwrap_or_default());
            }
            workflow = serde_json::from_value(reduced)?;
        }
        workflow.evidence.retain(|e| e.source != "observed");
        if let Some(c) = context.as_mut() {
            c.apps.clear();
            c.events.clear();
            c.signal_count = 0;
        }
    }
    Ok((workflow, context))
}
pub fn start(
    db: &Database,
    description: String,
    context: Option<ThreadContext>,
) -> AppResult<InterviewSession> {
    if description.chars().count() > 4000 {
        return Err(invalid("Describe a workflow in at most 4000 characters."));
    }
    let now = Utc::now().timestamp();
    let settings = db.settings()?;
    let exclusions = Exclusions::from_settings(&settings);
    // Query candidate time windows directly; a busy activity feed cannot hide
    // selected older records behind the general history pagination limit.
    let mut candidate_times = context
        .as_ref()
        .map(|c| {
            c.events
                .iter()
                .filter_map(|e| {
                    chrono::DateTime::parse_from_rfc3339(&e.observed_at)
                        .ok()
                        .map(|time| time.timestamp())
                })
                .filter(|time| *time >= now - 30 * 86400 && *time <= now)
                .take(100)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    candidate_times.sort_unstable();
    candidate_times.dedup();
    let mut native_events = Vec::new();
    for time in candidate_times {
        native_events.extend(db.history(&HistoryRequest {
            start_at: time,
            end_at: time,
            search: None,
            source: None,
            limit: Some(1000),
            offset: None,
        })?);
    }
    let context = context.map(|c| {
        let matches = native_events
            .iter()
            .filter(|native| {
                if exclusions.matches_event(native)
                    || native
                        .browser_profile_id
                        .as_ref()
                        .is_some_and(|id| !settings.selected_chrome_profiles.contains(id))
                {
                    return false;
                }
                c.events.iter().any(|candidate| {
                    chrono::DateTime::parse_from_rfc3339(&candidate.observed_at)
                        .ok()
                        .is_some_and(|time| time.timestamp() == native.occurred_at)
                        && candidate.app_name == native.app_name
                        && match candidate.source.as_str() {
                            "collector" => "app_focus",
                            "history" => "chrome_history",
                            "chrome" => "chrome_extension",
                            "editor" => "editor_history",
                            other => other,
                        } == native.source.as_str()
                })
            })
            .take(100)
            .collect::<Vec<_>>();
        let mut apps = matches
            .iter()
            .map(|e| e.app_name.clone())
            .collect::<Vec<_>>();
        apps.sort();
        apps.dedup();
        let events = matches
            .iter()
            .map(|e| ThreadContextEvent {
                observed_at: chrono::DateTime::from_timestamp(e.occurred_at, 0)
                    .map(|time| time.to_rfc3339())
                    .unwrap_or_default(),
                app_name: e.app_name.clone(),
                source: e.source.as_str().into(),
                title: None,
                resource: None,
                search_query: None,
                observed_active_seconds: None,
            })
            .collect::<Vec<_>>();
        ThreadContext {
            version: 1,
            subject: c.subject.chars().take(160).collect(),
            signal_count: events.len(),
            apps,
            modified_files: vec![],
            observed_from: None,
            observed_through: None,
            events,
        }
    });
    let description = if description.trim().is_empty() {
        context
            .as_ref()
            .filter(|c| !c.events.is_empty())
            .map(|c| format!("Explore selected thread: {}", c.subject))
            .ok_or_else(|| invalid("Describe a workflow or select recorded thread activity."))?
    } else {
        description
    };
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().timestamp();
    let doc: WorkflowDocument = serde_json::from_value(
        json!({"id":Uuid::new_v4().to_string(),"sessionId":id,"name":"Untitled workflow","description":description,"businessGoal":"","trigger":"","actors":[],"steps":[],"applications":[],"resources":[],"inputs":[],"outputs":[],"decisions":[],"dependencies":[],"approvals":[],"exceptions":[],"bottlenecks":[],"frequency":"","estimatedMinutes":null,"desiredOutcome":"","automationOpportunities":[],"evidence":[{"source":"user_reported","detail":description}],"confidence":0.0,"confirmed":false,"updatedAt":now}),
    )?;
    let mut doc = doc;
    if let Some(c) = &context {
        for e in &c.events {
            doc.evidence.push(WorkflowEvidence {
                source: "observed".into(),
                detail: format!(
                    "Recorded {} activity in {} at {}",
                    e.source, e.app_name, e.observed_at
                ),
            });
        }
    }
    let mut result = InterviewSession {
        id,
        status: "active".into(),
        thread_context: context.clone(),
        messages: vec![
            InterviewMessage {
                role: "user".into(),
                content: description,
                created_at: now,
            },
            InterviewMessage {
                role: "assistant".into(),
                content: context_question(&context),
                created_at: now,
            },
        ],
        workflow: doc,
        missing_information: vec!["Goal and trigger".into()],
        created_at: now,
        updated_at: now,
        revision: 0,
        user_edit_fields: vec![],
        observation_policy: observation_policy(db)?,
    };
    persist(db, &mut result, None)?;
    Ok(result)
}
pub fn set_status(db: &Database, id: &str, status: &str) -> AppResult<InterviewSession> {
    if !matches!(status, "active" | "paused") {
        return Err(invalid("Status must be active or paused."));
    }
    let mut s = session(db, id)?;
    if s.status == "completed" {
        return Err(invalid("Completed interviews cannot be resumed."));
    }
    let rev = s.revision;
    s.status = status.into();
    persist(db, &mut s, Some(rev))?;
    Ok(s)
}
pub fn workflows(db: &Database) -> AppResult<Vec<WorkflowDocument>> {
    stored_documents(
        db,
        "SELECT id,document FROM discovered_workflows ORDER BY updated_at DESC,id",
        "",
    )
}
pub fn save_workflow(db: &Database, mut doc: WorkflowDocument) -> AppResult<WorkflowDocument> {
    validate_workflow(&doc)?;
    let mut s = session(db, &doc.session_id)?;
    if doc.id != s.workflow.id || doc.updated_at != s.workflow.updated_at {
        return Err(invalid(
            "Workflow changed. Reload before saving your corrections.",
        ));
    }
    // A user correction cannot manufacture observations.
    for e in &mut doc.evidence {
        if e.source == "observed"
            && !s
                .workflow
                .evidence
                .iter()
                .any(|prior| prior.source == "observed" && prior.detail == e.detail)
        {
            e.source = "user_confirmed".into();
        }
    }
    let old = serde_json::to_value(&s.workflow)?;
    let edited = serde_json::to_value(&doc)?;
    for (key, value) in edited.as_object().unwrap() {
        if !matches!(key.as_str(), "id" | "sessionId" | "updatedAt" | "confirmed")
            && old.get(key) != Some(value)
            && !s.user_edit_fields.contains(key)
        {
            s.user_edit_fields.push(key.clone());
        }
    }
    let rev = s.revision;
    s.workflow = doc;
    persist(db, &mut s, Some(rev))?;
    Ok(s.workflow)
}
pub fn advance(
    db: &Database,
    model: &dyn ModelProvider,
    id: &str,
    action: &str,
    answer: Option<String>,
) -> AppResult<InterviewSession> {
    let mut s = session(db, id)?;
    if s.status != "active" {
        return Err(invalid("Resume the interview before answering."));
    }
    if !matches!(action, "answer" | "skip" | "end") {
        return Err(invalid("Unknown interview action."));
    }
    if action == "end" {
        let rev = s.revision;
        s.status = "completed".into();
        s.messages.push(InterviewMessage{role:"assistant".into(),content:"Interview ended. Review and correct the saved workflow; unknown details remain unknown.".into(),created_at:Utc::now().timestamp()});
        persist(db, &mut s, Some(rev))?;
        return Ok(s);
    }
    ensure_ready(model)?;
    let text = if action == "skip" {
        "[User skipped the current question. Do not repeat it.]".into()
    } else {
        answer
            .filter(|v| !v.trim().is_empty() && v.chars().count() <= 6000)
            .ok_or_else(|| invalid("Answer must contain 1–6000 characters."))?
    };
    let rev = s.revision;
    s.messages.push(InterviewMessage {
        role: "user".into(),
        content: text,
        created_at: Utc::now().timestamp(),
    });
    let request_policy = observation_policy(db)?;
    let (provider_workflow, provider_context) = provider_view(db, &s)?;
    let observation_allowed = s.observation_policy == observation_policy(db)?;
    // Early interviews have no steps, so the current document alone cannot
    // communicate the nested step contract to the provider.
    let step_template = json!({
        "id": "stable-step-id", "name": "Action name", "description": "",
        "actor": "", "application": "", "inputs": [], "outputs": [],
        "dependsOn": [], "decision": null, "requiresApproval": true,
        "evidence": [], "confidence": 0.0
    });
    let conversation = s
        .messages
        .iter()
        .filter(|m| observation_allowed || m.role == "user")
        .collect::<Vec<_>>();
    // Keep the latest turns that fit the local model's context window,
    // dropping the oldest first; the workflow document itself is never cut.
    let mut turns = conversation.len().min(16);
    let encoded = loop {
        let recent = &conversation[conversation.len() - turns..];
        let prompt = json!({"workflow":provider_workflow,"workflowStepShape":step_template,"selectedThreadLead":provider_context,"recentConversation":recent});
        let encoded = serde_json::to_string(&prompt)?;
        if interview_fits(model, &encoded) {
            break encoded;
        }
        if turns <= 1 {
            return Err(invalid(
                "Interview context exceeds the local model's budget. End and review this workflow.",
            ));
        }
        turns -= 1;
    };
    let response = interview_turn(model, encoded)?;
    ensure_request_policy(db, &request_policy)?;
    apply_response(&mut s, &response)?;
    persist(db, &mut s, Some(rev))?;
    Ok(s)
}

fn ensure_request_policy(db: &Database, policy: &str) -> AppResult<()> {
    if observation_policy(db)? != policy {
        return Err(invalid("Observation permissions changed while the provider was responding. Retry with your current privacy settings."));
    }
    Ok(())
}
fn apply_response(s: &mut InterviewSession, text: &str) -> AppResult<()> {
    let mut response = parse_json_response(text)?;
    normalize_incomplete_steps(&mut response, &s.workflow);
    let mut output: InterviewResponse = serde_json::from_value(response)?;
    if output.workflow.id != s.workflow.id || output.workflow.session_id != s.id {
        return Err(invalid("Provider changed the workflow identity."));
    }
    if (output.complete && output.question.is_some())
        || output.missing_information.len() > 40
        || output.missing_information.iter().any(|v| v.len() > 500)
        || (!output.complete
            && output
                .question
                .as_ref()
                .is_none_or(|q| q.trim().is_empty() || q.len() > 2000))
    {
        return Err(invalid(
            "Provider returned an invalid interview question or information gaps.",
        ));
    }
    output.workflow.confirmed = s.workflow.confirmed;
    for e in &mut output.workflow.evidence {
        if matches!(e.source.as_str(), "observed" | "user_confirmed")
            && !s
                .workflow
                .evidence
                .iter()
                .any(|prior| prior.source == e.source && prior.detail == e.detail)
        {
            e.source = "hypothesis".into();
        }
    }
    if s.workflow.confirmed {
        output.workflow = s.workflow.clone();
    } else {
        let old = serde_json::to_value(&s.workflow)?;
        let mut proposed = serde_json::to_value(&output.workflow)?;
        for key in &s.user_edit_fields {
            if let Some(value) = old.get(key) {
                proposed[key] = value.clone();
            }
        }
        output.workflow = serde_json::from_value(proposed)?;
    }
    validate_workflow(&output.workflow)?;
    s.workflow = output.workflow;
    s.missing_information = information_gaps(&s.workflow);
    for gap in output.missing_information {
        if !s.missing_information.contains(&gap) {
            s.missing_information.push(gap);
        }
    }
    if output.complete && !information_gaps(&s.workflow).is_empty() {
        output.complete = false;
        output.question = s
            .missing_information
            .iter()
            .map(|gap| {
                format!(
                    "Could you give a concrete example that explains the {}?",
                    gap.to_lowercase()
                )
            })
            .find(|question| {
                !s.messages
                    .iter()
                    .any(|m| m.role == "assistant" && m.content == *question)
            });
        if output.question.is_none() {
            output.question=Some("Would you like to describe another part of this workflow, or end and review the unknown details?".into());
        }
    }
    if output.complete {
        s.status = "completed".into();
    }
    s.messages.push(InterviewMessage {
        role: "assistant".into(),
        content: output
            .question
            .unwrap_or_else(|| "The workflow is ready for your review and corrections.".into()),
        created_at: Utc::now().timestamp(),
    });
    Ok(())
}

/// Missing information is expected while interviewing. Normalize only unknown
/// step details; identity, names, unexpected keys, and invalid types stay strict.
fn normalize_incomplete_steps(response: &mut serde_json::Value, previous: &WorkflowDocument) {
    let Some(steps) = response
        .pointer_mut("/workflow/steps")
        .and_then(|v| v.as_array_mut())
    else {
        return;
    };
    for step in steps {
        let Some(fields) = step.as_object_mut() else {
            continue;
        };
        let prior = fields
            .get("id")
            .and_then(|id| id.as_str())
            .and_then(|id| previous.steps.iter().find(|step| step.id == id))
            .and_then(|step| serde_json::to_value(step).ok());
        for (key, default) in [
            ("description", json!("")),
            ("actor", json!("")),
            ("application", json!("")),
            ("inputs", json!([])),
            ("outputs", json!([])),
            ("dependsOn", json!([])),
            ("evidence", json!([])),
            ("requiresApproval", json!(true)),
            ("confidence", json!(0.0)),
        ] {
            if fields.get(key).is_none_or(serde_json::Value::is_null) {
                let value = prior
                    .as_ref()
                    .and_then(|step| step.get(key))
                    .filter(|value| !value.is_null())
                    .cloned()
                    .unwrap_or(default);
                fields.insert(key.into(), value);
            }
        }
    }
}

pub fn delete_session(db: &Database, id: &str) -> AppResult<()> {
    let mut conn = db.conn();
    let tx = conn.transaction()?;
    graph::delete_session(&tx, id)?;
    tx.execute("DELETE FROM discovered_workflows WHERE session_id=?1", [id])?;
    tx.execute("DELETE FROM discovery_sessions WHERE id=?1", [id])?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_provider_steps_keep_unknown_details_and_interview_progress() {
        for actor in [None, Some(serde_json::Value::Null)] {
            let db = Database::in_memory().unwrap();
            let mut current = start(&db, "Review invoices on Fridays".into(), None).unwrap();
            current.messages.push(InterviewMessage {
                role: "user".into(),
                content: "The invoices arrive by email".into(),
                created_at: Utc::now().timestamp(),
            });
            let mut workflow = serde_json::to_value(&current.workflow).unwrap();
            let mut step = json!({"id":"compare", "name":"Compare invoice records"});
            if let Some(actor) = actor {
                step["actor"] = actor;
            }
            workflow["steps"] = json!([step]);
            apply_response(
                &mut current,
                &json!({
                    "workflow":workflow, "question":"Who compares the invoice records?",
                    "missingInformation":["Invoice reviewer"], "complete":false
                })
                .to_string(),
            )
            .unwrap();
            let step = &current.workflow.steps[0];
            assert!(step.actor.is_empty());
            assert!(step.inputs.is_empty());
            assert!(step.requires_approval);
            assert_eq!(step.confidence, 0.0);
            assert!(current
                .missing_information
                .iter()
                .any(|gap| gap.contains("actor for step")));
            assert_eq!(current.status, "active");
            let revision = current.revision;
            persist(&db, &mut current, Some(revision)).unwrap();
            let restored = session(&db, &current.id).unwrap();
            assert_eq!(
                restored.messages.last().unwrap().content,
                "Who compares the invoice records?"
            );
            assert!(restored
                .messages
                .iter()
                .any(|message| message.content == "The invoices arrive by email"));
            assert!(restored.workflow.steps[0].actor.is_empty());
        }
    }

    /// Rewrites both stored copies of an interview the way another build left them.
    fn rewrite_stored(db: &Database, id: &str, change: impl Fn(&mut serde_json::Value)) {
        for (table, key, workflow) in [
            ("discovery_sessions", "id", "/workflow"),
            ("discovered_workflows", "session_id", ""),
        ] {
            let conn = db.conn();
            let raw: String = conn
                .query_row(
                    &format!("SELECT document FROM {table} WHERE {key}=?1"),
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            let mut document: serde_json::Value = serde_json::from_str(&raw).unwrap();
            change(document.pointer_mut(workflow).unwrap());
            conn.execute(
                &format!("UPDATE {table} SET document=?2 WHERE {key}=?1"),
                params![id, document.to_string()],
            )
            .unwrap();
        }
    }

    #[test]
    fn saved_lists_survive_rows_from_revenue_builds_and_unreadable_rows() {
        let db = Database::in_memory().unwrap();
        let ids = ["Plain", "Revenue", "Sandbox", "Broken"]
            .map(|name| start(&db, name.into(), None).unwrap().id);
        for (id, demo) in [(&ids[1], false), (&ids[2], true)] {
            rewrite_stored(&db, id, |workflow| {
                workflow["commercialContext"] = json!({"opportunityId":"o","demo":demo});
            });
        }
        rewrite_stored(&db, &ids[3], |workflow| workflow["steps"] = json!("?"));

        let expected = std::collections::HashSet::from([ids[0].clone(), ids[1].clone()]);
        let listed = sessions(&db).unwrap().into_iter().map(|s| s.id);
        assert_eq!(
            listed.collect::<std::collections::HashSet<_>>(),
            expected,
            "interviews"
        );
        let listed = workflows(&db).unwrap().into_iter().map(|w| w.session_id);
        assert_eq!(
            listed.collect::<std::collections::HashSet<_>>(),
            expected,
            "workflows"
        );
        // The recovered interview opens and can be changed again.
        assert_eq!(set_status(&db, &ids[1], "paused").unwrap().status, "paused");
    }

    #[test]
    fn a_late_answer_is_dropped_after_the_user_stops_waiting() {
        let db = Database::in_memory().unwrap();
        let id = start(&db, "Review invoices".into(), None).unwrap().id;
        let mut late = session(&db, &id).unwrap();
        let revision = late.revision;
        late.messages.push(InterviewMessage {
            role: "assistant".into(),
            content: "Late question?".into(),
            created_at: 0,
        });
        // "Stop waiting" re-asserts the active status, which moves the revision on.
        let stopped = set_status(&db, &id, "active").unwrap();
        assert_eq!(stopped.status, "active");
        assert!(persist(&db, &mut late, Some(revision)).is_err());
        assert_eq!(
            session(&db, &id).unwrap().messages.len(),
            stopped.messages.len()
        );
    }

    #[test]
    fn incomplete_step_normalization_does_not_accept_invalid_identity_or_types() {
        let db = Database::in_memory().unwrap();
        let initial = start(&db, "Compare invoices".into(), None).unwrap();
        for step in [
            json!({"name":"Compare invoices"}),
            json!({"id":"compare"}),
            json!({"id":"compare", "name":"Compare invoices", "actor":42}),
            json!({"id":"compare", "name":"Compare invoices", "dependsOn":["compare"]}),
            json!({"id":"compare", "name":"Compare invoices", "confidence":1.5}),
        ] {
            let mut current = initial.clone();
            let mut workflow = serde_json::to_value(&current.workflow).unwrap();
            workflow["steps"] = json!([step]);
            assert!(apply_response(
                &mut current,
                &json!({
                    "workflow":workflow, "question":"Who reviews them?",
                    "missingInformation":[], "complete":false
                })
                .to_string()
            )
            .is_err());
            assert!(current.workflow.steps.is_empty());
        }
    }

    #[test]
    fn incomplete_step_response_preserves_known_details_and_explicit_values() {
        let db = Database::in_memory().unwrap();
        let mut current = start(&db, "Review invoices".into(), None).unwrap();
        current.workflow.steps.push(WorkflowStep {
            id: "compare".into(),
            name: "Compare invoices".into(),
            description: "Compare each invoice with ledger entries".into(),
            actor: "Accounting reviewer".into(),
            application: "Ledger".into(),
            inputs: vec!["Invoice".into()],
            outputs: vec!["Comparison".into()],
            depends_on: vec![],
            decision: None,
            requires_approval: true,
            evidence: vec![],
            confidence: 0.6,
        });
        let mut workflow = serde_json::to_value(&current.workflow).unwrap();
        workflow["steps"] = json!([{"id":"compare", "name":"Compare invoices",
            "requiresApproval": false}]);
        apply_response(
            &mut current,
            &json!({"workflow":workflow,
            "question":"What happens when totals differ?",
            "missingInformation":["Exceptions"],"complete":false})
            .to_string(),
        )
        .unwrap();
        let step = &current.workflow.steps[0];
        assert_eq!(step.actor, "Accounting reviewer");
        assert_eq!(step.inputs, vec!["Invoice"]);
        assert_eq!(step.confidence, 0.6);
        assert!(!step.requires_approval);
    }

    #[test]
    fn interview_and_graph_resume_after_database_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("discovery.sqlite3");
        let interview_id = {
            let db = Database::open(path.clone()).unwrap();
            let initial = start(&db, "Reconcile invoices every Friday".into(), None).unwrap();
            let mut current = session(&db, &initial.id).unwrap();
            let mut proposed = current.workflow.clone();
            proposed.name = "Invoice reconciliation".into();
            proposed.trigger = "Friday morning".into();
            apply_response(
                &mut current,
                &json!({
                    "workflow": proposed,
                    "question": "Which records do you compare invoices against?",
                    "missingInformation": ["Accounting records"],
                    "complete": false
                })
                .to_string(),
            )
            .unwrap();
            let revision = current.revision;
            persist(&db, &mut current, Some(revision)).unwrap();
            set_status(&db, &initial.id, "paused").unwrap();
            initial.id
        };
        let db = Database::open(path).unwrap();
        let restored = session(&db, &interview_id).unwrap();
        assert_eq!(restored.status, "paused");
        assert_eq!(restored.workflow.name, "Invoice reconciliation");
        assert_eq!(
            restored.messages.last().unwrap().content,
            "Which records do you compare invoices against?"
        );
        assert_eq!(
            graph::get_history(&db.conn(), &interview_id).unwrap().len(),
            3
        );
        let resumed = set_status(&db, &interview_id, "active").unwrap();
        assert_eq!(resumed.workflow.trigger, "Friday morning");
        assert!(resumed.revision > restored.revision);
        delete_session(&db, &interview_id).unwrap();
        assert!(graph::get_history(&db.conn(), &interview_id)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn changed_observation_permissions_suppress_external_context() {
        let db = Database::in_memory().unwrap();
        let mut s = start(&db, "Invoices".into(), None).unwrap();
        s.workflow.evidence.push(WorkflowEvidence {
            source: "observed".into(),
            detail: "Mail activity".into(),
        });
        s.workflow.applications = vec!["Revoked native app".into()];
        s.workflow.trigger = "Observed trigger".into();
        s.workflow.name = "My corrected name".into();
        s.user_edit_fields.push("name".into());
        let mut settings = db.settings().unwrap();
        settings.excluded_apps.push("Mail".into());
        db.save_settings(&settings).unwrap();
        let (sent, _) = provider_view(&db, &s).unwrap();
        assert!(sent.evidence.iter().all(|e| e.source != "observed"));
        assert!(sent.applications.is_empty());
        assert!(sent.trigger.is_empty());
        assert_eq!(sent.name, "My corrected name");
        assert!(ensure_request_policy(&db, &s.observation_policy).is_err());
        assert!(s.workflow.evidence.iter().any(|e| e.source == "observed"));
    }
    #[test]
    fn vague_steps_expose_missing_actor_rules_and_examples() {
        let db = Database::in_memory().unwrap();
        let mut doc = start(&db, "Check invoices".into(), None).unwrap().workflow;
        doc.steps.push(WorkflowStep {
            id: "compare".into(),
            name: "Compare records".into(),
            description: "Compare records".into(),
            actor: String::new(),
            application: "Accounting".into(),
            inputs: vec![],
            outputs: vec![],
            depends_on: vec![],
            decision: Some("Match".into()),
            requires_approval: true,
            evidence: vec![],
            confidence: 0.4,
        });
        let gaps = information_gaps(&doc);
        for label in [
            "actor for step",
            "concrete action example",
            "decision rule",
            "approval owner",
            "supporting example",
        ] {
            assert!(gaps.iter().any(|gap| gap.contains(label)));
        }
    }
    #[test]
    fn recorded_context_accepts_frontend_sources_and_respects_current_exclusions() {
        use crate::models::{ActivityEvent, ActivitySource};
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp() - 10;
        db.insert_event(
            &ActivityEvent {
                id: None,
                occurred_at: now,
                ended_at: None,
                duration_seconds: 0,
                app_name: "Mail".into(),
                window_title: Some("secret title".into()),
                url: None,
                page_title: None,
                search_query: None,
                browser_profile_id: None,
                source: ActivitySource::AppFocus,
                is_bootstrap: false,
            },
            "interview-context",
        )
        .unwrap();
        let context = ThreadContext {
            version: 1,
            subject: "Invoice review".into(),
            signal_count: 1,
            apps: vec!["Mail".into()],
            modified_files: vec![],
            observed_from: None,
            observed_through: None,
            events: vec![ThreadContextEvent {
                observed_at: chrono::DateTime::from_timestamp(now, 0)
                    .unwrap()
                    .to_rfc3339(),
                app_name: "Mail".into(),
                source: "collector".into(),
                title: Some("forged".into()),
                resource: None,
                search_query: None,
                observed_active_seconds: None,
            }],
        };
        for index in 0..1001 {
            db.insert_event(
                &ActivityEvent {
                    id: None,
                    occurred_at: now + 1,
                    ended_at: None,
                    duration_seconds: 0,
                    app_name: "Other".into(),
                    window_title: None,
                    url: None,
                    page_title: None,
                    search_query: None,
                    browser_profile_id: None,
                    source: ActivitySource::AppFocus,
                    is_bootstrap: false,
                },
                &format!("newer-{index}"),
            )
            .unwrap();
        }
        let selected = start(&db, String::new(), Some(context.clone())).unwrap();
        assert!(selected.messages[1]
            .content
            .contains("recorded use of Mail"));
        assert_eq!(
            selected.thread_context.as_ref().unwrap().events[0].title,
            None
        );
        assert!(selected
            .workflow
            .evidence
            .iter()
            .any(|e| e.source == "observed"));
        let mut settings = db.settings().unwrap();
        settings.capture_pause_history = vec![crate::exclusions::PauseSpan {
            start: now - 1,
            end: now + 1,
        }];
        db.save_settings(&settings).unwrap();
        assert!(start(&db, String::new(), Some(context.clone())).is_err());
        settings.capture_pause_history.clear();
        settings.excluded_apps = vec!["Mail".into()];
        db.save_settings(&settings).unwrap();
        assert!(start(&db, String::new(), Some(context)).is_err());
    }
    #[test]
    fn structured_response_reconstructs_and_preserves_draft_corrections() {
        let db = Database::in_memory().unwrap();
        let initial = start(&db, "Check invoices".into(), None).unwrap();
        let mut doc = initial.workflow.clone();
        doc.name = "My invoice workflow".into();
        let saved = save_workflow(&db, doc).unwrap();
        assert!(!saved.confirmed);
        let mut current = session(&db, &initial.id).unwrap();
        let mut proposed = current.workflow.clone();
        proposed.name = "Provider replacement".into();
        proposed.trigger = "Friday".into();
        proposed.confirmed = true;
        proposed.evidence.push(WorkflowEvidence {
            source: "observed".into(),
            detail: "Invented activity".into(),
        });
        let fixture=json!({"workflow":proposed,"question":"Where do the invoices come from?","missingInformation":["Invoice source"],"complete":false}).to_string();
        apply_response(&mut current, &fixture).unwrap();
        assert_eq!(current.workflow.name, "My invoice workflow");
        assert_eq!(current.workflow.trigger, "Friday");
        assert!(!current.workflow.confirmed);
        assert_eq!(
            current.workflow.evidence.last().unwrap().source,
            "hypothesis"
        );
        assert_eq!(
            current.messages.last().unwrap().content,
            "Where do the invoices come from?"
        );
        let rev = current.revision;
        persist(&db, &mut current, Some(rev)).unwrap();
        assert_eq!(
            session(&db, &initial.id).unwrap().workflow.trigger,
            "Friday"
        );
        assert!(graph::get_history(&db.conn(), &initial.id).unwrap().len() >= 3);
    }
    #[test]
    fn invalid_provider_json_and_premature_completion_are_rejected_or_corrected() {
        let db = Database::in_memory().unwrap();
        let mut s = start(&db, "Review invoices".into(), None).unwrap();
        assert!(apply_response(&mut s, "not json").is_err());
        let fixture =
            json!({"workflow":s.workflow,"question":null,"missingInformation":[],"complete":true})
                .to_string();
        apply_response(&mut s, &fixture).unwrap();
        assert_eq!(s.status, "active");
        assert!(s.messages.last().unwrap().content.contains("business goal"));
        let contradictory=json!({"workflow":s.workflow,"question":"Another question?","missingInformation":[],"complete":true}).to_string();
        assert!(apply_response(&mut s, &contradictory).is_err());
        let mut wrong = s.workflow.clone();
        wrong.id = "forged".into();
        assert!(apply_response(
            &mut s,
            &json!({"workflow":wrong,"question":"Next?","missingInformation":[],"complete":false})
                .to_string()
        )
        .is_err());
        delete_session(&db, &s.id).unwrap();
        assert!(session(&db, &s.id).is_err());
        assert!(graph::get_history(&db.conn(), &s.id).unwrap().is_empty());
    }
    #[test]
    fn sessions_resume_and_user_corrections_are_authoritative() {
        let db = Database::in_memory().unwrap();
        let started = start(&db, "Check vendor invoices every Friday".into(), None).unwrap();
        let paused = set_status(&db, &started.id, "paused").unwrap();
        assert_eq!(paused.status, "paused");
        assert_eq!(session(&db, &started.id).unwrap().messages.len(), 2);
        let resumed = set_status(&db, &started.id, "active").unwrap();
        assert!(resumed.revision > paused.revision);
        let mut doc = resumed.workflow.clone();
        doc.confirmed = true;
        doc.name = "Friday invoices".into();
        doc.trigger = "Friday morning".into();
        doc.evidence.push(WorkflowEvidence {
            source: "observed".into(),
            detail: "User correction".into(),
        });
        let saved = save_workflow(&db, doc.clone()).unwrap();
        assert!(saved.confirmed);
        assert_eq!(saved.evidence.last().unwrap().source, "user_confirmed");
        assert!(save_workflow(&db, doc).is_err());
        assert_eq!(workflows(&db).unwrap()[0].name, "Friday invoices");
    }
    #[test]
    fn stale_provider_results_cannot_overwrite_pause_or_correction() {
        let db = Database::in_memory().unwrap();
        let mut pending = start(&db, "Review requests".into(), None).unwrap();
        let revision = pending.revision;
        set_status(&db, &pending.id, "paused").unwrap();
        pending.workflow.name = "Stale".into();
        assert!(persist(&db, &mut pending, Some(revision)).is_err());
        assert_eq!(session(&db, &pending.id).unwrap().status, "paused");
        assert_ne!(workflows(&db).unwrap()[0].name, "Stale");
    }
    #[test]
    fn schema_rejects_invalid_confidence_and_dependency_cycles() {
        let db = Database::in_memory().unwrap();
        let mut doc = start(&db, "Handle reports".into(), None).unwrap().workflow;
        doc.confidence = 1.5;
        assert!(validate_workflow(&doc).is_err());
        doc.confidence = 0.5;
        doc.steps.push(WorkflowStep {
            id: "a".into(),
            name: "Review".into(),
            description: String::new(),
            actor: String::new(),
            application: String::new(),
            inputs: vec![],
            outputs: vec![],
            depends_on: vec!["a".into()],
            decision: None,
            requires_approval: false,
            evidence: vec![],
            confidence: 0.5,
        });
        assert!(validate_workflow(&doc).is_err());
    }
    #[test]
    fn selected_context_is_provisional_and_raw_metadata_is_removed() {
        let db = Database::in_memory().unwrap();
        let context = ThreadContext {
            version: 1,
            subject: "Invoice review".into(),
            signal_count: 999,
            apps: vec!["Forged observation".into()],
            modified_files: vec!["/private/file".into()],
            observed_from: None,
            observed_through: None,
            events: vec![],
        };
        let s = start(&db, "Check invoices".into(), Some(context)).unwrap();
        assert!(s.messages[1].content.contains("Invoice review"));
        let lead = s.thread_context.unwrap();
        assert!(lead.apps.is_empty());
        assert!(lead.modified_files.is_empty());
        assert_eq!(lead.signal_count, 0);
        assert!(s.workflow.evidence.iter().all(|e| e.source != "observed"));
    }
    #[test]
    fn deletion_purges_sessions_documents_and_graph() {
        let db = Database::in_memory().unwrap();
        start(&db, "Prepare weekly report".into(), None).unwrap();
        db.delete_all_local_data().unwrap();
        assert!(sessions(&db).unwrap().is_empty());
        assert!(workflows(&db).unwrap().is_empty());
    }
}
