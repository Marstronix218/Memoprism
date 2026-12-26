//! Which approved facts reach a question asked in Ask (test-only).
//!
//! Three made-up people's facts and questions labeled with the facts that answer
//! them. The ordinary tests measure matching by words alone and check that a
//! model's choice is used as given; `eval_real_model_question_facts` (ignored)
//! measures the bundled local model. The prompt was adjusted on the first two
//! people's questions: the third person's say how it does on new ones.

use std::{path::PathBuf, time::Instant};

use serde_json::json;

use crate::{
    db::Database,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    intelligence::{
        period,
        personal_facts::{self, insert_for_test, Words},
    },
    model::{
        cancel::CancelToken, Completion, CompletionRequest, Locality, ModelAccess, ModelProvider,
        ModelStatus,
    },
};

pub(super) const NOW: i64 = 1_797_508_800;
pub(super) const LIMIT: usize = 6;

/// `(key, text, category)`.
const FACTS: &[(&str, &str, &str)] = &[
    ("kyoto", "Planning a trip to Kyoto in April", "plan"),
    ("marathon", "Training for a half marathon in May", "plan"),
    ("vegetarian", "Prefers vegetarian food", "preference"),
    ("rust", "Learning Rust", "skill"),
    ("spanish", "Learning Spanish", "skill"),
    (
        "furniture",
        "Interested in mid-century furniture",
        "interest",
    ),
    ("film", "Interested in film photography", "interest"),
    ("swim", "Swims before work on most mornings", "routine"),
    ("car", "Planning to buy an electric car", "plan"),
    ("jazz", "Learning jazz piano", "skill"),
    ("meetings", "Prefers short meetings", "preference"),
    ("invoices", "Sends invoices on Fridays", "routine"),
    ("tomatoes", "Growing tomatoes on a balcony", "interest"),
    ("lisbon", "Planning to move to Lisbon in the autumn", "plan"),
    ("figma", "Designs interfaces in Figma", "skill"),
    ("chess", "Interested in chess openings", "interest"),
    ("dog", "Planning to adopt a dog", "plan"),
    ("trains", "Prefers trains over flying", "preference"),
    ("bread", "Learning to bake sourdough", "skill"),
    (
        "talk",
        "Planning a conference talk about accessibility",
        "plan",
    ),
];

/// `(key, decision, reason, ruled out)`.
const DECISIONS: &[(&str, &str, &str, &str)] = &[
    (
        "hetzner",
        "Host the site on Hetzner",
        "One predictable bill",
        "Vercel",
    ),
    (
        "postgres",
        "Use Postgres for the analytics data",
        "The team already knows SQL",
        "MongoDB",
    ),
];

struct Person {
    facts: &'static [(&'static str, &'static str, &'static str)],
    decisions: &'static [(&'static str, &'static str, &'static str, &'static str)],
    questions: &'static [Question],
}

const FIRST: Person = Person {
    facts: FACTS,
    decisions: DECISIONS,
    questions: QUESTIONS,
};
const SECOND: Person = Person {
    facts: SECOND_FACTS,
    decisions: SECOND_DECISIONS,
    questions: SECOND_QUESTIONS,
};
const THIRD: Person = Person {
    facts: THIRD_FACTS,
    decisions: THIRD_DECISIONS,
    questions: THIRD_QUESTIONS,
};

struct Question {
    asks: &'static str,
    /// The facts a good answer needs.
    needs: &'static [&'static str],
    /// Facts that would not be out of place either.
    allows: &'static [&'static str],
}

const fn q(
    asks: &'static str,
    needs: &'static [&'static str],
    allows: &'static [&'static str],
) -> Question {
    Question {
        asks,
        needs,
        allows,
    }
}

