//! Questions that name a date, over a month of made-up activity: each finds
//! what that time held, and one nothing can answer finds nothing instead of
//! something from another day.

use chrono::{Duration, Local, TimeZone};

use crate::{
    commands::{search_work_local, WorkSearchResult},
    context::build_scoped_context_package,
    db::Database,
    exclusions::Exclusions,
    intelligence::{
        asked,
        personal_facts::{self, Words},
    },
    models::{ActivityEvent, ActivitySource},
};

/// Local time in 2026. "Now" is 20:55 on Wednesday, December 23.
fn at(month: u32, day: u32, hour: u32, minute: u32) -> i64 {
    Local
        .with_ymd_and_hms(2026, month, day, hour, minute, 0)
        .unwrap()
        .timestamp()
}

fn now() -> i64 {
    at(12, 23, 20, 55)
}

fn see(db: &Database, start: i64, app: &str, title: &str) {
    let event = ActivityEvent {
        id: None,
        occurred_at: start,
        ended_at: Some(start + 1_200),
        duration_seconds: 1_200,
        app_name: app.into(),
        window_title: Some(title.into()),
        url: None,
        page_title: None,
        search_query: None,
        browser_profile_id: None,
        source: ActivitySource::AppFocus,
        is_bootstrap: false,
    };
    db.insert_event(&event, &format!("{app}-{start}")).unwrap();
}

fn decide(db: &Database, saved: i64, text: &str, reason: &str) {
    let words = Words {
        text: Some(text),
        reason: Some(reason),
        ..Default::default()
    };
    personal_facts::add_decision(db, words, saved).unwrap();
}

fn month() -> Database {
    let db = Database::in_memory().unwrap();
    for (start, app, title) in [
        (at(11, 27, 11, 0), "Figma", "Onboarding screens"),
        (at(12, 3, 10, 0), "Safari", "Kyoto temples guide"),
        (at(12, 3, 15, 0), "Code", "Invoice export"),
        (at(12, 8, 14, 0), "Safari", "Snowflake pricing"),
        (at(12, 18, 9, 0), "Numbers", "Budget draft"),
        (at(12, 19, 16, 0), "Safari", "Sourdough recipe"),
        (at(12, 22, 13, 0), "Safari", "Kyoto hotels"),
        (at(12, 23, 9, 0), "Code", "Release checklist"),
    ] {
        see(&db, start, app, title);
    }
    decide(
        &db,
        at(9, 14, 12, 0),
        "Use Postgres for the ledger",
        "it is what we know",
    );
    decide(
        &db,
        at(10, 6, 12, 0),
        "Skip the Berlin conference",
        "too close to launch",
    );
    decide(
        &db,
        at(12, 8, 15, 0),
        "Stay on Snowflake",
        "moving costs more",
    );
    crate::intelligence::refresh_sessions(&db, now()).unwrap();
    db
}

const TITLES: [&str; 8] = [
    "Onboarding screens",
    "Kyoto temples guide",
    "Invoice export",
    "Snowflake pricing",
    "Budget draft",
    "Sourdough recipe",
    "Kyoto hotels",
    "Release checklist",
];
const DECISIONS: [&str; 3] = [
    "Use Postgres for the ledger",
    "Skip the Berlin conference",
    "Stay on Snowflake",
];

fn ask(db: &Database, question: &str) -> WorkSearchResult {
    search_work_local(db, question, at(12, 23, 0, 0), now()).unwrap()
}

/// Which of `known` the hits name.
fn named<'a>(result: &WorkSearchResult, known: &[&'a str]) -> Vec<&'a str> {
    known
        .iter()
        .filter(|name| {
            result.hits.iter().any(|hit| {
                hit.title.contains(**name)
                    || hit
                        .detail
                        .as_deref()
                        .is_some_and(|detail| detail.contains(**name))
            })
        })
        .copied()
        .collect()
}

/// What the on-device model is given to answer from.
fn context(db: &Database, question: &str) -> String {
    let rules = Exclusions::default();
    let span = asked::span(question, at(12, 23, 0, 0), now());
    let terms = crate::db::meaningful_query_terms(question);
    let found = asked::load(db, &rules, question, &terms, &span, now(), None).unwrap();
    let facts = db
        .query_activity_facts(question, span.start, span.end, &rules)
        .unwrap();
    build_scoped_context_package(&found, &[], &facts, None, None, None, 2_500).text
}

