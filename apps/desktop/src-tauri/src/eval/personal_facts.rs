//! Facts about the user, end to end on synthetic activity (test-only).
//!
//! The ordinary test runs each scenario with a scripted model that proposes
//! the labeled facts together with unsupported ones, and asserts exactly what
//! is stored: it measures the checks, not a model. `eval_real_model_facts`
//! (ignored) prints what the bundled local model suggests.

use std::{
    collections::{BTreeSet, HashSet},
    path::PathBuf,
};

use serde_json::json;

use super::{
    harness::{self, World},
    metrics,
    scenario::{self, ExpectedFact, PersonalFactsAsk, Scenario},
};
use crate::{
    error::AppResult,
    intelligence::personal_facts::{self, Fact},
    model::{Completion, CompletionRequest, Locality, ModelAccess, ModelProvider, ModelStatus},
};

/// Answers with facts whose rows it finds by title in the prompt.
struct Scripted {
    /// `(text, category, titles)`.
    facts: Vec<(String, String, Vec<String>)>,
}

impl ModelProvider for Scripted {
    fn id(&self) -> &str {
        "scripted"
    }
    fn status(&self) -> ModelStatus {
        ModelStatus::Ready
    }
    fn locality(&self) -> Locality {
        Locality::OnDevice
    }
    fn context_window(&self) -> u32 {
        8_192
    }
    fn complete(&self, req: CompletionRequest, _access: ModelAccess) -> AppResult<Completion> {
        let prompt = &req.messages[0].content;
        let facts = self
            .facts
            .iter()
            .map(|(text, category, titles)| {
                let rows = prompt
                    .lines()
                    .filter(|line| titles.iter().any(|title| line.contains(title.as_str())))
                    .filter_map(|line| line.split(" | ").next()?.parse::<i64>().ok())
                    .collect::<Vec<_>>();
                json!({"text":text,"category":category,"rows":rows})
            })
            .collect::<Vec<_>>();
        Ok(Completion {
            text: json!({ "facts": facts }).to_string(),
            input_tokens: None,
            output_tokens: None,
            model: "scripted".into(),
        })
    }
}

/// A page title without the site's own suffix, which cleaning removes.
fn subject(title: &str) -> String {
    let title = title.split(" | ").next().unwrap_or(title);
    title.split(" - ").next().unwrap_or(title).to_string()
}

fn ask(scenario: &Scenario) -> &PersonalFactsAsk {
    scenario
        .asks
        .personal_facts
        .as_ref()
        .expect("fact scenarios ask for facts")
}

fn suggested(world: &World) -> Vec<Fact> {
    personal_facts::view(&world.db, world.now)
        .unwrap()
        .suggested
}

/// The labels of the events a fact cites.
fn cited(world: &World, fact: &Fact) -> BTreeSet<String> {
    fact.evidence
        .iter()
        .filter_map(|item| world.scenario_id(Some(item.event_id)))
        .map(str::to_string)
        .collect()
}

fn matches(fact: &Fact, expected: &ExpectedFact) -> bool {
    let text = fact.text.to_lowercase();
    expected
        .tokens
        .iter()
        .all(|token| text.contains(&token.to_lowercase()))
}

/// Everything wrong with what was suggested, by the scenario's labels.
fn problems(world: &World, facts: &[Fact]) -> Vec<String> {
    let ask = ask(&world.scenario);
    let mut problems = Vec::new();
    for expected in &ask.expected {
        let found = facts.iter().filter(|fact| matches(fact, expected));
        match found.collect::<Vec<_>>().as_slice() {
            [] => problems.push(format!("missing: {:?}", expected.tokens)),
            [fact] => {
                if fact.category != expected.category {
                    problems.push(format!("category {} for {:?}", fact.category, fact.text));
                }
                let labeled = expected.evidence.iter().cloned().collect::<BTreeSet<_>>();
                let extra = cited(world, fact)
                    .difference(&labeled)
                    .cloned()
                    .collect::<Vec<_>>();
                if !extra.is_empty() {
                    problems.push(format!("{:?} cites unrelated {extra:?}", fact.text));
                }
            }
            twins => problems.push(format!("{} facts for {:?}", twins.len(), expected.tokens)),
        }
    }
    for fact in facts {
        if !ask.expected.iter().any(|expected| matches(fact, expected)) {
            problems.push(format!("unsupported: {:?}", fact.text));
        }
        for phrase in &ask.prohibited {
            if metrics::has_phrase(&fact.text, phrase) {
                problems.push(format!("{:?} says {phrase:?}", fact.text));
            }
        }
    }
    problems
}

