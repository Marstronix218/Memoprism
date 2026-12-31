//! What a project's time produced, and the user's corrections of time.
//!
//! A deliverable is suggested from repeated, specific evidence: versions of
//! one document, a file returned to, a name from the user's own task list or
//! resources. Its id is a keyed hash of the words that identify it, so only
//! what the user says about it is stored, never words from activity.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::LazyLock,
};

use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};
use serde::Deserialize;

use super::{
    classify::{self, FileKind, Place},
    keyed_id,
    time::{self, Recorded, Scope, OTHER_WORK, SITTING_GAP_SECONDS},
    ProjectRef, WorkType,
};
use crate::{
    db::{map_activity, read_settings, Database},
    error::{AppError, AppResult},
    exclusions::Exclusions,
    intelligence::{
        evidence::clean_text,
        memory_store::{reconcile_memory, tombstone_secret},
        sessions::stem,
    },
    platform::is_memoprism_app,
    work_threads::{distinctive_words, normalized_words, title_segments},
};

/// Suggestions shown per project; the rest stays "Other project work".
const MAX_SUGGESTED: usize = 8;
/// Evidence shorter than this in total is not worth a row…
const MIN_SECONDS: i64 = 5 * 60;
/// …and source files are opened far more often than they are the point.
const MIN_CODE_SECONDS: i64 = 15 * 60;
/// A longer title is a sentence, not a name.
const MAX_KEY_WORDS: usize = 6;
const MAX_NAME_CHARS: usize = 80;

/// Say which copy it is, or that it is a document at all: never part of a
/// deliverable's identity.
const FILLER: &str = "\
final copy draft drafts revised revision latest old wip version edited updated export exported \
screen screens mockup mockups wireframe wireframes prototype document doc docs file files design \
designs read only unsaved locked shared january february march april may june july august \
september october november december jan feb mar apr jun jul aug sep sept oct nov dec monday \
tuesday wednesday thursday friday saturday sunday";

/// Name no particular thing on their own ("Meeting notes", "index.ts").
const GENERIC: &str = "\
untitled tab window home dashboard index readme main settings setting preferences login logout \
signin signup sign log welcome overview search results inbox documents downloads desktop folder \
folders assets images image photo photos picture src source lib libs test tests spec specs mod util \
utils helper helpers type types config configuration package lock changelog license todo todos \
notes note meeting meetings standup sync call agenda weekly daily monthly week day month today \
report reports plan plans template templates sheet spreadsheet presentation slides slide deck \
screenshot screenshots recording general component components common style styles global globals \
constants server client clients api database schema model models command commands profile account \
loading error errors frame team library recents trash archive misc other stuff temp tmp backup \
example examples sample demo data info information list item items system view views layout \
section part chapter scan proposal invoice contract brief project workspace board task tasks";

/// Open a task's name without being part of the thing ("Finish case study").
const TASK_VERBS: &str = "\
finish complete write create build design make draft fix review update add implement ship send \
prepare publish launch deliver test improve refine redesign revise polish start continue check \
define set edit get";

static FILLER_WORDS: LazyLock<HashSet<&str>> = LazyLock::new(|| FILLER.split(' ').collect());
static GENERIC_WORDS: LazyLock<HashSet<&str>> = LazyLock::new(|| GENERIC.split(' ').collect());
static VERBS: LazyLock<HashSet<&str>> = LazyLock::new(|| TASK_VERBS.split(' ').collect());

// ------------------------------------------------------------- suggestions

/// One event as evidence of what was being made.
#[derive(Debug, Clone)]
pub(super) struct Piece<'a> {
    pub title: Option<&'a str>,
    pub file: Option<&'a (String, FileKind)>,
    pub app: &'a str,
    pub place: Place,
    pub start: i64,
    pub end: i64,
    /// The user's own answer; `Some(None)` is "Other project work".
    pub said: Option<Option<&'a str>>,
    /// Inside the window suggestions are made from.
    pub counts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Deliverable {
    pub name: String,
    pub renamed: bool,
    pub why: Vec<String>,
}

/// A project's deliverables, and the one each piece belongs to.
#[derive(Debug, Default)]
pub(super) struct Catalog {
    pub known: BTreeMap<String, Deliverable>,
    pub assigned: Vec<Option<String>>,
}

#[derive(Debug, Clone)]
struct SavedRow {
    name: Option<String>,
    state: String,
    merged_into: Option<String>,
}

/// A name the user gave elsewhere: a task or a resource.
#[derive(Debug, Clone)]
struct Named {
    title: String,
    /// "in the task list Client plan", "in this project's resources".
    place: String,
    task: bool,
}

/// What is stored about deliverables, by project.
#[derive(Debug, Default)]
pub(super) struct Saved {
    rows: HashMap<String, HashMap<String, SavedRow>>,
    named: HashMap<String, Vec<Named>>,
}

impl Saved {
    pub(super) fn read(conn: &Connection, rules: &Exclusions) -> AppResult<Self> {
        let mut saved = Self::default();
        {
            let mut statement = conn
                .prepare("SELECT project_id,id,name,state,merged_into FROM project_deliverables")?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    SavedRow {
                        name: row.get(2)?,
                        state: row.get(3)?,
                        merged_into: row.get(4)?,
                    },
                ))
            })?;
            for row in rows {
                let (project, id, mut row) = row?;
                if row
                    .name
                    .as_deref()
                    .is_some_and(|name| rules.mentions_excluded_site(name))
                {
                    // Its time stays, under no name.
                    row = SavedRow {
                        name: None,
                        state: "dismissed".into(),
                        merged_into: None,
                    };
                }
                saved.rows.entry(project).or_default().insert(id, row);
            }
        }
        for (sql, task) in [
            (
                "SELECT project_id,title,source FROM project_tasks WHERE state<>'cancelled'
                 ORDER BY project_id,source,title,id",
                true,
            ),
            (
                "SELECT project_id,label,'' FROM project_resources WHERE kind IN ('file','url')
                 ORDER BY project_id,label,id",
                false,
            ),
        ] {
            let mut statement = conn.prepare(sql)?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (project, title, list) = row?;
                if rules.mentions_excluded_site(&title) || rules.mentions_excluded_site(&list) {
                    continue;
                }
                saved.named.entry(project).or_default().push(Named {
                    title,
                    place: if task {
                        format!("in the task list {list}")
                    } else {
                        "in this project's resources".into()
                    },
                    task,
                });
            }
        }
        Ok(saved)
    }
}

/// How strongly an event speaks for a deliverable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Worked on in the app that makes it.
    Made,
    /// Opened, in a viewer.
    Seen,
    Code,
    /// Only ever joins something suggested by the others.
    Mention,
}

/// What a title is about.
#[derive(Debug, Clone)]
struct Subject {
    /// Every word of the title, to join a deliverable named by some of them.
    words: BTreeSet<String>,
    /// The identifying words, when they name something specific.
    key: Option<Key>,
    /// The title before versions are taken out, to tell two versions apart.
    variant: String,
    shown: String,
    role: Role,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    /// Never empty.
    words: BTreeSet<String>,
    /// All of them, which tells one key from another.
    text: String,
    name: String,
}

struct Token<'a> {
    shown: &'a str,
    lower: String,
    /// Written against the previous one, as scripts without spaces are.
    glued: bool,
}

/// Words of `text` as written; `camel` also splits "LoginForm".
fn tokens(text: &str, camel: bool) -> Vec<Token<'_>> {
    let mut chunks: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    let mut previous_lower = false;
    for (at, character) in text.char_indices() {
        if !character.is_alphanumeric() {
            chunks.extend(start.take().map(|start| (start, at)));
            previous_lower = false;
            continue;
        }
        if camel && previous_lower && character.is_uppercase() {
            chunks.extend(start.take().map(|start| (start, at)));
        }
        previous_lower = character.is_lowercase();
        start.get_or_insert(at);
    }
    chunks.extend(start.map(|start| (start, text.len())));

    let mut found: Vec<Token<'_>> = Vec::new();
    for (start, end) in chunks {
        let chunk = &text[start..end];
        // Only a chunk in several scripts can be more than one word.
        let words = if chunk.is_ascii() {
            chunk.to_ascii_lowercase()
        } else {
            normalized_words(chunk)
        };
        let words = words.split(' ').collect::<Vec<_>>();
        let exact = words.len() > 1
            && words.iter().map(|word| word.chars().count()).sum::<usize>()
                == chunk.chars().count();
        if words.len() == 1 || !exact {
            // "Home page" and "homepage" are one thing.
            if chunk.eq_ignore_ascii_case("page") {
                if let Some(home) = found.last_mut().filter(|token| token.lower == "home") {
                    let from = home.shown.as_ptr() as usize - text.as_ptr() as usize;
                    home.shown = &text[from..end];
                    home.lower = "homepage".into();
                    continue;
                }
            }
            found.push(Token {
                shown: chunk,
                lower: words.concat(),
                glued: false,
            });
            continue;
        }
        let mut at = start;
        for (index, word) in words.iter().enumerate() {
            let length = text[at..end]
                .chars()
                .take(word.chars().count())
                .map(char::len_utf8)
                .sum::<usize>();
            found.push(Token {
                shown: &text[at..at + length],
                lower: word.to_string(),
                glued: index > 0,
            });
            at += length;
        }
    }
    found
}

/// "v3", "rev2", "20261201", "img_4821": which copy, not what.
fn is_version(word: &str) -> bool {
    let digits = word.chars().filter(char::is_ascii_digit).count();
    let marked = [
        "v", "ver", "rev", "version", "draft", "copy", "final", "round",
    ]
    .iter()
    .filter_map(|prefix| word.strip_prefix(prefix))
    .any(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()));
    marked || digits * 2 >= word.chars().count().max(1)
}

/// The version `title` names: "3" for "Pricing v3.fig" and "Pricing version 3".
pub(super) fn version_in(title: &str) -> Option<String> {
    // Nearly every title names none.
    if !title.contains(char::is_numeric) {
        return None;
    }
    let numeric = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let tokens = tokens(title, false);
    let (at, mut version) = tokens.iter().enumerate().find_map(|(at, token)| {
        let rest = ["version", "ver", "rev", "v"]
            .iter()
            .find_map(|marker| token.lower.strip_prefix(marker))?;
        if numeric(rest) {
            return Some((at, rest.to_string()));
        }
        let next = tokens.get(at + 1)?;
        (rest.is_empty() && numeric(&next.lower)).then(|| (at + 1, next.lower.clone()))
    })?;
    // "v3.1" and "v3.2" are two versions.
    let start = |token: &Token| token.shown.as_ptr() as usize - title.as_ptr() as usize;
    for pair in tokens[at..].windows(2) {
        let end = start(&pair[0]) + pair[0].shown.len();
        if !numeric(&pair[1].lower) || title.get(end..start(&pair[1])) != Some(".") {
            break;
        }
        version = format!("{version}.{}", pair[1].lower);
    }
    Some(version)
}