const QUESTIONS: &[Question] = &[
    // The question uses a word of the fact.
    q(
        "Which neighbourhood should I stay in in Kyoto?",
        &["kyoto"],
        &["trains"],
    ),
    q(
        "Is Rust a good choice for a command line tool?",
        &["rust"],
        &[],
    ),
    q("Why did I pick Hetzner?", &["hetzner"], &[]),
    q(
        "What did I rule out for the analytics data?",
        &["postgres"],
        &[],
    ),
    q("How often should I water tomatoes?", &["tomatoes"], &[]),
    q("Which chess openings suit a beginner?", &["chess"], &[]),
    q("Fix the auto layout in my Figma file", &["figma"], &[]),
    q("What should I check before I adopt a dog?", &["dog"], &[]),
    // The question means the fact without naming it.
    q("What should I pack for Japan?", &["kyoto"], &["trains"]),
    q(
        "Which temples are worth seeing this spring?",
        &["kyoto"],
        &[],
    ),
    q(
        "How do I say thank you in Japanese?",
        &["kyoto"],
        &["spanish"],
    ),
    q(
        "What should my long run be this weekend?",
        &["marathon"],
        &["swim"],
    ),
    q(
        "Suggest a race day breakfast",
        &["marathon"],
        &["vegetarian"],
    ),
    q(
        "What can I cook tonight?",
        &["vegetarian"],
        &["bread", "tomatoes"],
    ),
    q(
        "Is there a steakhouse nearby I would like?",
        &["vegetarian"],
        &[],
    ),
    q("Explain ownership and lifetimes", &["rust"], &[]),
    q(
        "What is the borrow checker complaining about?",
        &["rust"],
        &[],
    ),
    q("When do I use ser and when estar?", &["spanish"], &[]),
    q(
        "Suggest a telenovela to practise listening",
        &["spanish"],
        &[],
    ),
    q(
        "Would an Eames chair suit my living room?",
        &["furniture"],
        &["lisbon"],
    ),
    q("Which ISO should I use on a cloudy day?", &["film"], &[]),
    q("Where can I get a roll of 35mm developed?", &["film"], &[]),
    q("Which goggles should I buy?", &["swim"], &[]),
    q("Do I need a charger at home?", &["car"], &["lisbon"]),
    q(
        "How far does a Tesla go on one charge?",
        &["car"],
        &["trains"],
    ),
    q("How do I voice a ii-V-I?", &["jazz"], &[]),
    q(
        "Which Bill Evans album should I start with?",
        &["jazz"],
        &[],
    ),
    q(
        "How long should I make the calendar invite for our weekly sync?",
        &["meetings"],
        &[],
    ),
    q("When do I usually bill clients?", &["invoices"], &[]),
    q("My plants have yellow leaves", &["tomatoes"], &[]),
    q("How do I find an apartment in Portugal?", &["lisbon"], &[]),
    q("What do I need for a D7 visa?", &["lisbon"], &[]),
    q(
        "Make this mockup easier to hand over to developers",
        &["figma"],
        &["talk"],
    ),
    q("Teach me a trap in the Sicilian", &["chess"], &[]),
    q("Which breeds are calm in a flat?", &["dog"], &[]),
    q(
        "What is the best way to get from Paris to Barcelona?",
        &["trains"],
        &["spanish"],
    ),
    q("Why is my starter not rising?", &["bread"], &[]),
    q(
        "How do I explain screen readers to an audience?",
        &["talk"],
        &[],
    ),
    q("Help me outline my slides", &["talk"], &["figma"]),
    q("Where does our website run?", &["hetzner"], &[]),
    q("Should we move to serverless?", &["hetzner"], &["postgres"]),
    q("Which database are we using?", &["postgres"], &[]),
    q("日本に持っていく物は？", &["kyoto"], &["trains"]),
    q(
        "今夜の夕食は何がいい？",
        &["vegetarian"],
        &["bread", "tomatoes"],
    ),
    // Nothing approved helps.
    q("Fix my printer", &[], &[]),
    q("What is the capital of Peru?", &[], &["spanish"]),
    q("Why is my router slow?", &[], &[]),
    q("Convert 40 miles to kilometres", &[], &[]),
    q("Write a birthday message for my sister", &[], &[]),
    q("Who won the football last night?", &[], &[]),
    q("How do I unblock a sink?", &[], &[]),
    q("What does this error in my spreadsheet mean?", &[], &[]),
    q("Summarise the news about interest rates", &[], &[]),
    q(
        "What is a good name for a bakery's newsletter?",
        &[],
        &["bread"],
    ),
    q("How do I renew my passport?", &[], &["kyoto", "lisbon"]),
    q("Recommend a thriller to read", &[], &[]),
    q("How do I tie a tie?", &[], &[]),
    q(
        "What is the difference between a virus and a bacterium?",
        &[],
        &[],
    ),
    q("Translate this sentence into German", &[], &[]),
    q("確定申告の書き方を教えて", &[], &["invoices"]),
];

