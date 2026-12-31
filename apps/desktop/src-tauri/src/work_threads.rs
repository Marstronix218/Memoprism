//! Work threads for the Now and Threads pages.
//!
//! Threads are anchored on the user's projects (the model-generated profile after
//! Memory corrections) and fall back to local semantic or heuristic topics when no
//! project is known. Matching is deterministic and local: no model call happens at
//! dashboard time.

use std::collections::{HashMap, HashSet};

use crate::{
    models::{ActivityEvent, ActivitySource, CorrectionKind, UserCorrection},
    projects::Project,
};

/// Threads are judged on this window, whatever range the dashboard shows.
pub const THREAD_LOOKBACK_SECONDS: i64 = 7 * 86_400;
/// A thread needs at least this many events…
pub const MIN_THREAD_EVENTS: usize = 3;
/// …or this much observed foreground time (browser-history and editor durations excluded)…
pub const MIN_THREAD_FOREGROUND_SECONDS: i64 = 5 * 60;
/// …or this many editor file saves.
pub const MIN_THREAD_EDITOR_SAVES: usize = 1;
/// Activity this recent is "active" even before today's local midnight passes.
pub const ACTIVE_WINDOW_SECONDS: i64 = 2 * 3_600;
/// A CJK name shorter than this must match a whole script run, not a substring,
/// so "インド" does not match "インドネシア".
const CJK_SUBSTRING_MIN_CHARS: usize = 4;

/// Generic words that never identify a project on their own.
const GENERIC_PROJECT_WORDS: &[&str] = &[
    "and", "app", "apps", "for", "from", "into", "new", "page", "project", "projects", "site",
    "the", "website", "with", "work",
];

/// Everyday words that many organizations, courses and products are named with
/// ("Global Solutions", "Digital Group"). In a longer project name they count
/// only beside a word that is the project's own, or in the full name.
const COMMON_NAME_WORDS: &[&str] = &[
    "academy",
    "agency",
    "business",
    "center",
    "centre",
    "cloud",
    "community",
    "company",
    "consulting",
    "corp",
    "corporation",
    "creative",
    "data",
    "design",
    "development",
    "digital",
    "education",
    "enterprise",
    "foundation",
    "general",
    "global",
    "group",
    "health",
    "inc",
    "industries",
    "institute",
    "international",
    "learning",
    "limited",
    "llc",
    "ltd",
    "management",
    "market",
    "marketing",
    "media",
    "national",
    "network",
    "online",
    "partners",
    "platform",
    "program",
    "research",
    "school",
    "service",
    "services",
    "smart",
    "software",
    "solution",
    "solutions",
    "studio",
    "studios",
    "support",
    "system",
    "systems",
    "team",
    "tech",
    "technologies",
    "technology",
    "university",
    "ventures",
    "world",
    "worldwide",
];

/// Separators between a page's own title and the site or account name after it.
const TITLE_SEPARATORS: &[&str] = &[" - ", " – ", " — ", " | ", " · "];
/// Site chrome is a trailing chain of at most this many title segments…
const MAX_CHROME_SEGMENTS: usize = 3;
/// …that ends at least this many distinct titles on the same host.
const MIN_CHROME_TITLES: usize = 3;
/// Mail list views (Gmail inbox, labels, search) carry no work signal.
const MAIL_VIEWS: &[&str] = &[
    "inbox",
    "starred",
    "snoozed",
    "important",
    "sent",
    "sent mail",
    "drafts",
    "scheduled",
    "spam",
    "trash",
    "bin",
    "all mail",
    "search results",
];
/// Words that start a calendar date-range title such as "December 2026" or "Week of …".
const CALENDAR_DATE_WORDS: &[&str] = &[
    "week",
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
    "jan",
    "feb",
    "mar",
    "apr",
    "jun",
    "jul",
    "aug",
    "sep",
    "sept",
    "oct",
    "nov",
    "dec",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

/// Wording that retires a project when it applies to the project itself.
/// Apostrophes split words, so "don't" is "don t".
const RETIRED_PROJECT_MARKERS: &[&str] = &[
    "no longer",
    "not working on",
    "don t work on",
    "dont work on",
    "doesn t work on",
    "doesnt work on",
    "done with",
    "stopped",
    "finished",
    "completed",
    "dropped",
    "abandoned",
    "paused",
    "on hold",
    "wrapped up",
    "anymore",
    "incorrect",
    "wrong",
    "not my project",
    "not a project",
];
/// How many filler words may sit between retirement wording and the project name.
const RETIREMENT_MAX_GAP: usize = 3;
/// Between leading wording and the name: "no longer [working on] Payroll".
const RETIREMENT_LEAD_FILLER: &[&str] = &[
    "working", "on", "with", "the", "using", "use", "doing", "building", "my", "project", "about",
    "at",
];
/// Between the name and trailing wording: "Payroll [is] wrong".
const RETIREMENT_TRAIL_FILLER: &[&str] = &[
    "is",
    "was",
    "are",
    "has",
    "been",
    "project",
    "now",
    "all",
    "totally",
    "completely",
];
/// After a name retired by leading wording, only these may follow in the clause,
/// so "Completed the Memoprism onboarding milestone" does not retire Memoprism.
const RETIREMENT_TAIL_WORDS: &[&str] = &[
    "anymore",
    "now",
    "project",
    "already",
    "entirely",
    "completely",
    "for",
    "good",
    "yet",
    "any",
    "more",
    "at",
    "all",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadStatus {
    Active,
    Cooling,
    /// No qualifying evidence within the lookback; shown for review only.
    Discovered,
}

impl ThreadStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Cooling => "cooling",
            Self::Discovered => "discovered",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadOrigin {
    Project,
    Topic,
}

impl ThreadOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Topic => "topic",
        }
    }
}

/// Local topics of one event.
#[derive(Debug, Clone, Default)]
pub struct EventTopics {
    /// Shown and used for grouping when there are no projects; may be a heuristic label.
    pub display: Option<String>,
    /// Semantic or editor-workspace topic only; the project matcher reads this one.
    pub matchable: Option<String>,
}

/// When the threads are computed and which window decides their status.
#[derive(Debug, Clone, Copy)]
pub struct ThreadClock {
    pub now: i64,
    pub today_start: i64,
    /// Start of the status lookback ([`THREAD_LOOKBACK_SECONDS`] before `now`).
    pub recent_since: i64,
}

/// A continuity recommendation that may be attached to the thread it is about.
#[derive(Debug, Clone)]
pub struct Continuity {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone)]
pub struct WorkThread {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub next_move: String,
    pub status: ThreadStatus,
    pub origin: ThreadOrigin,
    /// Indices into the input events, newest first.
    pub events: Vec<usize>,
    pub foreground_seconds: i64,
    pub editor_saves: usize,
    pub last_active_at: Option<i64>,
    pub first_active_at: Option<i64>,
}

/// Whether a free-text note retires `project`: it names the project as whole
/// words and says it is no longer worked on. Typed corrections are ignored here;
/// [`crate::projects::effective_projects`] applies them.
pub fn project_retired_by(project: &str, corrections: &[UserCorrection]) -> bool {
    let name = words(project);
    !name.is_empty()
        && corrections
            .iter()
            .filter(|correction| correction.kind == CorrectionKind::Note)
            .any(|correction| {
                [correction.subject.as_str(), correction.value.as_str()]
                    .into_iter()
                    .flat_map(clauses)
                    .any(|clause| clause_retires(&clause, &name))
            })
}

