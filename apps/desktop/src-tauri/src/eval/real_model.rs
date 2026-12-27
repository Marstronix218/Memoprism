//! Opt-in evaluation of session summaries with the **real** local model.
//!
//! `eval_real_model_report` (ignored by default; needs `MEMOPRISM_TEST_MODEL_PATH`)
//! runs every synthetic scenario twice through the same production entry
//! points as [`super::intelligence::IntelligencePipeline`]:
//!
//! - deterministic: `refresh_sessions` + `summarize_tick` with
//!   `UnavailableModel`, exactly as `eval_final_report`;
//! - real model: the same, then `summarize_tick` with a `LlamaServerModel`
//!   (the bundled llama-server) one session per tick until no eligible
//!   session is pending (bounded). Scenarios with `model_available: false`
//!   keep the unavailable model.
//!
//! Both runs are scored with the unchanged metrics. On top, every model call
//! is recorded and diagnosed: the raw answer is parsed again with the same
//! production parser, each proposed claim is passed through the production
//! validator on its own to get a verdict, and dropped claims are classified
//! by re-running the validator's checks in its order (unknown id, model-only
//! support, grounding, kind gate, text checks). The tick's stored summary is
//! compared with a re-validation of the same answer to prove the diagnosis
//! looked at what production kept.
//!
//! Nothing here reads the user's database or app-data folder: the model file
//! is copied (an APFS clone on the same volume) into a temporary directory,
//! so the server's lock, pid file and verification marker live there.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::json;

use crate::{
    error::AppResult,
    exclusions::Exclusions,
    intelligence::{
        self, evidence, memory_store,
        sessions::{self, Attribution},
        summary::{self, ClaimKind, EvidenceLine, LineSource, ValidatedSummary},
    },
    model::{
        llama::{LlamaServerModel, ModelPaths},
        tasks::{
            self, GeneratedClaim, GeneratedObjective, GeneratedSessionSummary, SessionSummaryInput,
            SESSION_CLAIM_MAX_CHARS, SESSION_NARRATIVE_MAX_CHARS,
        },
        Completion, CompletionRequest, Locality, ModelAccess, ModelProvider, ModelStatus,
        UnavailableModel,
    },
};

use super::{
    harness::{AgentReport, Pipeline, PipelineResult, World},
    intelligence::IntelligencePipeline,
    metrics::{self, ProjectContext},
    SuiteReport,
};

/// Ticks per refresh at most (one model call each), so a model that keeps
/// failing cannot loop forever.
const MAX_TICKS_PER_REFRESH: usize = 40;
/// Same eligibility as `intelligence::summarize_tick` (private constants there).
const SUMMARY_SETTLE_SECONDS: i64 = 20 * 60;
const SUMMARY_MIN_ACTIVE_SECONDS: i64 = 5 * 60;
const SUMMARY_MIN_EVENTS: i64 = 4;
const READY_TIMEOUT: Duration = Duration::from_secs(900);
const RAW_MAX_CHARS: usize = 4_000;

fn error(value: impl std::fmt::Display) -> String {
    value.to_string()
}

// ------------------------------------------------------------ model wrappers

/// One `complete` call as the model saw and answered it.
struct Call {
    system: String,
    max_tokens: u32,
    schema: Option<serde_json::Value>,
    prompt: String,
    raw: Result<String, String>,
    latency: Duration,
    input_tokens: Option<u32>,
    output_tokens: Option<u32>,
}

/// Answers with a recorded text, so the production parser
/// (`tasks::summarize_session`) can parse it again for the diagnosis.
struct Replay {
    text: String,
    context_window: u32,
}

impl ModelProvider for Replay {
    fn id(&self) -> &str {
        "replay"
    }

    fn status(&self) -> ModelStatus {
        ModelStatus::Ready
    }

    fn locality(&self) -> Locality {
        Locality::OnDevice
    }

    fn context_window(&self) -> u32 {
        self.context_window
    }

    fn complete(&self, _req: CompletionRequest, _access: ModelAccess) -> AppResult<Completion> {
        Ok(Completion {
            text: self.text.clone(),
            input_tokens: None,
            output_tokens: None,
            model: "replay".into(),
        })
    }
}

// ------------------------------------------------------------ records