const SECOND_FACTS: &[(&str, &str, &str)] = &[
    ("oslo", "Planning a trip to Norway in June", "plan"),
    ("guitar", "Learning to play the acoustic guitar", "skill"),
    ("python", "Learning Python", "skill"),
    ("coffee", "Interested in specialty coffee", "interest"),
    ("birds", "Interested in birdwatching", "interest"),
    ("window", "Prefers window seats", "preference"),
    (
        "climbing",
        "Goes to the climbing gym on Tuesdays",
        "routine",
    ),
    ("wedding", "Planning a small wedding in September", "plan"),
    ("french", "Learning French", "skill"),
    ("metric", "Prefers metric units", "preference"),
    (
        "newsletter",
        "Writes a weekly newsletter about cities",
        "routine",
    ),
    ("knitting", "Learning to knit", "skill"),
    ("kitchen", "Planning to renovate the kitchen", "plan"),
    ("vinyl", "Collects vinyl records", "interest"),
    ("keynote", "Makes presentations in Keynote", "skill"),
    ("nuts", "Prefers recipes without nuts", "preference"),
    ("bike", "Commutes by bicycle", "routine"),
    ("astronomy", "Interested in astronomy", "interest"),
    ("podcast", "Planning to start a podcast", "plan"),
    ("concise", "Prefers concise answers", "preference"),
];

const SECOND_DECISIONS: &[(&str, &str, &str, &str)] = &[
    (
        "swiftui",
        "Build the app in SwiftUI",
        "Native feel on the Mac",
        "Electron",
    ),
    (
        "coop",
        "Bank with the credit union",
        "Lower fees",
        "The big bank downtown",
    ),
];

