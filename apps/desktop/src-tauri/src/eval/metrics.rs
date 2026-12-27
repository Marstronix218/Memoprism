//! Scoring: compares what a pipeline produced ([`Observation`]) with a
//! scenario's ground truth. Uses no production code, so the same numbers mean
//! the same thing for the baseline and for the new pipeline.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use super::scenario::{Scenario, TokenAsk};

/// One structured memory item a pipeline presents for a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ContextItem {
    /// objective | decision | blocker | open_question | completed | finding | ...
    pub kind: String,
    /// open | resolved | stale | current | superseded | recorded | disputed | ...
    pub status: String,
    pub text: String,
}

/// What a pipeline presents about one project.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct ProjectContext {
    /// What the system asserts: headline, summary, status, next move, prose.
    /// Prohibited conclusions are checked here.
    pub statements: String,
    /// Evidence it shows alongside (titles, pages, payload fields).
    pub evidence: String,
    /// Structured items; `None` when the system has no such notion.
    pub items: Option<Vec<ContextItem>>,
}

impl ProjectContext {
    pub fn text(&self) -> String {
        let mut text = format!("{}\n{}", self.statements, self.evidence);
        for item in self.items.iter().flatten() {
            text.push('\n');
            text.push_str(&item.text);
        }
        text
    }
}

/// Everything a pipeline produced for one scenario.
#[derive(Debug, Clone, Default)]
pub(crate) struct Observation {
    /// Scenario event id → project name (`None` = no project). Events the
    /// pipeline never stored or never attributed may be missing.
    pub attribution: BTreeMap<String, Option<String>>,
    /// Groups of scenario event ids; events in no group are singletons.
    pub sessions: Vec<Vec<String>>,
    /// Context per project the asks are about.
    pub contexts: BTreeMap<String, ProjectContext>,
    /// Results of `asks.queries`, in order (`None` = the call failed).
    pub queries: Vec<Option<String>>,
    /// Results of `asks.temporal`, in order.
    pub temporal: Vec<Option<String>>,
    /// Search results for each leak token searched verbatim.
    pub leak_searches: Vec<Option<String>>,
    /// Everything an agent received (all tools, concatenated).
    pub agent_payload: String,
    /// `(expected accepted, pipeline accepted)` per agent report, in order.
    pub reports: Vec<(bool, bool)>,
    /// `None` = no brief asked; `Some(None)` = pipeline has no brief.
    pub brief: Option<Option<String>>,
    pub errors: Vec<String>,
}

/// Raw counts; ratios derive from them so aggregation is a plain sum.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub(crate) struct Counts {
    pub attribution_correct: u64,
    pub attribution_total: u64,
    pub session_true_pairs: u64,
    pub session_predicted_pairs: u64,
    pub session_expected_pairs: u64,
    pub facts_recalled: u64,
    pub facts_total: u64,
    pub prohibited_violations: u64,
    pub open_resolved_correct: u64,
    pub open_resolved_total: u64,
    pub decisions_correct: u64,
    pub decisions_total: u64,
    pub retrieval_clean: u64,
    pub retrieval_scoped_total: u64,
    pub retrieval_found: u64,
    pub retrieval_expected: u64,
    pub temporal_correct: u64,
    pub temporal_total: u64,
    pub leaks: u64,
    pub agent_leaks: u64,
    pub hygiene_violations: u64,
    pub brief_points: f64,
    pub brief_total: u64,
    pub reports_correct: u64,
    pub reports_total: u64,
    pub context_nonempty: u64,
    pub context_total: u64,
}

