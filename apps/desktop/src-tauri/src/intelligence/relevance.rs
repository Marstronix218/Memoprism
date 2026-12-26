//! Which of the user's confirmed facts, decisions and notes fit a question.
//!
//! Agents name what they are helping with and get only what matches, because
//! a true fact in an unrelated answer is still wrong there. Matching is by
//! words, with a few related ones folded together. It runs without the model,
//! so the same question always gets the same answer. It cannot tell that Kyoto
//! is in Japan: agents are told to send related words, and a miss is reported
//! as a miss. Ask also has the on-device model choose
//! (`personal_facts::for_question_by_meaning`).

use std::{
    collections::{BTreeSet, HashSet},
    sync::LazyLock,
};

use super::personal_facts::{named_words, DECISION, FOLDS};
use crate::work_threads::normalized_words;

/// Words that ask, or that name the user's memory as a whole. They say
/// nothing about the subject.
const ASKING_WORDS: &str = "\
    tell myself yourself itself anything everything something nothing please could would should \
    must help helps helping recommend recommends recommended recommendation recommendations \
    suggest suggests suggestion suggestions advise advice profile memory memories remember \
    remembers fact facts personal context background detail general relevant regarding related \
    said says ask asks asking such very really whether did does doing done been being had having \
    user users 今日 明日 予定 計画 質問 情報 方法 自分 \
    必要 今年 来年 最近 教 知 私 何";

/// Words for a kind of fact. They select by kind only when the question names
/// no subject: "what are my plans" does, "plan a birthday party" does not.
const KIND_WORDS: &[(&str, &str)] = &[
    ("interest", "interest interests interested hobby hobbies"),
    (
        "preference",
        "preference preferences prefer prefers preferred like likes",
    ),
    ("plan", "plan plans planning planned"),
    ("skill", "skill skills learning learn learns"),
    ("routine", "routine routines habit habits"),
    (
        DECISION,
        "decision decisions decide decides decided choice choices choose chose chosen",
    ),
];

/// Everyday words for one subject, on top of [`FOLDS`]. They match weakly.
const RELATED: &[(&str, &str)] = &[
    (
        "food",
        "food foods eat eats eating meal meals dinner lunch breakfast restaurant restaurants \
         dining cuisine cook cooks cooking recipe recipes bake baking 料理 食事 レシピ レストラン",
    ),
    (
        "exercise",
        "exercise exercises exercising workout workouts fitness gym run runs running runner \
         marathon jogging swim swimming cycling hike hikes hiking 運動 ランニング ジム",
    ),
    (
        "photo",
        "photo photos photography photographer picture pictures camera cameras lens lenses 写真 \
         カメラ",
    ),
    (
        "code",
        "code coding programming programmer software developer develop development 開発 \
         プログラミング",
    ),
    (
        "music",
        "music musical song songs guitar piano violin drums melody 音楽 ギター ピアノ",
    ),
    (
        "home",
        "home house apartment room rooms furniture decorate decorating",
    ),
    ("game", "game games gaming ゲーム"),
    ("news", "news newsletter newsletters ニュース"),
    ("colour", "color colors colour colours"),
];

static ASKING: LazyLock<HashSet<&str>> =
    LazyLock::new(|| ASKING_WORDS.split_whitespace().collect());

/// A shared name counts this much more than a related word.
const NAMED: usize = 100;

fn is_han(word: &str) -> bool {
    word.chars()
        .all(|c| matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF))
}

/// Chinese characters run together ("東京旅行"), so a run is compared by its
/// pairs of characters.
fn pieces(word: &str) -> Vec<String> {
    let characters = word.chars().collect::<Vec<_>>();
    if characters.len() <= 2 || !is_han(word) {
        return vec![word.to_string()];
    }
    characters
        .windows(2)
        .map(|pair| pair.iter().collect())
        .collect()
}

/// The words a text is matched by.
#[derive(Debug, Default)]
struct Words {
    /// What it names: "tokyo", "rust".
    named: BTreeSet<String>,
    /// The everyday subjects it touches: "travel", "food".
    related: BTreeSet<&'static str>,
}