const SECOND_QUESTIONS: &[Question] = &[
    q(
        "What is the weather like in Norway in June?",
        &["oslo"],
        &[],
    ),
    q(
        "Which guitar strings are easiest on the fingers?",
        &["guitar"],
        &[],
    ),
    q("Why did we choose SwiftUI?", &["swiftui"], &[]),
    q(
        "How do I see the fjords without a car?",
        &["oslo"],
        &["bike"],
    ),
    q("Is Bergen worth two days?", &["oslo"], &[]),
    q(
        "My fingertips hurt after practising chords",
        &["guitar"],
        &[],
    ),
    q("What is a capo for?", &["guitar"], &[]),
    q("What does a list comprehension do?", &["python"], &[]),
    q("Why do I get an IndentationError?", &["python"], &[]),
    q("Which grinder should I buy for espresso?", &["coffee"], &[]),
    q(
        "How fine should I grind for a V60?",
        &["coffee"],
        &["metric"],
    ),
    q("Which binoculars should I get?", &["birds"], &["astronomy"]),
    q(
        "What was that small brown one with the red chest?",
        &["birds"],
        &[],
    ),
    q(
        "Which seat should I book on the flight?",
        &["window"],
        &["oslo"],
    ),
    q("How do I get better at bouldering?", &["climbing"], &[]),
    q(
        "Which shoes should I wear for steep overhangs?",
        &["climbing"],
        &[],
    ),
    q("How many people should we invite?", &["wedding"], &[]),
    q(
        "Suggest a caterer for sixty guests",
        &["wedding"],
        &["nuts"],
    ),
    q("When do I use the subjonctif?", &["french"], &[]),
    q(
        "How tall is Mont Blanc?",
        &["metric"],
        &["french", "climbing"],
    ),
    q(
        "What should I write about this week?",
        &["newsletter"],
        &["podcast"],
    ),
    q("How do I fix a dropped stitch?", &["knitting"], &[]),
    q("Which yarn is good for a first scarf?", &["knitting"], &[]),
    q(
        "What does it cost to replace the countertops?",
        &["kitchen"],
        &[],
    ),
    q("How do I clean a dusty LP?", &["vinyl"], &[]),
    q("How do I animate a slide transition?", &["keynote"], &[]),
    q("Suggest a dessert for Saturday", &["nuts"], &["wedding"]),
    q("What should I do about a squeaky chain?", &["bike"], &[]),
    q("Which planets can I see tonight?", &["astronomy"], &[]),
    q("Which microphone should I buy?", &["podcast"], &["guitar"]),
    q(
        "How do I add a menu bar item to our app?",
        &["swiftui"],
        &[],
    ),
    q("Where do I keep my savings?", &["coop"], &[]),
    q("ノルウェーで何を食べたらいい？", &["oslo"], &["nuts"]),
    // Nothing approved helps.
    q("How do I reset my phone?", &[], &[]),
    q("Who wrote Middlemarch?", &[], &[]),
    q("Why is my tap dripping?", &[], &["kitchen"]),
    q("Write a thank you note to my neighbour", &[], &[]),
    q("What does this letter from my landlord mean?", &[], &[]),
    q("Draft a polite reply to a late parcel", &[], &[]),
    q("How long does paint take to dry?", &[], &["kitchen"]),
    q("What is a haiku?", &[], &[]),
    q("How do I merge two PDFs?", &[], &[]),
    q("Who is the president of Brazil?", &[], &[]),
    q("How do I get a stain out of a shirt?", &[], &[]),
    q("Explain how vaccines work", &[], &[]),
];

/// Written before the prompt was finished and never used to adjust it.
const THIRD_FACTS: &[(&str, &str, &str)] = &[
    ("greece", "Planning a trip to Greece in August", "plan"),
    ("violin", "Learning the violin", "skill"),
    ("sailing", "Learning to sail", "skill"),
    ("korean", "Learning Korean", "skill"),
    ("blender", "Learning Blender", "skill"),
    ("gluten", "Prefers gluten-free recipes", "preference"),
    ("hiking", "Goes hiking on weekends", "routine"),
    ("house", "Planning to buy a first home", "plan"),
    ("roses", "Interested in growing roses", "interest"),
    ("sql", "Uses SQL for reports at work", "skill"),
    (
        "audiobooks",
        "Prefers audiobooks to printed books",
        "preference",
    ),
    ("yoga", "Does yoga in the evening", "routine"),
    ("cats", "Has two cats", "interest"),
    ("board", "Interested in board games", "interest"),
    ("formula", "Follows Formula 1", "interest"),
    ("hybrid", "Works from home on Mondays", "routine"),
    ("exam", "Planning to take the bar exam in February", "plan"),
    ("tea", "Interested in Japanese tea", "interest"),
    ("darkmode", "Prefers dark mode", "preference"),
    ("van", "Planning to convert a van into a camper", "plan"),
];

const THIRD_DECISIONS: &[(&str, &str, &str, &str)] = &[
    (
        "linear",
        "Track work in Linear",
        "Faster than the old tool",
        "Jira",
    ),
    (
        "hedge",
        "Plant a hedge instead of a fence",
        "Better for birds",
        "A wooden fence",
    ),
];

