//! Deterministic evaluation of context intelligence (test-only).
//!
//! Synthetic scenarios (`scenarios/*.json`) are seeded into an in-memory
//! database at a fixed "now"; a [`harness::Pipeline`] adapter answers the
//! scenario's asks; [`metrics`] scores the answers against ground-truth labels
//! with code independent of production logic. `eval_baseline_report` measures
//! the pre-milestone implementation; `eval_final_report` runs the same suite
//! on [`intelligence::IntelligencePipeline`] next to a fresh baseline run. See
//! `docs/evaluation.md`.

mod ask_speed;
mod baseline;
mod date_questions;
mod harness;
mod intelligence;
mod metrics;
mod personal_facts;
mod question_facts;
mod real_model;
mod scenario;
mod smoke_seed;

use serde::Serialize;

use harness::Pipeline;
use metrics::{Counts, Summary};
use scenario::Scenario;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ScenarioReport {
    pub id: String,
    pub title: String,
    pub counts: Counts,
    pub summary: Summary,
    pub errors: Vec<String>,
    /// What the pipeline said, for debugging score differences (truncated).
    pub samples: Samples,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Samples {
    /// Project → its statements.
    pub statements: std::collections::BTreeMap<String, String>,
    /// Scoped query → result.
    pub queries: Vec<(String, String)>,
    pub temporal: Vec<(String, String)>,
    pub sessions: Vec<Vec<String>>,
    pub attribution: std::collections::BTreeMap<String, Option<String>>,
    /// Home paths and query-string URLs found on any surface.
    pub hygiene: Vec<String>,
    /// Project → its structured items as `kind/status: text`.
    pub items: std::collections::BTreeMap<String, Vec<String>>,
    pub brief: Option<String>,
    /// `(expected, accepted)` per agent report.
    pub reports: Vec<(bool, bool)>,
}

fn truncated(text: &str) -> String {
    text.chars().take(600).collect()
}

fn samples(scenario: &Scenario, observation: &metrics::Observation) -> Samples {
    let pairs = |asks: &[scenario::QueryAsk], results: &[Option<String>]| {
        asks.iter()
            .zip(results)
            .map(|(ask, result)| {
                (
                    ask.query.clone(),
                    truncated(result.as_deref().unwrap_or("<error>")),
                )
            })
            .collect()
    };
    Samples {
        statements: observation
            .contexts
            .iter()
            .map(|(project, context)| (project.clone(), truncated(&context.statements)))
            .collect(),
        queries: pairs(&scenario.asks.queries, &observation.queries),
        temporal: pairs(&scenario.asks.temporal, &observation.temporal),
        sessions: observation.sessions.clone(),
        attribution: observation.attribution.clone(),
        hygiene: metrics::surfaces(observation)
            .iter()
            .flat_map(|surface| metrics::hygiene_offenders(surface))
            .collect(),
        items: observation
            .contexts
            .iter()
            .map(|(project, context)| {
                let items = context
                    .items
                    .iter()
                    .flatten()
                    .map(|item| format!("{}/{}: {}", item.kind, item.status, item.text))
                    .collect();
                (project.clone(), items)
            })
            .collect(),
        brief: observation.brief.clone().flatten(),
        reports: observation.reports.clone(),
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SuiteReport {
    pub pipeline: String,
    pub now: i64,
    pub scenarios: Vec<ScenarioReport>,
    pub aggregate_counts: Counts,
    pub aggregate: Summary,
}

pub(crate) fn run_suite(scenarios: &[Scenario], pipeline: &mut dyn Pipeline) -> SuiteReport {
    let mut total = Counts::default();
    let reports = scenarios
        .iter()
        .map(|scenario| {
            let observation = harness::run(scenario, pipeline);
            let counts = metrics::score(scenario, &observation);
            total.add(&counts);
            ScenarioReport {
                id: scenario.id.clone(),
                title: scenario.title.clone(),
                summary: counts.summary(),
                counts,
                samples: samples(scenario, &observation),
                errors: observation.errors,
            }
        })
        .collect();
    SuiteReport {
        pipeline: pipeline.name().into(),
        now: scenario::NOW,
        scenarios: reports,
        aggregate: total.summary(),
        aggregate_counts: total,
    }
}

fn cell(value: Option<f64>) -> String {
    value.map_or("–".into(), |value| format!("{value:.2}"))
}

fn row(name: &str, s: &Summary) -> String {
    format!(
        "| {name} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
        cell(s.attribution_accuracy),
        cell(s.session_f1),
        cell(s.fact_recall),
        s.prohibited_violations,
        cell(s.open_resolved_correctness),
        cell(s.decision_correctness),
        cell(s.retrieval_precision),
        cell(s.retrieval_recall),
        cell(s.temporal_correctness),
        s.privacy_leaks,
        s.hygiene_violations,
        cell(s.brief_score),
        cell(s.agent_report_correctness),
        cell(s.context_coverage),
        cell(s.session_precision),
    )
}

pub(crate) fn markdown(report: &SuiteReport) -> String {
    let mut lines = vec![
        "| Scenario | Attribution | Session F1 | Fact recall | Prohibited | Open/resolved | Decisions | Retrieval P | Retrieval R | Temporal | Leaks | Hygiene | Brief | Agent reports | Coverage | Session P |".to_string(),
        "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|".to_string(),
    ];
    for scenario in &report.scenarios {
        lines.push(row(&scenario.id, &scenario.summary));
    }
    lines.push(row("**All (micro)**", &report.aggregate));
    lines.join("\n")
}

/// Aggregate metrics of two runs side by side (same scenarios, same scoring).
pub(crate) fn comparison(before: &SuiteReport, after: &SuiteReport) -> String {
    let (b, a) = (&before.aggregate, &after.aggregate);
    let ratios: [(&str, Option<f64>, Option<f64>); 13] = [
        (
            "Attribution",
            b.attribution_accuracy,
            a.attribution_accuracy,
        ),
        (
            "Session precision",
            b.session_precision,
            a.session_precision,
        ),
        ("Session recall", b.session_recall, a.session_recall),
        ("Session F1", b.session_f1, a.session_f1),
        ("Fact recall", b.fact_recall, a.fact_recall),
        (
            "Open/resolved",
            b.open_resolved_correctness,
            a.open_resolved_correctness,
        ),
        ("Decisions", b.decision_correctness, a.decision_correctness),
        (
            "Retrieval precision",
            b.retrieval_precision,
            a.retrieval_precision,
        ),
        ("Retrieval recall", b.retrieval_recall, a.retrieval_recall),
        ("Temporal", b.temporal_correctness, a.temporal_correctness),
        ("Brief", b.brief_score, a.brief_score),
        (
            "Agent reports",
            b.agent_report_correctness,
            a.agent_report_correctness,
        ),
        ("Coverage", b.context_coverage, a.context_coverage),
    ];
    let counts: [(&str, u64, u64); 3] = [
        (
            "Prohibited (count)",
            b.prohibited_violations,
            a.prohibited_violations,
        ),
        ("Leaks (count)", b.privacy_leaks, a.privacy_leaks),
        (
            "Hygiene (count)",
            b.hygiene_violations,
            a.hygiene_violations,
        ),
    ];
    let mut lines = vec![
        format!(
            "| Metric | {} | {} | Change |",
            before.pipeline, after.pipeline
        ),
        "|---|---|---|---|".to_string(),
    ];
    for (name, left, right) in ratios {
        let change = match (left, right) {
            (Some(left), Some(right)) => format!("{:+.2}", right - left),
            _ => "–".into(),
        };
        lines.push(format!(
            "| {name} | {} | {} | {change} |",
            cell(left),
            cell(right)
        ));
    }
    for (name, left, right) in counts {
        lines.push(format!(
            "| {name} | {left} | {right} | {:+} |",
            right as i64 - left as i64
        ));
    }
    lines.join("\n")
}

fn write_report(report: &SuiteReport, file: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/eval");
    std::fs::create_dir_all(&dir).expect("create target/eval");
    let path = dir.join(file);
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(report).expect("serialize report"),
    )
    .expect("write report");
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scenarios() -> Vec<Scenario> {
        scenario::load_all().expect("every scenario file parses")
    }

    #[test]
    fn eval_scenarios_parse_and_labels_are_consistent() {
        let scenarios = scenarios();
        assert_eq!(scenarios.len(), scenario::SCENARIO_FILES.len());
        let mut ids = std::collections::HashSet::new();
        let mut problems = Vec::new();
        for (scenario, (file, _)) in scenarios.iter().zip(scenario::SCENARIO_FILES) {
            assert!(
                ids.insert(scenario.id.clone()),
                "duplicate id {}",
                scenario.id
            );
            assert_eq!(format!("{}.json", scenario.id), *file);
            problems.extend(scenario.validate());
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn eval_seeding_drops_exactly_the_capture_time_hidden_events() {
        // Exclusions and pauses apply at insert; purged events are stored
        // until their purge operation runs.
        for scenario in scenarios() {
            let world = harness::seed(&scenario).expect("seed");
            for event in &scenario.events {
                let stored = world.event_ids.values().any(|id| *id == event.id);
                let dropped = matches!(
                    event.hidden,
                    Some(scenario::Hidden::Excluded | scenario::Hidden::Paused)
                );
                assert_eq!(stored, !dropped, "{}: {}", scenario.id, event.id);
            }
        }
    }

    /// Measures the current implementation. Never fails on low scores.
    #[test]
    fn eval_baseline_report() {
        let scenarios = scenarios();
        let report = run_suite(&scenarios, &mut baseline::BaselinePipeline);
        let path = write_report(&report, "baseline.json");
        println!(
            "\nBaseline ({}):\n\n{}\n",
            path.display(),
            markdown(&report)
        );
        for scenario in &report.scenarios {
            for error in &scenario.errors {
                println!("  {}: {error}", scenario.id);
            }
        }
        assert_eq!(report.scenarios.len(), scenarios.len());
        assert!(report.aggregate_counts.attribution_total > 0);
    }

    /// Measures the new pipeline next to a fresh baseline run (identical
    /// scenarios and scoring). Never fails on low scores.
    #[test]
    fn eval_final_report() {
        let scenarios = scenarios();
        let baseline = run_suite(&scenarios, &mut baseline::BaselinePipeline);
        let report = run_suite(&scenarios, &mut intelligence::IntelligencePipeline);
        let path = write_report(&report, "final.json");
        println!("\nFinal ({}):\n\n{}\n", path.display(), markdown(&report));
        for scenario in &report.scenarios {
            for error in &scenario.errors {
                println!("  {}: {error}", scenario.id);
            }
        }
        println!(
            "\nBaseline vs final (micro):\n\n{}\n",
            comparison(&baseline, &report)
        );
        assert_eq!(report.scenarios.len(), scenarios.len());
        assert!(report.aggregate_counts.attribution_total > 0);
    }
}