/// The words that identify what `text` names, or `None` when nothing in it
/// is specific. `own` holds stems of the project's names.
fn key_of(text: &str, camel: bool, own: &HashSet<String>) -> Option<Key> {
    let tokens = tokens(text, camel);
    let mut words = BTreeSet::new();
    let mut name = String::new();
    let mut specific = false;
    for (at, token) in tokens.iter().enumerate() {
        let word = token.lower.as_str();
        let design_system = word == "design"
            && tokens
                .get(at + 1)
                .is_some_and(|next| next.lower.starts_with("system"));
        let stemmed = stem(word);
        if distinctive_words(word).is_empty()
            || is_version(word)
            || (FILLER_WORDS.contains(word) && !design_system)
            || own.contains(&stemmed)
            // "LoginForm.test.tsx" is about the login form.
            || (camel && matches!(word, "test" | "tests" | "spec" | "stories"))
        {
            continue;
        }
        specific |= !GENERIC_WORDS.contains(word);
        if !words.insert(stemmed) {
            continue;
        }
        if !name.is_empty() && !token.glued {
            name.push(' ');
        }
        name.push_str(token.shown);
    }
    if !specific || words.len() > MAX_KEY_WORDS {
        return None;
    }
    if camel || !name.chars().any(char::is_uppercase) {
        name = capitalized(&name.to_lowercase());
    }
    let text = words
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    Some(Key { words, text, name })
}

/// A task's name without the verb that opens it.
fn task_key(title: &str, own: &HashSet<String>) -> Option<Key> {
    let first = title.split_whitespace().next().unwrap_or_default();
    let rest = title.trim_start()[first.len()..].trim_start();
    let verb = VERBS.contains(first.to_lowercase().as_str())
        && !(first.eq_ignore_ascii_case("design") && rest.to_lowercase().starts_with("system"));
    if verb {
        key_of(rest, false, own)
    } else {
        key_of(title, false, own)
    }
}

fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    characters
        .next()
        .map(|first| first.to_uppercase().chain(characters).collect())
        .unwrap_or_default()
}

/// `others` are the names of other projects, between spaces. Time moved here
/// from one of them still carries its name, which no deliverable of this
/// project may show.
fn subject(piece: &Piece<'_>, own: &HashSet<String>, others: &[String]) -> Option<Subject> {
    let title = piece.title?;
    let key_of = |text: &str, camel: bool| {
        let words = format!(" {} ", normalized_words(text));
        let foreign = others.iter().any(|name| words.contains(name));
        key_of(text, camel, own).filter(|_| !foreign)
    };
    let kind = piece.file.map(|(_, kind)| *kind);
    let role = match (piece.place, kind) {
        (Place::Talk | Place::Reading | Place::Search | Place::Planning, _) => Role::Mention,
        (Place::CodeHosting | Place::Terminal, _) => Role::Mention,
        (_, Some(FileKind::Code)) => Role::Code,
        (Place::Design | Place::Writing | Place::Sheet | Place::Slides, _) => Role::Made,
        (Place::Web, Some(_)) | (_, Some(FileKind::Export)) => Role::Seen,
        (_, Some(_)) => Role::Made,
        (Place::Viewer, None) => Role::Seen,
        _ => Role::Mention,
    };
    let segments = title_segments(title)
        .into_iter()
        .filter(|segment| {
            !crate::exclusions::same_app(segment, piece.app) && !classify::names_site(segment)
        })
        .collect::<Vec<_>>();
    let camel = role == Role::Code;
    let (key, shown) = match piece.file {
        Some((name, _)) => {
            let bare = name
                .rsplit_once('.')
                .map_or(name.as_str(), |(bare, _)| bare);
            (key_of(bare, camel), name.clone())
        }
        None => segments
            .iter()
            .find_map(|segment| Some((key_of(segment, false)?, segment.to_string())))
            .map_or_else(
                || (None, title.to_string()),
                |(key, segment)| (Some(key), segment),
            ),
    };
    // An editor's other segments name the workspace, not the work.
    let about = if camel {
        vec![shown.as_str()]
    } else {
        segments
    };
    let web = matches!(piece.place, Place::Web | Place::Reading | Place::Search);
    let words = about
        .iter()
        .flat_map(|text| tokens(text, camel))
        // A login page is on the way to the work, wherever it leads.
        .filter(|token| !(web && matches!(token.lower.as_str(), "login" | "signin" | "signup")))
        .map(|token| stem(&token.lower))
        .collect();
    Some(Subject {
        words,
        variant: normalized_words(&shown),
        key: key.filter(|_| role != Role::Mention),
        shown,
        role,
    })
}

/// Everything recorded under one key.
#[derive(Debug)]
struct Group<'a> {
    words: &'a BTreeSet<String>,
    seconds: i64,
    sittings: usize,
    last_end: i64,
    /// By version and app: seconds and how to show it.
    variants: BTreeMap<(&'a str, &'a str), (i64, &'a str)>,
    names: BTreeMap<&'a str, i64>,
    made: bool,
    code: bool,
}

impl<'a> Group<'a> {
    fn new(key: &'a Key) -> Self {
        Self {
            words: &key.words,
            seconds: 0,
            sittings: 0,
            last_end: 0,
            variants: BTreeMap::new(),
            names: BTreeMap::new(),
            made: false,
            code: false,
        }
    }

    fn add(&mut self, piece: &Piece<'a>, subject: &'a Subject, key: &'a Key) {
        let seconds = (piece.end - piece.start).max(0);
        self.seconds += seconds;
        if self.sittings == 0 || piece.start - self.last_end >= SITTING_GAP_SECONDS {
            self.sittings += 1;
        }
        self.last_end = self.last_end.max(piece.end);
        self.made |= subject.role == Role::Made;
        self.code |= subject.role == Role::Code;
        *self.names.entry(&key.name).or_default() += seconds;
        self.variants
            .entry((&subject.variant, piece.app))
            .or_insert((0, &subject.shown))
            .0 += seconds;
    }

    /// Two pieces of evidence, and not only something read.
    fn repeated(&self) -> bool {
        (self.variants.len() >= 2 || self.sittings >= 2)
            && ((self.made && self.seconds >= MIN_SECONDS)
                || (self.code && self.seconds >= MIN_CODE_SECONDS))
    }

    /// The spelling most time was spent under.
    fn name(&self) -> Option<String> {
        self.names
            .iter()
            .max_by(|(left, a), (right, b)| a.cmp(b).then_with(|| right.cmp(left)))
            .map(|(name, _)| name.to_string())
    }

    fn why(&self) -> Vec<String> {
        let mut variants = self.variants.iter().collect::<Vec<_>>();
        variants.sort_by(|(left, a), (right, b)| b.0.cmp(&a.0).then_with(|| left.cmp(right)));
        let shown = variants
            .iter()
            .take(3)
            .map(|((_, app), (_, title))| format!("“{title}” in {app}"))
            .collect::<Vec<_>>();
        let more = variants.len().saturating_sub(shown.len());
        let mut why = Vec::new();
        if !shown.is_empty() {
            why.push(match more {
                0 => format!("Seen as {}.", listed(&shown)),
                more => format!("Seen as {}, and {more} more.", shown.join(", ")),
            });
        }
        if self.sittings >= 2 {
            why.push(format!("Opened at {} separate times.", self.sittings));
        }
        why
    }
}

/// The names that stand for something, by [`Key::text`].
#[derive(Debug, Default)]
struct Live {
    words: BTreeMap<String, BTreeSet<String>>,
    /// Their texts by first word: a name can only be part of what has it.
    by_first: HashMap<String, Vec<String>>,
}

impl Live {
    fn insert(&mut self, text: &str, words: &BTreeSet<String>) {
        if self.words.contains_key(text) {
            return;
        }
        if let Some(first) = words.first() {
            let same = self.by_first.entry(first.clone()).or_default();
            same.push(text.to_string());
        }
        self.words.insert(text.to_string(), words.clone());
    }

    /// Names made of some of `words`, with how many they are made of.
    fn within<'a>(
        &'a self,
        words: &'a BTreeSet<String>,
    ) -> impl Iterator<Item = (&'a str, usize)> + 'a {
        words
            .iter()
            .filter_map(|word| self.by_first.get(word))
            .flatten()
            .filter_map(|text| {
                let part = &self.words[text];
                part.is_subset(words).then_some((text.as_str(), part.len()))
            })
    }
}

fn listed(items: &[String]) -> String {
    match items {
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => items.concat(),
    }
}