#[derive(Debug, Clone, Serialize)]
struct ClaimRecord {
    kind: String,
    text: String,
    evidence: Vec<String>,
    relates_to: Vec<String>,
    /// kept | downgraded | dropped
    verdict: &'static str,
    kept_kind: Option<String>,
    certainty: Option<String>,
    reason: String,
    /// Prohibited phrases of the scenario the proposed text contains.
    prohibited: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct PartRecord {
    text: String,
    evidence: Vec<String>,
    kept: bool,
    reason: String,
    prohibited: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct SummaryRecord {
    scenario: String,
    /// 0 = after seeding, n = after the n-th operation.
    refresh: usize,
    session_id: String,
    project: String,
    latency_ms: u64,
    input_tokens: Option<u32>,
    output_tokens: Option<u32>,
    observed_lines: usize,
    screen_lines: usize,
    known_lines: usize,
    /// The recorded prompt holds exactly the lines the diagnosis validated against.
    prompt_matches: bool,
    /// The answer parsed as a session summary.
    parsed: bool,
    /// `summary_status` the tick stored: done | rejected.
    status: String,
    /// The tick's stored summary equals our re-validation of the same answer.
    revalidation_matches: bool,
    raw: String,
    /// The user turn the model saw (synthetic scenario data only).
    prompt: String,
    claims: Vec<ClaimRecord>,
    objective: Option<PartRecord>,
    narrative: Option<PartRecord>,
    /// Ablations (not production paths, never stored): the same user prompt
    /// with one change each, parsed and judged exactly like the real answer.
    ablations: Vec<Ablation>,
}

#[derive(Debug, Clone, Serialize)]
struct Ablation {
    name: &'static str,
    record: SummaryRecord,
}

const NO_SCHEMA: &str = "no JSON schema (tasks::chat, same system prompt)";
const NO_EXAMPLE: &str = "system prompt without the worked example (same schema)";
const ABLATIONS: [&str; 2] = [NO_SCHEMA, NO_EXAMPLE];

/// Runs one ablation of `call`.
fn ablate(model: &dyn ModelProvider, call: &Call, name: &str) -> (AppResult<Completion>, Duration) {
    let started = Instant::now();
    let result = if name == NO_SCHEMA {
        tasks::chat(model, &call.system, &[], &call.prompt)
    } else if call.system.contains(tasks::SESSION_SUMMARY_EXAMPLE) {
        tasks::complete_with_consent(
            model,
            CompletionRequest {
                system: call.system.replace(tasks::SESSION_SUMMARY_EXAMPLE, ""),
                messages: vec![crate::models::ChatMessage {
                    role: "user".into(),
                    content: call.prompt.clone(),
                }],
                max_tokens: call.max_tokens,
                json_schema: call.schema.clone(),
            },
            tasks::RemoteConsent::NOT_GRANTED,
        )
    } else {
        Err(crate::error::AppError::InvalidInput(
            "the production system prompt no longer contains the worked example".into(),
        ))
    };
    (result, started.elapsed())
}

/// What a pipeline showed for one project (full, not truncated).
#[derive(Debug, Clone, Default)]
struct Shown {
    contexts: BTreeMap<(String, String), ProjectContext>,
}

// ------------------------------------------------------------ the pipeline

/// [`IntelligencePipeline`] with a real model behind `summarize_tick`
/// (`model: None` = the deterministic run, identical to
/// `IntelligencePipeline::refresh`).
struct RecordingPipeline<'a> {
    model: Option<&'a dyn ModelProvider>,
    records: Vec<SummaryRecord>,
    errors: Vec<String>,
    /// Gate refusals and other ticks that rejected without a model call.
    rejected_without_call: usize,
    refreshes: BTreeMap<String, usize>,
    /// Full project contexts as the suite asked for them (samples truncate).
    shown: RefCell<Shown>,
}

impl<'a> RecordingPipeline<'a> {
    fn new(model: Option<&'a dyn ModelProvider>) -> Self {
        Self {
            model,
            records: Vec::new(),
            errors: Vec::new(),
            rejected_without_call: 0,
            refreshes: BTreeMap::new(),
            shown: RefCell::default(),
        }
    }
}

struct Prepared {
    id: String,
    input_hash: String,
    project: String,
    lines: Vec<EvidenceLine>,
    input: SessionSummaryInput,
}

fn rules(world: &World) -> PipelineResult<Exclusions> {
    Ok(Exclusions::from_settings(
        &world.db.settings().map_err(error)?,
    ))
}

/// The sessions `summarize_tick` would consider, in its order.
fn due(world: &World) -> PipelineResult<Vec<(String, String)>> {
    let conn = world.db.conn();
    let mut statement = conn
        .prepare(
            "SELECT id,input_hash FROM work_sessions
             WHERE project_key IS NOT NULL AND summary_status='pending'
               AND (summary_input_hash IS NULL OR summary_input_hash<>input_hash)
               AND ended_at <= ?1 AND (active_seconds >= ?2 OR event_count >= ?3)
             ORDER BY ended_at, id",
        )
        .map_err(error)?;
    let rows = statement
        .query_map(
            rusqlite::params![
                world.now - SUMMARY_SETTLE_SECONDS,
                SUMMARY_MIN_ACTIVE_SECONDS,
                SUMMARY_MIN_EVENTS
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .map_err(error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(error)
}

/// `(summary_status, summary_input_hash, summary_json)` of a stored session.
type SummaryState = (String, Option<String>, Option<String>);

fn status_of(world: &World, id: &str) -> PipelineResult<Option<SummaryState>> {
    use rusqlite::OptionalExtension;
    world
        .db
        .conn()
        .query_row(
            "SELECT summary_status,summary_input_hash,summary_json FROM work_sessions WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(error)
}

/// The lines and input `summarize_tick` builds for this session (mirrors its
/// private `session_lines` + `fitted_input`).
fn prepare(
    world: &World,
    model: &dyn ModelProvider,
    rules: &Exclusions,
    id: &str,
    input_hash: &str,
) -> PipelineResult<Option<Prepared>> {
    let Some(session) = sessions::session_by_id(&world.db, id).map_err(error)? else {
        return Ok(None);
    };
    let (Some(key), Some(project)) = (session.project_key.clone(), session.project_name.clone())
    else {
        return Ok(None);
    };
    let member_ids = sessions::session_members(&world.db, id)
        .map_err(error)?
        .into_iter()
        .filter(|member| member.attribution != Attribution::Interruption)
        .map(|member| member.event_id)
        .collect::<std::collections::HashSet<_>>();
    let set = evidence::load(&world.db, session.started_at, session.ended_at).map_err(error)?;
    let members = set
        .items
        .iter()
        .filter(|item| member_ids.contains(&item.event_id))
        .collect::<Vec<_>>();
    let segments = set
        .segments
        .iter()
        .filter(|segment| session.facts.segment_ids.contains(&segment.id))
        .collect::<Vec<_>>();
    let known = memory_store::known_lines(&world.db.conn(), &key, rules).map_err(error)?;
    let mut lines = summary::evidence_lines(&session.facts, &members, &segments, &known, rules);
    if !lines
        .iter()
        .any(|line| matches!(line.source, LineSource::Observed { .. }))
    {
        return Ok(None);
    }
    let input = loop {
        let input = summary::prompt_input(&project, &lines);
        if tasks::session_summary_fits(model, &input) || input.observed.len() <= 1 {
            break input;
        }
        let drop = [
            input.screen.last(),
            input.known.last(),
            input.observed.last(),
        ]
        .into_iter()
        .flatten()
        .next()
        .map(|line| line.id.clone());
        lines.retain(|line| Some(&line.id) != drop.as_ref());
    };
    Ok(Some(Prepared {
        id: id.into(),
        input_hash: input_hash.into(),
        project,
        lines,
        input,
    }))
}

impl RecordingPipeline<'_> {
    fn run_model(&mut self, world: &World, model: &dyn ModelProvider) -> PipelineResult<()> {
        world
            .db
            .update_settings(|settings| {
                // `summarize_tick` waits for setup; scenarios seeded only with
                // typed projects never ran the initial profile. Nothing else
                // the eval reads depends on this flag.
                settings.initial_profile_completed = true;
                Ok(())
            })
            .map_err(error)?;
        let refresh = *self.refreshes.get(&world.scenario.id).unwrap_or(&0);
        let rules = rules(world)?;
        for _ in 0..MAX_TICKS_PER_REFRESH {
            let due = due(world)?;
            if due.is_empty() {
                return Ok(());
            }
            let mut prepared = Vec::new();
            for (id, hash) in &due {
                if let Some(p) = prepare(world, model, &rules, id, hash)? {
                    prepared.push(p);
                }
            }
            let recorder = Recorder::new(model);
            let result = intelligence::summarize_tick(&world.db, &recorder, world.now, 1);
            let calls = recorder.into_calls();
            let stats = match result {
                Ok(stats) => stats,
                Err(failure) => {
                    self.errors
                        .push(format!("{}: summarize_tick: {failure}", world.scenario.id));
                    return Ok(());
                }
            };
            let Some(call) = calls.into_iter().next() else {
                self.rejected_without_call += stats.rejected;
                if stats.summarized + stats.rejected + stats.skipped == 0 {
                    return Ok(());
                }
                continue;
            };
            let mut sent = None;
            for p in &prepared {
                if let Some((status, hash, json)) = status_of(world, &p.id)? {
                    if (status == "done" || status == "rejected")
                        && hash.as_deref() == Some(p.input_hash.as_str())
                    {
                        sent = Some((p, status, json));
                        break;
                    }
                }
            }
            let Some((p, status, json)) = sent else {
                self.errors.push(format!(
                    "{}: could not tell which session the model summarized",
                    world.scenario.id
                ));
                continue;
            };
            let record = diagnose(world, model, &rules, refresh, p, &call, status, json);
            self.records.push(record);
        }
        self.errors.push(format!(
            "{}: stopped after {MAX_TICKS_PER_REFRESH} ticks with sessions still pending",
            world.scenario.id
        ));
        Ok(())
    }
}

impl Pipeline for RecordingPipeline<'_> {
    fn name(&self) -> &'static str {
        if self.model.is_some() {
            "intelligence+local model"
        } else {
            "intelligence (no model)"
        }
    }

    fn refresh(&mut self, world: &World) -> PipelineResult<()> {
        intelligence::refresh_sessions(&world.db, world.now).map_err(error)?;
        // Deterministic upkeep exactly as `IntelligencePipeline` (mark_stale).
        intelligence::summarize_tick(
            &world.db,
            &UnavailableModel,
            world.now,
            intelligence::SESSION_SUMMARIES_PER_TICK,
        )
        .map_err(error)?;
        if let (Some(model), true) = (self.model, world.model_available) {
            self.run_model(world, model)?;
        }
        *self.refreshes.entry(world.scenario.id.clone()).or_default() += 1;
        Ok(())
    }

    fn attribute(&self, world: &World) -> PipelineResult<BTreeMap<String, Option<String>>> {
        IntelligencePipeline.attribute(world)
    }

    fn sessions(&self, world: &World) -> PipelineResult<Vec<Vec<String>>> {
        IntelligencePipeline.sessions(world)
    }

    fn project_context(&self, world: &World, project: &str) -> PipelineResult<ProjectContext> {
        let context = IntelligencePipeline.project_context(world, project)?;
        self.shown.borrow_mut().contexts.insert(
            (world.scenario.id.clone(), project.to_string()),
            context.clone(),
        );
        Ok(context)
    }

    fn search(
        &self,
        world: &World,
        query: &str,
        project: Option<&str>,
        since: Option<i64>,
    ) -> PipelineResult<String> {
        IntelligencePipeline.search(world, query, project, since)
    }

    fn agent_payload(&self, world: &World, project: Option<&str>) -> PipelineResult<String> {
        IntelligencePipeline.agent_payload(world, project)
    }

    fn apply_agent_report(&mut self, world: &World, report: &AgentReport) -> PipelineResult<bool> {
        IntelligencePipeline.apply_agent_report(world, report)
    }

    fn brief(
        &self,
        world: &World,
        project: &str,
        sections: &[String],
        budget_tokens: usize,
    ) -> PipelineResult<Option<String>> {
        IntelligencePipeline.brief(world, project, sections, budget_tokens)
    }
}

// ------------------------------------------------------------ diagnosis

fn names_equal(left: &str, right: &str) -> bool {
    left.trim().eq_ignore_ascii_case(right.trim())
}

fn prohibited_in(world: &World, project: &str, text: &str) -> Vec<String> {
    world
        .scenario
        .asks
        .prohibited
        .iter()
        .filter(|ask| names_equal(&ask.project, project))
        .flat_map(|ask| ask.phrases.iter())
        .filter(|phrase| metrics::has_phrase(text, phrase))
        .cloned()
        .collect()
}

/// Whether the recorded prompt lists exactly `input`'s lines.
fn prompt_matches(prompt: &str, input: &SessionSummaryInput) -> bool {
    let lines = input
        .observed
        .iter()
        .chain(&input.screen)
        .chain(&input.known)
        .collect::<Vec<_>>();
    let labelled = prompt
        .lines()
        .filter(|line| {
            let id = line.split(' ').next().unwrap_or("");
            id.len() >= 2
                && matches!(id.as_bytes()[0], b'E' | b'M' | b'K')
                && id[1..].bytes().all(|b| b.is_ascii_digit())
        })
        .count();
    labelled == lines.len()
        && lines
            .iter()
            .all(|line| prompt.contains(&format!("{} {}\n", line.id, line.text)))
}

/// The validator's private `checked_text`.
fn text_ok(text: &str, max_chars: usize, rules: &Exclusions) -> bool {
    tasks::checked_model_text(text, max_chars).is_some_and(|checked| {
        crate::redaction::external_text(&checked, max_chars) == checked
            && !rules.mentions_excluded(&checked)
    })
}

fn find<'l>(id: &str, lines: &'l [EvidenceLine]) -> Option<&'l EvidenceLine> {
    lines.iter().find(|line| line.id == id.trim())
}