/// Words of each clause: split at sentence and clause punctuation and at "but".
fn clauses(text: &str) -> Vec<Vec<String>> {
    let mut clauses = Vec::new();
    for part in text.split(['.', ';', '!', '?', ',', ':', '\n', '。', '、', '；']) {
        let mut clause = Vec::new();
        for word in words(part) {
            if word == "but" {
                clauses.push(std::mem::take(&mut clause));
            } else {
                clause.push(word);
            }
        }
        clauses.push(clause);
    }
    clauses.retain(|clause| !clause.is_empty());
    clauses
}

fn positions(haystack: &[String], needle: &[String]) -> Vec<usize> {
    (0..=haystack.len().saturating_sub(needle.len()))
        .filter(|&at| !needle.is_empty() && haystack[at..].starts_with(needle))
        .collect()
}

fn all_in(words: &[String], allowed: &[&str]) -> bool {
    words.iter().all(|word| allowed.contains(&word.as_str()))
}

/// Whether retirement wording in `clause` applies to `name`: it leads the name
/// ("no longer working on Payroll") with nothing but filler after the name, or
/// trails it ("Payroll is wrong").
fn clause_retires(clause: &[String], name: &[String]) -> bool {
    positions(clause, name).into_iter().any(|start| {
        let end = start + name.len();
        RETIRED_PROJECT_MARKERS.iter().any(|marker| {
            let marker = words(marker);
            positions(clause, &marker).into_iter().any(|at| {
                let marker_end = at + marker.len();
                let leads = marker_end <= start
                    && start - marker_end <= RETIREMENT_MAX_GAP
                    && all_in(&clause[marker_end..start], RETIREMENT_LEAD_FILLER)
                    && all_in(&clause[end..], RETIREMENT_TAIL_WORDS);
                let trails = at >= end
                    && at - end <= RETIREMENT_MAX_GAP
                    && all_in(&clause[end..at], RETIREMENT_TRAIL_FILLER);
                leads || trails
            })
        })
    })
}

/// Whether `text` names `phrase` as whole words (case-insensitive).
pub fn mentions_phrase(text: &str, phrase: &str) -> bool {
    let phrase = normalized_words(phrase);
    !phrase.is_empty() && Text::from_parts([text]).contains_phrase(&phrase)
}

/// Groups `events` into threads. With projects, each event matches at most one
/// project; without, events group by their display topic. Raw app names never
/// become threads.
pub fn build_threads(
    events: &[ActivityEvent],
    topics: &[EventTopics],
    projects: &[Project],
    continuity: &[Continuity],
    clock: ThreadClock,
) -> Vec<WorkThread> {
    let topic = |index: usize| topics.get(index).cloned().unwrap_or_default();
    let mut groups: Vec<(String, ThreadOrigin, Vec<usize>)> = Vec::new();
    if projects.is_empty() {
        for index in 0..events.len() {
            let Some(title) = topic(index)
                .display
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
            else {
                continue;
            };
            let key = normalized_words(&title);
            match groups
                .iter_mut()
                .find(|(existing, _, _)| normalized_words(existing) == key)
            {
                Some((_, _, members)) => members.push(index),
                None => groups.push((title, ThreadOrigin::Topic, vec![index])),
            }
        }
    } else {
        groups = projects
            .iter()
            .map(|project| (project.name.clone(), ThreadOrigin::Project, Vec::new()))
            .collect();
        for (index, project) in attribute_events(events, topics, projects)
            .into_iter()
            .enumerate()
        {
            if let Some(project) = project {
                groups[project].2.push(index);
            }
        }
    }

    let active_since = clock.today_start.min(clock.now - ACTIVE_WINDOW_SECONDS);
    let mut used_ids = HashSet::new();
    let mut threads = groups
        .into_iter()
        .filter_map(|(title, origin, mut members)| {
            members.sort_by_key(|&index| {
                (
                    std::cmp::Reverse(events[index].occurred_at),
                    std::cmp::Reverse(events[index].id),
                )
            });
            let recent = members
                .iter()
                .copied()
                .filter(|&index| events[index].occurred_at >= clock.recent_since)
                .collect::<Vec<_>>();
            let status = if qualifies(events, &recent) {
                if events[recent[0]].occurred_at >= active_since {
                    ThreadStatus::Active
                } else {
                    ThreadStatus::Cooling
                }
            } else if origin == ThreadOrigin::Project || qualifies(events, &members) {
                // Projects, and topics that only had evidence before the lookback,
                // are worth reviewing; weak topics are noise.
                ThreadStatus::Discovered
            } else {
                return None;
            };
            let (summary, next_move) = evidence_text(events, &members, status);
            Some(WorkThread {
                id: unique_id(&title, &mut used_ids),
                summary,
                next_move,
                status,
                origin,
                foreground_seconds: foreground_seconds(events, &members),
                editor_saves: editor_saves(events, &members),
                last_active_at: members.first().map(|&index| events[index].occurred_at),
                first_active_at: members.last().map(|&index| events[index].occurred_at),
                events: members,
                title,
            })
        })
        .collect::<Vec<_>>();

    // Active and cooling threads come first, newest evidence first; threads for
    // review follow in their original order (profile rank, or topic first-seen).
    threads.sort_by_key(|thread| {
        let review = thread.status == ThreadStatus::Discovered;
        let recency = if review {
            0
        } else {
            thread.last_active_at.unwrap_or(i64::MIN)
        };
        (review, std::cmp::Reverse(recency))
    });

    let mut used = vec![false; continuity.len()];
    for thread in threads
        .iter_mut()
        .filter(|thread| thread.status != ThreadStatus::Discovered)
    {
        let matcher = ProjectMatcher::new(&thread.title);
        if let Some(index) = (0..continuity.len()).find(|&index| {
            !used[index]
                && matcher.score(&Text::from_parts([
                    continuity[index].title.as_str(),
                    continuity[index].body.as_str(),
                ])) > 0
        }) {
            used[index] = true;
            thread.summary = continuity[index].body.clone();
            thread.next_move = continuity[index].title.clone();
        }
    }
    threads
}

/// Score of evidence a project's include association names: above any name match.
const ASSOCIATION_SCORE: usize = usize::MAX / 2;

/// The project (index into `projects`) each event matches, if any. An event
/// matches at most one project: the best-scoring one, ties going to the earlier
/// (higher-ranked) project. Threads and work sessions share this matching.
pub(crate) fn attribute_events(
    events: &[ActivityEvent],
    topics: &[EventTopics],
    projects: &[Project],
) -> Vec<Option<usize>> {
    attribute_some_events(events, topics, projects, |_| true)
}