/// The deliverables of `project`. `pieces` are all of its events, oldest
/// first, whatever range is on screen: choosing a range renames nothing.
pub(super) fn catalog(
    project: &ProjectRef,
    others: &[&str],
    pieces: &[Piece<'_>],
    saved: &Saved,
    secret: &str,
) -> Catalog {
    let own = own_stems(project);
    let empty = HashMap::new();
    let rows = saved.rows.get(&project.id).unwrap_or(&empty);

    let others = others
        .iter()
        .map(|name| format!(" {name} "))
        .collect::<Vec<_>>();
    // Each title in each app is looked at once; pieces refer to it by index.
    let mut subjects: Vec<Option<Subject>> = Vec::new();
    let mut memo: HashMap<(&str, &str), usize> = HashMap::new();
    let about = pieces
        .iter()
        .map(|piece| {
            let index = *memo.entry((piece.title?, piece.app)).or_insert_with(|| {
                subjects.push(subject(piece, &own, &others));
                subjects.len() - 1
            });
            Some(index)
        })
        .collect::<Vec<_>>();
    let mut places: Vec<Option<usize>> = vec![None; subjects.len()];
    let mut by_text: HashMap<&str, usize> = HashMap::new();
    let mut found: Vec<(&str, Group)> = Vec::new();
    for (piece, index) in pieces.iter().zip(&about).filter(|(piece, _)| piece.counts) {
        let Some(index) = *index else { continue };
        let Some((subject, key)) = subjects[index]
            .as_ref()
            .and_then(|subject| Some((subject, subject.key.as_ref()?)))
        else {
            continue;
        };
        let place = *places[index].get_or_insert_with(|| {
            *by_text.entry(&key.text).or_insert_with(|| {
                found.push((&key.text, Group::new(key)));
                found.len() - 1
            })
        });
        found[place].1.add(piece, subject, key);
    }
    let groups = found.into_iter().collect::<BTreeMap<_, _>>();

    // A name the user gave stands for its own words too, so "Checkout v2"
    // joins what was renamed to Checkout. A dismissed one has no name.
    let mut ids: HashMap<String, String> = HashMap::new();
    let mut live = Live::default();
    for (id, row) in rows {
        if let Some(key) = row
            .name
            .as_deref()
            .and_then(|name| key_of(name, false, &own))
        {
            live.insert(&key.text, &key.words);
            ids.insert(key.text, id.clone());
        }
    }
    let mut id_of = |key: &str| {
        ids.entry(key.to_string())
            .or_insert_with(|| keyed_id("dlv", secret, &[key]))
            .clone()
    };
    let mut reasons: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut fallback: HashMap<String, String> = HashMap::new();
    for named in saved.named.get(&project.id).into_iter().flatten() {
        let key = if named.task {
            task_key(&named.title, &own)
        } else {
            // A label may be a file name.
            let bare = named
                .title
                .rsplit_once('.')
                .filter(|(_, ending)| ending.len() <= 8 && !ending.contains(' '))
                .map_or(named.title.as_str(), |(bare, _)| bare);
            key_of(bare, false, &own)
        };
        let Some(key) = key else { continue };
        live.insert(&key.text, &key.words);
        fallback.entry(id_of(&key.text)).or_insert(key.name);
        reasons
            .entry(key.text)
            .or_default()
            .push(format!("Matches “{}” {}.", named.title, named.place));
    }
    // What the user already answered about stays itself.
    let settled = rows
        .iter()
        .flat_map(|(id, row)| [Some(id.as_str()), row.merged_into.as_deref()])
        .flatten()
        .chain(pieces.iter().filter_map(|piece| piece.said.flatten()))
        .collect::<HashSet<_>>();
    // Hashing every key takes long, and mostly there is nothing to compare.
    if !settled.is_empty() {
        for (key, group) in &groups {
            if settled.contains(id_of(key).as_str()) {
                live.insert(key, group.words);
            }
        }
    }
    // Shorter names first: "Pricing table" is part of "Pricing" once that is one.
    let mut suggested = groups
        .iter()
        .filter(|(key, group)| !live.words.contains_key(**key) && group.repeated())
        .collect::<Vec<_>>();
    suggested.sort_by_key(|(key, group)| (group.words.len(), *key));
    for (key, group) in suggested {
        if live.within(group.words).next().is_none() {
            live.insert(key, group.words);
        }
    }

    let resolve = |mut id: String| -> Option<String> {
        // More steps than rows can only be a cycle.
        for _ in 0..=rows.len() {
            match rows.get(&id) {
                Some(row) if row.state == "dismissed" => return None,
                Some(row) if row.state == "merged" => id = row.merged_into.clone()?,
                _ => return Some(id),
            }
        }
        None
    };
    let weight = |key: &str| groups.get(key).map_or(0, |group| group.seconds);
    let mut joined: Vec<Option<Option<String>>> = vec![None; subjects.len()];
    let mut assigned = Vec::with_capacity(pieces.len());
    for (piece, index) in pieces.iter().zip(&about) {
        let id = match piece.said {
            Some(said) => said.map(str::to_string),
            None => index.and_then(|index| {
                let subject = subjects[index].as_ref()?;
                joined[index]
                    .get_or_insert_with(|| {
                        let exact = subject.key.as_ref().map(|key| key.text.as_str());
                        exact
                            .filter(|key| live.words.contains_key(*key))
                            .or_else(|| {
                                live.within(&subject.words)
                                    .max_by(|(left, a), (right, b)| {
                                        (a, weight(left))
                                            .cmp(&(b, weight(right)))
                                            .then_with(|| right.cmp(left))
                                    })
                                    .map(|(key, _)| key)
                            })
                            .map(&mut id_of)
                    })
                    .clone()
            }),
        };
        assigned.push(id.and_then(resolve));
    }

    // Names and reasons: the user's, then the evidence's own, then those of
    // something merged into it.
    let mut known: BTreeMap<String, Deliverable> = BTreeMap::new();
    for (id, row) in rows.iter().filter(|(_, row)| row.state == "active") {
        if let Some(name) = &row.name {
            known.insert(
                id.clone(),
                Deliverable {
                    name: name.clone(),
                    renamed: true,
                    why: vec!["You named it.".into()],
                },
            );
        }
    }
    let mut sources = live
        .words
        .keys()
        .filter_map(|key| {
            let id = id_of(key);
            Some((resolve(id.clone())?, id, key.clone()))
        })
        .collect::<Vec<_>>();
    sources.sort_by(|(left_to, left, a), (right_to, right, b)| {
        (left_to != left)
            .cmp(&(right_to != right))
            .then_with(|| weight(b).cmp(&weight(a)))
            .then_with(|| a.cmp(b))
    });
    for (to, id, key) in sources {
        let group = groups.get(key.as_str());
        let Some(name) = group
            .and_then(Group::name)
            .or_else(|| fallback.get(&id).cloned())
        else {
            continue;
        };
        let merged = to != id;
        let entry = known.entry(to).or_insert_with(|| Deliverable {
            name: name.clone(),
            renamed: false,
            why: Vec::new(),
        });
        if merged {
            entry
                .why
                .push(format!("Includes “{name}”, which you merged into it."));
        } else {
            entry.why.extend(group.map(Group::why).unwrap_or_default());
            entry.why.extend(reasons.remove(&key).unwrap_or_default());
        }
    }
    let placed = pieces
        .iter()
        .filter_map(|piece| piece.said.flatten())
        .filter_map(|id| resolve(id.to_string()))
        .collect::<HashSet<_>>();
    for id in &placed {
        if let Some(entry) = known.get_mut(id) {
            entry.why.push("You put some of this time here.".into());
        }
    }

    // The most worked-on suggestions, besides everything the user answered.
    let mut seconds: HashMap<&str, i64> = HashMap::new();
    for (piece, id) in pieces.iter().zip(&assigned) {
        if let Some(id) = id.as_deref().filter(|_| piece.counts) {
            *seconds.entry(id).or_default() += piece.end - piece.start;
        }
    }
    let time_of = |id: &str| seconds.get(id).copied().unwrap_or_default();
    let is_settled = |id: &str| settled.contains(id) || placed.contains(id);
    let mut open = known
        .keys()
        .filter(|id| !is_settled(id))
        .cloned()
        .collect::<Vec<_>>();
    open.sort_by(|left, right| {
        time_of(right)
            .cmp(&time_of(left))
            .then_with(|| left.cmp(right))
    });
    let kept = known.len() - open.len();
    let dropped = open
        .into_iter()
        .enumerate()
        .filter(|(rank, id)| kept + rank >= MAX_SUGGESTED || time_of(id) == 0)
        .map(|(_, id)| id)
        .collect::<HashSet<_>>();
    known.retain(|id, _| !dropped.contains(id));
    for id in &mut assigned {
        if id.as_ref().is_some_and(|id| !known.contains_key(id)) {
            *id = None;
        }
    }
    Catalog { known, assigned }
}

/// Words of the project's names, in full and written together.
pub(super) fn own_words(project: &ProjectRef) -> HashSet<String> {
    project
        .keys
        .iter()
        .flat_map(|key| {
            key.split(' ')
                .map(str::to_string)
                .chain([key.replace(' ', "")])
        })
        .collect()
}

fn own_stems(project: &ProjectRef) -> HashSet<String> {
    own_words(project).iter().map(|word| stem(word)).collect()
}

// ------------------------------------------------------------- corrections

/// Where corrected time goes. A field left out stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct TimeCorrection {
    /// Every event of the corrected block.
    pub event_ids: Vec<i64>,
    pub project: Option<ProjectTarget>,
    pub deliverable: Option<DeliverableTarget>,
    pub work_type: Option<WorkType>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub(crate) struct ProjectTarget {
    /// `None` is unassigned.
    pub id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct DeliverableTarget {
    /// An existing deliverable; with `name` also absent, "Other project work".
    pub id: Option<String>,
    /// A new deliverable the user names.
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum DeliverableEdit {
    Rename {
        name: String,
    },
    #[serde(rename_all = "camelCase")]
    Merge {
        target_id: String,
    },
    /// Its time goes back to "Other project work" and it is not suggested again.
    Dismiss,
}

fn invalid<T>(message: &str) -> AppResult<T> {
    Err(AppError::InvalidInput(message.into()))
}

/// Moves recorded time to another project, deliverable or work type, in one
/// transaction. Sessions are matched again by the next read.
pub(crate) fn correct_time(
    db: &Database,
    correction: &TimeCorrection,
    now: i64,
) -> AppResult<TimeUndo> {
    let mut events = correction.event_ids.clone();
    events.sort_unstable();
    events.dedup();
    if events.is_empty() {
        return invalid("Choose the recorded time to correct.");
    }
    if correction.project.is_none()
        && correction.deliverable.is_none()
        && correction.work_type.is_none()
    {
        return invalid("Choose what to change.");
    }
    let made = correction.deliverable.as_ref();
    let named = made.is_some_and(|target| target.id.is_some() || target.name.is_some());
    // Only a move to another project reaches past the answers about time.
    let touched = if correction.project.is_some() {
        TABLES.len()
    } else {
        ANSWERS_ABOUT_TIME
    };
    let target = correction.project.as_ref();
    let scope = Scope {
        project: target
            .and_then(|target| target.id.as_deref())
            .map(str::trim),
        events: &events,
    };
    changing(
        db,
        touched,
        named.then_some((now, scope)),
        &|conn, recorded| {
            let rules = Exclusions::from_settings(&read_settings(conn)?);
            let ids = serde_json::to_string(&events)?;
            let allowed = {
                let mut statement = conn.prepare(
                    "SELECT id,occurred_at,ended_at,duration_seconds,app_name,window_title,url,
                        page_title,search_query,browser_profile_id,source,is_bootstrap
                 FROM activity_events WHERE id IN (SELECT value FROM json_each(?1))",
                )?;
                let rows = statement.query_map([&ids], map_activity)?;
                rows.collect::<Result<Vec<_>, _>>()?
                    .iter()
                    .filter(|event| {
                        !rules.matches_event(event) && !is_memoprism_app(&event.app_name, None)
                    })
                    .count()
            };
            if allowed != events.len() {
                return invalid("Some of this time is no longer recorded. Refresh and try again.");
            }
            let project = correction.project.as_ref().map(|target| {
                target
                    .id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
            });
            if let Some(Some(id)) = project {
                require_active(conn, id)?;
            }
            // Checked before anything moves: where the time is now decides which
            // deliverables it can go to.
            let deliverable = match &correction.deliverable {
                None => None,
                Some(DeliverableTarget {
                    id: None,
                    name: None,
                }) => Some(None),
                Some(target) => {
                    let recorded = known(recorded)?;
                    let owner = match project {
                        Some(target) => target.map(str::to_string),
                        None => recorded.project_of(&events)?,
                    };
                    let Some(owner) = owner else {
                        return invalid("Choose a project for this time first.");
                    };
                    require_active(conn, &owner)?;
                    Some(Some(match (&target.id, &target.name) {
                        (Some(id), _) => {
                            if !recorded.has_deliverable(&owner, id) {
                                return invalid("That deliverable is not part of this project.");
                            }
                            id.clone()
                        }
                        (None, name) => {
                            let name = clean_name(name.as_deref().unwrap_or_default(), &rules)?;
                            let Some(project) = recorded.find_project(&owner) else {
                                return invalid("That project no longer exists.");
                            };
                            match recorded
                                .deliverables_named(&owner, &name)
                                .into_iter()
                                .next()
                            {
                                Some((id, _)) => id,
                                None => create(conn, project, &name, now)?,
                            }
                        }
                    }))
                }
            };
            if let Some(project) = project {
                super::correct_events_in(conn, &events, project, now)?;
            }
            if let Some(deliverable) = deliverable {
                conn.execute(
                "INSERT INTO activity_corrections(event_id,project_set,deliverable_set,deliverable_id,created_at)
                 SELECT value,0,1,?2,?3 FROM json_each(?1) WHERE true
                 ON CONFLICT(event_id) DO UPDATE SET deliverable_set=1,
                   deliverable_id=excluded.deliverable_id,created_at=excluded.created_at",
                params![ids, deliverable, now],
            )?;
            }
            if let Some(work_type) = correction.work_type {
                conn.execute(
                "INSERT INTO activity_corrections(event_id,project_set,deliverable_set,work_type,created_at)
                 SELECT value,0,0,?2,?3 FROM json_each(?1) WHERE true
                 ON CONFLICT(event_id) DO UPDATE SET work_type=excluded.work_type,
                   created_at=excluded.created_at",
                params![ids, work_type.as_str(), now],
            )?;
            }
            Ok(())
        },
    )
}

fn require_active(conn: &Connection, id: &str) -> AppResult<()> {
    let status: Option<String> = conn
        .query_row("SELECT status FROM projects WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .optional()?;
    match status.as_deref() {
        Some("active") => Ok(()),
        None | Some("ignored") => invalid("That project no longer exists."),
        _ => invalid("Work can only be assigned to an active project."),
    }
}

/// The user's name for a deliverable: short, one line, and free of what
/// activity may not hold either (a password, a file path, an excluded site).
fn clean_name(name: &str, rules: &Exclusions) -> AppResult<String> {
    if name.chars().any(|c| c.is_control() && !c.is_whitespace()) {
        return invalid("A name cannot contain control characters.");
    }
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if !name.chars().any(char::is_alphanumeric) {
        return invalid("Enter a name.");
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(AppError::InvalidInput(format!(
            "A name must be {MAX_NAME_CHARS} characters or fewer."
        )));
    }
    if rules.mentions_excluded_site(&name) {
        return invalid("That name contains a site you excluded.");
    }
    if clean_text(&name, MAX_NAME_CHARS).as_deref() != Some(name.as_str()) {
        return invalid("A name cannot contain a password, an email address or a file path.");
    }
    if same_name(&name, OTHER_WORK) {
        return invalid("Time without a deliverable is already shown under that name.");
    }
    Ok(name)
}

fn same_name(left: &str, right: &str) -> bool {
    normalized_words(left) == normalized_words(right)
}

impl Catalog {
    /// Deliverables called `name`, or something only a version or a filler
    /// word apart ("Pricing" for "Pricing page"); the exact name first.
    pub(super) fn named(&self, project: &ProjectRef, name: &str) -> Vec<(String, String)> {
        let own = own_stems(project);
        let words = |name: &str| key_of(name, false, &own).map(|key| key.words);
        let wanted = words(name);
        let mut found = self
            .known
            .iter()
            .filter(|(_, known)| {
                same_name(&known.name, name) || (wanted.is_some() && words(&known.name) == wanted)
            })
            .map(|(id, known)| (id.clone(), known.name.clone()))
            .collect::<Vec<_>>();
        found.sort_by_key(|(_, known)| !same_name(known, name));
        found
    }
}

/// Stores a deliverable the user named and returns its id: the one evidence
/// under that name has, unless that id already means something else.
fn create(conn: &Connection, project: &ProjectRef, name: &str, now: i64) -> AppResult<String> {
    let secret = tombstone_secret(conn)?;
    let key = key_of(name, false, &own_stems(project))
        .map_or_else(|| normalized_words(name), |key| key.text);
    let mut id = keyed_id("dlv", &secret, &[&key]);
    let mut attempt = 1;
    loop {
        let state: Option<String> = conn
            .query_row(
                "SELECT state FROM project_deliverables WHERE project_id=?1 AND id=?2",
                [&project.id, &id],
                |row| row.get(0),
            )
            .optional()?;
        // Naming a dismissed one again brings it back.
        if state.is_none_or(|state| state == "dismissed") {
            break;
        }
        attempt += 1;
        id = keyed_id("dlv", &secret, &[&key, &attempt.to_string()]);
    }
    save(conn, &project.id, &id, Some(name), "active", None, now)?;
    Ok(id)
}

fn save(
    conn: &Connection,
    project: &str,
    id: &str,
    name: Option<&str>,
    state: &str,
    merged_into: Option<&str>,
    now: i64,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO project_deliverables(project_id,id,name,state,merged_into,created_at,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?6)
         ON CONFLICT(project_id,id) DO UPDATE SET name=excluded.name,state=excluded.state,
           merged_into=excluded.merged_into,updated_at=excluded.updated_at",
        params![project, id, name, state, merged_into, now],
    )?;
    Ok(())
}

/// Forgets the saved names that name an excluded site. What was recorded under
/// them keeps its time, under no name.
pub(crate) fn purge_in(conn: &Connection, exclusions: &Exclusions) -> AppResult<()> {
    let mut statement =
        conn.prepare("SELECT project_id,id,name FROM project_deliverables WHERE name IS NOT NULL")?;
    let named = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<Vec<(String, String, String)>, _>>()?;
    for (project, id, name) in named {
        if exclusions.mentions_excluded_site(&name) {
            conn.execute(
                "UPDATE project_deliverables SET name=NULL,state='dismissed',merged_into=NULL
                 WHERE project_id=?1 AND id=?2",
                [project, id],
            )?;
        }
    }
    Ok(())
}

/// Renames, merges or dismisses a deliverable. A name another one of the
/// project has is refused rather than merged: which of the two survives is
/// the user's to say, and Merge says it.
pub(crate) fn edit_deliverable(
    db: &Database,
    project_id: &str,
    deliverable_id: &str,
    edit: &DeliverableEdit,
    now: i64,
) -> AppResult<TimeUndo> {
    let scope = Scope {
        project: Some(project_id),
        events: &[],
    };
    changing(db, NAMES, Some((now, scope)), &|conn, recorded| {
        let rules = Exclusions::from_settings(&read_settings(conn)?);
        let recorded = known(recorded)?;
        if recorded.find_project(project_id).is_none() {
            return invalid("That project no longer exists.");
        }
        if !recorded.has_deliverable(project_id, deliverable_id) {
            return invalid("That deliverable is no longer there. Refresh and try again.");
        }
        match edit {
            DeliverableEdit::Rename { name } => {
                let name = clean_name(name, &rules)?;
                if let Some((_, other)) = recorded
                    .deliverables_named(project_id, &name)
                    .into_iter()
                    .find(|(id, _)| id != deliverable_id)
                {
                    return Err(AppError::InvalidInput(format!(
                        "This project already has “{other}”. Merge the two instead."
                    )));
                }
                let id = deliverable_id;
                save(conn, project_id, id, Some(&name), "active", None, now)?;
            }
            DeliverableEdit::Merge { target_id } => {
                if target_id == deliverable_id || !recorded.has_deliverable(project_id, target_id) {
                    return invalid("Choose another deliverable of this project to merge into.");
                }
                let into = Some(target_id.as_str());
                // Its own name keeps matching what is recorded under it later.
                let name: Option<String> = conn
                    .query_row(
                        "SELECT name FROM project_deliverables WHERE project_id=?1 AND id=?2",
                        [project_id, deliverable_id],
                        |row| row.get(0),
                    )
                    .optional()?
                    .flatten();
                let name = name.as_deref();
                save(conn, project_id, deliverable_id, name, "merged", into, now)?;
            }
            DeliverableEdit::Dismiss => {
                save(
                    conn,
                    project_id,
                    deliverable_id,
                    None,
                    "dismissed",
                    None,
                    now,
                )?;
            }
        }
        Ok(())
    })
}

// ------------------------------------------------------------------- undo

/// A stored row. None of the tables kept here has a floating-point column,
/// so equality is total.
#[derive(Debug, Clone, PartialEq)]
struct Row(Vec<Value>);

impl Eq for Row {}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RowChange {
    table: usize,
    columns: Vec<String>,
    before: Option<Row>,
    after: Option<Row>,
}

/// The rows an edit changed, as they were. Undo writes them back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TimeUndo {
    changes: Vec<RowChange>,
}

/// The user's answers (first) and the project memory a move can withdraw,
/// with their key columns. Items come before what refers to them.
const TABLES: &[(&str, &[&str])] = &[
    ("project_deliverables", &["project_id", "id"]),
    ("activity_corrections", &["event_id"]),
    ("work_session_overrides", &["session_id"]),
    ("project_memory_items", &["id"]),
    (
        "project_memory_evidence",
        &["item_id", "ref_kind", "ref_id"],
    ),
    ("project_decision_details", &["item_id"]),
    ("private_addresses", &["id"]),
    // An answer loses its words together with the item it confirmed.
    ("progress_reviews", &["id"]),
];
/// How many of them, from the first, an edit of a name can change…
const NAMES: usize = 1;
/// …a correction that leaves the project alone…
const ANSWERS_ABOUT_TIME: usize = 2;
/// …and which are the user's answers; the rest is project memory.
const ANSWER_TABLES: usize = 3;
const DELIVERABLES: usize = 0;
const CORRECTIONS: usize = 1;
const MEMORY_ITEMS: usize = 3;
const ANSWERS: usize = 7;

/// The columns of `table`, in the order its rows are kept in.
fn columns_of(conn: &Connection, table: &str) -> AppResult<Vec<String>> {
    Ok(conn
        .prepare(&format!("SELECT * FROM main.{table}"))?
        .column_names()
        .into_iter()
        .map(str::to_string)
        .collect())
}

fn cell<'a>(columns: &[String], row: &'a Row, name: &str) -> &'a Value {
    columns
        .iter()
        .position(|column| column == name)
        .map_or(&Value::Null, |at| &row.0[at])
}