impl Words {
    fn of(text: &str) -> Self {
        let mut words = Self::default();
        let group = |word: &str| {
            FOLDS
                .iter()
                .chain(RELATED)
                .filter(|(_, members)| members.split_whitespace().any(|member| member == word))
                .map(|(group, _)| *group)
                .collect::<Vec<_>>()
        };
        for word in normalized_words(text).split(' ').flat_map(pieces) {
            words.related.extend(group(&word));
        }
        words.named = named_words(text)
            .iter()
            .flat_map(|word| pieces(word))
            .filter(|word| {
                !FOLDS.iter().any(|(fold, _)| fold == word)
                    && !ASKING.contains(word.as_str())
                    && !word.chars().all(char::is_numeric)
            })
            .collect();
        words
    }
}

/// What a question is about.
#[derive(Debug)]
pub(crate) struct Topic {
    words: Words,
    kinds: Vec<&'static str>,
}

impl Topic {
    /// `None` when the question names nothing ("what do you know about me").
    pub(crate) fn of(question: &str) -> Option<Self> {
        let mut words = Words::of(question);
        // Asking words are removed before stemming changes them.
        let subject = normalized_words(question)
            .split(' ')
            .filter(|word| !ASKING.contains(word) && kind_of(word).is_none())
            .collect::<Vec<_>>()
            .join(" ");
        words.named = Words::of(&subject).named;
        let named_something = !words.named.is_empty() || !words.related.is_empty();
        let kinds = normalized_words(question)
            .split(' ')
            .filter_map(kind_of)
            .filter(|_| !named_something)
            .collect::<Vec<_>>();
        (named_something || !kinds.is_empty()).then_some(Self { words, kinds })
    }

    /// How well an entry fits; 0 is not at all. `subject` is what the entry is
    /// about and `detail` what it adds, such as the reason for a decision.
    fn score(&self, entry: &Entry<'_>) -> usize {
        if !self.kinds.is_empty() {
            return usize::from(self.kinds.iter().any(|kind| entry.kinds.contains(kind)));
        }
        let subject = Words::of(&entry.subject);
        let detail = Words::of(entry.detail);
        let named = self.words.named.intersection(&subject.named).count();
        let related = self.words.related.intersection(&subject.related).count();
        let mentioned = self.words.named.intersection(&detail.named).count();
        named * NAMED + related + mentioned
    }

    /// Whether the question asks only for a kind of fact ("what are my
    /// plans?"), which needs no judgment about meaning.
    pub(crate) fn is_a_kind(&self) -> bool {
        !self.kinds.is_empty()
    }

    /// The part of [`Self::matching`] that shares a name with the question,
    /// not only an everyday word such as "home" or "run".
    pub(crate) fn naming(&self, entries: &[Entry<'_>], limit: usize) -> Vec<usize> {
        let mut found = self.matching(entries, limit);
        found.retain(|index| self.score(&entries[*index]) >= NAMED);
        found
    }

    /// The positions of the entries that fit, best first and otherwise in the
    /// order given. Once something shares a name with the question, entries
    /// that are only loosely related are left out: a question about Tokyo
    /// hotels gets the Tokyo trip, not every trip.
    pub(crate) fn matching(&self, entries: &[Entry<'_>], limit: usize) -> Vec<usize> {
        let mut scored = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (self.score(entry), index))
            .filter(|(score, _)| *score > 0)
            .collect::<Vec<_>>();
        if scored.iter().any(|(score, _)| *score >= NAMED) {
            scored.retain(|(score, _)| *score >= NAMED);
        }
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        scored
            .into_iter()
            .take(limit)
            .map(|(_, index)| index)
            .collect()
    }
}

fn kind_of(word: &str) -> Option<&'static str> {
    KIND_WORDS
        .iter()
        .find(|(_, words)| words.split(' ').any(|known| known == word))
        .map(|(kind, _)| *kind)
}