/// [`attribute_events`], leaving out the events `wanted` says no to. What is
/// learned from all events, like a site's own name in its titles, still is.
pub(crate) fn attribute_some_events(
    events: &[ActivityEvent],
    topics: &[EventTopics],
    projects: &[Project],
    wanted: impl Fn(&ActivityEvent) -> bool,
) -> Vec<Option<usize>> {
    // A project matches by its current name or any earlier one, since old
    // window titles still say the old name.
    let matchers = projects
        .iter()
        .map(|project| {
            std::iter::once(&project.name)
                .chain(&project.aliases)
                .map(|name| ProjectMatcher::new(name))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let chrome = SiteChrome::learn(events);
    let games = crate::games::Games::learn(events);
    let ambiguous = crate::projects::ambiguous_bases(
        projects.iter().flat_map(|project| &project.associations),
        events,
    );
    events
        .iter()
        .enumerate()
        .map(|(index, event)| {
            if !wanted(event) {
                return None;
            }
            let topic = topics
                .get(index)
                .and_then(|topic| topic.matchable.as_deref());
            let text = Text::for_event(event, topic, &chrome);
            // A game can share a project's name by chance ("One Piece").
            let game = games.has(event);
            let mut best: Option<(usize, usize)> = None;
            for (project, names) in matchers.iter().enumerate() {
                // The user's associations: an exclude rule rules the project
                // out; an include rule beats any name match.
                let rules = &projects[project].associations;
                if rules
                    .iter()
                    .any(|rule| !rule.include && rule.matches(event, &ambiguous))
                {
                    continue;
                }
                let score = if rules
                    .iter()
                    .any(|rule| rule.include && rule.matches(event, &ambiguous))
                {
                    ASSOCIATION_SCORE
                } else if game {
                    0
                } else {
                    names
                        .iter()
                        .map(|matcher| matcher.score(&text))
                        .max()
                        .unwrap_or_default()
                };
                // Strictly greater: ties keep the earlier (higher-ranked) project.
                if score > 0 && best.is_none_or(|(_, top)| score > top) {
                    best = Some((project, score));
                }
            }
            best.map(|(project, _)| project)
        })
        .collect()
}

/// Each event's page or window title without email-account segments and, on
/// browser pages, without the host's learned site chrome. `None` for mail and
/// calendar navigation views and for empty titles.
pub(crate) fn clean_titles(events: &[ActivityEvent]) -> Vec<Option<String>> {
    let chrome = SiteChrome::learn(events);
    let mut known: HashMap<PageText<'_>, Option<String>> = HashMap::new();
    events
        .iter()
        .map(|event| {
            known
                .entry(page_text(event))
                .or_insert_with(|| clean_title(event, &chrome))
                .clone()
        })
        .collect()
}

fn clean_title(event: &ActivityEvent, chrome: &SiteChrome) -> Option<String> {
    let title = [event.page_title.as_deref(), event.window_title.as_deref()]
        .into_iter()
        .flatten()
        .find(|title| !title.trim().is_empty())?;
    let host = event_host(event);
    let segments = title_segments(title);
    if is_navigation_view(&segments, host.as_deref()) {
        return None;
    }
    let mut kept = &segments[..without_account(&segments)];
    if let Some(host) = host.as_deref() {
        kept = &kept[..chrome.kept(host, kept)];
    }
    Some(kept.join(" - ")).filter(|title| !title.is_empty())
}

/// An event's address, page title and window title. Many events have the
/// same ones, and what they say is then only worked out once.
pub(crate) type PageText<'a> = [Option<&'a str>; 3];

pub(crate) fn page_text(event: &ActivityEvent) -> PageText<'_> {
    [
        event.url.as_deref(),
        event.page_title.as_deref(),
        event.window_title.as_deref(),
    ]
}

/// Whether the event is a mail or calendar navigation view (inbox, label,
/// date range) that names no work.
pub(crate) fn is_navigation_event(event: &ActivityEvent) -> bool {
    let host = event_host(event);
    [event.window_title.as_deref(), event.page_title.as_deref()]
        .into_iter()
        .flatten()
        .any(|title| is_navigation_view(&title_segments(title), host.as_deref()))
}

/// Distinctive words of `value` (lowercase, at least three letters, generic
/// project words left out), as the project matcher sees them.
pub(crate) fn distinctive_words(value: &str) -> Vec<String> {
    significant_words(value)
}

/// Whether a (lowercase) word says too little to tie activity to a project by
/// itself; see [`COMMON_NAME_WORDS`].
pub(crate) fn is_common_name_word(word: &str) -> bool {
    COMMON_NAME_WORDS.contains(&word)
}

fn qualifies(events: &[ActivityEvent], members: &[usize]) -> bool {
    !members.is_empty()
        && (members.len() >= MIN_THREAD_EVENTS
            || foreground_seconds(events, members) >= MIN_THREAD_FOREGROUND_SECONDS
            || editor_saves(events, members) >= MIN_THREAD_EDITOR_SAVES)
}

/// Foreground durations are observed; browser-history and editor-save durations are not.
/// Overlapping focus and live-tab rows are counted once (their union).
fn foreground_seconds(events: &[ActivityEvent], members: &[usize]) -> i64 {
    let mut intervals = members
        .iter()
        .map(|&index| &events[index])
        .filter(|event| {
            matches!(
                event.source,
                ActivitySource::AppFocus | ActivitySource::ChromeExtension
            )
        })
        .map(|event| {
            (
                event.occurred_at,
                event
                    .occurred_at
                    .saturating_add(event.duration_seconds.max(0)),
            )
        })
        .collect::<Vec<_>>();
    crate::db::merged_interval_seconds(&mut intervals)
}

fn editor_saves(events: &[ActivityEvent], members: &[usize]) -> usize {
    members
        .iter()
        .filter(|&&index| events[index].source == ActivitySource::EditorHistory)
        .count()
}