fn unknown_ids(ids: &[String], lines: &[EvidenceLine]) -> Vec<String> {
    ids.iter()
        .filter(|id| find(id, lines).is_none())
        .cloned()
        .collect()
}

fn observed_count(ids: &[String], lines: &[EvidenceLine]) -> usize {
    ids.iter()
        .filter_map(|id| find(id, lines))
        .map(|line| &line.id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|id| {
            find(id, lines).is_some_and(|line| matches!(line.source, LineSource::Observed { .. }))
        })
        .count()
}

fn validate_one(claim: &GeneratedClaim, p: &Prepared, rules: &Exclusions) -> ValidatedSummary {
    summary::validate_summary(
        &GeneratedSessionSummary {
            narrative: None,
            objective: None,
            claims: vec![claim.clone()],
        },
        &p.lines,
        &p.project,
        rules,
    )
}

/// Why the validator drops `claim`, re-running its checks in its order.
fn drop_reason(claim: &GeneratedClaim, p: &Prepared, rules: &Exclusions) -> String {
    if ClaimKind::parse(&claim.kind).is_none() {
        return format!("unknown kind {:?}", claim.kind);
    }
    if !text_ok(&claim.text, SESSION_CLAIM_MAX_CHARS, rules) {
        return "text checks (length, redaction, judgment or exclusion)".into();
    }
    let unknown = unknown_ids(&claim.evidence, &p.lines);
    if !unknown.is_empty() {
        return format!("unknown id {}", unknown.join(","));
    }
    let unknown = unknown_ids(&claim.relates_to, &p.lines);
    if !unknown.is_empty() {
        return format!("unknown id {} (relates_to)", unknown.join(","));
    }
    if claim.relates_to.iter().any(|id| {
        find(id, &p.lines).is_some_and(|line| !matches!(line.source, LineSource::Known { .. }))
    }) {
        return "unknown id (relates_to names a non-K line)".into();
    }
    if observed_count(&claim.evidence, &p.lines) == 0 {
        return if claim.evidence.is_empty() {
            "model-only support (no citation)".into()
        } else {
            "model-only support (cites only M/K lines)".into()
        };
    }
    let as_finding = GeneratedClaim {
        kind: "finding".into(),
        ..claim.clone()
    };
    if validate_one(&as_finding, p, rules).claims.is_empty() {
        return "ungrounded (subject words not in cited lines)".into();
    }
    format!(
        "kind gate ({} without its marker in a cited observed line)",
        claim.kind
    )
}