const THIRD_QUESTIONS: &[Question] = &[
    q("What should I pack for Greece?", &["greece"], &["sailing"]),
    q("Which violin shoulder rest should I get?", &["violin"], &[]),
    q("Why did we move to Linear?", &["linear"], &[]),
    q("Is the Acropolis open in the evening?", &["greece"], &[]),
    q(
        "How long is the ferry to Santorini?",
        &["greece"],
        &["sailing"],
    ),
    q("Why does my bow squeak on the E string?", &["violin"], &[]),
    q("What is rosin for?", &["violin"], &[]),
    q("How do I tie a bowline?", &["sailing"], &[]),
    q(
        "What does it mean to tack into the wind?",
        &["sailing"],
        &[],
    ),
    q("How do I read Hangul?", &["korean"], &[]),
    q("Recommend a K-drama for beginners", &["korean"], &[]),
    q("How do I unwrap UVs on a mesh?", &["blender"], &[]),
    q("What can I bake for a picnic?", &["gluten"], &["hiking"]),
    q("Is couscous all right for me?", &["gluten"], &[]),
    q(
        "Which boots are good for rocky trails?",
        &["hiking"],
        &["greece"],
    ),
    q(
        "How big a deposit do I need for a mortgage?",
        &["house"],
        &[],
    ),
    q("What should I look at during a viewing?", &["house"], &[]),
    q("When should I prune in winter?", &["roses"], &["hedge"]),
    q(
        "What are the black spots on the leaves?",
        &["roses"],
        &["hedge"],
    ),
    q("Explain a left join", &["sql"], &[]),
    q("How do I group rows by month in a query?", &["sql"], &[]),
    q(
        "What should I listen to on a long drive?",
        &["audiobooks"],
        &["van", "formula"],
    ),
    q("How do I hold downward dog longer?", &["yoga"], &[]),
    q("Which litter smells the least?", &["cats"], &[]),
    q("Why does she knock things off the table?", &["cats"], &[]),
    q(
        "What should we play with five people on Friday?",
        &["board"],
        &[],
    ),
    q("Who is on pole for Sunday?", &["formula"], &[]),
    q("How do I study for the multistate section?", &["exam"], &[]),
    q(
        "What temperature should the water be for gyokuro?",
        &["tea"],
        &[],
    ),
    q("How do I insulate the roof of a Sprinter?", &["van"], &[]),
    q("Where do I log this bug?", &["linear"], &[]),
    q(
        "What grows fast enough to block the view?",
        &["hedge"],
        &["roses"],
    ),
    q("ギリシャの島でおすすめは？", &["greece"], &["sailing"]),
    // Nothing approved helps.
    q("How do I change a car tyre?", &[], &["van", "formula"]),
    q("What is the boiling point of ethanol?", &[], &[]),
    q("Write a haiku about the sea", &[], &["sailing"]),
    q("How do I cancel a gym membership?", &[], &[]),
    q("Who painted Guernica?", &[], &[]),
    q("Why is my laptop fan so loud?", &[], &[]),
    q("How do I whiten my trainers?", &[], &[]),
    q("What time is it in Toronto?", &[], &[]),
    q("Summarise this contract clause", &[], &["exam"]),
    q("How many ounces are in a pound?", &[], &[]),
    q("What is the plot of Hamlet?", &[], &[]),
    q("How do I block a phone number?", &[], &[]),
];

impl Person {
    /// Their approved facts.
    fn database(&self) -> Database {
        let db = Database::in_memory().unwrap();
        for (index, (_, text, category)) in self.facts.iter().enumerate() {
            let at = NOW - 60 * (index as i64 + 1);
            insert_for_test(&db, text, category, "confirmed", at);
        }
        for (index, (_, text, reason, ruled_out)) in self.decisions.iter().enumerate() {
            let words = Words {
                text: Some(text),
                reason: Some(reason),
                ruled_out: Some(ruled_out),
                ends_on: None,
            };
            personal_facts::add_decision(&db, words, NOW - 30 - index as i64).unwrap();
        }
        db
    }

