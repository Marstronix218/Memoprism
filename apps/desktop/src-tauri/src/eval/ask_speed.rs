//! How long Ask takes to show an answer with the bundled model (ignored; needs
//! `MEMOPRISM_TEST_MODEL_PATH`). It measures; it never fails on a slow Mac.
//!
//! Every question goes through the two model calls Ask makes: choosing the
//! approved facts that help, then writing the answer. "Whole answer" is when
//! Ask showed something before answers were shown while they are written. The
//! searches of the database in between take milliseconds and are left out.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::{
    context::package_opening,
    db::Database,
    exclusions::Exclusions,
    intelligence::personal_facts,
    model::{cancel::CancelToken, tasks, ModelProvider},
};

use super::question_facts::{self, LIMIT, NOW};

/// The context budget Ask uses unless told otherwise.
const FULL_CONTEXT_TOKENS: i64 = 2_500;
const SMALL_CONTEXT_TOKENS: i64 = 800;
const QUESTIONS: [&str; 3] = [
    "What should I pack for Japan?",
    "Which goggles should I buy?",
    "Explain ownership and lifetimes",
];

/// Made-up activity in the form Ask gives it, up to `tokens` in all. No two
/// start alike, or the server would reuse what it read for another question.
fn context(tokens: i64, question: usize) -> String {
    let mut text = format!(
        "{}QUERY-COMPLETE CONTEXT UNITS:",
        package_opening(FULL_CONTEXT_TOKENS)
    );
    for index in 0.. {
        let unit = format!(
            "\n- [recent-matching-item | seen=Dec {}, {}:{:02}] title=\"Notes on subject {tokens}-{question}, part {index}\" site=\"example.com\"",
            1 + index % 28,
            8 + index % 12,
            (index * 7) % 60
        );
        if tasks::estimate_tokens(&text) + tasks::estimate_tokens(&unit) > tokens {
            break;
        }
        text.push_str(&unit);
    }
    text
}

#[derive(Debug, Clone, Copy)]
struct Timing {
    facts: Duration,
    first_words: Duration,
    whole_answer: Duration,
}

fn ask(model: &dyn ModelProvider, db: &Database, question: usize, tokens: i64) -> Timing {
    let cancel = CancelToken::default();
    let started = Instant::now();
    let asked = QUESTIONS[question];
    personal_facts::for_question_by_meaning(
        db,
        &Exclusions::default(),
        asked,
        LIMIT,
        NOW,
        model,
        &cancel,
    )
    .expect("facts");
    let facts = started.elapsed();
    let first = Arc::new(Mutex::new(None));
    let seen = first.clone();
    tasks::chat_cancellable(
        model,
        &context(tokens, question),
        &[],
        asked,
        &cancel,
        Some(Arc::new(move |_: &str| {
            seen.lock()
                .unwrap()
                .get_or_insert_with(|| started.elapsed());
        })),
    )
    .expect("an answer");
    let whole_answer = started.elapsed();
    let first_words = first.lock().unwrap().unwrap_or(whole_answer);
    Timing {
        facts,
        first_words,
        whole_answer,
    }
}

/// What typing a question sets off.
fn prepare(model: &dyn ModelProvider, db: &Database) -> Duration {
    let cancel = CancelToken::default();
    let started = Instant::now();
    tasks::prepare_chat(model, &package_opening(FULL_CONTEXT_TOKENS), &cancel).expect("prepare");
    personal_facts::prepare_for_question(db, &Exclusions::default(), NOW, model, &cancel)
        .expect("prepare");
    started.elapsed()
}

/// Run with `MEMOPRISM_TEST_MODEL_PATH=<model.gguf> cargo test --release --lib
/// eval_real_model_ask_speed -- --ignored --nocapture`.
#[test]
#[ignore = "starts the bundled llama-server against a locally downloaded model"]
fn eval_real_model_ask_speed() {
    let Some(model_path) = std::env::var_os("MEMOPRISM_TEST_MODEL_PATH").map(PathBuf::from) else {
        eprintln!("MEMOPRISM_TEST_MODEL_PATH is not set; skipping the speed of Ask");
        return;
    };
    let seconds = |time: Duration| format!("{:.1} s", time.as_secs_f64());
    let db = question_facts::first_person();
    // A server for each, so that nothing read for one is ready for the other.
    for prepared in [false, true] {
        let dir = tempfile::tempdir().expect("temp dir");
        let model = super::real_model::start_model(&model_path, dir.path());
        for (name, tokens) in [
            ("a lot", FULL_CONTEXT_TOKENS),
            ("little", SMALL_CONTEXT_TOKENS),
        ] {
            for question in 0..QUESTIONS.len() {
                let ahead = prepared.then(|| prepare(&model, &db));
                let timing = ask(&model, &db, question, tokens);
                println!(
                    "{}, {name} to read, question {}: facts {}, first words {}, whole answer {}{}",
                    if prepared {
                        "prepared while typing"
                    } else {
                        "not prepared"
                    },
                    question + 1,
                    seconds(timing.facts),
                    seconds(timing.first_words),
                    seconds(timing.whole_answer),
                    ahead.map_or(String::new(), |time| format!(
                        " (preparing took {})",
                        seconds(time)
                    )),
                );
            }
        }
        model.shutdown();
    }
}