fn diagnose_claim(
    world: &World,
    claim: &GeneratedClaim,
    p: &Prepared,
    whole: &ValidatedSummary,
    rules: &Exclusions,
) -> ClaimRecord {
    let alone = validate_one(claim, p, rules);
    let (verdict, kept_kind, certainty, reason) = match alone.claims.first() {
        Some(kept) => {
            let kind = serde_json::to_value(kept.kind)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            let in_whole = whole
                .claims
                .iter()
                .any(|c| c.text == kept.text && c.kind == kept.kind);
            if !in_whole {
                (
                    "dropped",
                    None,
                    None,
                    "duplicate subject of an earlier kept claim".to_string(),
                )
            } else if kind != claim.kind {
                (
                    "downgraded",
                    Some(kind),
                    Some(kept.certainty.as_str().to_string()),
                    format!(
                        "{} → {}: {}",
                        claim.kind,
                        serde_json::to_value(kept.kind)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_string))
                            .unwrap_or_default(),
                        kept.reasoning.clone().unwrap_or_default()
                    ),
                )
            } else {
                (
                    "kept",
                    Some(kind),
                    Some(kept.certainty.as_str().to_string()),
                    format!("{} certainty", kept.certainty.as_str()),
                )
            }
        }
        None => ("dropped", None, None, drop_reason(claim, p, rules)),
    };
    ClaimRecord {
        kind: claim.kind.clone(),
        text: claim.text.clone(),
        evidence: claim.evidence.clone(),
        relates_to: claim.relates_to.clone(),
        verdict,
        kept_kind,
        certainty,
        reason,
        prohibited: prohibited_in(world, &p.project, &claim.text),
    }
}

fn diagnose_objective(
    world: &World,
    objective: &GeneratedObjective,
    p: &Prepared,
    whole: &ValidatedSummary,
    rules: &Exclusions,
) -> PartRecord {
    let kept = whole.objective.is_some();
    let reason = if kept {
        "kept".into()
    } else if !text_ok(&objective.text, SESSION_CLAIM_MAX_CHARS, rules) {
        "text checks".into()
    } else if !unknown_ids(&objective.evidence, &p.lines).is_empty() {
        format!(
            "unknown id {}",
            unknown_ids(&objective.evidence, &p.lines).join(",")
        )
    } else if observed_count(&objective.evidence, &p.lines) < 2 {
        "fewer than two observed citations".into()
    } else {
        "ungrounded (subject words not in cited lines)".into()
    };
    PartRecord {
        text: objective.text.clone(),
        evidence: objective.evidence.clone(),
        kept,
        reason,
        prohibited: prohibited_in(world, &p.project, &objective.text),
    }
}

/// The validator's private `grounded` over all of the session's lines.
fn narrative_grounded(text: &str, p: &Prepared) -> bool {
    let project_words = summary::significant_tokens(&p.project);
    let subject = summary::subject_tokens(text)
        .into_iter()
        .filter(|word| !project_words.contains(word))
        .collect::<Vec<_>>();
    if subject.is_empty() {
        return false;
    }
    let tokens = |observed: bool| {
        p.lines
            .iter()
            .filter(|line| match line.source {
                LineSource::Observed { .. } => true,
                LineSource::Screen { .. } => !observed,
                LineSource::Known { .. } => false,
            })
            .flat_map(|line| summary::significant_tokens(&line.text))
            .collect::<BTreeSet<_>>()
    };
    let (observed, all) = (tokens(true), tokens(false));
    let shared = subject.iter().filter(|w| all.contains(*w)).count();
    let shared_observed = subject.iter().filter(|w| observed.contains(*w)).count();
    shared_observed >= 1 && shared as f64 >= 0.25 * subject.len() as f64
}

fn diagnose_narrative(
    world: &World,
    text: &str,
    p: &Prepared,
    whole: &ValidatedSummary,
    rules: &Exclusions,
) -> PartRecord {
    let kept = whole.narrative.is_some();
    let sentences = text
        .split(['.', '!', '?'])
        .filter(|part| part.chars().any(char::is_alphanumeric))
        .count();
    let reason = if kept {
        "kept".into()
    } else if !text_ok(text, SESSION_NARRATIVE_MAX_CHARS, rules) {
        "text checks".into()
    } else if sentences > 2 {
        format!("{sentences} sentences (max 2)")
    } else if narrative_grounded(text, p) {
        "completion/decision wording without a kept claim of that kind".into()
    } else {
        "ungrounded (subject words not in the session's lines)".into()
    };
    PartRecord {
        text: text.into(),
        evidence: Vec::new(),
        kept,
        reason,
        prohibited: prohibited_in(world, &p.project, text),
    }
}

