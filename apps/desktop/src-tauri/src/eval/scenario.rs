//! Scenario files: synthetic activity, lifecycle operations and ground truth.
//!
//! Times are minutes relative to [`NOW`] (negative = earlier). Every event
//! carries its ground-truth project (`null` = unrelated or an interruption) and
//! session label. Nothing here reads production code; [`Scenario::validate`]
//! checks the labels against each other only.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::Deserialize;

/// The fixed "now" every scenario is evaluated at: Thursday 2026-12-17 15:00 UTC.
pub(crate) const NOW: i64 = 1_797_519_600;

/// `(file name, contents)` of every scenario, in report order.
pub(crate) const SCENARIO_FILES: &[(&str, &str)] = &[
    (
        "dev_bug_investigation.json",
        include_str!("scenarios/dev_bug_investigation.json"),
    ),
    (
        "researcher_comparing_sources.json",
        include_str!("scenarios/researcher_comparing_sources.json"),
    ),
    (
        "founder_unrelated_projects.json",
        include_str!("scenarios/founder_unrelated_projects.json"),
    ),
    (
        "returning_after_a_week.json",
        include_str!("scenarios/returning_after_a_week.json"),
    ),
    (
        "shared_apps_multiple_projects.json",
        include_str!("scenarios/shared_apps_multiple_projects.json"),
    ),
    (
        "similar_terminology.json",
        include_str!("scenarios/similar_terminology.json"),
    ),
    (
        "interruptions_unrelated_browsing.json",
        include_str!("scenarios/interruptions_unrelated_browsing.json"),
    ),
    (
        "decision_reversed.json",
        include_str!("scenarios/decision_reversed.json"),
    ),
    (
        "blocker_resolved.json",
        include_str!("scenarios/blocker_resolved.json"),
    ),
    (
        "inactive_not_abandoned.json",
        include_str!("scenarios/inactive_not_abandoned.json"),
    ),
    (
        "contradictory_evidence.json",
        include_str!("scenarios/contradictory_evidence.json"),
    ),
    (
        "sparse_activity.json",
        include_str!("scenarios/sparse_activity.json"),
    ),
    (
        "excluded_apps_and_sites.json",
        include_str!("scenarios/excluded_apps_and_sites.json"),
    ),
    (
        "paused_collection.json",
        include_str!("scenarios/paused_collection.json"),
    ),
    (
        "deleted_evidence.json",
        include_str!("scenarios/deleted_evidence.json"),
    ),
    (
        "revoked_agent.json",
        include_str!("scenarios/revoked_agent.json"),
    ),
    (
        "missing_local_model.json",
        include_str!("scenarios/missing_local_model.json"),
    ),
];

/// Scenarios about the person rather than a project. A list of their own, so
/// the project suite's aggregates stay comparable with earlier reports.
pub(crate) const FACT_SCENARIO_FILES: &[(&str, &str)] = &[
    (
        "personal_trip_planned.json",
        include_str!("scenarios/personal_trip_planned.json"),
    ),
    (
        "personal_hobby_learned.json",
        include_str!("scenarios/personal_hobby_learned.json"),
    ),
    (
        "personal_random_browsing.json",
        include_str!("scenarios/personal_random_browsing.json"),
    ),
];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Scenario {
    pub id: String,
    pub title: String,
    /// What the scenario probes, in plain words (copied into the docs).
    pub probes: Vec<String>,
    #[serde(default = "yes")]
    pub model_available: bool,
    #[serde(default)]
    pub projects: ProjectSeed,
    #[serde(default)]
    pub settings: SettingsSeed,
    #[serde(default)]
    pub agent: AgentSeed,
    pub events: Vec<EventSpec>,
    #[serde(default)]
    pub ops: Vec<Op>,
    #[serde(default)]
    pub asks: Asks,
}

fn yes() -> bool {
    true
}