fn evidence_text(
    events: &[ActivityEvent],
    members: &[usize],
    status: ThreadStatus,
) -> (String, String) {
    let Some(&latest) = members.first() else {
        return (
            "Memoprism inferred this project from your profile, but no matching activity was observed recently.".into(),
            "Review this project in Memory and confirm whether it is still active.".into(),
        );
    };
    let mut apps = Vec::<&str>::new();
    for &index in members {
        let app = events[index].app_name.as_str();
        if !apps.contains(&app) {
            apps.push(app);
        }
    }
    let count = members.len();
    let plural = if count == 1 { "" } else { "s" };
    let summary = if status == ThreadStatus::Discovered {
        format!(
            "{count} signal{plural} matched, but not enough in the last 7 days; review whether this is still active."
        )
    } else {
        format!(
            "{count} recent signal{plural} across {}.",
            apps.iter().take(3).copied().collect::<Vec<_>>().join(", ")
        )
    };
    let event = &events[latest];
    let target = [event.page_title.as_deref(), event.window_title.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
        .unwrap_or(event.app_name.as_str());
    // Terminal titles carry absolute paths; the last segment is enough.
    let target = crate::redaction::shorten_local_paths(target);
    (summary, format!("Return to {target}."))
}

/// Stable across days and the same id predictions use for the name; a repeated id
/// gets a numeric suffix in group order.
fn unique_id(title: &str, used: &mut HashSet<String>) -> String {
    let base = crate::prediction::stable_thread_id(title);
    let mut id = base.clone();
    let mut suffix = 2;
    while !used.insert(id.clone()) {
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
    id
}

/// Hiragana, katakana, han and hangul runs are words of their own, so "Memoprismの開発"
/// splits into "memoprism", "の", "開発".
fn script(character: char) -> u8 {
    match character as u32 {
        0x3040..=0x309F => 1,
        0x30A0..=0x30FF | 0x31F0..=0x31FF => 2,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF => 3,
        0xAC00..=0xD7AF => 4,
        _ => 0,
    }
}

fn words(value: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut current_script = 0;
    for character in value.chars() {
        if !character.is_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            continue;
        }
        let class = script(character);
        if !current.is_empty() && class != current_script {
            words.push(std::mem::take(&mut current));
        }
        current_script = class;
        current.extend(character.to_lowercase());
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

pub(crate) fn normalized_words(value: &str) -> String {
    words(value).join(" ")
}

fn is_cjk(word: &str) -> bool {
    word.chars().any(|character| script(character) != 0)
}

fn significant_words(value: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for word in words(value) {
        let long_enough = if is_cjk(&word) {
            // Hiragana-only runs are particles and inflections.
            word.chars().count() >= 2 && !word.chars().all(|character| script(character) == 1)
        } else {
            word.chars().count() >= 3
        };
        if long_enough
            && !GENERIC_PROJECT_WORDS.contains(&word.as_str())
            && !word.chars().all(char::is_numeric)
            && !tokens.contains(&word)
        {
            tokens.push(word);
        }
    }
    tokens
}

/// A title split at [`TITLE_SEPARATORS`]; empty segments are dropped.
pub(crate) fn title_segments(title: &str) -> Vec<&str> {
    // One left-to-right scan: every separator starts with a space, and none
    // is a prefix of another, so the first one found is the earliest.
    let mut segments = Vec::new();
    let (mut start, mut at) = (0, 0);
    while let Some(offset) = title[at..].find(' ') {
        at += offset;
        match TITLE_SEPARATORS
            .iter()
            .find(|separator| title[at..].starts_with(*separator))
        {
            Some(separator) => {
                segments.push(title[start..at].trim());
                at += separator.len();
                start = at;
            }
            None => at += 1,
        }
    }
    segments.push(title[start..].trim());
    segments.retain(|segment| !segment.is_empty());
    segments
}

fn has_email(segment: &str) -> bool {
    segment.split_whitespace().any(|word| {
        let word = word.trim_matches(|character: char| !character.is_alphanumeric());
        word.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain
                    .split_once('.')
                    .is_some_and(|(name, tld)| !name.is_empty() && !tld.is_empty())
        })
    })
}

/// Segments before the first one naming an email account. What follows the
/// account in a mail title ("… - you@org.edu - Org Mail") is the mail app's chrome.
fn without_account(segments: &[&str]) -> usize {
    segments
        .iter()
        .position(|segment| has_email(segment))
        .unwrap_or(segments.len())
}

/// Mail list views (inbox, labels, search) and calendar date views name no work.
fn is_navigation_view(segments: &[&str], host: Option<&str>) -> bool {
    let mail_account = segments.iter().any(|segment| has_email(segment));
    let mail_site = host.is_some_and(|host| host.split('.').any(|label| label == "mail"));
    let first = segments.first().map(|segment| segment.to_lowercase());
    let first = first.as_deref().unwrap_or_default();
    // "Inbox (6,817)": the unread count is optional.
    let (view, count) = match first
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" ("))
    {
        Some((view, count))
            if !count.is_empty()
                && count.chars().all(|character| {
                    character.is_ascii_digit() || matches!(character, ',' | '.' | ' ')
                }) =>
        {
            (view.trim(), true)
        }
        _ => (first, false),
    };
    // A label list shows its unread count after the label name.
    let mail_view = MAIL_VIEWS.contains(&view) || (mail_account && count);
    // Evaluated lazily: most titles are neither calendar nor date views.
    let calendar = || {
        segments.iter().any(|segment| {
            matches!(
                segment.to_lowercase().as_str(),
                "calendar" | "google calendar"
            )
        })
    };
    let date_view = || {
        segments.iter().any(|segment| {
            words(segment)
                .first()
                .is_some_and(|word| CALENDAR_DATE_WORDS.contains(&word.as_str()))
        })
    };
    (mail_view && (mail_account || mail_site)) || (calendar() && date_view())
}

/// Per-host site chrome learned from the titles at hand: a trailing chain of up
/// to [`MAX_CHROME_SEGMENTS`] segments that ends [`MIN_CHROME_TITLES`] distinct
/// titles on one host ("… - Acme Corp - Slack", "… | Minerva University").
/// Only browser pages are learned and stripped: an editor's "file — workspace"
/// suffix is the project signal.
#[derive(Debug, Default)]
struct SiteChrome {
    /// Host → normalized trailing chains.
    suffixes: HashMap<String, HashSet<String>>,
}

impl SiteChrome {
    fn learn(events: &[ActivityEvent]) -> Self {
        let mut titles: HashMap<String, HashSet<Vec<String>>> = HashMap::new();
        let mut known = HashSet::new();
        for event in events
            .iter()
            .filter(|event| event.url.is_some() && known.insert(page_text(event)))
        {
            let Some(host) = event_host(event) else {
                continue;
            };
            for title in [event.window_title.as_deref(), event.page_title.as_deref()]
                .into_iter()
                .flatten()
            {
                let segments = title_segments(title);
                let kept = &segments[..without_account(&segments)];
                if !kept.is_empty() {
                    titles.entry(host.clone()).or_default().insert(
                        kept.iter()
                            .map(|segment| normalized_words(segment))
                            .collect(),
                    );
                }
            }
        }
        let mut suffixes: HashMap<String, HashSet<String>> = HashMap::new();
        for (host, titles) in titles {
            let mut counts: HashMap<String, usize> = HashMap::new();
            for title in &titles {
                // A chain counts only where it leaves the page's own title in front.
                for length in 1..=MAX_CHROME_SEGMENTS.min(title.len().saturating_sub(1)) {
                    *counts
                        .entry(title[title.len() - length..].join(" | "))
                        .or_default() += 1;
                }
            }
            let chains = counts
                .into_iter()
                .filter(|&(_, count)| count >= MIN_CHROME_TITLES)
                .map(|(chain, _)| chain)
                .collect::<HashSet<_>>();
            if !chains.is_empty() {
                suffixes.insert(host, chains);
            }
        }
        Self { suffixes }
    }

    /// How many leading segments remain once the longest chrome chain is removed.
    fn kept(&self, host: &str, segments: &[&str]) -> usize {
        let Some(chains) = self.suffixes.get(host) else {
            return segments.len();
        };
        (1..=MAX_CHROME_SEGMENTS.min(segments.len()))
            .rev()
            .find(|&length| {
                let chain = segments[segments.len() - length..]
                    .iter()
                    .map(|segment| normalized_words(segment))
                    .collect::<Vec<_>>()
                    .join(" | ");
                chains.contains(&chain)
            })
            .map_or(segments.len(), |length| segments.len() - length)
    }
}

fn event_host(event: &ActivityEvent) -> Option<String> {
    let url = url::Url::parse(event.url.as_deref()?).ok()?;
    url.host_str()
        .filter(|host| !host.is_empty())
        .map(str::to_string)
}

/// Searchable metadata as whole words. `tool_words` are the event's app and URL
/// host names: they say which tool was used, not what the work was about.
struct Text {
    padded: String,
    words: HashSet<String>,
    tool_words: HashSet<String>,
}

impl Text {
    /// Titles, search query, URL host and path (editor workspace and file path live
    /// in the editor window title), and the matchable topic. Titles lose email
    /// account segments and, on browser pages, the host's learned site chrome; a
    /// mail or calendar navigation view yields no text at all.
    fn for_event(event: &ActivityEvent, topic: Option<&str>, chrome: &SiteChrome) -> Self {
        let url = event
            .url
            .as_deref()
            .and_then(|value| url::Url::parse(value).ok());
        let host = url
            .as_ref()
            .and_then(|url| url.host_str())
            .unwrap_or_default();
        let path = url.as_ref().map(url::Url::path).unwrap_or_default();
        let page_host = (!host.is_empty()).then_some(host);
        let mut titles = Vec::new();
        for title in [event.window_title.as_deref(), event.page_title.as_deref()] {
            let segments = title_segments(title.unwrap_or_default());
            if is_navigation_view(&segments, page_host) {
                return Self::from_parts([]);
            }
            let mut kept = &segments[..without_account(&segments)];
            if let Some(host) = page_host {
                kept = &kept[..chrome.kept(host, kept)];
            }
            titles.push(kept.join(" - "));
        }
        let mut text = Self::from_parts([
            titles[0].as_str(),
            titles[1].as_str(),
            event.search_query.as_deref().unwrap_or_default(),
            host,
            path,
            topic.unwrap_or_default(),
        ]);
        text.tool_words = words(&event.app_name)
            .into_iter()
            .chain(words(host))
            .collect();
        text
    }