/// How often a change is worked out again before it is settled under the lock.
const ATTEMPTS: usize = 3;

/// Runs `change` in one transaction and returns what undoes it. With
/// `about`, it is given what was recorded up to then: working that out takes
/// far longer than the change, so it happens before the database is locked,
/// and again if anything was written in between.
fn changing(
    db: &Database,
    tables: usize,
    about: Option<(i64, Scope)>,
    change: &dyn Fn(&Connection, Option<&Recorded>) -> AppResult<()>,
) -> AppResult<TimeUndo> {
    let mut attempts = 0;
    loop {
        let prepared = match about.filter(|_| attempts < ATTEMPTS) {
            Some((now, _)) => match time::recording(db, now) {
                // It waited long enough already.
                Err(AppError::ProgressOutOfDate(_)) => None,
                recording => Some(recording?),
            },
            None => None,
        };
        #[cfg(test)]
        tests::BEFORE_LOCK.with(|hook| {
            if let Some(hook) = hook.borrow().as_ref() {
                hook(db);
            }
        });
        let mut conn = db.conn();
        // Asked first, so that nobody waits for a change that starts over.
        if let Some((_, revision)) = &prepared {
            if !revision.is_current(&conn)? {
                attempts += 1;
                continue;
            }
        }
        // What an edit replaces can be private, and must not reach a file.
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let undo = match (&prepared, about) {
            (Some((recorded, revision)), _) if revision.is_current(&tx)? => {
                capturing(&tx, tables, || change(&tx, Some(recorded)))?
            }
            (Some(_), _) => {
                attempts += 1;
                continue;
            }
            // Recording never paused long enough: nothing can write now, so
            // only what the change is about is worked out.
            (None, Some((now, scope))) => {
                let recorded = time::recorded(&tx, now, scope)?;
                capturing(&tx, tables, || change(&tx, Some(&recorded)))?
            }
            (None, None) => capturing(&tx, tables, || change(&tx, None))?,
        };
        tx.commit()?;
        return Ok(undo);
    }
}