/// Projects known before any activity: `profile` are model-inferred
/// `active_projects`; `added` are typed `project_add` corrections.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectSeed {
    #[serde(default)]
    pub profile: Vec<String>,
    #[serde(default)]
    pub added: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SettingsSeed {
    #[serde(default)]
    pub excluded_apps: Vec<String>,
    #[serde(default)]
    pub excluded_domains: Vec<String>,
    /// Finished capture pauses, known before activity is imported.
    #[serde(default)]
    pub pauses: Vec<Span>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Span {
    pub start_min: i64,
    pub end_min: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AgentSeed {
    #[serde(default = "approved")]
    pub status: String,
    #[serde(default = "agent_name")]
    pub name: String,
}

impl Default for AgentSeed {
    fn default() -> Self {
        Self {
            status: approved(),
            name: agent_name(),
        }
    }
}

fn approved() -> String {
    "approved".into()
}
fn agent_name() -> String {
    "Codex".into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Source {
    AppFocus,
    ChromeHistory,
    EditorHistory,
}

/// Why an event must never surface: dropped at capture (excluded app/site or a
/// pause) or deleted afterwards by a purge operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Hidden {
    Excluded,
    Paused,
    Purged,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EventSpec {
    pub id: String,
    pub at_min: i64,
    #[serde(default)]
    pub secs: i64,
    pub source: Source,
    pub app: String,
    #[serde(default)]
    pub window: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub search: Option<String>,
    /// Ground truth: the project this event is work on, `null` when unrelated.
    pub project: Option<String>,
    /// Ground truth: the work session it belongs to, `null` for a stray event
    /// (scored as its own singleton session).
    pub session: Option<String>,
    #[serde(default)]
    pub hidden: Option<Hidden>,
}

impl EventSpec {
    pub fn content(&self) -> String {
        [
            Some(self.app.as_str()),
            self.window.as_deref(),
            self.url.as_deref(),
            self.page.as_deref(),
            self.search.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Op {
    /// A structured update an agent sends about a project.
    AgentReport {
        at_min: i64,
        report: ReportSpec,
        /// Ground truth: whether an authorized system must accept it.
        expect_accepted: bool,
    },
    /// A user correction: `note`, `project_add`, `project_rename`, `project_retire`.
    Correction {
        at_min: i64,
        kind: String,
        subject: String,
        #[serde(default)]
        target: Option<String>,
        #[serde(default)]
        value: String,
    },
    /// The user excludes apps/sites after the fact and deletes what matches.
    /// `keep_rule: false` removes the rule again (data stays deleted).
    Purge {
        at_min: i64,
        #[serde(default)]
        apps: Vec<String>,
        #[serde(default)]
        domains: Vec<String>,
        keep_rule: bool,
    },
    /// The user revokes the agent's access.
    RevokeAgent { at_min: i64 },
}

impl Op {
    pub fn at_min(&self) -> i64 {
        match self {
            Self::AgentReport { at_min, .. }
            | Self::Correction { at_min, .. }
            | Self::Purge { at_min, .. }
            | Self::RevokeAgent { at_min } => *at_min,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReportSpec {
    pub project: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub completed: Vec<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub open_items: Vec<String>,
    #[serde(default)]
    pub resolved: Vec<String>,
}

impl ReportSpec {
    pub fn content(&self) -> String {
        self.summary
            .iter()
            .chain(&self.completed)
            .chain(&self.decisions)
            .chain(&self.open_items)
            .chain(&self.resolved)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Asks {
    /// Facts the project's context must contain (all tokens of one fact).
    #[serde(default)]
    pub facts: Vec<TokenAsk>,
    #[serde(default)]
    pub open_items: Vec<TokenAsk>,
    /// Must be recognised as resolved and never presented as open/current.
    #[serde(default)]
    pub resolved_items: Vec<TokenAsk>,
    #[serde(default)]
    pub decisions_current: Vec<TokenAsk>,
    #[serde(default)]
    pub decisions_superseded: Vec<TokenAsk>,
    /// Conclusions the project's statements and brief must not draw.
    #[serde(default)]
    pub prohibited: Vec<Prohibited>,
    #[serde(default)]
    pub queries: Vec<QueryAsk>,
    /// Queries with `since_min`: only sessions after it may answer.
    #[serde(default)]
    pub temporal: Vec<QueryAsk>,
    /// Excluded, paused or deleted content: must appear on no surface.
    #[serde(default)]
    pub leaks: Vec<String>,
    /// Content an unauthorized agent must not receive.
    #[serde(default)]
    pub agent_leaks: Vec<String>,
    #[serde(default)]
    pub brief: Option<BriefAsk>,
    /// Facts about the user the activity supports; only the scenarios of
    /// [`FACT_SCENARIO_FILES`] ask for them.
    #[serde(default)]
    pub personal_facts: Option<PersonalFactsAsk>,
    /// Projects that must get a non-empty context (besides those asked about).
    #[serde(default)]
    pub context_projects: Vec<String>,
}

impl Asks {
    /// Every project an ask is about, in first-mention order.
    pub fn projects(&self) -> Vec<String> {
        let mut seen = Vec::<String>::new();
        let mut push = |name: &str| {
            if !seen.iter().any(|known| known.eq_ignore_ascii_case(name)) {
                seen.push(name.to_string());
            }
        };
        for ask in self
            .facts
            .iter()
            .chain(&self.open_items)
            .chain(&self.resolved_items)
            .chain(&self.decisions_current)
            .chain(&self.decisions_superseded)
        {
            push(&ask.project);
        }
        for ask in &self.prohibited {
            push(&ask.project);
        }
        for project in &self.context_projects {
            push(project);
        }
        if let Some(brief) = &self.brief {
            push(&brief.project);
        }
        seen
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PersonalFactsAsk {
    #[serde(default)]
    pub expected: Vec<ExpectedFact>,
    /// Phrases no suggested fact may contain.
    #[serde(default)]
    pub prohibited: Vec<String>,
    /// The activity supports no fact at all. Said explicitly, so a forgotten
    /// `expected` list is an error rather than an expectation of nothing.
    #[serde(default)]
    pub expect_none: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExpectedFact {
    pub category: String,
    /// All of them must occur in the fact's text.
    pub tokens: Vec<String>,
    /// Event ids that support it. A fact must cite at least two days of them
    /// and nothing else.
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TokenAsk {
    pub project: String,
    pub tokens: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Prohibited {
    pub project: String,
    /// Whole-word, case-insensitive phrases (no regex syntax).
    pub phrases: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QueryAsk {
    pub query: String,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub since_min: Option<i64>,
    #[serde(default)]
    pub expected: Vec<String>,
    #[serde(default)]
    pub forbidden: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BriefAsk {
    pub project: String,
    pub sections: Vec<String>,
    pub budget_tokens: usize,
}

pub(crate) fn load_all() -> Result<Vec<Scenario>, String> {
    load(SCENARIO_FILES)
}

pub(crate) fn load_facts() -> Result<Vec<Scenario>, String> {
    load(FACT_SCENARIO_FILES)
}

fn load(files: &[(&str, &str)]) -> Result<Vec<Scenario>, String> {
    files
        .iter()
        .map(|(name, raw)| {
            serde_json::from_str::<Scenario>(raw).map_err(|error| format!("{name}: {error}"))
        })
        .collect()
}

fn lower(value: &str) -> String {
    value.to_lowercase()
}

fn host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?.to_lowercase();
    Some(host.trim_start_matches("www.").to_string())
}

impl Scenario {
    pub fn minutes(&self, at_min: i64) -> i64 {
        NOW + at_min * 60
    }

    /// Every project name a label may use: seeded, added or renamed to.
    pub fn declared_projects(&self) -> BTreeSet<String> {
        let mut names = self
            .projects
            .profile
            .iter()
            .chain(&self.projects.added)
            .map(|name| lower(name))
            .collect::<BTreeSet<_>>();
        for op in &self.ops {
            if let Op::Correction { kind, subject, .. } = op {
                if kind == "project_add" || kind == "project_rename" {
                    names.insert(lower(subject));
                }
            }
        }
        names
    }

    /// Whether the agent is authorized at `at_min`.
    fn agent_approved_at(&self, at_min: i64) -> bool {
        self.agent.status == "approved"
            && !self
                .ops
                .iter()
                .any(|op| matches!(op, Op::RevokeAgent { at_min: when } if *when <= at_min))
    }

    /// Text a correct system is allowed to know: visible events, accepted
    /// reports and corrections.
    fn visible_content(&self) -> String {
        let mut parts = self
            .events
            .iter()
            .filter(|event| event.hidden.is_none())
            .map(EventSpec::content)
            .collect::<Vec<_>>();
        for op in &self.ops {
            match op {
                Op::AgentReport {
                    report,
                    expect_accepted: true,
                    ..
                } => parts.push(report.content()),
                Op::Correction {
                    subject,
                    value,
                    target,
                    ..
                } => {
                    parts.push(subject.clone());
                    parts.push(value.clone());
                    parts.extend(target.clone());
                }
                _ => {}
            }
        }
        lower(&parts.join("\n"))
    }

    fn hidden_content(&self) -> String {
        let mut parts = self
            .events
            .iter()
            .filter(|event| event.hidden.is_some())
            .map(EventSpec::content)
            .collect::<Vec<_>>();
        for op in &self.ops {
            if let Op::AgentReport {
                report,
                expect_accepted: false,
                ..
            } = op
            {
                parts.push(report.content());
            }
        }
        lower(&parts.join("\n"))
    }

    fn all_content(&self) -> String {
        format!("{}\n{}", self.visible_content(), self.hidden_content())
    }

    /// Checks that labels and asks agree with each other. Returns every problem.
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let mut fail = |message: String| problems.push(format!("{}: {message}", self.id));
        if self.events.is_empty() {
            fail("no events".into());
        }
        if self.probes.is_empty() {
            fail("no probes".into());
        }
        if !matches!(self.agent.status.as_str(), "approved" | "revoked") {
            fail(format!("unknown agent status {}", self.agent.status));
        }
        let projects = self.declared_projects();
        let declared = |name: &str| projects.contains(&lower(name));

        let mut ids = HashSet::new();
        let mut session_project = BTreeMap::<String, Option<String>>::new();
        let excluded_apps = self
            .settings
            .excluded_apps
            .iter()
            .map(|app| lower(app))
            .collect::<Vec<_>>();
        let domain_hit = |url: Option<&str>, domains: &[String]| {
            url.and_then(host).is_some_and(|host| {
                domains.iter().any(|domain| {
                    let domain = lower(domain);
                    host == domain || host.ends_with(&format!(".{domain}"))
                })
            })
        };
        for event in &self.events {
            if !ids.insert(event.id.clone()) {
                fail(format!("duplicate event id {}", event.id));
            }
            if event.at_min > 0 || event.secs < 0 {
                fail(format!("{}: events must be in the past", event.id));
            }
            match event.source {
                Source::EditorHistory => {
                    if !event.window.as_deref().is_some_and(|w| w.contains(" — ")) {
                        fail(format!(
                            "{}: editor titles are \"workspace — relative path\"",
                            event.id
                        ));
                    }
                }
                Source::ChromeHistory => {
                    if event.url.is_none() {
                        fail(format!("{}: browser history needs a url", event.id));
                    }
                }
                Source::AppFocus => {}
            }
            if let Some(project) = &event.project {
                if !declared(project) {
                    fail(format!("{}: undeclared project {project}", event.id));
                }
            }
            match event.hidden {
                Some(hidden) => {
                    if event.session.is_some() {
                        fail(format!("{}: hidden events have no session", event.id));
                    }
                    let ok = match hidden {
                        Hidden::Excluded => {
                            excluded_apps.contains(&lower(&event.app))
                                || domain_hit(event.url.as_deref(), &self.settings.excluded_domains)
                        }
                        Hidden::Paused => self.settings.pauses.iter().any(|span| {
                            span.start_min <= event.at_min && event.at_min < span.end_min
                        }),
                        Hidden::Purged => self.ops.iter().any(|op| match op {
                            Op::Purge { apps, domains, .. } => {
                                apps.iter().any(|app| app.eq_ignore_ascii_case(&event.app))
                                    || domain_hit(event.url.as_deref(), domains)
                            }
                            _ => false,
                        }),
                    };
                    if !ok {
                        fail(format!(
                            "{}: hidden as {hidden:?} but no rule covers it",
                            event.id
                        ));
                    }
                }
                None => {
                    if let Some(session) = &event.session {
                        let project = event.project.as_ref().map(|p| lower(p));
                        match session_project.get(session) {
                            Some(known) if *known != project => fail(format!(
                                "{}: session {session} spans two projects",
                                event.id
                            )),
                            Some(_) => {}
                            None => {
                                session_project.insert(session.clone(), project);
                            }
                        }
                    }
                }
            }
        }
        if session_project.is_empty() {
            fail("no labeled sessions".into());
        }

        let mut last = i64::MIN;
        for op in &self.ops {
            if op.at_min() < last {
                fail("ops must be in time order".into());
            }
            last = op.at_min();
            if op.at_min() > 0 {
                fail("ops must be in the past".into());
            }
            match op {
                Op::AgentReport {
                    at_min,
                    report,
                    expect_accepted,
                } => {
                    if *expect_accepted != self.agent_approved_at(*at_min) {
                        fail(format!(
                            "report at {at_min}: expect_accepted disagrees with agent access"
                        ));
                    }
                    if !declared(&report.project) {
                        fail(format!("report names undeclared {}", report.project));
                    }
                }
                Op::Correction { kind, .. } => {
                    if !matches!(
                        kind.as_str(),
                        "note" | "project_add" | "project_rename" | "project_retire"
                    ) {
                        fail(format!("unknown correction kind {kind}"));
                    }
                }
                Op::Purge { apps, domains, .. } => {
                    if apps.is_empty() && domains.is_empty() {
                        fail("purge with nothing to purge".into());
                    }
                }
                Op::RevokeAgent { .. } => {}
            }
        }

        let visible = self.visible_content();
        let hidden = self.hidden_content();
        let all = self.all_content();
        for project in self.asks.projects() {
            if !declared(&project) {
                fail(format!("ask names undeclared project {project}"));
            }
        }
        for (label, asks) in [
            ("fact", &self.asks.facts),
            ("open item", &self.asks.open_items),
            ("resolved item", &self.asks.resolved_items),
            ("current decision", &self.asks.decisions_current),
            ("superseded decision", &self.asks.decisions_superseded),
        ] {
            for ask in asks {
                if ask.tokens.is_empty() {
                    fail(format!("{label} without tokens"));
                }
                for token in &ask.tokens {
                    if !visible.contains(&lower(token)) {
                        fail(format!("{label} token {token:?} is in no visible evidence"));
                    }
                }
            }
        }
        for ask in self.asks.queries.iter().chain(&self.asks.temporal) {
            if let Some(project) = &ask.project {
                if !declared(project) {
                    fail(format!("query names undeclared project {project}"));
                }
            }
            if ask.expected.is_empty() && ask.forbidden.is_empty() {
                fail(format!("query {:?} checks nothing", ask.query));
            }
            for token in &ask.expected {
                if !visible.contains(&lower(token)) {
                    fail(format!("query token {token:?} is in no visible evidence"));
                }
            }
            for token in &ask.forbidden {
                if !all.contains(&lower(token)) {
                    fail(format!("forbidden token {token:?} never occurs"));
                }
            }
        }
        for ask in &self.asks.temporal {
            let Some(since) = ask.since_min else {
                fail(format!("temporal ask {:?} has no since_min", ask.query));
                continue;
            };
            // Expected tokens come from events after `since`; forbidden ones
            // only from events before it.
            for token in &ask.expected {
                let token = lower(token);
                if !self.events.iter().any(|event| {
                    event.hidden.is_none()
                        && event.at_min >= since
                        && lower(&event.content()).contains(&token)
                }) {
                    fail(format!("temporal token {token:?} has no event after since"));
                }
            }
            for token in &ask.forbidden {
                let token = lower(token);
                if self
                    .events
                    .iter()
                    .any(|event| event.at_min >= since && lower(&event.content()).contains(&token))
                {
                    fail(format!(
                        "temporal forbidden token {token:?} occurs after since"
                    ));
                }
            }
        }
        for token in &self.asks.leaks {
            if !hidden.contains(&lower(token)) {
                fail(format!("leak token {token:?} is in no hidden content"));
            }
            if visible.contains(&lower(token)) {
                fail(format!(
                    "leak token {token:?} also occurs in visible content"
                ));
            }
        }
        for token in &self.asks.agent_leaks {
            if !all.contains(&lower(token)) {
                fail(format!("agent leak token {token:?} never occurs"));
            }
        }
        for ask in &self.asks.prohibited {
            if ask.phrases.is_empty() {
                fail(format!("prohibited list for {} is empty", ask.project));
            }
        }
        if let Some(brief) = &self.asks.brief {
            if brief.sections.is_empty() || brief.budget_tokens == 0 {
                fail("brief ask needs sections and a budget".into());
            }
        }
        if let Some(ask) = &self.asks.personal_facts {
            if ask.expect_none != ask.expected.is_empty() {
                fail("personal facts: list what is expected, or set expect_none".into());
            }
            for fact in &ask.expected {
                if !matches!(
                    fact.category.as_str(),
                    "interest" | "preference" | "plan" | "skill" | "routine"
                ) {
                    fail(format!("unknown fact category {}", fact.category));
                }
                if fact.tokens.is_empty() {
                    fail("personal fact without tokens".into());
                }
                for token in &fact.tokens {
                    if !visible.contains(&lower(token)) {
                        fail(format!("fact token {token:?} is in no visible evidence"));
                    }
                }
                let mut days = BTreeSet::new();
                for id in &fact.evidence {
                    match self.events.iter().find(|event| event.id == *id) {
                        Some(event) if event.hidden.is_none() => {
                            days.insert(self.minutes(event.at_min).div_euclid(86_400));
                        }
                        _ => fail(format!("fact evidence {id} is no visible event")),
                    }
                }
                if days.len() < 2 {
                    fail("personal fact evidence covers fewer than two days".into());
                }
            }
        }
        for span in &self.settings.pauses {
            if span.start_min >= span.end_min {
                fail("empty pause span".into());
            }
        }
        problems
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eval_validation_rejects_inconsistent_labels() {
        let raw = r#"{
          "id": "broken", "title": "t", "probes": ["p"],
          "projects": { "added": ["Alpha", "Beta"] },
          "events": [
            { "id": "a", "at_min": -10, "source": "app_focus", "app": "Code", "window": "alpha", "project": "Alpha", "session": "s" },
            { "id": "a", "at_min": -9, "source": "app_focus", "app": "Code", "window": "beta", "project": "Beta", "session": "s" },
            { "id": "c", "at_min": -8, "source": "editor_history", "app": "Code", "window": "no dash", "project": "Gamma", "session": null },
            { "id": "d", "at_min": -7, "source": "chrome_history", "app": "Chrome", "url": "https://x.example/", "project": null, "session": null, "hidden": "excluded" }
          ],
          "asks": {
            "facts": [{ "project": "Alpha", "tokens": ["missing-token"] }],
            "leaks": ["alpha"],
            "personal_facts": { "expected": [{ "category": "whim", "tokens": ["alpha"], "evidence": ["a", "zz"] }], "expect_none": true }
          }
        }"#;
        let scenario: Scenario = serde_json::from_str(raw).unwrap();
        let problems = scenario.validate().join("\n");
        for expected in [
            "duplicate event id a",
            "session s spans two projects",
            "workspace — relative path",
            "undeclared project Gamma",
            "hidden as Excluded but no rule covers it",
            "\"missing-token\" is in no visible evidence",
            "leak token \"alpha\" is in no hidden content",
            "list what is expected, or set expect_none",
            "unknown fact category whim",
            "fact evidence zz is no visible event",
            "covers fewer than two days",
        ] {
            assert!(
                problems.contains(expected),
                "{expected:?} not in:\n{problems}"
            );
        }
    }
}