    /// `(key, text)` of every fact and decision.
    fn labels(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let facts = self.facts.iter().map(|(key, fact, _)| (*key, *fact));
        facts.chain(self.decisions.iter().map(|(key, fact, _, _)| (*key, *fact)))
    }

    fn key(&self, text: &str) -> &'static str {
        self.labels()
            .find(|(_, fact)| *fact == text)
            .map(|(key, _)| key)
            .expect("a labeled fact")
    }

    fn text(&self, key: &str) -> &'static str {
        self.labels()
            .find(|(known, _)| *known == key)
            .map(|(_, fact)| fact)
            .unwrap_or_else(|| panic!("no fact is labeled {key}"))
    }
}

#[derive(Debug, Default)]
struct Score {
    questions: usize,
    answerable: usize,
    found: usize,
    with_unrelated: usize,
    problems: Vec<String>,
}

impl Score {
    fn add(&mut self, question: &Question, got: &[&'static str]) {
        let missing = question.needs.iter().any(|key| !got.contains(key));
        let unrelated = got
            .iter()
            .filter(|key| !question.needs.contains(key) && !question.allows.contains(key))
            .collect::<Vec<_>>();
        self.questions += 1;
        if !question.needs.is_empty() {
            self.answerable += 1;
            self.found += usize::from(!missing);
        }
        self.with_unrelated += usize::from(!unrelated.is_empty());
        if missing || !unrelated.is_empty() {
            self.problems
                .push(format!("{:?}: got {got:?}", question.asks));
        }
    }

    fn summary(&self) -> String {
        format!(
            "found {} of {}, unrelated facts in {} of {}",
            self.found, self.answerable, self.with_unrelated, self.questions
        )
    }
}

/// The first person's approved facts.
pub(super) fn first_person() -> Database {
    FIRST.database()
}

fn measure(person: &Person, model: &dyn ModelProvider) -> Score {
    let db = person.database();
    let mut score = Score::default();
    for question in person.questions {
        let got = personal_facts::for_question_by_meaning(
            &db,
            &Exclusions::default(),
            question.asks,
            LIMIT,
            NOW,
            model,
            &CancelToken::default(),
        )
        .unwrap();
        score.add(
            question,
            &got.iter()
                .map(|fact| person.key(&fact.text))
                .collect::<Vec<_>>(),
        );
    }
    score
}

/// Answers every request with what the function returns, within a context
/// window of this many tokens.
struct Scripted<F>(F, u32);

impl<F: Fn(&str) -> AppResult<String> + Send + Sync> ModelProvider for Scripted<F> {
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
        self.1
    }
    fn complete(&self, req: CompletionRequest, _access: ModelAccess) -> AppResult<Completion> {
        Ok(Completion {
            text: (self.0)(&req.messages[0].content)?,
            input_tokens: None,
            output_tokens: None,
            model: "scripted".into(),
        })
    }
}

/// The number a prompt gives the fact labeled `key`.
fn number(prompt: &str, key: &str) -> usize {
    prompt
        .lines()
        .filter_map(|line| line.split_once(". "))
        .find(|(_, fact)| fact.starts_with(FIRST.text(key)))
        .and_then(|(number, _)| number.parse().ok())
        .expect("every approved fact is offered")
}

#[test]
fn eval_every_question_is_labeled_with_known_facts() {
    for person in [FIRST, SECOND, THIRD] {
        for question in person.questions {
            for key in question.needs.iter().chain(question.allows) {
                person.text(key);
            }
        }
        assert!(person.questions.len() >= 45);
    }
}