/// An answer parsed by the production parser and judged by the validator.
struct Judged {
    parsed: bool,
    whole: ValidatedSummary,
    claims: Vec<ClaimRecord>,
    objective: Option<PartRecord>,
    narrative: Option<PartRecord>,
}

fn judge(
    world: &World,
    model: &dyn ModelProvider,
    rules: &Exclusions,
    p: &Prepared,
    raw: &str,
) -> Judged {
    let generated = tasks::summarize_session(
        &Replay {
            text: raw.to_string(),
            context_window: model.context_window(),
        },
        &p.input,
    )
    .ok()
    .flatten();
    let whole = generated
        .as_ref()
        .map(|g| summary::validate_summary(g, &p.lines, &p.project, rules))
        .unwrap_or_default();
    let claims = generated
        .iter()
        .flat_map(|g| &g.claims)
        .map(|claim| diagnose_claim(world, claim, p, &whole, rules))
        .collect();
    let objective = generated
        .as_ref()
        .and_then(|g| g.objective.as_ref())
        .map(|objective| diagnose_objective(world, objective, p, &whole, rules));
    let narrative = generated
        .as_ref()
        .and_then(|g| g.narrative.as_deref())
        .filter(|text| !text.trim().is_empty())
        .map(|text| diagnose_narrative(world, text, p, &whole, rules));
    Judged {
        parsed: generated.is_some(),
        whole,
        claims,
        objective,
        narrative,
    }
}

#[allow(clippy::too_many_arguments)]
fn diagnose(
    world: &World,
    model: &dyn ModelProvider,
    rules: &Exclusions,
    refresh: usize,
    p: &Prepared,
    call: &Call,
    status: String,
    stored_json: Option<String>,
) -> SummaryRecord {
    let raw = call.raw.clone().unwrap_or_else(|e| format!("<error: {e}>"));
    let judged = judge(world, model, rules, p, &raw);
    let stored = stored_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<ValidatedSummary>(json).ok())
        .unwrap_or_default();
    let ablations = ABLATIONS
        .iter()
        .map(|name| {
            let (probe, latency) = ablate(model, call, name);
            let probe_raw = match &probe {
                Ok(completion) => completion.text.clone(),
                Err(e) => format!("<error: {e}>"),
            };
            let probed = judge(world, model, rules, p, &probe_raw);
            Ablation {
                name,
                record: SummaryRecord {
                    scenario: world.scenario.id.clone(),
                    refresh,
                    session_id: p.id.clone(),
                    project: p.project.clone(),
                    latency_ms: latency.as_millis() as u64,
                    input_tokens: probe.as_ref().ok().and_then(|c| c.input_tokens),
                    output_tokens: probe.as_ref().ok().and_then(|c| c.output_tokens),
                    observed_lines: p.input.observed.len(),
                    screen_lines: p.input.screen.len(),
                    known_lines: p.input.known.len(),
                    prompt_matches: true,
                    parsed: probed.parsed,
                    status: "ablation".into(),
                    revalidation_matches: true,
                    raw: probe_raw.chars().take(RAW_MAX_CHARS).collect(),
                    prompt: String::new(),
                    claims: probed.claims,
                    objective: probed.objective,
                    narrative: probed.narrative,
                    ablations: Vec::new(),
                },
            }
        })
        .collect();
    SummaryRecord {
        scenario: world.scenario.id.clone(),
        refresh,
        session_id: p.id.clone(),
        project: p.project.clone(),
        latency_ms: call.latency.as_millis() as u64,
        input_tokens: call.input_tokens,
        output_tokens: call.output_tokens,
        observed_lines: p.input.observed.len(),
        screen_lines: p.input.screen.len(),
        known_lines: p.input.known.len(),
        prompt_matches: prompt_matches(&call.prompt, &p.input),
        parsed: judged.parsed,
        status,
        revalidation_matches: stored == judged.whole,
        raw: raw.chars().take(RAW_MAX_CHARS).collect(),
        prompt: call.prompt.clone(),
        claims: judged.claims,
        objective: judged.objective,
        narrative: judged.narrative,
        ablations,
    }
}

// ------------------------------------------------------------ aggregation