/// One thing the user confirmed or wrote.
#[derive(Debug, Default)]
pub(crate) struct Entry<'a> {
    pub subject: String,
    pub detail: &'a str,
    /// Its category, and [`DECISION`] when it is one.
    pub kinds: Vec<&'a str>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const FACTS: &[(&str, &str)] = &[
        ("Planning a trip to Tokyo", "plan"),
        ("Planning a trip to Lisbon", "plan"),
        ("Learning Rust", "skill"),
        ("Learning Go", "skill"),
        ("Enjoys Thai food", "preference"),
        ("Interested in editorial typography", "interest"),
        ("Planning to run a half marathon in the spring", "plan"),
        ("東京の旅行は4月", "note"),
    ];

    fn found(question: &str) -> Vec<&'static str> {
        let entries = FACTS
            .iter()
            .map(|(text, kind)| Entry {
                subject: (*text).into(),
                kinds: vec![*kind],
                ..Default::default()
            })
            .collect::<Vec<_>>();
        Topic::of(question).map_or(Vec::new(), |topic| {
            topic
                .matching(&entries, 10)
                .into_iter()
                .map(|index| FACTS[index].0)
                .collect()
        })
    }

    #[test]
    fn a_question_gets_what_it_is_about_and_nothing_else() {
        for (question, expected) in [
            ("Tokyo hotels in April", vec![FACTS[0].0]),
            ("rust borrow checker error", vec![FACTS[2].0]),
            ("Is Go good for a CLI?", vec![FACTS[3].0]),
            ("choosing typography for a book", vec![FACTS[5].0]),
            ("recommend a restaurant for dinner", vec![FACTS[4].0]),
            ("best running shoes", vec![FACTS[6].0]),
            ("fix my printer", vec![]),
            ("write a birthday message", vec![]),
            ("top 10 of 2026", vec![]),
        ] {
            assert_eq!(found(question), expected, "{question}");
        }
    }

    #[test]
    fn a_loose_match_counts_only_when_nothing_is_named() {
        let entry = |subject: &str| Entry {
            subject: subject.into(),
            ..Default::default()
        };
        let entries = [entry("Planning a trip to Tokyo"), entry("Learning Rust")];
        let naming = |question: &str| Topic::of(question).unwrap().naming(&entries, 10);
        assert_eq!(naming("flights to tokyo"), [0]);
        assert!(naming("book flights for my vacation").is_empty());
        assert_eq!(
            found("book flights for my vacation"),
            [FACTS[0].0, FACTS[1].0, FACTS[7].0]
        );
        assert_eq!(found("flights to Lisbon"), [FACTS[1].0]);
    }

    #[test]
    fn a_kind_is_used_only_when_no_subject_is_named() {
        assert_eq!(found("what are my skills?"), [FACTS[2].0, FACTS[3].0]);
        assert_eq!(found("What does the user like?"), [FACTS[4].0]);
        assert!(found("plan a birthday party").is_empty());
    }

    #[test]
    fn a_question_about_nothing_in_particular_has_no_topic() {
        for question in [
            "what do you know about me?",
            "tell me everything about myself",
            "personal context",
            "??",
        ] {
            assert!(Topic::of(question).is_none(), "{question}");
        }
    }

    #[test]
    fn japanese_questions_match_without_spaces() {
        assert_eq!(found("東京旅行のホテル"), [FACTS[7].0]);
        assert!(found("確定申告の書き方").is_empty());
    }

    #[test]
    fn a_decision_matches_on_what_was_ruled_out_and_loosely_on_its_reason() {
        let entries = [
            Entry {
                subject: "Chose Hetzner Vercel".into(),
                detail: "Cheaper for a hobby project in Europe",
                kinds: vec![DECISION],
            },
            Entry {
                subject: "Interested in Europe".into(),
                detail: "",
                kinds: vec!["interest"],
            },
        ];
        let matching = |question: &str| Topic::of(question).unwrap().matching(&entries, 10);
        assert_eq!(matching("deploy to vercel"), [0]);
        assert_eq!(matching("trains in europe"), [1]);
        assert_eq!(matching("cheaper options"), [0]);
        assert_eq!(matching("what did I decide?"), [0]);
        assert_eq!(matching("what did I decide about vercel"), [0]);
        assert!(matching("kubernetes").is_empty());
    }

    #[test]
    fn the_best_match_comes_first_within_the_limit() {
        let entries = ["Rust books", "Rust compiler internals", "Rust compiler"].map(|text| {
            let subject = text.to_string();
            Entry {
                subject,
                ..Default::default()
            }
        });
        let topic = Topic::of("rust compiler").unwrap();
        assert_eq!(topic.matching(&entries, 10), [1, 2, 0]);
        assert_eq!(topic.matching(&entries, 2), [1, 2]);
    }
}