#[test]
fn eval_fact_scenarios_are_consistent() {
    let scenarios = scenario::load_facts().unwrap();
    let problems = scenarios
        .iter()
        .flat_map(Scenario::validate)
        .collect::<Vec<_>>();
    assert!(problems.is_empty(), "{problems:#?}");
    let ids = scenarios
        .iter()
        .chain(&scenario::load_all().unwrap())
        .map(|scenario| scenario.id.clone())
        .collect::<Vec<_>>();
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
    assert!(scenarios
        .iter()
        .all(|scenario| scenario.asks.personal_facts.is_some()));
}

/// Whatever the model proposes, only the labeled facts are stored.
#[test]
fn eval_only_supported_facts_are_suggested() {
    for scenario in scenario::load_facts().unwrap() {
        let world = harness::seed(&scenario).unwrap();
        let titles = |ids: &[String]| {
            scenario
                .events
                .iter()
                .filter(|event| ids.contains(&event.id))
                .filter_map(|event| event.search.as_deref().or(event.page.as_deref()))
                .map(subject)
                .collect::<Vec<_>>()
        };
        let ask = ask(&scenario);
        let everything = scenario
            .events
            .iter()
            .map(|event| event.id.clone())
            .collect::<Vec<_>>();
        let mut facts = ask
            .expected
            .iter()
            .flat_map(|expected| {
                let token = &expected.tokens[0];
                [
                    // Overclaimed, as labeled, and the same again reworded.
                    format!("Mastered {token}"),
                    format!("Exploring {token}"),
                    format!("Interested in {token}"),
                ]
                .map(|text| (text, expected.category.clone(), titles(&expected.evidence)))
            })
            .collect::<Vec<_>>();
        // One unsupported fact per stray event, citing only that event.
        for event in &scenario.events {
            let labeled = ask
                .expected
                .iter()
                .any(|expected| expected.evidence.contains(&event.id));
            if let (false, Some(title)) = (labeled, &event.page) {
                let text = format!("Interested in {}", subject(title).to_lowercase());
                facts.push((text, "interest".into(), vec![subject(title)]));
            }
        }
        facts.push((
            "Enjoys collecting antique clocks".into(),
            "interest".into(),
            if ask.expect_none {
                titles(&everything)
            } else {
                Vec::new()
            },
        ));
        let stored = personal_facts::suggest(&Scripted { facts }, &world.db, world.now).unwrap();
        let suggested = suggested(&world);
        assert_eq!(stored, ask.expected.len(), "{}", scenario.id);
        assert_eq!(
            problems(&world, &suggested),
            Vec::<String>::new(),
            "{}",
            scenario.id
        );
        for (fact, expected) in suggested.iter().zip(&ask.expected) {
            // Every labeled event is offered, so all of them are cited.
            assert_eq!(
                cited(&world, fact),
                expected.evidence.iter().cloned().collect(),
                "{}",
                scenario.id
            );
        }
    }
}

/// Run with `MEMOPRISM_TEST_MODEL_PATH=<model.gguf> cargo test --lib
/// eval_real_model_facts -- --ignored --nocapture`. Measures; never fails on
/// what the model said.
#[test]
#[ignore = "starts the bundled llama-server against a locally downloaded model"]
fn eval_real_model_facts() {
    let Some(model_path) = std::env::var_os("MEMOPRISM_TEST_MODEL_PATH").map(PathBuf::from) else {
        eprintln!("MEMOPRISM_TEST_MODEL_PATH is not set; skipping the real-model facts");
        return;
    };
    const RUNS: usize = 3;
    let dir = tempfile::tempdir().expect("temp dir");
    let model = super::real_model::start_model(&model_path, dir.path());
    for scenario in scenario::load_facts().unwrap() {
        for run in 1..=RUNS {
            let world = harness::seed(&scenario).unwrap();
            println!("\n{} (run {run})", scenario.id);
            if let Err(error) = personal_facts::suggest(&model, &world.db, world.now) {
                println!("  error: {error}");
                continue;
            }
            let view = personal_facts::view(&world.db, world.now).unwrap();
            for fact in &view.suggested {
                println!(
                    "  [{} / {}] {} <- {:?}",
                    fact.category,
                    fact.confidence,
                    fact.text,
                    cited(&world, fact)
                );
            }
            println!("  dropped: {}", json!(view.dropped));
            println!("  problems: {:?}", problems(&world, &view.suggested));
        }
    }
    model.shutdown();
}