/// What words alone find, which is also what Ask falls back to when the
/// model fails.
#[test]
fn eval_words_alone_miss_most_facts_that_are_not_named() {
    let off = Scripted(
        |_: &str| Err(AppError::ModelUnavailable("off".into())),
        8_192,
    );
    for (person, summary) in [
        (FIRST, "found 11 of 44, unrelated facts in 7 of 60"),
        (SECOND, "found 5 of 33, unrelated facts in 1 of 45"),
        (THIRD, "found 4 of 33, unrelated facts in 1 of 45"),
    ] {
        let score = measure(&person, &off);
        assert_eq!(score.summary(), summary, "{:#?}", score.problems);
    }
}

/// With a model that chooses the labeled facts, those arrive. Only a fact that
/// shares a word matching takes for a name ("move") comes along unasked.
#[test]
fn eval_the_models_choice_reaches_the_answer() {
    let score = measure(
        &FIRST,
        &Scripted(
            |prompt: &str| {
                let asked = prompt.split("QUESTION: ").nth(1).unwrap_or_default();
                let question = QUESTIONS
                    .iter()
                    .find(|question| question.asks == asked)
                    .expect("a labeled question");
                let numbers = question
                    .needs
                    .iter()
                    .map(|key| number(prompt, key))
                    .collect::<Vec<_>>();
                Ok(json!({ "facts": numbers }).to_string())
            },
            8_192,
        ),
    );
    assert_eq!(
        score.problems,
        [r#""Should we move to serverless?": got ["lisbon", "hetzner"]"#]
    );
    assert_eq!(score.found, score.answerable);
}

fn asked(db: &Database, question: &str, model: &dyn ModelProvider) -> Vec<String> {
    let rules = Exclusions::from_settings(&db.settings().unwrap());
    let cancel = CancelToken::default();
    personal_facts::for_question_by_meaning(db, &rules, question, LIMIT, NOW, model, &cancel)
        .unwrap()
        .into_iter()
        .map(|fact| fact.text)
        .collect()
}

/// The model is offered approved facts only: not a suggestion, a changed
/// decision, a plan that went quiet or a fact naming an excluded site.
#[test]
fn eval_the_model_sees_only_what_is_approved_and_current() {
    let db = Database::in_memory().unwrap();
    insert_for_test(&db, "Learning Rust", "skill", "confirmed", NOW - 60);
    insert_for_test(&db, "Learning Go", "skill", "suggested", NOW - 60);
    insert_for_test(&db, "Host on Vercel", "decision", "replaced", NOW - 60);
    insert_for_test(
        &db,
        "Planning a trip to Oslo",
        "plan",
        "confirmed",
        NOW - 40 * 86_400,
    );
    insert_for_test(
        &db,
        "Reads patreon.com daily",
        "routine",
        "confirmed",
        NOW - 60,
    );
    db.update_settings(|settings| {
        settings.excluded_domains = vec!["patreon.com".into()];
        Ok(())
    })
    .unwrap();
    let model = Scripted(
        |prompt: &str| {
            assert_eq!(
                prompt,
                "FACTS:\n1. Learning Rust\n\nQUESTION: What should I pack?"
            );
            Ok(json!({ "facts": [1] }).to_string())
        },
        8_192,
    );
    assert_eq!(asked(&db, "What should I pack?", &model), ["Learning Rust"]);
}

#[test]
fn eval_a_model_answer_that_makes_no_sense_changes_nothing() {
    let db = FIRST.database();
    let words = asked(
        &db,
        "book flights for my vacation",
        &Scripted(
            |_: &str| Err(AppError::ModelUnavailable("off".into())),
            8_192,
        ),
    );
    assert!(words.contains(&FIRST.text("kyoto").to_string()));
    let answers = |answer: &'static str| Scripted(move |_: &str| Ok(answer.to_string()), 8_192);
    for answer in [
        "",
        "The trip to Kyoto",
        r#"{"facts":"1"}"#,
        r#"{"facts":[-1]}"#,
    ] {
        let got = asked(&db, "book flights for my vacation", &answers(answer));
        assert_eq!(got, words, "{answer}");
    }
    // An answer that names nearly everything is a guess: its first two count.
    let got = asked(
        &db,
        "Something else entirely",
        &answers(r#"{"facts":[3,4,5,6]}"#),
    );
    assert_eq!(got.len(), 2);
    // Numbers of no fact are ignored, and a repeated one counts once.
    let got = asked(&db, "Kyoto", &answers(r#"{"facts":[0,99,4,4]}"#));
    assert_eq!(got, [FIRST.text("kyoto"), FIRST.text("marathon")]);
}

#[test]
fn eval_the_model_is_not_asked_when_there_is_nothing_to_judge() {
    let never = |_: &str| -> AppResult<String> { panic!("the model is not needed") };
    let model = Scripted(never, 8_192);
    let db = FIRST.database();
    assert_eq!(
        asked(&db, "What do you know about me?", &model).len(),
        LIMIT
    );
    assert_eq!(
        asked(&db, "What did I decide?", &model).len(),
        DECISIONS.len()
    );
    let empty = Database::in_memory().unwrap();
    assert!(asked(&empty, "What should I pack for Japan?", &model).is_empty());
}

/// What was seen or done is in the activity, so the question gets only facts
/// it names and does not wait for the model.
#[test]
fn eval_the_model_is_not_asked_what_happened() {
    let never = |_: &str| -> AppResult<String> { panic!("the model is not needed") };
    let model = Scripted(never, 8_192);
    let db = FIRST.database();
    assert!(asked(&db, "What was I working on yesterday?", &model).is_empty());
    assert_eq!(
        asked(&db, "When did I read about temples in Kyoto?", &model),
        [FIRST.text("kyoto")]
    );
    for person in [FIRST, SECOND, THIRD] {
        for question in person.questions {
            assert!(
                !period::asks_what_happened(question.asks),
                "{}",
                question.asks
            );
        }
    }
}

/// A person with more facts than the context window holds still gets an
/// answer: the most recently approved are offered.
#[test]
fn eval_facts_that_do_not_fit_are_left_out_oldest_first() {
    let db = FIRST.database();
    for index in 0..200 {
        let text = format!("Interested in museum number {index} of a long list of museums");
        insert_for_test(&db, &text, "interest", "confirmed", NOW - 86_400 - index);
    }
    let model = Scripted(
        |prompt: &str| {
            assert!(prompt.contains(FIRST.text("kyoto")) && !prompt.contains("number 199 "));
            Ok(json!({ "facts": [number(prompt, "kyoto")] }).to_string())
        },
        4_096,
    );
    assert_eq!(
        asked(&db, "What should I pack for Japan?", &model),
        [FIRST.text("kyoto")]
    );
}

/// Run with `MEMOPRISM_TEST_MODEL_PATH=<model.gguf> cargo test --lib
/// eval_real_model_question_facts -- --ignored --nocapture`. Measures; never
/// fails on what the model said.
#[test]
#[ignore = "starts the bundled llama-server against a locally downloaded model"]
fn eval_real_model_question_facts() {
    let Some(model_path) = std::env::var_os("MEMOPRISM_TEST_MODEL_PATH").map(PathBuf::from) else {
        eprintln!("MEMOPRISM_TEST_MODEL_PATH is not set; skipping the real-model question facts");
        return;
    };
    let dir = tempfile::tempdir().expect("temp dir");
    let model = super::real_model::start_model(&model_path, dir.path());
    for (name, person) in [("first", FIRST), ("second", SECOND), ("third", THIRD)] {
        let started = Instant::now();
        let score = measure(&person, &model);
        println!("real model, {name} person: {}", score.summary());
        println!(
            "average per question: {} ms",
            started.elapsed().as_millis() / person.questions.len() as u128
        );
        println!("{:#?}", score.problems);
    }
    model.shutdown();
}