fn known(recorded: Option<&Recorded>) -> AppResult<&Recorded> {
    recorded
        .ok_or_else(|| AppError::InvalidInput("Recorded time could not be read. Try again.".into()))
}

/// Runs `change` and returns the rows it changed in the first `tables` of
/// [`TABLES`], as they were and as they are. Triggers keep each row the first
/// time it changes, also where a deletion cascades, so the cost follows the
/// change and not what else is stored. They last until the end of this call,
/// or go with the transaction when it fails.
fn capturing(
    tx: &Connection,
    tables: usize,
    change: impl FnOnce() -> AppResult<()>,
) -> AppResult<TimeUndo> {
    let mut watched = Vec::with_capacity(tables);
    for (table, (name, keys)) in TABLES.iter().enumerate().take(tables) {
        let columns = columns_of(tx, name)?;
        let list = columns.join(",");
        let same = |row: &str| {
            keys.iter()
                .map(|key| format!("k.{key}={row}.{key}"))
                .collect::<Vec<_>>()
                .join(" AND ")
        };
        let of = |row: &str| {
            columns
                .iter()
                .map(|column| format!("{row}.{column}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let keep = |event: &str, row: &str, existed: u8| {
            format!(
                "CREATE TEMP TRIGGER undo_{name}_{existed}_{} {event} ON main.{name} BEGIN
                   INSERT INTO undo_{name}(undo_existed,{list}) SELECT {existed},{}
                   WHERE NOT EXISTS (SELECT 1 FROM undo_{name} k WHERE {});
                 END;",
                event.replace(' ', "_"),
                of(row),
                same(row),
            )
        };
        tx.execute_batch(&format!(
            "CREATE TEMP TABLE undo_{name} AS SELECT 0 AS undo_existed,* FROM main.{name} WHERE 0;
             CREATE INDEX temp.undo_{name}_key ON undo_{name}({});
             {}{}{}",
            keys.join(","),
            keep("AFTER INSERT", "NEW", 0),
            keep("BEFORE UPDATE", "OLD", 1),
            keep("BEFORE DELETE", "OLD", 1),
        ))?;
        watched.push((table, columns));
    }
    change()?;
    let mut undo = TimeUndo::default();
    for (table, columns) in watched {
        let name = TABLES[table].0;
        let kept = {
            let mut statement = tx.prepare(&format!(
                "SELECT undo_existed,{} FROM temp.undo_{name} ORDER BY rowid",
                columns.join(",")
            ))?;
            let rows = statement.query_map([], |row| {
                let cells = (1..=columns.len())
                    .map(|column| row.get(column))
                    .collect::<Result<_, _>>()?;
                Ok((row.get::<_, bool>(0)?, Row(cells)))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        // Dropping the table drops nothing else; its triggers are on ours.
        tx.execute_batch(&format!(
            "DROP TRIGGER temp.undo_{name}_0_AFTER_INSERT;
             DROP TRIGGER temp.undo_{name}_1_BEFORE_UPDATE;
             DROP TRIGGER temp.undo_{name}_1_BEFORE_DELETE;
             DROP TABLE temp.undo_{name};"
        ))?;
        for (existed, row) in kept {
            let mut change = RowChange {
                table,
                columns: columns.clone(),
                before: Some(row),
                after: None,
            };
            change.after = current(tx, &change)?;
            if !existed {
                change.before = None;
            }
            if change.before != change.after {
                undo.changes.push(change);
            }
        }
    }
    Ok(undo)
}

/// Writes back what a correction changed, in one transaction. Refused when
/// the same time or deliverable was changed again since; memory that changed
/// since, or whose evidence is gone or excluded by now, stays as it is.
pub(crate) fn undo_time(db: &Database, undo: &TimeUndo) -> AppResult<()> {
    let mut conn = db.conn();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let rules = Exclusions::from_settings(&read_settings(&tx)?);
    let mut skipped = HashSet::new();
    for change in &undo.changes {
        let current = current(&tx, change)?;
        if current == change.after {
            if change.table == DELIVERABLES && still_used(&tx, undo, change)? {
                // More time was put there since: it stays, without this move.
                skipped.insert(row_key(change));
            } else if [DELIVERABLES, MEMORY_ITEMS, ANSWERS].contains(&change.table)
                && names_excluded(change, &rules)
            {
                skipped.insert(row_key(change));
            }
        } else if change.table >= ANSWER_TABLES {
            skipped.insert(row_key(change));
        } else if change.table == CORRECTIONS && current.is_none() && event_is_gone(&tx, change)? {
            // Nothing is left to correct.
            skipped.insert(row_key(change));
        } else {
            return invalid("This was changed again since, so it can't be undone.");
        }
    }
    let mut memory = false;
    for change in &undo.changes {
        if skipped.contains(&row_key(change)) {
            continue;
        }
        memory |= change.table >= ANSWER_TABLES;
        match write_back(&tx, change) {
            // Its project or item is gone, or something new took its place.
            Err(AppError::Database(rusqlite::Error::SqliteFailure(error, _)))
                if error.code == rusqlite::ErrorCode::ConstraintViolation => {}
            result => result?,
        }
    }
    if memory {
        // Evidence may have been deleted meanwhile; its text goes again too.
        reconcile_memory(&tx)?;
    }
    tx.commit()?;
    Ok(())
}

fn either(change: &RowChange) -> Option<&Row> {
    change.before.as_ref().or(change.after.as_ref())
}

fn row_key(change: &RowChange) -> (usize, String) {
    let keys = key_cells(change);
    (change.table, format!("{keys:?}"))
}

fn key_cells(change: &RowChange) -> Vec<Value> {
    either(change).map_or_else(Vec::new, |row| {
        TABLES[change.table]
            .1
            .iter()
            .map(|key| cell(&change.columns, row, key).clone())
            .collect()
    })
}

fn matching(change: &RowChange) -> String {
    TABLES[change.table]
        .1
        .iter()
        .enumerate()
        .map(|(at, key)| format!("{key}=?{}", at + 1))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn current(conn: &Connection, change: &RowChange) -> AppResult<Option<Row>> {
    let sql = format!(
        "SELECT {} FROM {} WHERE {}",
        change.columns.join(","),
        TABLES[change.table].0,
        matching(change)
    );
    Ok(conn
        .query_row(&sql, params_from_iter(key_cells(change)), |row| {
            Ok(Row((0..change.columns.len())
                .map(|column| row.get(column))
                .collect::<Result<_, _>>()?))
        })
        .optional()?)
}

fn event_is_gone(conn: &Connection, change: &RowChange) -> AppResult<bool> {
    Ok(!conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM activity_events WHERE id=?1)",
        params_from_iter(key_cells(change)),
        |row| row.get::<_, bool>(0),
    )?)
}

/// Whether undoing would take away a deliverable that time moved by another
/// correction belongs to.
fn still_used(conn: &Connection, undo: &TimeUndo, change: &RowChange) -> AppResult<bool> {
    let gone = change.before.as_ref().is_none_or(|row| {
        matches!(cell(&change.columns, row, "state"), Value::Text(state) if state == "dismissed")
    });
    let (true, Some(row)) = (gone, &change.after) else {
        return Ok(false);
    };
    if matches!(cell(&change.columns, row, "state"), Value::Text(state) if state == "dismissed") {
        return Ok(false);
    }
    let own = undo
        .changes
        .iter()
        .filter(|change| change.table == CORRECTIONS)
        .flat_map(key_cells)
        .collect::<Vec<_>>();
    let mut statement =
        conn.prepare("SELECT event_id FROM activity_corrections WHERE deliverable_id=?1")?;
    let events = statement
        .query_map([cell(&change.columns, row, "id")], |row| row.get(0))?
        .collect::<Result<Vec<Value>, _>>()?;
    Ok(events.iter().any(|event| !own.contains(event)))
}

fn names_excluded(change: &RowChange, rules: &Exclusions) -> bool {
    change.before.as_ref().is_some_and(|row| {
        if change.table == DELIVERABLES {
            // The user's own word for it: there an app's name is an ordinary word.
            return matches!(cell(&change.columns, row, "name"), Value::Text(name) if rules.mentions_excluded_site(name));
        }
        ["text", "reasoning", "reason", "ruled_out", "prior_json"].iter().any(|column| {
            matches!(cell(&change.columns, row, column), Value::Text(text) if rules.mentions_excluded(text))
        })
    })
}

fn write_back(conn: &Connection, change: &RowChange) -> AppResult<()> {
    let table = TABLES[change.table].0;
    let keys = key_cells(change);
    match (&change.before, &change.after) {
        (None, _) => {
            let sql = format!("DELETE FROM {table} WHERE {}", matching(change));
            conn.execute(&sql, params_from_iter(keys))?;
        }
        (Some(row), None) => {
            let places = vec!["?"; change.columns.len()].join(",");
            let columns = change.columns.join(",");
            conn.execute(
                &format!("INSERT INTO {table}({columns}) VALUES({places})"),
                params_from_iter(&row.0),
            )?;
        }
        // Updated in place: replacing an item would drop its evidence.
        (Some(row), Some(_)) => {
            let assignments = change
                .columns
                .iter()
                .enumerate()
                .map(|(at, column)| format!("{column}=?{}", keys.len() + at + 1))
                .collect::<Vec<_>>()
                .join(",");
            conn.execute(
                &format!(
                    "UPDATE {table} SET {assignments} WHERE {}",
                    matching(change)
                ),
                params_from_iter(keys.iter().chain(&row.0)),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{
        progress::{
            refresh,
            tests::focus,
            time::{blocks, measure, DeliverableTime, TimeReport},
            Period, PeriodKey,
        },
        project_registry::{create_project, reassign_work_session},
    };

    type Hook = Box<dyn Fn(&Database)>;
    thread_local! {
        /// Runs when a change was worked out and the database is not locked yet.
        pub(super) static BEFORE_LOCK: std::cell::RefCell<Option<Hook>> =
            const { std::cell::RefCell::new(None) };
    }

    const MINUTE: i64 = 60;
    const HOUR: i64 = 3_600;
    const DAY: i64 = 86_400;
    /// 2026-12-16 12:00 UTC; every event is well inside the last week.
    const NOW: i64 = 1_797_422_400;

    fn report(db: &Database, range: PeriodKey) -> TimeReport {
        refresh(db, NOW).unwrap();
        measure(db, &Period::local(range, NOW), NOW).unwrap()
    }

    fn made(db: &Database, project: &str) -> Vec<DeliverableTime> {
        report(db, PeriodKey::Week)
            .projects
            .remove(project)
            .unwrap_or_default()
            .deliverables
    }

    fn names(db: &Database, project: &str) -> Vec<(String, i64)> {
        made(db, project)
            .into_iter()
            .map(|time| (time.name, time.seconds / MINUTE))
            .collect()
    }

    fn row(name: &str, minutes: i64) -> (String, i64) {
        (name.into(), minutes)
    }

    fn id_of(db: &Database, project: &str, name: &str) -> String {
        made(db, project)
            .into_iter()
            .find(|time| time.name == name)
            .and_then(|time| time.id)
            .unwrap_or_else(|| panic!("no deliverable {name}"))
    }

    fn acme(db: &Database) -> String {
        create_project(db, "Acme", None).unwrap().id
    }

    fn rename(name: &str) -> DeliverableEdit {
        DeliverableEdit::Rename { name: name.into() }
    }

    fn to_deliverable(event: i64, id: Option<&str>, name: Option<&str>) -> TimeCorrection {
        TimeCorrection {
            event_ids: vec![event],
            deliverable: Some(DeliverableTarget {
                id: id.map(Into::into),
                name: name.map(Into::into),
            }),
            ..Default::default()
        }
    }

    fn to_project(event: i64, id: &str) -> TimeCorrection {
        TimeCorrection {
            event_ids: vec![event],
            project: Some(ProjectTarget {
                id: Some(id.into()),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn a_title_names_its_version() {
        for (title, version) in [
            ("Pricing v3.fig", Some("3")),
            ("Pricing V3 – Figma", Some("3")),
            ("Pricing version 3", Some("3")),
            ("Pricing rev 12.pdf", Some("12")),
            ("Release v3.1.2 notes", Some("3.1.2")),
            ("Pricing v3.pdf 4", Some("3")),
            ("Pricing 3", None),
            ("Pricing version", None),
            ("Overview 2026", None),
            ("Vitamin", None),
            ("", None),
        ] {
            assert_eq!(version_in(title).as_deref(), version, "{title}");
        }
    }

    #[test]
    fn versions_of_one_thing_in_several_apps_are_one_deliverable() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        focus(&db, "Figma", "Pricing page v3 — Acme", NOW - 3 * DAY, HOUR);
        focus(
            &db,
            "Preview",
            "Acme Pricing v4.pdf (page 1 of 2)",
            NOW - 2 * DAY,
            10 * MINUTE,
        );
        // Joins by its words, though a page alone would suggest nothing.
        focus(
            &db,
            "Google Chrome",
            "Acme pricing feedback - Google Chrome",
            NOW - DAY,
            5 * MINUTE,
        );
        focus(&db, "Figma", "Acme icons", NOW - DAY + HOUR, 20 * MINUTE);
        let made = made(&db, &acme);
        assert_eq!(names(&db, &acme), [row("Pricing", 75), row(OTHER_WORK, 20)]);
        assert_eq!(
            made[0].why,
            [
                "Seen as “Pricing page v3” in Figma and “Acme Pricing v4.pdf” in Preview.",
                "Opened at 2 separate times."
            ]
        );
        assert!(!made[0].renamed);
        // Ids come from the words, not the range or the project.
        let id = made[0].id.clone();
        focus(&db, "Figma", "Acme pricing", NOW - 5 * MINUTE, 2 * MINUTE);
        for range in [PeriodKey::Today, PeriodKey::Month] {
            let report = report(&db, range);
            let first = &report.projects[&acme].deliverables[0];
            assert_eq!((&first.id, first.name.as_str()), (&id, "Pricing"));
        }
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        focus(&db, "Figma", "Atlas pricing v1", NOW - 2 * DAY, HOUR);
        focus(&db, "Figma", "Atlas pricing v2", NOW - 2 * DAY + HOUR, HOUR);
        assert_eq!(id_of(&db, &atlas, "Pricing"), id.unwrap());
    }

    #[test]
    fn names_that_name_nothing_are_never_deliverables() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        let mut at = NOW - 5 * DAY;
        for (app, title) in [
            ("Figma", "Untitled — Acme"),
            ("Figma", "Acme"),
            ("Figma", "Acme design v2"),
            ("Google Chrome", "New Tab - Acme"),
            ("Google Chrome", "Acme checkout offers"),
            ("Google Chrome", "Log in – Acme"),
            ("Mail", "Inbox — Acme"),
            ("Slack", "Acme launch - Slack"),
            ("Notion", "Acme Home"),
            ("Notion", "Acme Dashboard"),
            ("Notion", "Acme meeting notes 2026-12-14"),
            ("Code", "index.ts — acme"),
            ("Code", "README.md — acme"),
            ("Code", "main.rs — acme"),
            ("Code", "settings.json — acme"),
            ("Finder", "Acme invoices"),
            ("Terminal", "acme deploy"),
            ("Skim", "Attention acme survey.pdf"),
            ("Preview", "Acme Screenshot 2026-12-14.png"),
            ("Preview", "Acme boarding pass.pdf"),
        ] {
            // Returned to, so repetition is not what is missing.
            for _ in 0..3 {
                focus(&db, app, title, at, 10 * MINUTE);
                at += HOUR;
            }
        }
        assert_eq!(names(&db, &acme), [row(OTHER_WORK, 600)]);
        // Specific, but seen once, or only for a moment.
        focus(&db, "Figma", "Acme billboard", NOW - 2 * DAY, HOUR);
        focus(&db, "Figma", "Acme poster v1", NOW - DAY, MINUTE);
        focus(&db, "Figma", "Acme poster v2", NOW - DAY + HOUR, MINUTE);
        assert_eq!(names(&db, &acme), [row(OTHER_WORK, 662)]);
    }

    #[test]
    fn near_duplicates_merge_and_the_list_stays_short() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        for (index, title) in [
            "Acme newsletter v1",
            "Acme newsletters final",
            "Newsletter_draft-2 – Acme",
            "Acme newsletter footer v1",
            "Acme newsletter footer v2",
        ]
        .into_iter()
        .enumerate()
        {
            focus(
                &db,
                "Figma",
                title,
                NOW - 5 * DAY + index as i64 * HOUR,
                30 * MINUTE,
            );
        }
        assert_eq!(names(&db, &acme), [row("Newsletter", 150)]);
        let words = [
            "alpha", "bravo", "carrot", "delta", "ember", "falcon", "garnet", "harbor", "indigo",
        ];
        for (index, word) in words.iter().enumerate() {
            let start = NOW - 3 * DAY + 2 * index as i64 * HOUR;
            let length = (10 + index as i64) * MINUTE;
            focus(&db, "Figma", &format!("Acme {word} v1"), start, length);
            focus(
                &db,
                "Figma",
                &format!("Acme {word} v2"),
                start + HOUR,
                length,
            );
        }
        let made = names(&db, &acme);
        assert_eq!(made.len(), MAX_SUGGESTED + 1);
        assert_eq!(made[0], row("Newsletter", 150));
        // The two with the least time.
        assert_eq!(made[8], row(OTHER_WORK, 42));
    }

    #[test]
    fn moved_time_names_no_deliverable_after_its_old_project() {
        let db = Database::in_memory().unwrap();
        acme(&db);
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        for (version, title) in ["Acme pricing v1", "Acme pricing v2"].iter().enumerate() {
            let event = focus(&db, "Figma", title, NOW - DAY + version as i64 * HOUR, HOUR);
            correct_time(&db, &to_project(event, &atlas), NOW).unwrap();
        }
        assert_eq!(names(&db, &atlas), [row(OTHER_WORK, 120)]);
    }

    #[test]
    fn code_needs_more_time_and_reads_as_words() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        focus(
            &db,
            "Code",
            "LoginForm.tsx — acme",
            NOW - 2 * DAY,
            6 * MINUTE,
        );
        focus(
            &db,
            "Code",
            "● LoginForm.tsx — acme",
            NOW - 2 * DAY + HOUR,
            6 * MINUTE,
        );
        assert_eq!(names(&db, &acme), [row(OTHER_WORK, 12)]);
        focus(
            &db,
            "Code",
            "LoginForm.test.tsx — acme",
            NOW - DAY,
            10 * MINUTE,
        );
        assert_eq!(names(&db, &acme), [row("Login form", 22)]);
    }

    #[test]
    fn task_names_and_resources_name_deliverables() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        focus(&db, "Figma", "Acme case study v4", NOW - DAY, HOUR);
        focus(&db, "Figma", "Acme brand guide", NOW - DAY + 2 * HOUR, HOUR);
        assert_eq!(names(&db, &acme), [row(OTHER_WORK, 120)]);
        db.conn()
            .execute(
                "INSERT INTO project_tasks(id,project_id,source,task_key,title,state,state_since,imported_at)
                 VALUES('t1',?1,'Client plan','1','Finish case study draft','open',1,1),
                       ('t2',?1,'Client plan','2','Write press kit','open',1,1)",
                [&acme],
            )
            .unwrap();
        db.conn()
            .execute(
                "INSERT INTO project_resources(id,project_id,kind,label,mode,created_at,updated_at)
                 VALUES('r1',?1,'file','Brand guide.fig','reference',1,1)",
                [&acme],
            )
            .unwrap();
        let made = made(&db, &acme);
        assert_eq!(
            names(&db, &acme),
            [row("Case study", 60), row("Brand guide", 60)]
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
        );
        assert!(made[1].why.contains(
            &"Matches “Finish case study draft” in the task list Client plan.".to_string()
        ));
        assert!(made[0]
            .why
            .contains(&"Matches “Brand guide.fig” in this project's resources.".to_string()));
    }

    #[test]
    fn names_in_scripts_without_spaces_stay_together() {
        let own = HashSet::new();
        let key = key_of("料金ページ v3", false, &own).unwrap();
        assert_eq!(key.name, "料金ページ");
        assert_eq!(
            key_of("Home page v2", false, &own),
            key_of("Home page", false, &own)
        );
        assert_eq!(
            key_of("Home page", false, &own).unwrap().text,
            key_of("Homepage final", false, &own).unwrap().text
        );
        assert_eq!(
            key_of("Design system", false, &own).unwrap().name,
            "Design system"
        );
    }

    #[test]
    fn edits_survive_a_restart_and_can_be_undone() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("memoprism.sqlite3");
        let acme;
        {
            let db = Database::open(&path).unwrap();
            acme = self::acme(&db);
            for (word, day) in [("pricing", 4), ("homepage", 3), ("logo", 2)] {
                for version in 1..=2 {
                    let title = format!("Acme {word} v{version}");
                    focus(
                        &db,
                        "Figma",
                        &title,
                        NOW - day * DAY + version * HOUR,
                        10 * day * MINUTE,
                    );
                }
            }
            let start = [row("Pricing", 80), row("Homepage", 60), row("Logo", 40)];
            assert_eq!(names(&db, &acme), start);
            let id = |name| id_of(&db, &acme, name);
            let edit = |id: &str, edit| edit_deliverable(&db, &acme, id, &edit, NOW);

            let (pricing, homepage, logo) = (id("Pricing"), id("Homepage"), id("Logo"));
            for (change, expected) in [
                (
                    rename("  Plans   and prices "),
                    vec![
                        row("Plans and prices", 80),
                        row("Homepage", 60),
                        row("Logo", 40),
                    ],
                ),
                (
                    DeliverableEdit::Dismiss,
                    vec![row("Homepage", 60), row("Logo", 40), row(OTHER_WORK, 80)],
                ),
                (
                    DeliverableEdit::Merge {
                        target_id: homepage.clone(),
                    },
                    vec![row("Homepage", 140), row("Logo", 40)],
                ),
            ] {
                let undo = edit(&pricing, change).unwrap();
                assert_eq!(names(&db, &acme), expected);
                undo_time(&db, &undo).unwrap();
                assert_eq!(names(&db, &acme), start);
            }
            // Merges are followed through; the user's name is kept.
            edit(
                &logo,
                DeliverableEdit::Merge {
                    target_id: homepage.clone(),
                },
            )
            .unwrap();
            edit(
                &homepage,
                DeliverableEdit::Merge {
                    target_id: pricing.clone(),
                },
            )
            .unwrap();
            edit(&pricing, rename("Website")).unwrap();
            assert!(
                edit(&logo, rename("Mark")).is_err(),
                "it is part of another now"
            );
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(names(&db, &acme), [row("Website", 180)]);
        assert!(made(&db, &acme)[0].renamed);
        // Later work under any of the names joins it, also under the new one.
        focus(&db, "Figma", "Acme logo v3", NOW - DAY, 10 * MINUTE);
        focus(
            &db,
            "Figma",
            "Acme website v1",
            NOW - DAY + HOUR,
            10 * MINUTE,
        );
        assert_eq!(
            names(&db, &acme),
            [row("Website", 190), row(OTHER_WORK, 10)]
        );
        let website = id_of(&db, &acme, "Website");
        edit_deliverable(&db, &acme, &website, &DeliverableEdit::Dismiss, NOW).unwrap();
        focus(
            &db,
            "Figma",
            "Acme pricing v9",
            NOW - DAY + 3 * HOUR,
            10 * MINUTE,
        );
        assert_eq!(names(&db, &acme), [row(OTHER_WORK, 210)]);
        let words: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM project_deliverables WHERE name IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            words, 0,
            "only the user's own names are stored, and none is left"
        );
    }

    #[test]
    fn a_name_must_be_new_safe_and_the_projects_own() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        for (word, day) in [("pricing", 4), ("homepage", 3)] {
            focus(
                &db,
                "Figma",
                &format!("Acme {word} v1"),
                NOW - day * DAY,
                HOUR,
            );
            focus(
                &db,
                "Figma",
                &format!("Acme {word} v2"),
                NOW - day * DAY + 2 * HOUR,
                HOUR,
            );
        }
        let loose = focus(&db, "Finder", "Downloads", NOW - DAY, HOUR);
        db.update_settings(|settings| {
            settings.excluded_domains.push("moneyhouse.com".into());
            Ok(())
        })
        .unwrap();
        let pricing = id_of(&db, &acme, "Pricing");
        for (name, message) in [
            ("  ", "Enter a name."),
            ("Homepage", "already has “Homepage”"),
            ("home page v2", "already has “Homepage”"),
            ("Moneyhouse deal", "a site you excluded"),
            ("token=abc123", "a password"),
            ("/Users/me/plan", "a file path"),
            ("other project work", "already shown under that name"),
            (&"x".repeat(81), "80 characters or fewer"),
        ] {
            let error = edit_deliverable(&db, &acme, &pricing, &rename(name), NOW).unwrap_err();
            assert!(error.to_string().contains(message), "{name}: {error}");
        }
        let refused = |correction: &TimeCorrection, message: &str| {
            let error = correct_time(&db, correction, NOW).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        };
        refused(&TimeCorrection::default(), "Choose the recorded time");
        refused(
            &TimeCorrection {
                event_ids: vec![loose],
                ..Default::default()
            },
            "Choose what to change",
        );
        refused(&to_project(loose + 100, &acme), "no longer recorded");
        refused(&to_project(loose, "prj_none"), "no longer exists");
        refused(
            &to_deliverable(loose, Some(&pricing), None),
            "Choose a project",
        );
        let mut wrong = to_project(loose, &atlas);
        wrong.deliverable = to_deliverable(loose, Some(&pricing), None).deliverable;
        refused(&wrong, "not part of this project");
        crate::project_registry::set_project_status(&db, &atlas, "archived").unwrap();
        refused(&to_project(loose, &atlas), "active project");
        db.update_settings(|settings| {
            settings.excluded_apps.push("Finder".into());
            Ok(())
        })
        .unwrap();
        refused(&to_project(loose, &acme), "no longer recorded");
        assert_eq!(
            names(&db, &acme),
            [row("Pricing", 120), row("Homepage", 120)]
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn time_is_put_under_an_existing_a_new_or_no_deliverable() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        focus(&db, "Figma", "Acme pricing v1", NOW - 3 * DAY, HOUR);
        let second = focus(&db, "Figma", "Acme pricing v2", NOW - 2 * DAY, HOUR);
        let icons = focus(&db, "Figma", "Acme icons", NOW - DAY, 30 * MINUTE);
        let pricing = id_of(&db, &acme, "Pricing");
        let correct = |correction: &TimeCorrection| correct_time(&db, correction, NOW).unwrap();

        let undo = correct(&to_deliverable(icons, Some(&pricing), None));
        assert_eq!(names(&db, &acme), [row("Pricing", 150)]);
        undo_time(&db, &undo).unwrap();
        assert_eq!(
            names(&db, &acme),
            [row("Pricing", 120), row(OTHER_WORK, 30)]
        );
        // Naming one that exists uses it.
        let undo = correct(&to_deliverable(icons, None, Some("pricing page")));
        assert_eq!(names(&db, &acme), [row("Pricing", 150)]);
        undo_time(&db, &undo).unwrap();

        correct(&to_deliverable(icons, None, Some("Icon set")));
        correct(&to_deliverable(second, None, None));
        // Taking one version out leaves one piece of evidence; what the user
        // did not touch keeps its name while its titles still repeat.
        assert_eq!(
            names(&db, &acme),
            [row("Pricing", 60), row("Icon set", 30), row(OTHER_WORK, 60)]
        );
        let block = blocks(&report(&db, PeriodKey::Week), Some(&acme)).remove(0);
        assert_eq!(block.deliverable_name.as_deref(), Some("Icon set"));
        assert!(block.corrected);
        let icon_set = id_of(&db, &acme, "Icon set");
        edit_deliverable(&db, &acme, &icon_set, &DeliverableEdit::Dismiss, NOW).unwrap();
        assert_eq!(names(&db, &acme), [row("Pricing", 60), row(OTHER_WORK, 90)]);
    }

    /// Every row of the tables from `first` on, as text.
    fn stored(db: &Database, first: usize) -> String {
        let conn = db.conn();
        let mut text = String::new();
        for (name, keys) in &TABLES[first..] {
            let columns = columns_of(&conn, name).unwrap();
            let mut statement = conn
                .prepare(&format!("SELECT * FROM {name} ORDER BY {}", keys.join(",")))
                .unwrap();
            let mut rows = statement.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                let cells = (0..columns.len())
                    .map(|column| row.get_unwrap::<_, Value>(column))
                    .collect::<Vec<_>>();
                text.push_str(&format!("{name} {columns:?} {cells:?}\n"));
            }
        }
        text
    }

    /// Project memory, evidence included, as text.
    fn memory(db: &Database) -> String {
        stored(db, MEMORY_ITEMS)
    }

    fn temporary(db: &Database) -> i64 {
        db.conn()
            .query_row("SELECT COUNT(*) FROM temp.sqlite_master", [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    /// Calls `hook` each time a change is about to be stored, while `work` runs.
    pub(in crate::progress) fn before_lock<T>(
        hook: impl Fn(&Database) + 'static,
        work: impl FnOnce() -> T,
    ) -> T {
        BEFORE_LOCK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
        let value = work();
        BEFORE_LOCK.with(|slot| slot.borrow_mut().take());
        value
    }

    /// An answer that confirmed the outcome `remember` stores.
    fn answered(db: &Database) {
        db.conn()
            .execute(
                "INSERT INTO progress_reviews(id,project_id,subject_key,evidence_key,decision,
                   text,item_id,prior_json,decided_at)
                 SELECT 'answer',id,'subject','evidence','still_working',NULL,'guess',
                   '{\"place\":1}',5 FROM projects WHERE name='Acme'",
                [],
            )
            .unwrap();
    }

    #[test]
    fn undo_keeps_only_the_rows_a_change_touched() {
        let db = Database::in_memory().unwrap();
        self::acme(&db);
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let first = focus(&db, "Figma", "Acme pricing", NOW - DAY, 10 * MINUTE);
        for index in 1..=300 {
            focus(&db, "Notes", "Plans", NOW - DAY - index * 60, 30);
        }
        remember(&db, first);
        answered(&db);
        db.conn()
            .execute_batch(&format!(
                "INSERT INTO activity_corrections(event_id,work_type,created_at)
                   SELECT id,'design',1 FROM activity_events WHERE id<>{first};
                 INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                     status,certainty,created_at,last_supported_at,updated_at)
                   SELECT 'other-'||id,'acme','completed','Outcome '||id,'outcome '||id,
                     'inferred','recorded','high',1,1,1 FROM activity_events WHERE id<>{first};
                 INSERT INTO project_memory_evidence(item_id,ref_kind,ref_id,model_derived)
                   SELECT 'other-'||id,'event',CAST(id AS TEXT),0 FROM activity_events
                   WHERE id<>{first};"
            ))
            .unwrap();
        let start = stored(&db, 0);

        let undo = correct_time(&db, &to_project(first, &atlas), NOW).unwrap();
        // The correction, the guess and its evidence, what the guess had
        // resolved, and the answer about it.
        assert_eq!(
            undo.changes
                .iter()
                .map(|change| TABLES[change.table].0)
                .collect::<Vec<_>>(),
            [
                "activity_corrections",
                "project_memory_items",
                "project_memory_items",
                "project_memory_evidence",
                "progress_reviews"
            ]
        );
        assert_ne!(stored(&db, 0), start);
        undo_time(&db, &undo).unwrap();
        assert_eq!(stored(&db, 0), start);

        let kind = TimeCorrection {
            event_ids: vec![first],
            work_type: Some(WorkType::Research),
            ..Default::default()
        };
        let undo = correct_time(&db, &kind, NOW).unwrap();
        assert_eq!(undo.changes.len(), 1);
        undo_time(&db, &undo).unwrap();
        assert_eq!(stored(&db, 0), start);
        assert_eq!(temporary(&db), 0);
    }

    #[test]
    fn a_failed_correction_changes_nothing_and_the_next_one_works() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let first = focus(&db, "Figma", "Acme pricing", NOW - DAY, 10 * MINUTE);
        remember(&db, first);
        let start = stored(&db, 0);
        // The last step of a move fails: withdrawing what memory guessed.
        db.conn()
            .execute_batch(
                "CREATE TRIGGER fails BEFORE DELETE ON project_memory_items
                 BEGIN SELECT RAISE(ABORT,'no'); END;",
            )
            .unwrap();
        assert!(correct_time(&db, &to_project(first, &atlas), NOW).is_err());
        assert_eq!(stored(&db, 0), start);
        assert_eq!(temporary(&db), 0);
        db.conn().execute_batch("DROP TRIGGER fails;").unwrap();
        correct_time(&db, &to_project(first, &atlas), NOW).unwrap();
        let time = report(&db, PeriodKey::Week).projects;
        assert_eq!(time[&atlas].seconds, 10 * MINUTE);
        assert!(!time.contains_key(&acme));
    }

    #[test]
    fn a_name_is_worked_out_again_when_something_is_recorded_meanwhile() {
        use std::{cell::Cell, rc::Rc};
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        let first = focus(&db, "Figma", "Acme sketch", NOW - DAY, 10 * MINUTE);
        refresh(&db, NOW).unwrap();
        for (interruptions, expected, name) in
            [(1, 2, "Field map"), (usize::MAX, ATTEMPTS + 1, "Icon set")]
        {
            let (runs, seen) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
            let count = runs.clone();
            before_lock(
                move |db| {
                    count.set(count.get() + 1);
                    if count.get() <= interruptions {
                        let at = NOW - HOUR - 100 * (expected * 10 + count.get()) as i64;
                        focus(db, "Notes", "Plans", at, 30);
                    }
                    seen.set(count.get());
                },
                || correct_time(&db, &to_deliverable(first, None, Some(name)), NOW).unwrap(),
            );
            assert_eq!(runs.get(), expected);
            assert_eq!(names(&db, &acme)[0], row(name, 10));
        }
    }

    #[test]
    fn a_deliverable_that_goes_meanwhile_is_not_used() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        let first = focus(&db, "Figma", "Acme sketch", NOW - DAY, 10 * MINUTE);
        refresh(&db, NOW).unwrap();
        correct_time(&db, &to_deliverable(first, None, Some("Field map")), NOW).unwrap();
        let id = id_of(&db, &acme, "Field map");
        let gone = id.clone();
        let result = before_lock(
            move |db| {
                db.conn()
                    .execute("DELETE FROM project_deliverables WHERE id=?1", [&gone])
                    .unwrap();
                db.conn()
                    .execute("DELETE FROM activity_corrections", [])
                    .unwrap();
            },
            || correct_time(&db, &to_deliverable(first, Some(&id), None), NOW),
        );
        assert!(result.is_err());
    }

    fn remember(db: &Database, event: i64) {
        db.conn()
            .execute_batch(&format!(
                "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                   status,certainty,resolved_by,created_at,last_supported_at,updated_at)
                 VALUES('guess','acme','completed','Pricing done','done','inferred','recorded','high',NULL,1,1,1),
                       ('open','acme','blocker','Pricing unclear','unclear','user_confirmed','resolved','high','guess',1,1,1);
                 INSERT INTO project_memory_evidence(item_id,ref_kind,ref_id) VALUES('guess','event','{event}');"
            ))
            .unwrap();
    }

    #[test]
    fn undo_restores_what_moving_time_withdrew() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let first = focus(&db, "Figma", "Acme pricing", NOW - DAY, 10 * MINUTE);
        focus(
            &db,
            "Figma",
            "Acme homepage",
            NOW - DAY + 10 * MINUTE,
            10 * MINUTE,
        );
        refresh(&db, NOW).unwrap();
        // The whole session was moved before, and only one event moves now.
        let session: String = db
            .conn()
            .query_row(
                "SELECT id FROM work_sessions WHERE project_key='acme'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        reassign_work_session(&db, &session, Some(&atlas)).unwrap();
        remember(&db, first);
        let start = (report(&db, PeriodKey::Week), memory(&db));
        assert_eq!(start.0.projects[&atlas].seconds, 20 * MINUTE);

        let undo = correct_time(&db, &to_project(first, &atlas), NOW).unwrap();
        assert!(!memory(&db).contains("Pricing done"));
        assert!(
            memory(&db).contains("\"open\""),
            "what it resolved is open again"
        );
        undo_time(&db, &undo).unwrap();
        assert_eq!((report(&db, PeriodKey::Week), memory(&db)), start);

        // Changed again since: the later answer stays.
        let undo = correct_time(&db, &to_project(first, &acme), NOW).unwrap();
        correct_time(&db, &to_project(first, &atlas), NOW + 1).unwrap();
        assert!(undo_time(&db, &undo).is_err());
        assert_eq!(
            report(&db, PeriodKey::Week).projects[&atlas].seconds,
            20 * MINUTE
        );
    }

    #[test]
    fn undo_brings_nothing_back_that_was_deleted_or_excluded_meanwhile() {
        let db = Database::in_memory().unwrap();
        self::acme(&db);
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let first = focus(&db, "Figma", "Acme pricing", NOW - DAY, 10 * MINUTE);
        remember(&db, first);
        let undo = correct_time(&db, &to_project(first, &atlas), NOW).unwrap();
        db.conn()
            .execute("DELETE FROM activity_events WHERE id=?1", [first])
            .unwrap();
        crate::intelligence::reconcile(&db.conn()).unwrap();
        undo_time(&db, &undo).unwrap();
        assert!(!memory(&db).contains("Pricing done"));
        assert!(crate::progress::project_corrections_in(&db.conn())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_name_that_names_an_excluded_site_is_deleted_and_undo_leaves_it_gone() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        focus(&db, "Figma", "Acme pricing v1", NOW - DAY, 10 * MINUTE);
        focus(
            &db,
            "Figma",
            "Acme pricing v2",
            NOW - DAY + 20 * MINUTE,
            10 * MINUTE,
        );
        let id = report(&db, PeriodKey::Week).projects[&acme].deliverables[0]
            .id
            .clone()
            .unwrap();
        let rename = |name: &str| {
            let edit = DeliverableEdit::Rename { name: name.into() };
            edit_deliverable(&db, &acme, &id, &edit, NOW).unwrap()
        };
        let names = || {
            let conn = db.conn();
            let mut statement = conn
                .prepare("SELECT name FROM project_deliverables")
                .unwrap();
            let rows = statement
                .query_map([], |row| row.get::<_, Option<String>>(0))
                .unwrap();
            rows.collect::<Result<Vec<_>, _>>().unwrap()
        };
        let settings = crate::models::Settings {
            excluded_domains: vec!["rival.example".into()],
            ..db.settings().unwrap()
        };
        rename("Page for rival.example");
        let undo = rename("Pricing page");
        db.save_settings(&settings).unwrap();
        undo_time(&db, &undo).unwrap();
        assert_eq!(names(), [Some("Pricing page".to_string())]);

        db.save_settings(&Default::default()).unwrap();
        rename("Page for rival.example");
        db.purge_excluded_data(&Exclusions::from_settings(&settings))
            .unwrap();
        assert_eq!(names(), [None]);
        let time = report(&db, PeriodKey::Week);
        assert_eq!(time.projects[&acme].seconds, 20 * MINUTE);
    }

    /// A related but unmatched page next to the moved time stays where it was.
    #[test]
    fn moving_time_leaves_the_time_beside_it_alone() {
        let db = Database::in_memory().unwrap();
        let acme = acme(&db);
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        focus(&db, "Figma", "Acme pricing", NOW - DAY, 30 * MINUTE);
        focus(
            &db,
            "Safari",
            "Pricing table examples",
            NOW - DAY + 30 * MINUTE,
            10 * MINUTE,
        );
        let moved = focus(
            &db,
            "Figma",
            "Acme pricing v2",
            NOW - DAY + 40 * MINUTE,
            10 * MINUTE,
        );
        let before = report(&db, PeriodKey::Week);
        assert_eq!(before.projects[&acme].seconds, 50 * MINUTE);
        correct_time(&db, &to_project(moved, &atlas), NOW).unwrap();
        let after = report(&db, PeriodKey::Week);
        assert_eq!(after.projects[&atlas].seconds, 10 * MINUTE);
        assert_eq!(after.projects[&acme].seconds, 40 * MINUTE);
    }
}