    fn from_parts<'a>(parts: impl IntoIterator<Item = &'a str>) -> Self {
        let mut normalized = Vec::new();
        let mut set = HashSet::new();
        for part in parts {
            for word in words(part) {
                set.insert(word.clone());
                normalized.push(word);
            }
            // Keep phrases from spanning two fields.
            normalized.push("|".into());
        }
        Self {
            padded: format!(" {} ", normalized.join(" ")),
            words: set,
            tool_words: HashSet::new(),
        }
    }

    /// `phrase` must already be normalized.
    fn contains_phrase(&self, phrase: &str) -> bool {
        self.padded.contains(&format!(" {phrase} "))
            || (is_cjk(phrase)
                && phrase.chars().filter(|c| !c.is_whitespace()).count() >= CJK_SUBSTRING_MIN_CHARS
                && self.padded.contains(phrase))
    }
}

struct ProjectMatcher {
    phrase: String,
    /// The name's words written together ("Atlas Mobile" → "atlasmobile"), as
    /// in a workspace or repository named `AtlasMobile`; `None` for one-word names.
    compact: Option<String>,
    tokens: Vec<String>,
    required: usize,
}

impl ProjectMatcher {
    fn new(name: &str) -> Self {
        let tokens = significant_words(name);
        // One or two distinctive words: any one identifies the project, unless
        // it is a common one (see `score`); longer names need two.
        let required = if tokens.len() <= 2 { 1 } else { 2 };
        let name_words = words(name);
        let compact = (name_words.len() >= 2 && !name_words.iter().any(|word| is_cjk(word)))
            .then(|| name_words.concat());
        Self {
            phrase: normalized_words(name),
            compact,
            tokens,
            required,
        }
    }