#[test]
fn a_named_date_finds_what_that_time_held_and_nothing_else() {
    let db = month();
    for (question, label, found) in [
        ("What did I do on December 3?", "December 3", &TITLES[1..3]),
        ("What did I do December 3rd?", "December 3", &TITLES[1..3]),
        ("What was I working on 12/3?", "December 3", &TITLES[1..3]),
        (
            "What did I do on December 3 at 3pm?",
            "Dec 3, 14:45–15:15",
            &TITLES[2..3],
        ),
        (
            "What did I do on December 3 between 9am and noon?",
            "Dec 3, 09:00–12:00",
            &TITLES[1..2],
        ),
        (
            "What did I read about Kyoto on December 3?",
            "December 3",
            &TITLES[1..2],
        ),
        (
            "What did I read about Kyoto in December?",
            "December",
            &["Kyoto temples guide", "Kyoto hotels"],
        ),
        (
            "What did I do last Friday?",
            "Friday, December 18",
            &TITLES[4..5],
        ),
        (
            "What did I do last weekend?",
            "the weekend of December 19",
            &TITLES[5..6],
        ),
        (
            "What did I do two weeks ago?",
            "the week of December 6",
            &TITLES[3..4],
        ),
        (
            "What did I work on from December 8 to 18?",
            "December 8 to December 18",
            &TITLES[3..5],
        ),
        (
            "What have I done since December 19?",
            "the time since December 19",
            &TITLES[5..8],
        ),
        ("What did I do in November?", "November", &TITLES[..1]),
        (
            "What did I do in the last 30 days?",
            "the last 30 days",
            &TITLES[..],
        ),
    ] {
        let result = ask(&db, question);
        assert_eq!(result.range_label, label, "{question}");
        assert_eq!(named(&result, &TITLES), found, "{question}");
    }
    let question = "What did I decide on December 8?";
    assert_eq!(
        named(&ask(&db, question), &DECISIONS),
        ["Stay on Snowflake"]
    );
}

/// Twenty questions nothing in the month can answer.
#[test]
fn a_question_nothing_can_answer_finds_no_activity() {
    let db = month();
    // The time is past what is kept: said so, with the decisions saved then.
    for (question, decided) in [
        ("What did I do in September?", &DECISIONS[..1]),
        ("What did I do last September?", &DECISIONS[..1]),
        ("What was I working on in October?", &DECISIONS[1..2]),
        ("What did I do last quarter?", &DECISIONS[..1]),
        ("What did I do on September 14?", &DECISIONS[..1]),
        ("What did I do on September 14 at 3pm?", &[]),
        (
            "What did I decide about the ledger in September?",
            &DECISIONS[..1],
        ),
        ("What did I decide about Berlin in September?", &[]),
        ("What did I read about Kyoto in September?", &[]),
        ("What did I do on December 25?", &[]),
        ("What did I do last year?", &[]),
        ("What did I do on November 3?", &[]),
        ("What was I doing two months ago?", &DECISIONS[1..2]),
    ] {
        let result = ask(&db, question);
        assert_eq!(named(&result, &TITLES), [""; 0], "{question}");
        assert_eq!(named(&result, &DECISIONS), decided, "{question}");
        let deleted = result.deleted.expect(question);
        assert!(deleted.all, "{question}");
        assert!(deleted.note.ends_with("has been deleted."), "{question}");
        let context = context(&db, question);
        assert!(context.contains("[deleted-activity]"), "{question}");
        assert!(
            !TITLES.iter().any(|title| context.contains(title)),
            "{question}"
        );
        for decision in decided {
            assert!(context.contains(decision), "{question}");
        }
    }
    // The time is kept and held nothing, or nothing like that.
    for question in [
        "What did I do on December 5?",
        "What did I do last Thursday?",
        "What did I do on December 3 at 8pm?",
        "What did I read about sourdough on December 3?",
        "What did I read about Kyoto last Friday?",
        "What did I do on December 24, 2027?",
        "When did I read about beekeeping?",
    ] {
        let result = ask(&db, question);
        assert_eq!(named(&result, &TITLES), [""; 0], "{question}");
        assert_eq!(result.deleted, None, "{question}");
        let context = context(&db, question);
        assert!(!context.contains("[deleted-activity]"), "{question}");
        assert!(
            !TITLES.iter().any(|title| context.contains(title)),
            "{question}"
        );
    }
}

#[test]
fn a_time_partly_deleted_says_from_when_activity_is_kept() {
    let db = month();
    let deleted = ask(&db, "What did I do in November?").deleted.unwrap();
    assert!(!deleted.all);
    assert!(deleted.note.contains("activity from before November 23"));
    // History imported for a first profile is not deleted yet.
    see(&db, at(11, 5, 10, 0), "Safari", "Imported page");
    assert_eq!(ask(&db, "What did I do in November?").deleted, None);
    // A question that names no time says nothing about deleting.
    assert_eq!(ask(&db, "Kyoto").deleted, None);
}

#[test]
fn a_changed_decision_is_not_listed_as_saved_then() {
    let db = month();
    let id: String = db
        .conn()
        .query_row(
            "SELECT id FROM personal_facts WHERE text LIKE 'Use Postgres%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let words = Words {
        text: Some("Use SQLite for the ledger"),
        reason: None,
        ..Default::default()
    };
    let later = now() - Duration::days(2).num_seconds();
    personal_facts::act(&db, &id, "change", words, later).unwrap();
    let result = ask(&db, "What did I do in September?");
    assert!(result.hits.is_empty(), "{:?}", result.hits);
}