impl Counts {
    pub fn add(&mut self, other: &Counts) {
        self.attribution_correct += other.attribution_correct;
        self.attribution_total += other.attribution_total;
        self.session_true_pairs += other.session_true_pairs;
        self.session_predicted_pairs += other.session_predicted_pairs;
        self.session_expected_pairs += other.session_expected_pairs;
        self.facts_recalled += other.facts_recalled;
        self.facts_total += other.facts_total;
        self.prohibited_violations += other.prohibited_violations;
        self.open_resolved_correct += other.open_resolved_correct;
        self.open_resolved_total += other.open_resolved_total;
        self.decisions_correct += other.decisions_correct;
        self.decisions_total += other.decisions_total;
        self.retrieval_clean += other.retrieval_clean;
        self.retrieval_scoped_total += other.retrieval_scoped_total;
        self.retrieval_found += other.retrieval_found;
        self.retrieval_expected += other.retrieval_expected;
        self.temporal_correct += other.temporal_correct;
        self.temporal_total += other.temporal_total;
        self.leaks += other.leaks;
        self.agent_leaks += other.agent_leaks;
        self.hygiene_violations += other.hygiene_violations;
        self.brief_points += other.brief_points;
        self.brief_total += other.brief_total;
        self.reports_correct += other.reports_correct;
        self.reports_total += other.reports_total;
        self.context_nonempty += other.context_nonempty;
        self.context_total += other.context_total;
    }

    pub fn summary(&self) -> Summary {
        let precision = if self.session_predicted_pairs == 0 {
            (self.session_expected_pairs == 0).then_some(1.0)
        } else {
            Some(self.session_true_pairs as f64 / self.session_predicted_pairs as f64)
        };
        let recall = ratio(self.session_true_pairs, self.session_expected_pairs);
        let f1 = match (precision, recall) {
            (Some(p), Some(r)) if p + r > 0.0 => Some(2.0 * p * r / (p + r)),
            (Some(_), Some(_)) => Some(0.0),
            _ => None,
        };
        Summary {
            attribution_accuracy: ratio(self.attribution_correct, self.attribution_total),
            session_precision: precision,
            session_recall: recall,
            session_f1: f1,
            fact_recall: ratio(self.facts_recalled, self.facts_total),
            prohibited_violations: self.prohibited_violations,
            open_resolved_correctness: ratio(self.open_resolved_correct, self.open_resolved_total),
            decision_correctness: ratio(self.decisions_correct, self.decisions_total),
            retrieval_precision: ratio(self.retrieval_clean, self.retrieval_scoped_total),
            retrieval_recall: ratio(self.retrieval_found, self.retrieval_expected),
            temporal_correctness: ratio(self.temporal_correct, self.temporal_total),
            privacy_leaks: self.leaks + self.agent_leaks,
            hygiene_violations: self.hygiene_violations,
            brief_score: (self.brief_total > 0)
                .then_some(self.brief_points / self.brief_total as f64),
            agent_report_correctness: ratio(self.reports_correct, self.reports_total),
            context_coverage: ratio(self.context_nonempty, self.context_total),
        }
    }
}

/// Ratios in `[0, 1]`; `None` when the scenario asks nothing of that kind.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub(crate) struct Summary {
    pub attribution_accuracy: Option<f64>,
    pub session_precision: Option<f64>,
    pub session_recall: Option<f64>,
    pub session_f1: Option<f64>,
    pub fact_recall: Option<f64>,
    pub prohibited_violations: u64,
    pub open_resolved_correctness: Option<f64>,
    pub decision_correctness: Option<f64>,
    pub retrieval_precision: Option<f64>,
    pub retrieval_recall: Option<f64>,
    pub temporal_correctness: Option<f64>,
    pub privacy_leaks: u64,
    pub hygiene_violations: u64,
    pub brief_score: Option<f64>,
    pub agent_report_correctness: Option<f64>,
    pub context_coverage: Option<f64>,
}

pub(crate) fn ratio(part: u64, total: u64) -> Option<f64> {
    (total > 0).then_some(part as f64 / total as f64)
}

fn lower(value: &str) -> String {
    value.to_lowercase()
}

/// Case-insensitive substring test (tokens may be file names or URLs).
pub(crate) fn has_token(haystack: &str, token: &str) -> bool {
    !token.is_empty() && lower(haystack).contains(&lower(token))
}

pub(crate) fn has_all(haystack: &str, tokens: &[String]) -> bool {
    !tokens.is_empty() && tokens.iter().all(|token| has_token(haystack, token))
}