    /// 0 means no match. A full-name match outranks any token overlap; both rank
    /// by distinctive words. Names without a distinctive word never match, common
    /// words ("global") match only beside a word of the project's own, and a
    /// name sharing a word with the event's app or site must match in full and
    /// still contain a word that is not the tool's name.
    fn score(&self, text: &Text) -> usize {
        if self.tokens.is_empty() {
            return 0;
        }
        let names_tool = self
            .tokens
            .iter()
            .any(|token| text.tool_words.contains(token));
        let compact = self
            .compact
            .as_ref()
            .is_some_and(|compact| text.words.contains(compact));
        if compact || text.contains_phrase(&self.phrase) {
            let about_work = self
                .tokens
                .iter()
                .any(|token| !text.tool_words.contains(token));
            return if about_work {
                10_000 + self.tokens.len() * 100
            } else {
                0
            };
        }
        if names_tool {
            return 0;
        }
        let matched = self
            .tokens
            .iter()
            .filter(|token| text.words.contains(token.as_str()))
            .collect::<Vec<_>>();
        if matched.len() < self.required || matched.iter().all(|token| is_common_name_word(token)) {
            return 0;
        }
        matched.len() * 100
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const TODAY: i64 = NOW - 10 * 3_600;
    const CLOCK: ThreadClock = ThreadClock {
        now: NOW,
        today_start: TODAY,
        recent_since: NOW - THREAD_LOOKBACK_SECONDS,
    };

    fn event(
        id: i64,
        at: i64,
        source: ActivitySource,
        app: &str,
        title: &str,
        seconds: i64,
    ) -> ActivityEvent {
        ActivityEvent {
            id: Some(id),
            occurred_at: at,
            ended_at: None,
            duration_seconds: seconds,
            app_name: app.into(),
            window_title: Some(title.into()),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source,
            is_bootstrap: false,
        }
    }

    fn focus(id: i64, at: i64, app: &str, title: &str, seconds: i64) -> ActivityEvent {
        event(id, at, ActivitySource::AppFocus, app, title, seconds)
    }

    fn save(id: i64, at: i64, title: &str) -> ActivityEvent {
        event(id, at, ActivitySource::EditorHistory, "Code", title, 0)
    }

    #[test]
    fn a_repeated_page_gets_the_same_title_as_when_cleaned_alone() {
        let page = |id: i64, url: Option<&str>, title: &str| ActivityEvent {
            url: url.map(str::to_string),
            page_title: (id % 2 == 0).then(|| title.to_string()),
            ..focus(id, NOW, "Google Chrome", title, 60)
        };
        let hub = Some("https://hub.example.org/board");
        let mail = Some("https://mail.example.org/u/0");
        let events = (0..60)
            .map(|id| match id % 7 {
                0 => page(id, hub, "Atlas board | Example Hub"),
                1 => page(id, hub, "Acme board | Example Hub"),
                2 => page(id, hub, "Orion board | Example Hub"),
                3 => page(id, None, "Atlas board | Example Hub"),
                4 => page(id, mail, "Inbox (3) - me@example.org - Example Mail"),
                5 => page(id, None, " "),
                _ => page(id, mail, "Atlas plan - me@example.org - Example Mail"),
            })
            .collect::<Vec<_>>();
        let chrome = SiteChrome::learn(&events);
        let alone = events
            .iter()
            .map(|event| clean_title(event, &chrome))
            .collect::<Vec<_>>();
        assert_eq!(clean_titles(&events), alone);
        assert_eq!(alone[0].as_deref(), Some("Atlas board"));
        assert_eq!(alone[3].as_deref(), Some("Atlas board - Example Hub"));
        assert_eq!((&alone[4], &alone[5]), (&None, &None));
        assert_eq!(alone[6].as_deref(), Some("Atlas plan"));
    }

    fn projects(values: &[&str]) -> Vec<Project> {
        values
            .iter()
            .map(|value| Project {
                name: value.to_string(),
                aliases: Vec::new(),
                ..Default::default()
            })
            .collect()
    }

    fn no_topics(count: usize) -> Vec<EventTopics> {
        vec![EventTopics::default(); count]
    }

    fn build(events: &[ActivityEvent], names: &[&str]) -> Vec<WorkThread> {
        build_threads(
            events,
            &no_topics(events.len()),
            &projects(names),
            &[],
            CLOCK,
        )
    }

    fn titles(threads: &[WorkThread]) -> Vec<&str> {
        threads.iter().map(|thread| thread.title.as_str()).collect()
    }

    fn members<'a>(threads: &'a [WorkThread], title: &str) -> &'a [usize] {
        &threads
            .iter()
            .find(|thread| thread.title == title)
            .unwrap()
            .events
    }

    #[test]
    fn matches_events_to_projects_case_insensitively_across_fields() {
        let mut web = focus(1, NOW - 60, "Google Chrome", "Pull request", 400);
        web.url = Some("https://github.com/acme/memoprism/pull/7".into());
        web.source = ActivitySource::ChromeExtension;
        let editor = save(2, NOW - 120, "MEMOPRISM — src/App.tsx");
        let mut topical = focus(3, NOW - 180, "Notion", "Weekly notes", 400);
        topical.page_title = Some("Launch plan".into());
        let unrelated = focus(4, NOW - 240, "Finder", "Downloads", 900);
        let events = vec![web, editor, topical, unrelated];
        let mut topics = no_topics(4);
        topics[2].matchable = Some("Memoprism".into());

        let threads = build_threads(&events, &topics, &projects(&["Memoprism"]), &[], CLOCK);

        assert_eq!(titles(&threads), ["Memoprism"]);
        assert_eq!(threads[0].events, [0, 1, 2]);
        assert_eq!(threads[0].origin, ThreadOrigin::Project);
    }

    #[test]
    fn heuristic_topics_never_match_projects() {
        let events = vec![focus(1, NOW - 60, "Code", "main.rs", 900)];
        let topics = vec![EventTopics {
            display: Some("Software development".into()),
            matchable: None,
        }];
        let threads = build_threads(
            &events,
            &topics,
            &projects(&["Software development"]),
            &[],
            CLOCK,
        );
        assert!(threads[0].events.is_empty());
    }

    #[test]
    fn an_event_matches_only_its_best_project_with_a_deterministic_tie_break() {
        let events = vec![
            focus(1, NOW - 60, "Code", "Memoprism desktop — main.rs", 600),
            focus(2, NOW - 120, "Code", "Memoprism — notes.md", 600),
        ];
        let threads = build(&events, &["Memoprism", "Memoprism desktop", "Notes"]);
        // More distinctive words in a full-name match win.
        assert_eq!(members(&threads, "Memoprism desktop"), [0]);
        // "Memoprism" and "Notes" tie on one word each: the earlier project wins,
        // whatever the byte length.
        assert_eq!(members(&threads, "Memoprism"), [1]);
        assert!(members(&threads, "Notes").is_empty());
        let total = threads
            .iter()
            .map(|thread| thread.events.len())
            .sum::<usize>();
        assert_eq!(total, events.len(), "no event is counted twice");
    }

    #[test]
    fn names_without_a_distinctive_word_never_match() {
        let events = vec![save(1, NOW - 60, "Memoprism — App.tsx")];
        let threads = build(&events, &["App"]);
        assert!(threads[0].events.is_empty());
    }

    #[test]
    fn tool_names_alone_do_not_claim_events() {
        let mut channel = focus(1, NOW - 60, "Google Chrome", "general | Acme", 900);
        channel.url = Some("https://app.slack.com/client/T1/C1".into());
        let mut bot = channel.clone();
        bot.id = Some(2);
        bot.window_title = Some("Slack bot release checklist".into());
        let app = focus(3, NOW - 120, "Slack", "random — Acme", 900);
        let deploy = focus(4, NOW - 180, "Slack", "bot deploy", 900);
        let threads = build(&[channel, bot, app, deploy], &["Slack bot", "Notion"]);
        // Only the full name counts when it shares the tool's name.
        assert_eq!(members(&threads, "Slack bot"), [1]);

        let notion = vec![focus(1, NOW - 60, "Notion", "Notion — Home", 900)];
        assert!(build(&notion, &["Notion"])[0].events.is_empty());
    }

    #[test]
    fn names_written_together_match_the_project() {
        let events = vec![
            focus(
                1,
                NOW - 60,
                "Xcode",
                "AtlasMobile — PushRegistration.swift",
                900,
            ),
            focus(2, NOW - 120, "Terminal", "atlas-mobile — swift test", 600),
            focus(3, NOW - 180, "Xcode", "Atlas — Mobile.swift", 600),
            focus(4, NOW - 240, "Safari", "Atlasmobiles for sale", 600),
        ];
        let threads = build(&events, &["Atlas Mobile"]);
        // A separated name still matches by its words ("Atlas"); a word that
        // only starts with the compact name does not.
        assert_eq!(members(&threads, "Atlas Mobile"), [0, 1, 2]);
    }

    #[test]
    fn common_words_of_a_name_never_match_alone() {
        let mut mail = focus(
            1,
            NOW - 60,
            "Google Chrome",
            "Get Started with Blue Cross Blue Shield Global Solutions - me@uni.example.edu - Mail",
            60,
        );
        mail.url = Some("https://mail.google.com/mail/u/0/".into());
        let mut address = focus(2, NOW - 90, "Google Chrome", "Home", 60);
        address.url = Some("https://app.hubspot.com/global-home/1".into());
        let events = vec![
            mail,
            address,
            focus(3, NOW - 120, "Safari", "GL92 - Global Learning II", 60),
            focus(4, NOW - 180, "Safari", "Dashboard – Global Launchers", 60),
            focus(5, NOW - 240, "Safari", "global-launchers - Claude", 60),
            focus(6, NOW - 300, "Safari", "Org of g-launchers.com", 60),
        ];
        let threads = build(&events, &["Global Launchers"]);
        assert_eq!(members(&threads, "Global Launchers"), [3, 4, 5]);

        // The topic of an event is held to the same rule.
        let mut topics = no_topics(1);
        topics[0].matchable = Some("Global".into());
        let unnamed = [focus(1, NOW - 60, "Safari", "Overview", 60)];
        assert_eq!(
            attribute_events(&unnamed, &topics, &projects(&["Global Launchers"])),
            [None]
        );

        // Two common words are no better than one; a name of only common words
        // still matches in full.
        let events = vec![
            focus(1, NOW - 60, "Safari", "Global marketing report", 60),
            focus(2, NOW - 120, "Safari", "Acme marketing report", 60),
        ];
        let threads = build(&events, &["Acme Global Marketing"]);
        assert_eq!(members(&threads, "Acme Global Marketing"), [1]);
        let events = vec![
            focus(1, NOW - 60, "Safari", "Digital Solutions — plan", 60),
            focus(2, NOW - 120, "Safari", "Solutions for digital teams", 60),
        ];
        let threads = build(&events, &["Digital Solutions"]);
        assert_eq!(members(&threads, "Digital Solutions"), [0]);
    }

    #[test]
    fn long_project_names_need_two_distinctive_words() {
        let events = vec![focus(1, NOW - 60, "Safari", "India visa checklist", 900)];
        let threads = build(&events, &["Capital Launchers India expansion"]);
        assert_eq!(threads[0].status, ThreadStatus::Discovered);
        assert!(threads[0].events.is_empty());
    }

    #[test]
    fn cjk_names_match_at_script_boundaries_only() {
        let events = vec![
            focus(1, NOW - 60, "Notes", "Memoprismの開発メモ", 900),
            focus(2, NOW - 120, "Safari", "インドネシア旅行", 900),
            focus(3, NOW - 180, "Safari", "ナレッジベース設計", 900),
        ];
        let threads = build(&events, &["Memoprism", "インド", "ナレッジベース"]);
        assert_eq!(members(&threads, "Memoprism"), [0]);
        assert!(members(&threads, "インド").is_empty());
        assert_eq!(members(&threads, "ナレッジベース"), [2]);
    }

    #[test]
    fn minimum_evidence_thresholds() {
        let status = |events: Vec<ActivityEvent>| build(&events, &["Memoprism"])[0].status;
        // A single short event is not a thread.
        assert_eq!(
            status(vec![focus(1, NOW - 60, "Code", "Memoprism", 3)]),
            ThreadStatus::Discovered
        );
        // Three events qualify.
        assert_eq!(
            status(
                (1..=3)
                    .map(|id| focus(id, NOW - id * 60, "Code", "Memoprism", 3))
                    .collect()
            ),
            ThreadStatus::Active
        );
        // Five minutes of foreground time qualifies.
        assert_eq!(
            status(vec![focus(
                1,
                NOW - 60,
                "Code",
                "Memoprism",
                MIN_THREAD_FOREGROUND_SECONDS
            )]),
            ThreadStatus::Active
        );
        // Browser-history duration is not foreground time.
        let mut history = focus(1, NOW - 60, "Google Chrome", "Memoprism", 3_600);
        history.source = ActivitySource::ChromeHistory;
        assert_eq!(status(vec![history]), ThreadStatus::Discovered);
        // One editor save qualifies.
        assert_eq!(
            status(vec![save(1, NOW - 60, "Memoprism — a.rs")]),
            ThreadStatus::Active
        );
    }

    #[test]
    fn status_reflects_recency_and_projects_without_evidence_need_review() {
        let events = vec![
            focus(1, NOW - 30 * 60, "Code", "Memoprism — main.rs", 600),
            focus(2, TODAY - 2 * 86_400, "Notion", "Atlas roadmap", 600),
        ];
        let threads = build(&events, &["Payroll", "Atlas", "Memoprism"]);
        assert_eq!(titles(&threads), ["Memoprism", "Atlas", "Payroll"]);
        let statuses = threads
            .iter()
            .map(|thread| thread.status)
            .collect::<Vec<_>>();
        assert_eq!(
            statuses,
            [
                ThreadStatus::Active,
                ThreadStatus::Cooling,
                ThreadStatus::Discovered
            ]
        );

        // Just after midnight, the last two hours still count as active.
        let late = vec![focus(1, NOW - 90 * 60, "Code", "Memoprism", 600)];
        let clock = ThreadClock {
            today_start: NOW - 60,
            ..CLOCK
        };
        let threads = build_threads(&late, &no_topics(1), &projects(&["Memoprism"]), &[], clock);
        assert_eq!(threads[0].status, ThreadStatus::Active);
    }

    #[test]
    fn evidence_older_than_the_lookback_needs_review_in_wider_ranges() {
        let old = NOW - 20 * 86_400;
        let events = vec![focus(1, old, "Code", "Memoprism — main.rs", 900)];
        let threads = build(&events, &["Memoprism"]);
        assert_eq!(threads[0].status, ThreadStatus::Discovered);
        assert_eq!(threads[0].events, [0]);

        let mut topics = no_topics(1);
        topics[0].display = Some("Snowflake".into());
        let threads = build_threads(&events, &topics, &[], &[], CLOCK);
        assert_eq!(threads[0].status, ThreadStatus::Discovered);
    }

    #[test]
    fn fallback_groups_by_topic_and_never_by_app_name() {
        let events = vec![
            focus(1, NOW - 60, "Finder", "Downloads", 900),
            focus(2, NOW - 120, "Slack", "general", 900),
            focus(3, NOW - 180, "Google Chrome", "Snowflake docs", 600),
            save(4, NOW - 240, "Memoprism — a.rs"),
        ];
        let mut topics = no_topics(4);
        topics[2].display = Some("Snowflake".into());
        topics[3].display = Some("snowflake".into());
        let threads = build_threads(&events, &topics, &[], &[], CLOCK);
        assert_eq!(titles(&threads), ["Snowflake"]);
        assert_eq!(threads[0].events, [2, 3]);
        assert_eq!(threads[0].origin, ThreadOrigin::Topic);

        // Weak topics are dropped rather than listed for review.
        let brief = vec![focus(5, NOW - 60, "Finder", "Downloads", 3)];
        let weak_topics = vec![EventTopics {
            display: Some("Downloads".into()),
            matchable: None,
        }];
        assert!(build_threads(&brief, &weak_topics, &[], &[], CLOCK).is_empty());
    }

    #[test]
    fn editor_events_matching_a_project_are_not_also_counted_as_software_development() {
        let events = vec![
            save(1, NOW - 60, "Memoprism — a.rs"),
            focus(2, NOW - 120, "Code", "main.rs", 600),
        ];
        let topics = vec![
            EventTopics {
                display: Some("Memoprism".into()),
                matchable: Some("Memoprism".into()),
            },
            EventTopics {
                display: Some("Software development".into()),
                matchable: None,
            },
        ];
        let threads = build_threads(
            &events,
            &topics,
            &projects(&["Memoprism", "Software development"]),
            &[],
            CLOCK,
        );
        assert_eq!(members(&threads, "Memoprism"), [0]);
        assert!(members(&threads, "Software development").is_empty());
    }

    #[test]
    fn continuity_attaches_only_to_the_thread_it_mentions() {
        let events = vec![
            focus(1, NOW - 60, "Code", "Payroll export", 600),
            focus(2, NOW - 120, "Code", "Memoprism — capture.rs", 600),
            focus(3, NOW - 180, "Code", "Capital Launchers India deck", 600),
        ];
        let continuity = vec![
            Continuity {
                title: "Plan the India trip".into(),
                body: "Visa paperwork for India is still open.".into(),
            },
            Continuity {
                title: "Validate the Memoprism permission bridge".into(),
                body: "Memoprism capture work paused at the permission bridge.".into(),
            },
        ];
        let threads = build_threads(
            &events,
            &no_topics(3),
            &projects(&["Payroll", "Memoprism", "Capital Launchers India"]),
            &continuity,
            CLOCK,
        );
        assert_eq!(
            titles(&threads),
            ["Payroll", "Memoprism", "Capital Launchers India"]
        );
        assert_eq!(threads[0].next_move, "Return to Payroll export.");
        assert_eq!(threads[0].summary, "1 recent signal across Code.");
        assert_eq!(
            threads[1].next_move,
            "Validate the Memoprism permission bridge"
        );
        // One shared word is not enough for a three-word name.
        assert_eq!(
            threads[2].next_move,
            "Return to Capital Launchers India deck."
        );
    }

    #[test]
    fn thread_ids_match_prediction_ids_and_never_collide() {
        let events = vec![
            focus(1, NOW - 60, "Code", "Memoprism", 600),
            focus(2, NOW - 120, "Notes", "ナレッジ", 600),
        ];
        let threads = build(
            &events,
            &[
                "Memoprism implementation!",
                "ナレッジ",
                "Memoprism  Implementation",
                "???",
            ],
        );
        let id = |title: &str| {
            threads
                .iter()
                .find(|thread| thread.title == title)
                .unwrap()
                .id
                .as_str()
        };
        assert_eq!(
            id("Memoprism implementation!"),
            crate::prediction::stable_thread_id("Memoprism implementation")
        );
        assert_eq!(
            id("ナレッジ"),
            crate::prediction::stable_thread_id("ナレッジ")
        );
        assert_eq!(
            id("Memoprism  Implementation"),
            "memoprism-implementation-2"
        );
        assert_eq!(id("???"), "untitled");
    }

    #[test]
    fn user_corrections_outrank_model_projects() {
        let correction = |subject: &str| UserCorrection {
            id: subject.into(),
            subject: subject.into(),
            value: String::new(),
            created_at: 0,
            updated_at: 0,
            ..Default::default()
        };
        let corrections = vec![
            correction("I stopped working on Payroll"),
            correction("My main project is Memoprism"),
            correction("She said hi"),
        ];
        let suppressed = vec![crate::commands::stable_profile_id("projects", "Atlas")];
        let rules = crate::exclusions::Exclusions::new(&["Slack".into()], &[], &[]);
        let kept = crate::projects::effective_projects(
            &[
                "Memoprism",
                "Payroll",
                "Atlas",
                "Slack bot",
                " memoprism ",
                "AI",
            ]
            .map(String::from),
            &corrections,
            &suppressed,
            &rules,
        );
        assert_eq!(kept.names(), ["Memoprism", "AI"]);
    }

    #[test]
    fn renamed_and_merged_projects_match_their_earlier_names() {
        let events = vec![
            focus(1, NOW - 60, "Code", "Memoprism alpha — main.rs", 600),
            focus(2, NOW - 120, "Safari", "Memoprism site launch", 600),
            focus(3, NOW - 180, "Code", "Memoprism — capture.rs", 600),
        ];
        let merged = vec![Project {
            name: "Memoprism".into(),
            aliases: vec!["Memoprism alpha".into(), "Memoprism site".into()],
            ..Default::default()
        }];
        let threads = build_threads(&events, &no_topics(3), &merged, &[], CLOCK);
        assert_eq!(titles(&threads), ["Memoprism"]);
        assert_eq!(threads[0].id, "memoprism");
        assert_eq!(threads[0].events, [0, 1, 2]);

        // Without the alias, the old window title belongs to no project.
        let renamed = vec![Project {
            name: "Orion".into(),
            aliases: vec!["Memoprism alpha".into()],
            ..Default::default()
        }];
        let threads = build_threads(&events[..1], &no_topics(1), &renamed, &[], CLOCK);
        assert_eq!(threads[0].events, [0]);
        assert_eq!(threads[0].id, "orion");
        let threads = build(&events[..1], &["Orion"]);
        assert!(threads[0].events.is_empty());
    }

    #[test]
    fn retirement_wording_must_apply_to_the_project_itself() {
        let retires = |project: &str, subject: &str| {
            project_retired_by(
                project,
                &[UserCorrection {
                    id: "c".into(),
                    subject: subject.into(),
                    value: String::new(),
                    created_at: 0,
                    updated_at: 0,
                    ..Default::default()
                }],
            )
        };
        for kept in [
            "Memoprism is my main project; I stopped using Slack",
            "Completed the Memoprism onboarding milestone",
            "My main project is Memoprism",
            "Memoprism is great but I stopped using Slack",
        ] {
            assert!(!retires("Memoprism", kept), "{kept}");
        }
        for retired in [
            "I don't work on Payroll anymore",
            "Payroll is wrong",
            "No longer working on Payroll",
            "I stopped working on Payroll",
            "Done with Payroll.",
            "She doesn't work on Payroll",
            "Payroll is incorrect",
            "Not working on Payroll now",
        ] {
            assert!(retires("Payroll", retired), "{retired}");
        }
        // The value is checked clause by clause too.
        assert!(project_retired_by(
            "Payroll",
            &[UserCorrection {
                id: "c".into(),
                subject: "Work update".into(),
                value: "Memoprism ships Friday. Payroll is finished".into(),
                created_at: 0,
                updated_at: 0,
                ..Default::default()
            }]
        ));
    }

    fn page(id: i64, url: &str, title: &str) -> ActivityEvent {
        let mut page = event(
            id,
            NOW - id * 60,
            ActivitySource::ChromeExtension,
            "Google Chrome",
            title,
            120,
        );
        page.url = Some(url.into());
        page.page_title = Some(title.into());
        page
    }

    const MINERVA: &str = "Engaging with Minerva University community forums";
    const GMAIL: &str = "https://mail.google.com/mail/u/0/#inbox/FMfcgzQXJ";

    #[test]
    fn mail_account_chrome_does_not_claim_messages() {
        let events = vec![
            page(
                1,
                GMAIL,
                "URGENT I MESSED UP BUT … - noriaki@uni.minerva.edu - Minerva University Mail",
            ),
            page(
                2,
                GMAIL,
                "Re: Minerva University community forums rollout - noriaki@uni.minerva.edu - Minerva University Mail",
            ),
        ];
        let threads = build(&events, &[MINERVA]);
        // The subject still counts when it names the project.
        assert_eq!(threads[0].events, [1]);
    }

    #[test]
    fn mail_and_calendar_navigation_views_never_match() {
        let views = vec![
            page(
                1,
                GMAIL,
                "Inbox (6,817) - noriaki@uni.minerva.edu - Minerva University Mail",
            ),
            page(
                2,
                GMAIL,
                "Starred - noriaki@uni.minerva.edu - Minerva University Mail",
            ),
            page(
                3,
                GMAIL,
                "Minerva forums (12) - noriaki@uni.minerva.edu - Minerva University Mail",
            ),
            page(
                4,
                "https://calendar.google.com/calendar/u/0/r/month",
                "Minerva University - Calendar - December 2026",
            ),
            page(
                5,
                "https://calendar.google.com/calendar/u/0/r/week",
                "Minerva University - Calendar - Week of December 21, 2026",
            ),
        ];
        let threads = build(&views, &["Minerva University", MINERVA]);
        assert!(threads.iter().all(|thread| thread.events.is_empty()));
    }

    #[test]
    fn repeated_site_suffixes_are_stripped_per_host() {
        let slack = "https://app.slack.com/client/T1/C1";
        let events = vec![
            page(1, slack, "general (Channel) - Acme Corp - Slack"),
            page(2, slack, "random (Channel) - Acme Corp - Slack"),
            page(3, slack, "design (Channel) - Acme Corp - Slack"),
            page(4, slack, "Acme rebrand kickoff - Acme Corp - Slack"),
            // Another host's titles are not this host's chrome.
            page(5, "https://docs.example.com/a", "Notes - Acme Corp"),
        ];
        let threads = build(&events, &["Acme Corp rebrand"]);
        assert_eq!(threads[0].events, [3, 4]);

        // Two distinct titles are not enough to call a suffix chrome.
        let few = vec![
            page(1, slack, "general (Channel) - Acme Corp - Slack"),
            page(2, slack, "random (Channel) - Acme Corp - Slack"),
        ];
        assert_eq!(build(&few, &["Acme Corp rebrand"])[0].events, [0, 1]);
    }

    #[test]
    fn editor_workspace_suffixes_are_kept() {
        let events = vec![
            focus(1, NOW - 60, "Code", "App.tsx — memoprism", 600),
            focus(2, NOW - 120, "Code", "main.rs — memoprism", 600),
            focus(3, NOW - 180, "Code", "lib.rs — memoprism", 600),
        ];
        assert_eq!(build(&events, &["Memoprism"])[0].events, [0, 1, 2]);
    }

    #[test]
    fn org_specific_pages_still_match() {
        let forum = "https://forum.minerva.edu/t/week-3";
        let events = vec![
            page(
                1,
                forum,
                "Minerva University course forum – Week 3 discussion",
            ),
            page(
                2,
                GMAIL,
                "Housing deposit - noriaki@uni.minerva.edu - Minerva University Mail",
            ),
            page(
                3,
                GMAIL,
                "Lunch? - noriaki@uni.minerva.edu - Minerva University Mail",
            ),
        ];
        let threads = build(&events, &["Minerva University"]);
        assert_eq!(threads[0].events, [0]);
    }

    #[test]
    fn title_cleaning_helpers() {
        assert_eq!(
            title_segments("a - b – c — d | e · f"),
            ["a", "b", "c", "d", "e", "f"]
        );
        assert_eq!(title_segments("well-known  -  x"), ["well-known", "x"]);
        assert!(has_email("<noriaki@uni.minerva.edu>"));
        assert!(!has_email("@handle"));
        assert!(!has_email("a@b"));
        assert!(!is_navigation_view(&["Inbox zero talk", "YouTube"], None));
        assert!(!is_navigation_view(
            &["Calendar sync bug", "memoprism"],
            None
        ));
    }

    #[test]
    fn mentions_phrase_matches_whole_words() {
        assert!(mentions_phrase("App.tsx — memoprism", "Memoprism"));
        assert!(!mentions_phrase("App.tsx — memoprisms", "Memoprism"));
    }
}