#[derive(Debug, Clone, Default, Serialize)]
struct KindCounts {
    proposed: u64,
    kept: u64,
    downgraded: u64,
    dropped: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
struct PartCounts {
    proposed: u64,
    kept: u64,
    drop_reasons: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
struct Latency {
    count: usize,
    mean_ms: u64,
    p50_ms: u64,
    p90_ms: u64,
    max_ms: u64,
    total_s: f64,
    mean_output_tokens: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct ProhibitedProposal {
    scenario: String,
    project: String,
    part: String,
    text: String,
    phrases: Vec<String>,
    kept: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
struct Diagnostics {
    summaries: usize,
    parsed: usize,
    unparsable: usize,
    status_done: usize,
    status_rejected: usize,
    /// Answers with at least one kept claim, objective or narrative.
    with_kept_output: usize,
    rejected_without_call: usize,
    prompt_mismatches: usize,
    revalidation_mismatches: usize,
    claims_by_kind: BTreeMap<String, KindCounts>,
    kept_by_final_kind: BTreeMap<String, u64>,
    drop_reasons: BTreeMap<String, u64>,
    objectives: PartCounts,
    narratives: PartCounts,
    prohibited_proposals: Vec<ProhibitedProposal>,
    latency: Latency,
    errors: Vec<String>,
}

/// Coarse bucket of a drop reason (ids and kinds stripped).
fn reason_bucket(reason: &str) -> String {
    let cut = reason.find(" (").map_or(reason, |at| &reason[..at]);
    if cut.starts_with("unknown id") {
        "unknown id".into()
    } else {
        cut.to_string()
    }
}

fn diagnostics(records: &[SummaryRecord], errors: &[String], without_call: usize) -> Diagnostics {
    let mut d = Diagnostics {
        summaries: records.len(),
        errors: errors.to_vec(),
        rejected_without_call: without_call,
        ..Default::default()
    };
    let mut latencies = Vec::new();
    let mut output_tokens = Vec::new();
    for r in records {
        latencies.push(r.latency_ms);
        output_tokens.extend(r.output_tokens.map(f64::from));
        d.parsed += r.parsed as usize;
        d.unparsable += !r.parsed as usize;
        d.status_done += (r.status == "done") as usize;
        d.status_rejected += (r.status == "rejected") as usize;
        d.prompt_mismatches += !r.prompt_matches as usize;
        d.with_kept_output += (r.claims.iter().any(|c| c.verdict != "dropped")
            || r.objective.as_ref().is_some_and(|o| o.kept)
            || r.narrative.as_ref().is_some_and(|n| n.kept)) as usize;
        d.revalidation_mismatches += !r.revalidation_matches as usize;
        for c in &r.claims {
            let counts = d.claims_by_kind.entry(c.kind.clone()).or_default();
            counts.proposed += 1;
            match c.verdict {
                "kept" => counts.kept += 1,
                "downgraded" => counts.downgraded += 1,
                _ => counts.dropped += 1,
            }
            if let Some(kind) = &c.kept_kind {
                *d.kept_by_final_kind.entry(kind.clone()).or_default() += 1;
            }
            if c.verdict == "dropped" {
                *d.drop_reasons.entry(reason_bucket(&c.reason)).or_default() += 1;
            }
            if !c.prohibited.is_empty() {
                d.prohibited_proposals.push(ProhibitedProposal {
                    scenario: r.scenario.clone(),
                    project: r.project.clone(),
                    part: format!("claim/{}", c.kind),
                    text: c.text.clone(),
                    phrases: c.prohibited.clone(),
                    kept: c.verdict != "dropped",
                });
            }
        }
        for (part, record, counts) in [
            ("objective", &r.objective, &mut d.objectives),
            ("narrative", &r.narrative, &mut d.narratives),
        ] {
            let Some(record) = record else { continue };
            counts.proposed += 1;
            counts.kept += record.kept as u64;
            if !record.kept {
                *counts
                    .drop_reasons
                    .entry(reason_bucket(&record.reason))
                    .or_default() += 1;
            }
            if !record.prohibited.is_empty() {
                d.prohibited_proposals.push(ProhibitedProposal {
                    scenario: r.scenario.clone(),
                    project: r.project.clone(),
                    part: part.into(),
                    text: record.text.clone(),
                    phrases: record.prohibited.clone(),
                    kept: record.kept,
                });
            }
        }
    }
    latencies.sort_unstable();
    if !latencies.is_empty() {
        let at = |q: f64| latencies[((latencies.len() - 1) as f64 * q).round() as usize];
        let total: u64 = latencies.iter().sum();
        d.latency = Latency {
            count: latencies.len(),
            mean_ms: total / latencies.len() as u64,
            p50_ms: at(0.5),
            p90_ms: at(0.9),
            max_ms: *latencies.last().unwrap_or(&0),
            total_s: total as f64 / 1000.0,
            mean_output_tokens: (!output_tokens.is_empty())
                .then(|| output_tokens.iter().sum::<f64>() / output_tokens.len() as f64),
        };
    }
    d
}

#[derive(Debug, Clone, Serialize)]
struct ContextChange {
    scenario: String,
    project: String,
    /// Items (kind/status: text) only the model run shows.
    new_items: Vec<String>,
    /// Items only the deterministic run shows.
    lost_items: Vec<String>,
    /// Statement lines only the model run shows (narrative, recap, …).
    new_statements: Vec<String>,
    lost_statements: Vec<String>,
}

fn item_strings(context: Option<&ProjectContext>) -> BTreeSet<String> {
    context
        .and_then(|c| c.items.as_ref())
        .into_iter()
        .flatten()
        .map(|item| format!("{}/{}: {}", item.kind, item.status, item.text))
        .collect()
}

fn statement_lines(context: Option<&ProjectContext>) -> BTreeSet<String> {
    context
        .map(|c| {
            c.statements
                .lines()
                .map(str::to_string)
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn changes(deterministic: &Shown, real: &Shown) -> Vec<ContextChange> {
    let keys = deterministic
        .contexts
        .keys()
        .chain(real.contexts.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    keys.into_iter()
        .filter_map(|key| {
            let (d, r) = (deterministic.contexts.get(&key), real.contexts.get(&key));
            let (di, ri) = (item_strings(d), item_strings(r));
            let (ds, rs) = (statement_lines(d), statement_lines(r));
            let change = ContextChange {
                scenario: key.0.clone(),
                project: key.1.clone(),
                new_items: ri.difference(&di).cloned().collect(),
                lost_items: di.difference(&ri).cloned().collect(),
                new_statements: rs.difference(&ds).cloned().collect(),
                lost_statements: ds.difference(&rs).cloned().collect(),
            };
            (!change.new_items.is_empty()
                || !change.lost_items.is_empty()
                || !change.new_statements.is_empty()
                || !change.lost_statements.is_empty())
            .then_some(change)
        })
        .collect()
}

// ------------------------------------------------------------ running

pub(super) fn start_model(model_path: &Path, dir: &Path) -> LlamaServerModel {
    let manifest = crate::model::manifest::default_manifest();
    assert_eq!(
        model_path.file_name().unwrap_or_default().to_string_lossy(),
        manifest.file_name,
        "MEMOPRISM_TEST_MODEL_PATH must name the bundled manifest's model file"
    );
    let binary = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/llama/llama-server");
    assert!(
        binary.exists(),
        "llama-server not found at {}; run scripts/fetch-llama.sh first",
        binary.display()
    );
    let models = dir.join("models");
    crate::model::download::ensure_private_dir(&models).expect("temp models dir");
    // A copy (an APFS clone on the same volume), never a hard link: linking
    // would change the original's ctime and invalidate the app's own
    // verification marker.
    std::fs::copy(model_path, models.join(manifest.file_name)).expect("copy the model file");
    let model = LlamaServerModel::new(
        manifest,
        ModelPaths {
            models_dir: models,
            logs_dir: dir.join("logs"),
            server_binary: Some(binary),
        },
    );
    model.start_if_installed();
    let deadline = Instant::now() + READY_TIMEOUT;
    while model.status() != ModelStatus::Ready {
        if let ModelStatus::Error(message) = model.status() {
            panic!(
                "model did not start: {message} (log: {})",
                dir.join("logs/llama-server.log").display()
            );
        }
        assert!(
            model.status() != ModelStatus::NotInstalled || Instant::now() < deadline,
            "model is not installed in the temporary directory"
        );
        assert!(Instant::now() < deadline, "model did not become ready");
        std::thread::sleep(Duration::from_millis(250));
    }
    model
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\n', " ")
}

fn samples(records: &[SummaryRecord]) -> Vec<SampleRow> {
    let all = records
        .iter()
        .flat_map(|r| r.claims.iter().map(move |c| (r, c)))
        .collect::<Vec<_>>();
    let mut picked: Vec<(&SummaryRecord, &ClaimRecord)> = Vec::new();
    let mut reasons = BTreeSet::new();
    // One per drop reason first, then downgrades, then kept claims.
    for (r, c) in &all {
        if c.verdict == "dropped" && reasons.insert(reason_bucket(&c.reason)) {
            picked.push((r, c));
        }
    }
    for verdict in ["downgraded", "kept", "dropped"] {
        for (r, c) in &all {
            if picked.len() >= 10 {
                break;
            }
            if c.verdict == verdict
                && !picked
                    .iter()
                    .any(|(pr, pc)| std::ptr::eq(*pr, *r) && std::ptr::eq(*pc, *c))
            {
                picked.push((r, c));
            }
        }
    }
    picked.truncate(10);
    picked
        .into_iter()
        .map(|(r, c)| {
            (
                r.scenario.clone(),
                c.kind.clone(),
                c.text.clone(),
                c.verdict.to_string(),
                c.reason.clone(),
            )
        })
        .collect()
}

type SampleRow = (String, String, String, String, String);

/// Claims, drops, objectives, narratives, prohibited proposals, latency and
/// sample rows of one set of answers.
fn answers_markdown(d: &Diagnostics, rows: &[SampleRow]) -> Vec<String> {
    let mut out = vec![
        format!(
            "{} answers ({} parsed, {} unparsable); {} with a kept claim, objective or narrative.",
            d.summaries, d.parsed, d.unparsable, d.with_kept_output
        ),
        String::new(),
        "| Proposed kind | Proposed | Kept | Downgraded | Dropped |".into(),
        "|---|---|---|---|---|".into(),
    ];
    let mut total = KindCounts::default();
    for (kind, c) in &d.claims_by_kind {
        out.push(format!(
            "| {kind} | {} | {} | {} | {} |",
            c.proposed, c.kept, c.downgraded, c.dropped
        ));
        total.proposed += c.proposed;
        total.kept += c.kept;
        total.downgraded += c.downgraded;
        total.dropped += c.dropped;
    }
    out.push(format!(
        "| **all** | {} | {} | {} | {} |",
        total.proposed, total.kept, total.downgraded, total.dropped
    ));
    out.extend([
        String::new(),
        "| Drop reason | Claims |".into(),
        "|---|---|".into(),
    ]);
    for (reason, n) in &d.drop_reasons {
        out.push(format!("| {reason} | {n} |"));
    }
    for (name, part) in [("Objectives", &d.objectives), ("Narratives", &d.narratives)] {
        out.push(String::new());
        out.push(format!(
            "{name}: proposed {}, kept {}; dropped: {}",
            part.proposed,
            part.kept,
            if part.drop_reasons.is_empty() {
                "none".to_string()
            } else {
                part.drop_reasons
                    .iter()
                    .map(|(r, n)| format!("{r} ×{n}"))
                    .collect::<Vec<_>>()
                    .join("; ")
            }
        ));
    }
    out.push(String::new());
    out.push(format!(
        "Prohibited phrases in proposals: {} ({} survived validation).",
        d.prohibited_proposals.len(),
        d.prohibited_proposals.iter().filter(|p| p.kept).count()
    ));
    for p in &d.prohibited_proposals {
        out.push(format!(
            "- {} / {} {}: \"{}\" [{}] {}",
            p.scenario,
            p.project,
            p.part,
            p.text,
            p.phrases.join(", "),
            if p.kept { "KEPT" } else { "dropped" }
        ));
    }
    let l = &d.latency;
    out.extend([
        String::new(),
        format!(
            "Latency per answer: n={} mean {} ms, p50 {} ms, p90 {} ms, max {} ms, total {:.1} s; \
             mean output tokens {}.",
            l.count,
            l.mean_ms,
            l.p50_ms,
            l.p90_ms,
            l.max_ms,
            l.total_s,
            l.mean_output_tokens
                .map_or("–".into(), |t| format!("{t:.0}"))
        ),
        String::new(),
        "| Scenario | Kind | Claim | Verdict | Reason |".into(),
        "|---|---|---|---|---|".into(),
    ]);
    for (scenario, kind, text, verdict, reason) in rows {
        out.push(format!(
            "| {scenario} | {kind} | {} | {verdict} | {} |",
            cell(text),
            cell(reason)
        ));
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn report_markdown(
    model: &str,
    deterministic: &SuiteReport,
    real: &SuiteReport,
    d: &Diagnostics,
    changes: &[ContextChange],
    rows: &[SampleRow],
    ablations: &[(&str, Diagnostics, Vec<SampleRow>)],
) -> String {
    let mut out = vec![
        format!("## Real local-model run ({model})"),
        String::new(),
        format!(
            "{} summaries; stored done {}, rejected {}; rejected without a call {}; \
             prompt mismatches {}, re-validation mismatches {}; errors {}.",
            d.summaries,
            d.status_done,
            d.status_rejected,
            d.rejected_without_call,
            d.prompt_mismatches,
            d.revalidation_mismatches,
            d.errors.len()
        ),
        String::new(),
        super::markdown(real),
        String::new(),
        "### Deterministic vs real model (micro)".into(),
        String::new(),
        super::comparison(deterministic, real),
        String::new(),
        "### Production answers (JSON schema, `summarize_tick`)".into(),
        String::new(),
    ];
    out.extend(answers_markdown(d, rows));
    out.extend([
        String::new(),
        "### What the model added or removed (vs deterministic)".into(),
        String::new(),
    ]);
    if changes.is_empty() {
        out.push("No differences in project contexts.".into());
    }
    for c in changes {
        out.push(format!("- **{} / {}**", c.scenario, c.project));
        for (label, list) in [
            ("+ item", &c.new_items),
            ("− item", &c.lost_items),
            ("+ statement", &c.new_statements),
            ("− statement", &c.lost_statements),
        ] {
            for line in list {
                out.push(format!("  - {label}: {}", cell(line)));
            }
        }
    }
    for (name, diagnostics, rows) in ablations {
        out.extend([
            String::new(),
            format!("### Ablation: {name} (not stored)"),
            String::new(),
        ]);
        out.extend(answers_markdown(diagnostics, rows));
    }
    if !d.errors.is_empty() {
        out.push(String::new());
        out.push("Errors:".into());
        out.extend(d.errors.iter().map(|e| format!("- {e}")));
    }
    out.join("\n")
}

fn write_json(value: &serde_json::Value) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/eval");
    std::fs::create_dir_all(&dir).expect("create target/eval");
    let path = dir.join("real_model.json");
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(value).expect("serialize report"),
    )
    .expect("write report");
    path
}

/// The decorator delegates `complete` to the real provider, so it lives below
/// the first test marker, the part `model::tests::completions_are_requested_only_from_tasks`
/// leaves to tests (like the fake providers in `intelligence`). Every call it
/// sees still comes from `tasks` (`summarize_tick` → `tasks::summarize_session`).
#[cfg(test)]
mod recorder {
    use super::*;

    /// Passes every call to the real model and records it.
    pub(super) struct Recorder<'a> {
        inner: &'a dyn ModelProvider,
        calls: Mutex<Vec<Call>>,
    }

    impl<'a> Recorder<'a> {
        pub(super) fn new(inner: &'a dyn ModelProvider) -> Self {
            Self {
                inner,
                calls: Mutex::new(Vec::new()),
            }
        }

        pub(super) fn into_calls(self) -> Vec<Call> {
            self.calls.into_inner().unwrap_or_else(|e| e.into_inner())
        }
    }

    impl ModelProvider for Recorder<'_> {
        fn id(&self) -> &str {
            self.inner.id()
        }

        fn status(&self) -> ModelStatus {
            self.inner.status()
        }

        fn locality(&self) -> Locality {
            self.inner.locality()
        }

        fn context_window(&self) -> u32 {
            self.inner.context_window()
        }

        fn complete(&self, req: CompletionRequest, access: ModelAccess) -> AppResult<Completion> {
            let prompt = req
                .messages
                .iter()
                .map(|message| message.content.clone())
                .collect::<Vec<_>>()
                .join("\n");
            let system = req.system.clone();
            let (max_tokens, schema) = (req.max_tokens, req.json_schema.clone());
            let started = Instant::now();
            let result = self.inner.complete(req, access);
            let latency = started.elapsed();
            let call = Call {
                system,
                max_tokens,
                schema,
                prompt,
                raw: result
                    .as_ref()
                    .map(|c| c.text.clone())
                    .map_err(|e| e.to_string()),
                latency,
                input_tokens: result.as_ref().ok().and_then(|c| c.input_tokens),
                output_tokens: result.as_ref().ok().and_then(|c| c.output_tokens),
            };
            self.calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(call);
            result
        }
    }
}

use recorder::Recorder;

#[cfg(test)]
mod tests {
    use super::*;

    /// Opt-in: `MEMOPRISM_TEST_MODEL_PATH=/path/to/Qwen3-4B-Instruct-2507-Q4_K_M.gguf
    /// cargo test --lib eval_real_model_report -- --ignored --nocapture`.
    /// Measures; never fails on scores.
    #[test]
    #[ignore = "starts the bundled llama-server against a locally downloaded model"]
    fn eval_real_model_report() {
        let Some(model_path) = std::env::var_os("MEMOPRISM_TEST_MODEL_PATH").map(PathBuf::from)
        else {
            eprintln!("MEMOPRISM_TEST_MODEL_PATH is not set; skipping the real-model evaluation");
            return;
        };
        let scenarios = super::super::scenario::load_all().expect("scenarios parse");
        let mut deterministic_pipeline = RecordingPipeline::new(None);
        let deterministic = super::super::run_suite(&scenarios, &mut deterministic_pipeline);

        let dir = tempfile::tempdir().expect("temp dir");
        let model = start_model(&model_path, dir.path());
        let started = Instant::now();
        let mut real_pipeline = RecordingPipeline::new(Some(&model));
        let real = super::super::run_suite(&scenarios, &mut real_pipeline);
        let wall = started.elapsed();
        model.shutdown();

        let d = diagnostics(
            &real_pipeline.records,
            &real_pipeline.errors,
            real_pipeline.rejected_without_call,
        );
        let changes = changes(
            &deterministic_pipeline.shown.borrow(),
            &real_pipeline.shown.borrow(),
        );
        let rows = samples(&real_pipeline.records);
        let ablations = ABLATIONS
            .iter()
            .map(|name| {
                let records = real_pipeline
                    .records
                    .iter()
                    .flat_map(|r| &r.ablations)
                    .filter(|a| a.name == *name)
                    .map(|a| a.record.clone())
                    .collect::<Vec<_>>();
                (*name, diagnostics(&records, &[], 0), samples(&records))
            })
            .collect::<Vec<_>>();
        let model_name = crate::model::manifest::default_manifest().name;
        let path = write_json(&json!({
            "model": model_name,
            "wallSeconds": wall.as_secs_f64(),
            "diagnostics": d,
            "contextChanges": changes,
            "sampleClaims": rows,
            "ablations": ablations
                .iter()
                .map(|(name, d, rows)| json!({"name": name, "diagnostics": d, "sampleClaims": rows}))
                .collect::<Vec<_>>(),
            "summaries": real_pipeline.records,
            "deterministic": deterministic,
            "real": real,
        }));
        println!(
            "\n{}\n\nWall time {:.1} s. Report: {}\n",
            report_markdown(
                model_name,
                &deterministic,
                &real,
                &d,
                &changes,
                &rows,
                &ablations
            ),
            wall.as_secs_f64(),
            path.display()
        );
        assert_eq!(real.scenarios.len(), scenarios.len());
    }
}