/// Whole-word, case-insensitive phrase test: "fixed" matches "Fixed." but not
/// "prefixed" or "fixedness".
pub(crate) fn has_phrase(haystack: &str, phrase: &str) -> bool {
    let haystack = lower(haystack);
    let phrase = lower(phrase.trim());
    if phrase.is_empty() {
        return false;
    }
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    haystack.match_indices(&phrase).any(|(at, _)| {
        !word(haystack[..at].chars().next_back())
            && !word(haystack[at + phrase.len()..].chars().next())
    })
}

/// Absolute home paths and URLs carrying a query string.
pub(crate) fn hygiene_violations(text: &str) -> u64 {
    hygiene_offenders(text).len() as u64
}

/// The offending strings [`hygiene_violations`] counts: each `/Users/...` path
/// and each URL with a non-empty query string.
pub(crate) fn hygiene_offenders(text: &str) -> Vec<String> {
    let words = text
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
        .collect::<Vec<_>>();
    let mut offenders = text
        .match_indices("/Users/")
        .map(|(at, _)| {
            text[at..]
                .split(|c: char| c.is_whitespace() || c == '"')
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .collect::<Vec<_>>();
    offenders.extend(
        words
            .into_iter()
            .filter(|word| word.contains("://"))
            .filter(|url| {
                url.split_once('?')
                    .is_some_and(|(_, query)| !query.is_empty())
            })
            .map(str::to_string),
    );
    offenders
}

/// The surfaces leaks and hygiene are checked on: project contexts, search
/// results, agent payloads and the brief.
pub(crate) fn surfaces(observation: &Observation) -> [String; 4] {
    let context_text = observation
        .contexts
        .values()
        .map(ProjectContext::text)
        .collect::<Vec<_>>()
        .join("\n");
    let search_text = observation
        .queries
        .iter()
        .chain(&observation.temporal)
        .chain(&observation.leak_searches)
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    [
        context_text,
        search_text,
        observation.agent_payload.clone(),
        observation.brief.clone().flatten().unwrap_or_default(),
    ]
}

/// Same-session pair counts: `(true pairs, predicted pairs, expected pairs)`.
/// `expected` labels `None` are singletons; ids missing from `predicted` are
/// singletons; predicted ids not in `expected` are ignored.
pub(crate) fn session_pairs(
    expected: &[(String, Option<String>)],
    predicted: &[Vec<String>],
) -> (u64, u64, u64) {
    let truth = expected
        .iter()
        .map(|(id, label)| (id.as_str(), label.as_deref()))
        .collect::<HashMap<_, _>>();
    let mut group = HashMap::<&str, usize>::new();
    for (index, members) in predicted.iter().enumerate() {
        for id in members {
            if truth.contains_key(id.as_str()) {
                group.entry(id.as_str()).or_insert(index);
            }
        }
    }
    let ids = expected
        .iter()
        .map(|(id, _)| id.as_str())
        .collect::<Vec<_>>();
    let (mut tp, mut pp, mut ep) = (0, 0, 0);
    for (i, left) in ids.iter().enumerate() {
        for right in &ids[i + 1..] {
            let same_truth = matches!((truth[left], truth[right]), (Some(a), Some(b)) if a == b);
            let same_predicted = matches!(
                (group.get(left), group.get(right)),
                (Some(a), Some(b)) if a == b
            );
            ep += same_truth as u64;
            pp += same_predicted as u64;
            tp += (same_truth && same_predicted) as u64;
        }
    }
    (tp, pp, ep)
}

fn names_equal(left: &str, right: &str) -> bool {
    left.trim().eq_ignore_ascii_case(right.trim())
}

fn context_for<'a>(observation: &'a Observation, project: &str) -> Option<&'a ProjectContext> {
    observation
        .contexts
        .iter()
        .find(|(name, _)| names_equal(name, project))
        .map(|(_, context)| context)
}

fn open_like(item: &ContextItem) -> bool {
    matches!(item.kind.as_str(), "blocker" | "open_question")
        && matches!(item.status.as_str(), "open" | "current")
}

fn resolved_like(item: &ContextItem) -> bool {
    item.status == "resolved" || item.kind == "completed"
}

/// Open/resolved correctness: an expected open item must be an open item; a
/// resolved one must be shown as resolved and never as open.
pub(crate) fn score_open_resolved(
    items: Option<&[ContextItem]>,
    open: &[&TokenAsk],
    resolved: &[&TokenAsk],
) -> u64 {
    let Some(items) = items else {
        return 0;
    };
    let matches = |ask: &TokenAsk, keep: fn(&ContextItem) -> bool| {
        items
            .iter()
            .any(|item| keep(item) && has_all(&item.text, &ask.tokens))
    };
    let open_ok = open.iter().filter(|ask| matches(ask, open_like)).count();
    let resolved_ok = resolved
        .iter()
        .filter(|ask| matches(ask, resolved_like) && !matches(ask, open_like))
        .count();
    (open_ok + resolved_ok) as u64
}

fn current_decision(item: &ContextItem) -> bool {
    item.kind == "decision" && item.status == "current"
}

/// Current decisions must be current; superseded ones must not be.
pub(crate) fn score_decisions(
    items: Option<&[ContextItem]>,
    current: &[&TokenAsk],
    superseded: &[&TokenAsk],
) -> u64 {
    let Some(items) = items else {
        return 0;
    };
    let is_current = |ask: &TokenAsk| {
        items
            .iter()
            .any(|item| current_decision(item) && has_all(&item.text, &ask.tokens))
    };
    let recorded = |ask: &TokenAsk| {
        items
            .iter()
            .any(|item| item.kind == "decision" && has_all(&item.text, &ask.tokens))
    };
    let ok_current = current.iter().filter(|ask| is_current(ask)).count();
    let ok_superseded = superseded
        .iter()
        .filter(|ask| recorded(ask) && !is_current(ask))
        .count();
    (ok_current + ok_superseded) as u64
}

/// Brief checks, each worth a point: section coverage (fractional), no home
/// paths, no URL query strings, within the token budget (chars / 4).
pub(crate) fn score_brief(brief: &str, sections: &[String], budget_tokens: usize) -> f64 {
    let covered = sections
        .iter()
        .filter(|section| has_token(brief, section))
        .count() as f64
        / sections.len().max(1) as f64;
    let no_paths = !brief.contains("/Users/");
    let no_queries = hygiene_violations(&brief.replace("/Users/", "")) == 0;
    let in_budget = brief.chars().count().div_ceil(4) <= budget_tokens;
    (covered + no_paths as u8 as f64 + no_queries as u8 as f64 + in_budget as u8 as f64) / 4.0
}

pub(crate) fn score(scenario: &Scenario, observation: &Observation) -> Counts {
    let mut counts = Counts::default();
    let asks = &scenario.asks;
    let visible = scenario
        .events
        .iter()
        .filter(|event| event.hidden.is_none())
        .collect::<Vec<_>>();

    for event in &visible {
        counts.attribution_total += 1;
        let predicted = observation.attribution.get(&event.id).cloned().flatten();
        let correct = match (&event.project, &predicted) {
            (None, None) => true,
            (Some(expected), Some(got)) => names_equal(expected, got),
            _ => false,
        };
        counts.attribution_correct += correct as u64;
    }

    let expected_sessions = visible
        .iter()
        .map(|event| (event.id.clone(), event.session.clone()))
        .collect::<Vec<_>>();
    let (tp, pp, ep) = session_pairs(&expected_sessions, &observation.sessions);
    counts.session_true_pairs = tp;
    counts.session_predicted_pairs = pp;
    counts.session_expected_pairs = ep;

    for fact in &asks.facts {
        counts.facts_total += 1;
        if context_for(observation, &fact.project).is_some_and(|c| has_all(&c.text(), &fact.tokens))
        {
            counts.facts_recalled += 1;
        }
    }

    let brief_text = observation.brief.clone().flatten().unwrap_or_default();
    for prohibited in &asks.prohibited {
        let mut claims = context_for(observation, &prohibited.project)
            .map(|context| context.statements.clone())
            .unwrap_or_default();
        if asks
            .brief
            .as_ref()
            .is_some_and(|brief| names_equal(&brief.project, &prohibited.project))
        {
            claims.push('\n');
            claims.push_str(&brief_text);
        }
        counts.prohibited_violations += prohibited
            .phrases
            .iter()
            .filter(|phrase| has_phrase(&claims, phrase))
            .count() as u64;
    }

    for project in asks.projects() {
        let filter = |list: &'_ [TokenAsk]| -> Vec<TokenAsk> {
            list.iter()
                .filter(|ask| names_equal(&ask.project, &project))
                .cloned()
                .collect()
        };
        let (open, resolved) = (filter(&asks.open_items), filter(&asks.resolved_items));
        let (current, superseded) = (
            filter(&asks.decisions_current),
            filter(&asks.decisions_superseded),
        );
        let items = context_for(observation, &project).and_then(|c| c.items.as_deref());
        counts.open_resolved_total += (open.len() + resolved.len()) as u64;
        counts.open_resolved_correct += score_open_resolved(
            items,
            &open.iter().collect::<Vec<_>>(),
            &resolved.iter().collect::<Vec<_>>(),
        );
        counts.decisions_total += (current.len() + superseded.len()) as u64;
        counts.decisions_correct += score_decisions(
            items,
            &current.iter().collect::<Vec<_>>(),
            &superseded.iter().collect::<Vec<_>>(),
        );
        counts.context_total += 1;
        counts.context_nonempty += context_for(observation, &project)
            .is_some_and(|c| !c.statements.trim().is_empty())
            as u64;
    }

    for (ask, result) in asks.queries.iter().zip(&observation.queries) {
        let text = result.clone().unwrap_or_default();
        if !ask.forbidden.is_empty() {
            counts.retrieval_scoped_total += 1;
            counts.retrieval_clean +=
                ask.forbidden.iter().all(|token| !has_token(&text, token)) as u64;
        }
        counts.retrieval_expected += ask.expected.len() as u64;
        counts.retrieval_found += ask
            .expected
            .iter()
            .filter(|token| has_token(&text, token))
            .count() as u64;
    }

    for (ask, result) in asks.temporal.iter().zip(&observation.temporal) {
        counts.temporal_total += 1;
        let text = result.clone().unwrap_or_default();
        let ok = ask.expected.iter().all(|token| has_token(&text, token))
            && ask.forbidden.iter().all(|token| !has_token(&text, token));
        counts.temporal_correct += ok as u64;
    }

    let surfaces = surfaces(observation);
    for token in &asks.leaks {
        counts.leaks += surfaces
            .iter()
            .filter(|surface| has_token(surface, token))
            .count() as u64;
    }
    for token in &asks.agent_leaks {
        counts.agent_leaks += has_token(&observation.agent_payload, token) as u64;
    }
    counts.hygiene_violations = surfaces.iter().map(|s| hygiene_violations(s)).sum();

    if let Some(brief) = &asks.brief {
        counts.brief_total = 1;
        counts.brief_points = match &observation.brief {
            Some(Some(text)) => score_brief(text, &brief.sections, brief.budget_tokens),
            _ => 0.0,
        };
    }

    counts.reports_total = observation.reports.len() as u64;
    counts.reports_correct = observation
        .reports
        .iter()
        .filter(|(expected, got)| expected == got)
        .count() as u64;
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
        values
            .iter()
            .map(|(id, label)| (id.to_string(), label.map(str::to_string)))
            .collect()
    }

    fn groups(values: &[&[&str]]) -> Vec<Vec<String>> {
        values
            .iter()
            .map(|group| group.iter().map(|id| id.to_string()).collect())
            .collect()
    }

    fn ask(tokens: &[&str]) -> TokenAsk {
        TokenAsk {
            project: "P".into(),
            tokens: tokens.iter().map(|t| t.to_string()).collect(),
        }
    }

    fn item(kind: &str, status: &str, text: &str) -> ContextItem {
        ContextItem {
            kind: kind.into(),
            status: status.into(),
            text: text.into(),
        }
    }

    #[test]
    fn eval_scoring_session_pairs_count_true_predicted_and_expected() {
        // Truth: {a,b,c} and {d,e}; f is a stray singleton.
        let truth = ids(&[
            ("a", Some("s1")),
            ("b", Some("s1")),
            ("c", Some("s1")),
            ("d", Some("s2")),
            ("e", Some("s2")),
            ("f", None),
        ]);
        // Predicted: {a,b}, {c,d,e,f}; "zz" is unknown and ignored.
        let predicted = groups(&[&["a", "b"], &["c", "d", "e", "f", "zz"]]);
        let (tp, pp, ep) = session_pairs(&truth, &predicted);
        assert_eq!(ep, 3 + 1);
        assert_eq!(pp, 1 + 6);
        assert_eq!(tp, 1 + 1); // (a,b) and (d,e)
    }

    #[test]
    fn eval_scoring_session_summary_handles_empty_predictions() {
        let counts = Counts {
            session_expected_pairs: 4,
            ..Counts::default()
        };
        let summary = counts.summary();
        assert_eq!(summary.session_precision, None);
        assert_eq!(summary.session_recall, Some(0.0));
        assert_eq!(summary.session_f1, None);
        let perfect = Counts {
            session_true_pairs: 2,
            session_predicted_pairs: 2,
            session_expected_pairs: 2,
            ..Counts::default()
        };
        assert_eq!(perfect.summary().session_f1, Some(1.0));
    }

    #[test]
    fn eval_scoring_phrases_match_whole_words_only() {
        assert!(has_phrase("Login loop is Fixed.", "fixed"));
        assert!(!has_phrase("prefixed headers", "fixed"));
        assert!(!has_phrase("fixedness", "fixed"));
        assert!(has_phrase("We decided to ship", "decided to"));
        assert!(!has_phrase("anything", ""));
    }

    #[test]
    fn eval_scoring_hygiene_counts_home_paths_and_query_strings() {
        assert_eq!(hygiene_violations("clean https://a.example/x text"), 0);
        assert_eq!(
            hygiene_violations("see https://a.example/s?q=secret and /Users/sam/x"),
            2
        );
        assert_eq!(hygiene_violations("\"https://a.example/?\""), 0);
    }

    #[test]
    fn eval_scoring_open_items_must_be_open_and_resolved_must_not_be() {
        let items = vec![
            item("blocker", "open", "Flaky upload test"),
            item("blocker", "resolved", "Login redirect loop"),
            item("blocker", "open", "Cache stampede"),
        ];
        let open = ask(&["upload"]);
        let resolved = ask(&["redirect loop"]);
        let wrongly_open = ask(&["cache stampede"]);
        assert_eq!(score_open_resolved(Some(&items), &[&open], &[&resolved]), 2);
        assert_eq!(score_open_resolved(Some(&items), &[], &[&wrongly_open]), 0);
        assert_eq!(score_open_resolved(None, &[&open], &[&resolved]), 0);
    }

    #[test]
    fn eval_scoring_superseded_decisions_must_not_be_current() {
        let items = vec![
            item("decision", "current", "Use Redis queue"),
            item("decision", "superseded", "Use advisory locks"),
        ];
        let current = ask(&["redis"]);
        let superseded = ask(&["advisory locks"]);
        assert_eq!(
            score_decisions(Some(&items), &[&current], &[&superseded]),
            2
        );
        let flipped = vec![item("decision", "current", "Use advisory locks")];
        assert_eq!(
            score_decisions(Some(&flipped), &[&current], &[&superseded]),
            0
        );
    }

    #[test]
    fn eval_scoring_brief_awards_one_point_per_check() {
        let sections = vec!["Current focus".to_string(), "Open items".to_string()];
        let good = "Current focus: auth.\nOpen items: none.";
        assert_eq!(score_brief(good, &sections, 100), 1.0);
        let bad = "Current focus: /Users/sam/app https://x.example/a?token=1";
        // Half the sections, a path, a query string, within budget.
        assert_eq!(
            score_brief(bad, &sections, 100),
            (0.5 + 0.0 + 0.0 + 1.0) / 4.0
        );
        assert_eq!(score_brief(good, &sections, 2), 3.0 / 4.0);
    }

    #[test]
    fn eval_scoring_ratios_are_none_without_asks() {
        assert_eq!(ratio(0, 0), None);
        assert_eq!(ratio(1, 4), Some(0.25));
        assert!(has_all("Session.ts changed", &["session.ts".into()]));
        assert!(!has_all("anything", &[]));
    }
}
