//! Work sessions: stretches of evidence about one project.
//!
//! [`reconstruct`] is pure and deterministic. Each project's sessions are built
//! on their own, so interleaved projects in the same apps stay apart, and a
//! project's evidence splits only where nothing of it happened for
//! [`SESSION_GAP_SECONDS`]. Unmatched evidence joins a project's session as
//! contextual when it is about the same thing (or carries no topic at all and
//! sits between the project's evidence); other unmatched activity inside the
//! session is an interruption, recorded but not attributed. Only evidence that
//! joined by what it says can bring in more, and games never join.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    evidence::{site_label, EvidenceItem, EvidenceKind, EvidenceSegment, EvidenceSet},
    summary::{build_facts, fact_text, SessionFacts},
};
use crate::{
    db::Database,
    error::AppResult,
    exclusions::Exclusions,
    games::Games,
    projects::{project_key, Project},
    work_threads::{attribute_events, distinctive_words},
};

/// A project's evidence splits into two sessions after this much idle time
/// (end of one piece of evidence to the start of the next).
pub(crate) const SESSION_GAP_SECONDS: i64 = 30 * 60;
/// Unmatched evidence this close to a project's evidence may join it.
pub(crate) const CONTEXT_WINDOW_SECONDS: i64 = 10 * 60;
/// Contextual matching repeats so a page can join through a search that joined first.
const CONTEXT_PASSES: usize = 4;
/// Common words that say nothing about the work.
const STOP_WORDS: &[&str] = &[
    "about", "after", "all", "are", "can", "does", "get", "has", "have", "how", "not", "one",
    "our", "out", "this", "that", "use", "using", "was", "what", "when", "where", "which", "who",
    "why", "will", "you", "your", "untitled", "home", "tab",
];
/// Names of video sites, stemmed ("YouTube" also splits into "tube"). Unlike
/// a work tool's name, they link nothing to a project: anything plays there.
/// They still count as a topic, so a video is never a pause in the work.
const VIDEO_SITE_WORDS: &[&str] = &["youtub", "tube", "vimeo", "netflix", "twitch"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Attribution {
    /// The project matcher matched the evidence itself.
    Direct,
    /// Unmatched, but about the same work and next to the project's evidence.
    Contextual,
    /// Unrelated activity inside the session: recorded, not attributed.
    Interruption,
}

impl Attribution {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Contextual => "contextual",
            Self::Interruption => "interruption",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "direct" => Some(Self::Direct),
            "contextual" => Some(Self::Contextual),
            "interruption" => Some(Self::Interruption),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionMember {
    pub event_id: i64,
    pub attribution: Attribution,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WorkSession {
    /// Stable: a hash of the first direct event id (see [`session_id`]).
    pub id: String,
    pub project_key: Option<String>,
    pub project_name: Option<String>,
    pub started_at: i64,
    pub ended_at: i64,
    /// Observed foreground seconds of direct and contextual evidence.
    pub active_seconds: i64,
    /// Direct and contextual evidence; interruptions are not counted.
    pub event_count: usize,
    /// Oldest first.
    pub members: Vec<SessionMember>,
    pub facts: SessionFacts,
    pub input_hash: String,
}

/// Rebuilds the sessions in `evidence` for `projects` (ranked, as from
/// [`crate::projects::effective_projects`]). Pure; `now` caps live evidence.
pub(crate) fn reconstruct(
    evidence: &EvidenceSet,
    projects: &[Project],
    now: i64,
) -> Vec<WorkSession> {
    let items = &evidence.items;
    let mut direct = attribute_events(&evidence.events, &evidence.topics, projects);
    let mut order = (0..items.len()).collect::<Vec<_>>();
    order.sort_by_key(|&index| (items[index].occurred_at, items[index].event_id));
    let words = items.iter().map(item_words).collect::<Vec<_>>();
    let known = Games::learn(&evidence.events);
    let games = evidence
        .events
        .iter()
        .map(|event| known.has(event))
        .collect::<Vec<_>>();

    // Direct evidence of each project, split at idle gaps.
    let mut clusters: Vec<Cluster> = Vec::new();
    for (project, _) in projects.iter().enumerate() {
        let mut current: Option<Cluster> = None;
        for &index in order
            .iter()
            .filter(|&&index| direct[index] == Some(project))
        {
            let item = &items[index];
            if let Some(cluster) = current
                .as_mut()
                .filter(|cluster| item.occurred_at - cluster.end <= SESSION_GAP_SECONDS)
            {
                cluster.add_direct(item, &words[index]);
                continue;
            }
            clusters.extend(current.take());
            let mut cluster = Cluster::new(project, item);
            cluster.add_direct(item, &words[index]);
            current = Some(cluster);
        }
        clusters.extend(current);
    }
    let common = common_words(items, &order, &direct, &words, &clusters, projects);
    let index = ClusterIndex::new(&clusters);

    // Unmatched evidence: contextual when related and near the project's own
    // evidence, interruption when inside a project's span, otherwise residual.
    let mut role: Vec<Option<(usize, Attribution)>> = vec![None; items.len()];
    for _ in 0..CONTEXT_PASSES {
        let mut changed = false;
        for &at_index in &order {
            if direct[at_index].is_some()
                || matches!(role[at_index], Some((_, Attribution::Contextual)))
            {
                continue;
            }
            let item = &items[at_index];
            let best = index
                .candidates(item)
                .into_iter()
                .filter_map(|at| {
                    let cluster = &clusters[at];
                    let (attribution, overlap) = if games[at_index] {
                        cluster.interruption(item)?
                    } else {
                        cluster.classify(item, &words[at_index], &common)?
                    };
                    let rank = usize::from(attribution == Attribution::Contextual);
                    Some((
                        (
                            rank,
                            overlap,
                            std::cmp::Reverse(cluster.direct_distance(item)),
                        ),
                        at,
                        attribution,
                    ))
                })
                .max_by_key(|(score, at, _)| (*score, std::cmp::Reverse(*at)));
            let Some(((_, overlap, _), at, attribution)) = best else {
                continue;
            };
            if attribution == Attribution::Contextual {
                // Joining by time or site alone says nothing about the work,
                // so it must not bring in more: one untitled page would.
                if overlap > 0 {
                    clusters[at].learned.add(item, &words[at_index]);
                }
                changed = true;
            }
            role[at_index] = Some((clusters[at].project, attribution));
        }
        if !changed {
            break;
        }
    }

    // What the user said about an event decides, for and against a project.
    // Applied last: a correction moves that event and nothing beside it.
    for (index, item) in items.iter().enumerate() {
        if let Some(project) = evidence.corrected.get(&item.event_id) {
            direct[index] = *project;
            role[index] = None;
        }
    }

    // The project whose own evidence (direct or contextual) each item is.
    let owners = (0..items.len())
        .map(|index| {
            direct[index].or(match role[index] {
                Some((owner, Attribution::Contextual)) => Some(owner),
                _ => None,
            })
        })
        .collect::<Vec<_>>();
    let mut sessions = Vec::new();
    let mut claimed = vec![false; items.len()];
    for (position, project) in projects.iter().enumerate() {
        let members = order
            .iter()
            .copied()
            .filter_map(|index| {
                if direct[index] == Some(position) {
                    Some((index, Attribution::Direct))
                } else {
                    match role[index] {
                        Some((owner, Attribution::Contextual)) if owner == position => {
                            Some((index, Attribution::Contextual))
                        }
                        _ => None,
                    }
                }
            })
            .collect::<Vec<_>>();
        for group in split_at_gaps(items, &members) {
            let start = items[group[0].0].occurred_at;
            let end = group
                .iter()
                .map(|(index, _)| items[*index].ended_at)
                .max()
                .unwrap_or(start);
            let interruptions = order
                .iter()
                .copied()
                .filter(|&index| {
                    !claimed[index]
                        && matches!(role[index], Some((owner, Attribution::Interruption)) if owner == position)
                        && items[index].occurred_at >= start
                        && items[index].occurred_at <= end
                })
                .collect::<Vec<_>>();
            for &(index, _) in &group {
                claimed[index] = true;
            }
            for &index in &interruptions {
                claimed[index] = true;
            }
            let segments =
                project_segments(evidence, &group, &interruptions, &owners, position, now);
            sessions.push(session(
                evidence,
                Some(project),
                &group,
                &interruptions,
                segments,
                now,
            ));
        }
    }
    // Residual activity no project claimed, kept for completeness.
    let residual = order
        .iter()
        .copied()
        .filter(|&index| !claimed[index] && direct[index].is_none())
        .map(|index| (index, Attribution::Direct))
        .collect::<Vec<_>>();
    for group in split_at_gaps(items, &residual) {
        let segments = overlapping_segments(evidence, &group, now);
        sessions.push(session(evidence, None, &group, &[], segments, now));
    }
    sessions.sort_by(|left, right| (left.started_at, &left.id).cmp(&(right.started_at, &right.id)));
    sessions
}

/// Unmatched evidence that recurs this often away from every project's own
/// evidence is about the user's whole day (an org, a team, a tool), not one project.
const COMMON_FAR_ITEMS: usize = 3;

/// Words that may not join unmatched evidence to a project: those used by
/// two or more projects' own evidence (unless a project's name has them),
/// and those that recur in unmatched evidence far from every project.
fn common_words(
    items: &[EvidenceItem],
    order: &[usize],
    direct: &[Option<usize>],
    words: &[Vec<String>],
    clusters: &[Cluster],
    projects: &[Project],
) -> HashSet<String> {
    let mut owners: HashMap<&str, HashSet<usize>> = HashMap::new();
    for cluster in clusters {
        for word in &cluster.own.words {
            owners.entry(word).or_default().insert(cluster.project);
        }
    }
    let name_words = projects
        .iter()
        .flat_map(|project| std::iter::once(&project.name).chain(&project.aliases))
        .flat_map(|name| stemmed_words(name))
        .collect::<HashSet<_>>();
    let mut common = owners
        .into_iter()
        .filter(|(word, projects)| projects.len() >= 2 && !name_words.contains(*word))
        .map(|(word, _)| word.to_string())
        .collect::<HashSet<_>>();
    // All projects' own evidence, by start, with the latest end so far.
    let mut spans = order
        .iter()
        .filter(|&&index| direct[index].is_some())
        .map(|&index| (items[index].occurred_at, items[index].ended_at))
        .collect::<Vec<_>>();
    spans.sort_unstable();
    let spans = DirectSpans::new(spans);
    let mut far: HashMap<&str, usize> = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        if direct[index].is_none() && spans.distance(item) > CONTEXT_WINDOW_SECONDS {
            for word in &words[index] {
                *far.entry(word).or_default() += 1;
            }
        }
    }
    common.extend(
        far.into_iter()
            .filter(|(word, count)| *count >= COMMON_FAR_ITEMS && !name_words.contains(*word))
            .map(|(word, _)| word.to_string()),
    );
    common
}

/// Time spans sorted by start, with the latest end among each prefix, for
/// nearest-span lookups in O(log n).
#[derive(Debug, Default)]
struct DirectSpans {
    starts: Vec<i64>,
    latest_end: Vec<i64>,
}

impl DirectSpans {
    /// `spans` must be sorted by start.
    fn new(spans: Vec<(i64, i64)>) -> Self {
        let mut this = Self::default();
        for (start, end) in spans {
            this.push(start, end);
        }
        this
    }

    /// Appends a span starting at or after every earlier one.
    fn push(&mut self, start: i64, end: i64) {
        let latest = self.latest_end.last().map_or(end, |last| (*last).max(end));
        self.starts.push(start);
        self.latest_end.push(latest);
    }

    /// Seconds between `item` and the nearest span (0 when they overlap).
    fn distance(&self, item: &EvidenceItem) -> i64 {
        self.distance_between(item.occurred_at, item.ended_at)
    }

    /// Seconds between the moment `at` and the nearest span.
    fn distance_to(&self, at: i64) -> i64 {
        self.distance_between(at, at)
    }

    fn distance_between(&self, from: i64, to: i64) -> i64 {
        let before = self.starts.partition_point(|start| *start <= to);
        let mut best = i64::MAX;
        if before > 0 {
            best = (from - self.latest_end[before - 1]).max(0);
        }
        if let Some(start) = self.starts.get(before) {
            best = best.min(start - to);
        }
        best
    }

    /// A span ends at most `window` before `item` starts (or still runs).
    fn precedes(&self, item: &EvidenceItem, window: i64) -> bool {
        let count = self
            .starts
            .partition_point(|start| *start <= item.occurred_at);
        count > 0 && item.occurred_at - self.latest_end[count - 1] <= window
    }

    /// A span starts at most `window` after `item` ends (or runs past its end).
    fn follows(&self, item: &EvidenceItem, window: i64) -> bool {
        let count = self.starts.partition_point(|start| *start < item.ended_at);
        self.starts
            .get(count)
            .is_some_and(|start| start - item.ended_at <= window)
            || (count > 0 && self.latest_end[count - 1] > item.ended_at)
    }
}

/// What evidence is about.
#[derive(Default)]
struct Vocabulary {
    /// Stemmed words.
    words: HashSet<String>,
    /// Hosts of its pages.
    domains: HashSet<String>,
    /// Registrable site names of its pages ("greenhouse"), matched as words.
    sites: HashSet<String>,
}

impl Vocabulary {
    fn add(&mut self, item: &EvidenceItem, words: &[String]) {
        self.words.extend(words.iter().cloned());
        if let Some(domain) = &item.domain {
            // A search engine says nothing about the work: neither its name
            // nor another search on it.
            if item.kind != EvidenceKind::Search {
                self.sites
                    .extend(site_label(domain).map(|label| stem(&label)));
                self.domains.insert(domain.clone());
            }
        }
    }

    fn has(&self, word: &str) -> bool {
        self.words.contains(word) || self.sites.contains(word)
    }
}

struct Cluster {
    project: usize,
    /// Span of the project's own (direct) evidence; contextual evidence never widens it.
    start: i64,
    end: i64,
    direct: DirectSpans,
    /// From the project's own evidence.
    own: Vocabulary,
    /// From evidence that joined because it shares words.
    learned: Vocabulary,
}

impl Cluster {
    fn new(project: usize, item: &EvidenceItem) -> Self {
        Self {
            project,
            start: item.occurred_at,
            end: item.ended_at,
            direct: DirectSpans::default(),
            own: Vocabulary::default(),
            learned: Vocabulary::default(),
        }
    }

    /// Adds the project's own evidence: it anchors the reach of related and
    /// topic-less neighbors.
    fn add_direct(&mut self, item: &EvidenceItem, words: &[String]) {
        self.own.add(item, words);
        self.start = self.start.min(item.occurred_at);
        self.end = self.end.max(item.ended_at);
        self.direct.push(item.occurred_at, item.ended_at);
    }

    /// Seconds between `item` and the project's nearest own evidence.
    fn direct_distance(&self, item: &EvidenceItem) -> i64 {
        self.direct.distance(item)
    }

    /// How unmatched `item` relates to this cluster, and how many words it shares.
    fn classify(
        &self,
        item: &EvidenceItem,
        words: &[String],
        common: &HashSet<String>,
    ) -> Option<(Attribution, usize)> {
        let near = self.direct_distance(item) <= CONTEXT_WINDOW_SECONDS;
        let shared = words
            .iter()
            .filter(|word| {
                !common.contains(*word)
                    && !VIDEO_SITE_WORDS.contains(&word.as_str())
                    && (self.own.has(word) || self.learned.has(word))
            })
            .collect::<Vec<_>>();
        let overlap = shared.len();
        let same_site = item.kind != EvidenceKind::Search
            && item.domain.as_ref().is_some_and(|domain| {
                self.own.domains.contains(domain) || self.learned.domains.contains(domain)
            });
        // Only the project's own words hold for a long stretch. A looser link
        // needs the project's evidence near the end of the stretch as well.
        let own_words = shared.iter().any(|word| self.own.has(word));
        let short = item.ended_at - item.occurred_at <= CONTEXT_WINDOW_SECONDS;
        let linked = overlap > 0 || same_site;
        if near && (own_words || (linked && (short || self.surrounds(item)))) {
            return Some((Attribution::Contextual, overlap));
        }
        // Topic-less activity (a terminal, a new tab) between the project's own
        // evidence on both sides belongs to it; an app's bare main window
        // ("Messages") is a different place, not a pause in the work.
        if words.is_empty()
            && !item.navigation
            && !bare_app_window(item)
            && self.direct.precedes(item, CONTEXT_WINDOW_SECONDS)
            && self.direct.follows(item, CONTEXT_WINDOW_SECONDS)
        {
            return Some((Attribution::Contextual, 0));
        }
        self.interruption(item)
    }

    /// Unrelated `item`, when it is inside the project's span.
    fn interruption(&self, item: &EvidenceItem) -> Option<(Attribution, usize)> {
        let inside = item.ended_at >= self.start && item.occurred_at <= self.end;
        inside.then_some((Attribution::Interruption, 0))
    }

    /// Both ends of `item` are near the project's own evidence.
    fn surrounds(&self, item: &EvidenceItem) -> bool {
        [item.occurred_at, item.ended_at]
            .into_iter()
            .all(|at| self.direct.distance_to(at) <= CONTEXT_WINDOW_SECONDS)
    }
}

/// Clusters by [`CONTEXT_WINDOW_SECONDS`] time bucket, so each item is only
/// compared with the clusters it could join.
struct ClusterIndex {
    buckets: HashMap<i64, Vec<usize>>,
}

impl ClusterIndex {
    fn new(clusters: &[Cluster]) -> Self {
        let mut buckets: HashMap<i64, Vec<usize>> = HashMap::new();
        for (at, cluster) in clusters.iter().enumerate() {
            let first = (cluster.start - CONTEXT_WINDOW_SECONDS).div_euclid(CONTEXT_WINDOW_SECONDS);
            let last = (cluster.end + CONTEXT_WINDOW_SECONDS).div_euclid(CONTEXT_WINDOW_SECONDS);
            for bucket in first..=last {
                buckets.entry(bucket).or_default().push(at);
            }
        }
        Self { buckets }
    }

    /// Clusters whose span, widened by the context window, may touch `item`.
    fn candidates(&self, item: &EvidenceItem) -> Vec<usize> {
        let first = item.occurred_at.div_euclid(CONTEXT_WINDOW_SECONDS);
        let last = item
            .ended_at
            .max(item.occurred_at)
            .div_euclid(CONTEXT_WINDOW_SECONDS);
        let mut found = (first..=last)
            .filter_map(|bucket| self.buckets.get(&bucket))
            .flatten()
            .copied()
            .collect::<Vec<_>>();
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// A window titled only with its app's name ("Messages", "Spotify").
fn bare_app_window(item: &EvidenceItem) -> bool {
    let Some(title) = item.title.as_deref() else {
        return false;
    };
    let app = distinctive_words(&item.app)
        .into_iter()
        .collect::<HashSet<_>>();
    let title = distinctive_words(title);
    !title.is_empty() && title.iter().all(|word| app.contains(word))
}

/// Light stemming so "webhooks" meets "webhook" and "billing" meets "bill":
/// plural, -ing and -ed endings, then a final "e". ASCII words only.
pub(crate) fn stem(word: &str) -> String {
    if !word
        .chars()
        .all(|character| character.is_ascii_alphanumeric())
    {
        return word.to_string();
    }
    let mut stem = word;
    if let Some(rest) = stem.strip_suffix("ies").filter(|rest| rest.len() >= 3) {
        return format!("{rest}y");
    }
    for suffix in ["ing", "ed"] {
        if let Some(rest) = stem.strip_suffix(suffix).filter(|rest| rest.len() >= 4) {
            stem = rest;
            break;
        }
    }
    if stem.len() == word.len() && !word.ends_with("ss") {
        if let Some(rest) = stem.strip_suffix('s').filter(|rest| rest.len() >= 3) {
            stem = rest;
        }
    }
    if stem.len() >= 5 {
        stem = stem.strip_suffix('e').unwrap_or(stem);
    }
    stem.to_string()
}

/// Distinctive, stemmed words of `text`, also split at camelCase boundaries
/// ("InvoiceTable" → "invoicetable", "invoice", "table").
fn stemmed_words(text: &str) -> Vec<String> {
    let mut split = String::with_capacity(text.len() + 8);
    let mut previous_lower = false;
    for character in text.chars() {
        if character.is_uppercase() && previous_lower {
            split.push(' ');
        }
        previous_lower = character.is_lowercase() || character.is_ascii_digit();
        split.push(character);
    }
    let mut words = Vec::new();
    // Without a camelCase boundary the split text adds nothing.
    let camel = (split.len() != text.len()).then(|| distinctive_words(&split));
    for word in distinctive_words(text)
        .into_iter()
        .chain(camel.into_iter().flatten())
    {
        let word = stem(&word);
        if !words.contains(&word) {
            words.push(word);
        }
    }
    words
}

/// Account or organization names in repository-style slugs ("acme" in
/// "acme/ledger-api"): they name who owns the work, not what it is about.
fn slug_owner_words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .filter_map(|token| {
            let token = token
                .trim_matches(|character: char| !character.is_alphanumeric() && character != '/');
            let (owner, name) = token.split_once('/')?;
            let plain = !owner.is_empty()
                && !name.is_empty()
                && !name.contains('/')
                && !owner.contains(':')
                && !owner.contains('.');
            plain.then(|| stemmed_words(owner))
        })
        .flatten()
        .collect()
}

/// Distinctive, stemmed words of an item's own content (not its app or site name).
fn item_words(item: &EvidenceItem) -> Vec<String> {
    let mut words = Vec::new();
    let mut owners = Vec::new();
    // A results page is titled "<query> - Google Search": only the query is about the work.
    let title = item
        .title
        .as_deref()
        .filter(|_| item.kind != EvidenceKind::Search);
    for text in [
        title,
        item.search_query.as_deref(),
        item.relative_path.as_deref(),
        item.workspace.as_deref(),
        item.branch.as_deref(),
    ]
    .into_iter()
    .flatten()
    .chain(item.changed_files.iter().map(String::as_str))
    {
        for word in stemmed_words(text) {
            if !STOP_WORDS.contains(&word.as_str()) && !words.contains(&word) {
                words.push(word);
            }
        }
    }
    if let Some(title) = item.title.as_deref() {
        owners.extend(slug_owner_words(title));
    }
    let tool_words = stemmed_words(&item.app)
        .into_iter()
        .chain(
            item.domain
                .as_deref()
                .map(stemmed_words)
                .unwrap_or_default(),
        )
        .chain(owners)
        .collect::<HashSet<_>>();
    words.retain(|word| !tool_words.contains(word));
    words
}

/// Consecutive runs of `members` (chronological) without an idle gap over
/// [`SESSION_GAP_SECONDS`].
fn split_at_gaps(
    items: &[EvidenceItem],
    members: &[(usize, Attribution)],
) -> Vec<Vec<(usize, Attribution)>> {
    let mut groups: Vec<Vec<(usize, Attribution)>> = Vec::new();
    let mut end = i64::MIN;
    for &(index, attribution) in members {
        let item = &items[index];
        match groups.last_mut() {
            Some(group) if item.occurred_at.saturating_sub(end) <= SESSION_GAP_SECONDS => {
                group.push((index, attribution));
            }
            _ => groups.push(vec![(index, attribution)]),
        }
        end = end.max(item.ended_at);
    }
    groups
}

/// Ids of the screen segments overlapping the group's span.
fn overlapping_segments(
    evidence: &EvidenceSet,
    group: &[(usize, Attribution)],
    now: i64,
) -> Vec<i64> {
    let items = &evidence.items;
    let started_at = items[group[0].0].occurred_at;
    let ended_at = group
        .iter()
        .map(|(index, _)| items[*index].ended_at)
        .max()
        .unwrap_or(started_at)
        .min(now.max(started_at));
    let mut ids = evidence
        .segments
        .iter()
        .filter(|segment| segment.ended_at >= started_at && segment.started_at <= ended_at)
        .map(|segment| segment.id)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids
}

/// The overlapping screen segments that show this project's own work: one
/// of its members was in the same app during the segment, and neither an
/// interruption nor another project's own (direct or contextual) evidence
/// in that app overlaps it. A segment of another project's browser tab
/// during this project's editor session, or one spanning this project's
/// editor window and then another project's, is not attached, so its
/// model-written text never reaches this project's summary prompt or search.
fn project_segments(
    evidence: &EvidenceSet,
    group: &[(usize, Attribution)],
    interruptions: &[usize],
    owners: &[Option<usize>],
    position: usize,
    now: i64,
) -> Vec<i64> {
    let items = &evidence.items;
    let shows = |index: usize, segment: &EvidenceSegment| {
        let item = &items[index];
        item.occurred_at <= segment.ended_at
            && item.ended_at.max(item.occurred_at) >= segment.started_at
            && segment
                .apps
                .iter()
                .any(|app| crate::exclusions::same_app(app, &item.app))
    };
    overlapping_segments(evidence, group, now)
        .into_iter()
        .filter(|id| {
            evidence
                .segments
                .iter()
                .find(|segment| segment.id == *id)
                .is_some_and(|segment| {
                    group.iter().any(|(index, _)| shows(*index, segment))
                        && !interruptions.iter().any(|index| shows(*index, segment))
                        && !owners.iter().enumerate().any(|(index, owner)| {
                            owner.is_some_and(|owner| owner != position) && shows(index, segment)
                        })
                })
        })
        .collect()
}

fn session(
    evidence: &EvidenceSet,
    project: Option<&Project>,
    group: &[(usize, Attribution)],
    interruptions: &[usize],
    segment_ids: Vec<i64>,
    now: i64,
) -> WorkSession {
    let items = &evidence.items;
    let first = &items[group[0].0];
    let started_at = first.occurred_at;
    let ended_at = group
        .iter()
        .map(|(index, _)| items[*index].ended_at)
        .max()
        .unwrap_or(started_at)
        .min(now.max(started_at));
    let project_key = project.map(|project| project_key(&project.name));
    let members_items = group
        .iter()
        .map(|(index, _)| &items[*index])
        .collect::<Vec<_>>();
    let interruption_items = interruptions
        .iter()
        .map(|index| &items[*index])
        .collect::<Vec<_>>();
    let facts = build_facts(&members_items, &interruption_items, segment_ids);
    let mut linked = group
        .iter()
        .copied()
        .chain(
            interruptions
                .iter()
                .map(|&index| (index, Attribution::Interruption)),
        )
        .collect::<Vec<_>>();
    linked.sort_by_key(|&(index, _)| (items[index].occurred_at, items[index].event_id));
    let members = linked
        .into_iter()
        .map(|(index, attribution)| SessionMember {
            event_id: items[index].event_id,
            attribution,
        })
        .collect::<Vec<_>>();
    let mut observed = members_items
        .iter()
        .filter(|item| item.observed)
        .map(|item| {
            (
                item.occurred_at,
                item.ended_at.min(now.max(item.occurred_at)),
            )
        })
        .collect::<Vec<_>>();
    let active_seconds = crate::db::merged_interval_seconds(&mut observed);
    // The first direct event anchors the id; residual sessions are all direct.
    let anchor = group
        .iter()
        .find(|(_, attribution)| *attribution == Attribution::Direct)
        .map_or(first.event_id, |(index, _)| items[*index].event_id);
    let id = session_id(anchor);
    let input_hash = input_hash(project.is_some(), &members_items, &members, &facts);
    WorkSession {
        id,
        project_name: project.map(|project| project.name.clone()),
        project_key,
        started_at,
        ended_at,
        active_seconds,
        event_count: group.len(),
        members,
        facts,
        input_hash,
    }
}

/// Stable across rebuilds, project renames and later contextual evidence:
/// a hash of the session's first direct event, which no other session holds.
/// (Earlier versions also hashed the project key, so stored ids change once.)
pub(crate) fn session_id(first_direct_event_id: i64) -> String {
    let mut digest = Sha256::new();
    digest.update(b"session-event\0");
    digest.update(first_direct_event_id.to_le_bytes());
    let hex = format!("{:x}", digest.finalize());
    format!("session-{}", &hex[..24])
}

/// What a summary depends on: the evidence, its roles and the facts, not the
/// project's name, so a rename keeps a session's summary.
fn input_hash(
    assigned: bool,
    items: &[&EvidenceItem],
    members: &[SessionMember],
    facts: &SessionFacts,
) -> String {
    let mut digest = Sha256::new();
    digest.update(if assigned { b"project" } else { b"residue" });
    digest.update([0]);
    digest.update(serde_json::to_vec(items).unwrap_or_default());
    digest.update(serde_json::to_vec(members).unwrap_or_default());
    digest.update(serde_json::to_vec(facts).unwrap_or_default());
    format!("{:x}", digest.finalize())
}

// ------------------------------------------------------------- persistence

/// A session as stored, with its optional model summary.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StoredSession {
    pub id: String,
    pub project_key: Option<String>,
    pub project_name: Option<String>,
    pub started_at: i64,
    pub ended_at: i64,
    pub active_seconds: i64,
    pub event_count: i64,
    pub facts: SessionFacts,
    pub input_hash: String,
    pub summary_json: Option<String>,
    pub summary_input_hash: Option<String>,
    /// `pending`, `done`, `rejected` or `skipped`.
    pub summary_status: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct StoreCounts {
    pub inserted: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub deleted: usize,
}

/// Replaces the stored sessions that start at or after `from` with
/// `sessions`. A session whose input hash is unchanged keeps its summary
/// (a renamed project only updates its name); a changed one goes back to
/// `pending`. Sessions starting earlier stay frozen.
pub(crate) fn store(
    conn: &Connection,
    sessions: &[WorkSession],
    from: i64,
    now: i64,
) -> AppResult<StoreCounts> {
    let mut counts = StoreCounts::default();
    let existing = {
        let mut statement = conn.prepare("SELECT id FROM work_sessions WHERE started_at >= ?1")?;
        let rows = statement.query_map([from], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let produced = sessions
        .iter()
        .map(|session| session.id.as_str())
        .collect::<HashSet<_>>();
    for id in existing.iter().filter(|id| !produced.contains(id.as_str())) {
        delete_session(conn, id)?;
        counts.deleted += 1;
    }
    // The user's manual reassignments win over attribution.
    let overrides = crate::project_registry::session_overrides_in(conn)?;
    for session in sessions {
        let reassigned = overrides.get(&session.id).map(|project| {
            let mut session = session.clone();
            session.project_key = project.as_ref().map(|(key, _)| key.clone());
            session.project_name = project.as_ref().map(|(_, name)| name.clone());
            session
        });
        let session = reassigned.as_ref().unwrap_or(session);
        match write_session(conn, session, now)? {
            Written::Inserted => counts.inserted += 1,
            Written::Updated => counts.updated += 1,
            Written::Unchanged => counts.unchanged += 1,
        }
    }
    Ok(counts)
}

enum Written {
    Inserted,
    Updated,
    Unchanged,
}

fn write_session(conn: &Connection, session: &WorkSession, now: i64) -> AppResult<Written> {
    let stored: Option<(String, Option<String>, Option<String>)> = conn
        .prepare_cached(
            "SELECT input_hash,project_key,project_name FROM work_sessions WHERE id=?1",
        )?
        .query_row([&session.id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    if let Some((hash, key, name)) = &stored {
        if *hash == session.input_hash {
            if *key == session.project_key && *name == session.project_name {
                return Ok(Written::Unchanged);
            }
            // Same evidence under a renamed project: the summary still holds.
            conn.execute(
                "UPDATE work_sessions SET project_key=?2,project_name=?3,updated_at=?4 WHERE id=?1",
                params![session.id, session.project_key, session.project_name, now],
            )?;
            return Ok(Written::Updated);
        }
    }
    let facts = serde_json::to_string(&session.facts)?;
    conn.execute(
        "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
           active_seconds,event_count,facts_json,input_hash,summary_status,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'pending',?10)
         ON CONFLICT(id) DO UPDATE SET
           project_key=excluded.project_key, project_name=excluded.project_name,
           started_at=excluded.started_at, ended_at=excluded.ended_at,
           active_seconds=excluded.active_seconds, event_count=excluded.event_count,
           facts_json=excluded.facts_json, input_hash=excluded.input_hash,
           summary_status='pending', updated_at=excluded.updated_at",
        params![
            session.id,
            session.project_key,
            session.project_name,
            session.started_at,
            session.ended_at,
            session.active_seconds,
            session.event_count as i64,
            facts,
            session.input_hash,
            now
        ],
    )?;
    // Only the member rows that changed are written: a live session keeps
    // most of its members from one refresh to the next.
    let linked = {
        let mut statement = conn.prepare_cached(
            "SELECT event_id,attribution FROM work_session_events WHERE session_id=?1",
        )?;
        let rows = statement.query_map([&session.id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<HashMap<_, _>, _>>()?
    };
    let members = session
        .members
        .iter()
        .map(|member| (member.event_id, member.attribution.as_str()))
        .collect::<HashMap<_, _>>();
    let mut delete =
        conn.prepare_cached("DELETE FROM work_session_events WHERE session_id=?1 AND event_id=?2")?;
    for event_id in linked.keys().filter(|id| !members.contains_key(*id)) {
        delete.execute(params![session.id, event_id])?;
    }
    let mut insert = conn.prepare_cached(
        "INSERT OR REPLACE INTO work_session_events(session_id,event_id,attribution)
         VALUES(?1,?2,?3)",
    )?;
    for member in &session.members {
        let attribution = member.attribution.as_str();
        if linked.get(&member.event_id).map(String::as_str) != Some(attribution) {
            insert.execute(params![session.id, member.event_id, attribution])?;
        }
    }
    Ok(if stored.is_some() {
        Written::Updated
    } else {
        Written::Inserted
    })
}

fn delete_session(conn: &Connection, id: &str) -> AppResult<()> {
    // Explicit: connections without foreign keys enabled do not cascade.
    conn.execute("DELETE FROM work_session_events WHERE session_id=?1", [id])?;
    conn.execute("DELETE FROM work_sessions WHERE id=?1", [id])?;
    Ok(())
}

/// Events linked to sessions that start before `from` but reach it: a
/// rebuild from `from` must leave them where they are.
pub(crate) fn frozen_event_ids(conn: &Connection, from: i64) -> AppResult<HashSet<i64>> {
    let mut statement = conn.prepare(
        "SELECT e.event_id FROM work_session_events e
         JOIN work_sessions s ON s.id=e.session_id
         WHERE s.started_at < ?1 AND s.ended_at >= ?1",
    )?;
    let rows = statement.query_map([from], |row| row.get::<_, i64>(0))?;
    Ok(rows.collect::<Result<HashSet<_>, _>>()?)
}

/// Rebuilds, in place, every stored session that links an event which no
/// longer exists, from its remaining events: their roles are kept, facts,
/// span and counts are recomputed, and a changed session's summary goes
/// back to `pending`. A session left without direct or contextual evidence
/// is deleted. When its anchor event is gone the id changes, and project
/// memory links to the old id follow it. Returns (rebuilt, deleted).
pub(crate) fn repair_after_deletion(
    conn: &Connection,
    rules: &Exclusions,
    now: i64,
) -> AppResult<(usize, usize)> {
    let damaged = {
        let mut statement = conn.prepare(
            "SELECT DISTINCT e.session_id FROM work_session_events e
             WHERE NOT EXISTS (SELECT 1 FROM activity_events a WHERE a.id=e.event_id)",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    conn.execute(
        "DELETE FROM work_session_events WHERE NOT EXISTS (
           SELECT 1 FROM activity_events a WHERE a.id=work_session_events.event_id)",
        [],
    )?;
    let (mut rebuilt, mut deleted) = (0, 0);
    for id in damaged {
        let stored: Option<(Option<String>, String)> = conn
            .query_row(
                "SELECT project_name,facts_json FROM work_sessions WHERE id=?1",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((project_name, facts_json)) = stored else {
            continue;
        };
        let (events, roles) = {
            let mut statement = conn.prepare(
                "SELECT a.id,a.occurred_at,a.ended_at,a.duration_seconds,a.app_name,
                        a.window_title,a.url,a.page_title,a.search_query,a.browser_profile_id,
                        a.source,a.is_bootstrap,e.attribution
                 FROM work_session_events e JOIN activity_events a ON a.id=e.event_id
                 WHERE e.session_id=?1",
            )?;
            let rows = statement.query_map([&id], |row| {
                Ok((crate::db::map_activity(row)?, row.get::<_, String>(12)?))
            })?;
            let mut events = Vec::new();
            let mut roles = HashMap::new();
            for row in rows {
                let (event, attribution) = row?;
                if let (Some(event_id), Some(attribution)) =
                    (event.id, Attribution::parse(&attribution))
                {
                    roles.insert(event_id, attribution);
                    events.push(event);
                }
            }
            (events, roles)
        };
        let evidence = EvidenceSet::from_parts(events, Vec::new(), rules);
        let mut group = Vec::new();
        let mut interruptions = Vec::new();
        for (index, item) in evidence.items.iter().enumerate() {
            match roles.get(&item.event_id) {
                Some(Attribution::Interruption) => interruptions.push(index),
                Some(attribution) => group.push((index, *attribution)),
                None => {}
            }
        }
        if group.is_empty() {
            delete_session(conn, &id)?;
            deleted += 1;
            continue;
        }
        let old_facts: SessionFacts = serde_json::from_str(&facts_json).unwrap_or_default();
        let project = project_name.map(|name| Project {
            name,
            aliases: Vec::new(),
            ..Default::default()
        });
        let repaired = session(
            &evidence,
            project.as_ref(),
            &group,
            &interruptions,
            old_facts.segment_ids,
            now,
        );
        if repaired.id != id {
            // Insert the new row first: with foreign keys on, links must
            // always point at an existing session.
            write_session(conn, &repaired, now)?;
            conn.execute(
                "UPDATE project_memory_evidence SET ref_id=?2
                 WHERE ref_kind='session' AND ref_id=?1
                   AND NOT EXISTS (SELECT 1 FROM project_memory_evidence other
                     WHERE other.item_id=project_memory_evidence.item_id
                       AND other.ref_kind='session' AND other.ref_id=?2)",
                params![id, repaired.id],
            )?;
            delete_session(conn, &id)?;
        } else {
            write_session(conn, &repaired, now)?;
        }
        rebuilt += 1;
    }
    Ok((rebuilt, deleted))
}

/// Whether a stored session may be shown under the current exclusions: its
/// facts must not name an excluded app or site.
pub(crate) fn session_allowed(
    project_name: Option<&str>,
    facts: &SessionFacts,
    rules: &Exclusions,
) -> bool {
    !facts.apps.iter().any(|app| rules.excludes_app(&app.name))
        && !facts
            .pages
            .iter()
            .filter_map(|page| page.url.as_deref())
            .any(|url| rules.excludes_url(url))
        && !rules.mentions_excluded(&fact_text(facts))
        && !project_name.is_some_and(|name| rules.mentions_excluded(name))
}

const SESSION_COLUMNS: &str = "id,project_key,project_name,started_at,ended_at,active_seconds,
    event_count,facts_json,input_hash,summary_json,summary_input_hash,summary_status,updated_at";

fn map_session(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredSession> {
    let facts: String = row.get(7)?;
    Ok(StoredSession {
        id: row.get(0)?,
        project_key: row.get(1)?,
        project_name: row.get(2)?,
        started_at: row.get(3)?,
        ended_at: row.get(4)?,
        active_seconds: row.get(5)?,
        event_count: row.get(6)?,
        facts: serde_json::from_str(&facts).unwrap_or_default(),
        input_hash: row.get(8)?,
        summary_json: row.get(9)?,
        summary_input_hash: row.get(10)?,
        summary_status: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn allowed_sessions(
    db: &Database,
    sql: &str,
    values: impl rusqlite::Params,
    limit: usize,
) -> AppResult<Vec<StoredSession>> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let conn = db.conn();
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map(values, map_session)?;
    let candidates = rows
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|session| session_allowed(session.project_name.as_deref(), &session.facts, &rules))
        .collect::<Vec<_>>();
    let mut allowed = Vec::new();
    // In order, a batch at a time, so a short list reads few members.
    for batch in candidates.chunks(32) {
        let hidden = sessions_touching_exclusions(&conn, batch, &rules)?;
        allowed.extend(
            batch
                .iter()
                .filter(|session| !hidden.contains(&session.id))
                .cloned(),
        );
        if allowed.len() >= limit {
            allowed.truncate(limit);
            break;
        }
    }
    Ok(allowed)
}

/// Ids of `sessions` that hold something the current rules exclude: a
/// member (direct or contextual) event whose app, site, title leak, time
/// window or pause is excluded, an attached screen segment that is no
/// longer allowed, or a span lying wholly in excluded time. Interruptions
/// do not count: their data never reaches facts, summaries or search (only
/// their observed time is subtracted). Such a session was built before
/// the rule, or is frozen outside the rebuild range; it stays hidden until a
/// rebuild or purge replaces it, so a rule hides derived text without a purge.
pub(crate) fn sessions_touching_exclusions(
    conn: &Connection,
    sessions: &[StoredSession],
    rules: &Exclusions,
) -> AppResult<HashSet<String>> {
    let mut hidden = HashSet::new();
    if rules.is_empty() || sessions.is_empty() {
        return Ok(hidden);
    }
    for session in sessions {
        if rules
            .allowed_interval(session.started_at, session.ended_at)
            .is_none()
        {
            hidden.insert(session.id.clone());
        }
    }
    let ids = sessions
        .iter()
        .map(|session| session.id.as_str())
        .collect::<Vec<_>>();
    let mut statement = conn.prepare(
        "SELECT a.id,a.occurred_at,a.ended_at,a.duration_seconds,a.app_name,a.window_title,
                a.url,a.page_title,a.search_query,a.browser_profile_id,a.source,a.is_bootstrap,
                e.session_id
         FROM work_session_events e JOIN activity_events a ON a.id=e.event_id
         WHERE e.session_id IN (SELECT value FROM json_each(?1))
           AND e.attribution<>'interruption'",
    )?;
    let rows = statement.query_map([serde_json::to_string(&ids)?], |row| {
        Ok((crate::db::map_activity(row)?, row.get::<_, String>(12)?))
    })?;
    for row in rows {
        let (event, session) = row?;
        if !hidden.contains(&session) && rules.matches_event(&event) {
            hidden.insert(session);
        }
    }
    let segment_ids = sessions
        .iter()
        .flat_map(|session| session.facts.segment_ids.iter().copied())
        .collect::<HashSet<_>>();
    if !segment_ids.is_empty() {
        let blocked = crate::screen_context::segments_by_id(
            conn,
            &segment_ids.into_iter().collect::<Vec<_>>(),
        )?
        .into_iter()
        .filter(|segment| !super::evidence::segment_allowed(segment, rules))
        .map(|segment| segment.id)
        .collect::<HashSet<_>>();
        for session in sessions {
            if session
                .facts
                .segment_ids
                .iter()
                .any(|id| blocked.contains(id))
            {
                hidden.insert(session.id.clone());
            }
        }
    }
    Ok(hidden)
}

/// Sessions of the projects with these keys that ended at or after `since`,
/// newest first, at most `limit`.
#[allow(dead_code)] // Read API for the understanding wave.
pub(crate) fn sessions_for_projects(
    db: &Database,
    keys: &[String],
    since: i64,
    limit: usize,
) -> AppResult<Vec<StoredSession>> {
    if keys.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let keys = serde_json::to_string(keys)?;
    allowed_sessions(
        db,
        &format!(
            "SELECT {SESSION_COLUMNS} FROM work_sessions
             WHERE project_key IN (SELECT value FROM json_each(?1)) AND ended_at >= ?2
             ORDER BY ended_at DESC, id"
        ),
        params![keys, since],
        limit,
    )
}

#[allow(dead_code)] // Read API for the summary and understanding waves.
pub(crate) fn session_by_id(db: &Database, id: &str) -> AppResult<Option<StoredSession>> {
    Ok(allowed_sessions(
        db,
        &format!("SELECT {SESSION_COLUMNS} FROM work_sessions WHERE id=?1"),
        [id],
        1,
    )?
    .into_iter()
    .next())
}

/// Sessions overlapping `[start, end]`, oldest first.
#[allow(dead_code)] // Read API for the understanding wave.
pub(crate) fn sessions_between(
    db: &Database,
    start: i64,
    end: i64,
) -> AppResult<Vec<StoredSession>> {
    allowed_sessions(
        db,
        &format!(
            "SELECT {SESSION_COLUMNS} FROM work_sessions
             WHERE ended_at >= ?1 AND started_at <= ?2 ORDER BY started_at, id"
        ),
        params![start, end],
        usize::MAX,
    )
}

/// The evidence links of one session, oldest event first.
#[allow(dead_code)] // Read API for the summary wave.
pub(crate) fn session_members(db: &Database, id: &str) -> AppResult<Vec<SessionMember>> {
    let conn = db.conn();
    let mut statement = conn.prepare(
        "SELECT e.event_id,e.attribution FROM work_session_events e
         LEFT JOIN activity_events a ON a.id=e.event_id
         WHERE e.session_id=?1 ORDER BY a.occurred_at, e.event_id",
    )?;
    let rows = statement.query_map([id], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    Ok(rows
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(|(event_id, attribution)| {
            Some(SessionMember {
                event_id,
                attribution: Attribution::parse(&attribution)?,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ActivityEvent, ActivitySource};

    /// 2026-12-21 10:00 UTC.
    const T: i64 = 1_798_538_400;
    const MIN: i64 = 60;

    fn event(
        id: i64,
        at: i64,
        seconds: i64,
        source: ActivitySource,
        app: &str,
        title: &str,
    ) -> ActivityEvent {
        ActivityEvent {
            id: Some(id),
            occurred_at: at,
            ended_at: Some(at + seconds),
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

    fn focus(id: i64, at: i64, seconds: i64, app: &str, title: &str) -> ActivityEvent {
        event(id, at, seconds, ActivitySource::AppFocus, app, title)
    }

    fn save(id: i64, at: i64, workspace: &str, path: &str) -> ActivityEvent {
        let mut save = event(
            id,
            at,
            0,
            ActivitySource::EditorHistory,
            "Code",
            &format!("{workspace} — {path}"),
        );
        save.page_title = Some(path.into());
        save
    }

    fn visit(id: i64, at: i64, title: &str, url: &str, query: Option<&str>) -> ActivityEvent {
        let mut visit = event(
            id,
            at,
            0,
            ActivitySource::ChromeHistory,
            "Google Chrome",
            title,
        );
        visit.page_title = Some(title.into());
        visit.url = Some(url.into());
        visit.search_query = query.map(Into::into);
        visit
    }

    fn tab(id: i64, at: i64, seconds: i64, title: &str, url: &str) -> ActivityEvent {
        let mut tab = event(
            id,
            at,
            seconds,
            ActivitySource::ChromeExtension,
            "Google Chrome",
            title,
        );
        tab.url = Some(url.into());
        tab
    }

    fn projects(names: &[&str]) -> Vec<Project> {
        names
            .iter()
            .map(|name| Project {
                name: name.to_string(),
                aliases: Vec::new(),
                ..Default::default()
            })
            .collect()
    }

    fn rebuild(events: Vec<ActivityEvent>, names: &[&str]) -> Vec<WorkSession> {
        let evidence = EvidenceSet::from_parts(events, Vec::new(), &Exclusions::default());
        reconstruct(&evidence, &projects(names), T + 86_400)
    }

    fn ids(session: &WorkSession, attribution: Attribution) -> Vec<i64> {
        session
            .members
            .iter()
            .filter(|member| member.attribution == attribution)
            .map(|member| member.event_id)
            .collect()
    }

    /// 10:02–10:35: editing collector.rs and permissions.rs in VS Code while
    /// searching and reading about macOS accessibility permissions in Chrome.
    fn research_morning() -> Vec<ActivityEvent> {
        vec![
            focus(1, T + 2 * MIN, 4 * MIN, "Code", "collector.rs — memoprism"),
            save(2, T + 6 * MIN, "memoprism", "src/collector.rs"),
            visit(
                3,
                T + 9 * MIN,
                "macOS accessibility permissions - Google Search",
                "https://www.google.com/search?q=macos+accessibility+permissions",
                Some("macOS accessibility permissions"),
            ),
            visit(
                4,
                T + 11 * MIN,
                "Accessibility | Apple Developer Documentation",
                "https://developer.apple.com/documentation/accessibility?lang=en",
                None,
            ),
            focus(
                5,
                T + 10 * MIN,
                8 * MIN,
                "Google Chrome",
                "Accessibility | Apple Developer Documentation - Google Chrome",
            ),
            focus(
                6,
                T + 18 * MIN,
                10 * MIN,
                "Code",
                "permissions.rs — memoprism",
            ),
            save(7, T + 30 * MIN, "memoprism", "src/permissions.rs"),
            save(8, T + 35 * MIN, "memoprism", "src/collector.rs"),
        ]
    }

    #[test]
    fn research_between_edits_forms_one_session() {
        let sessions = rebuild(research_morning(), &["Memoprism"]);
        assert_eq!(sessions.len(), 1, "{sessions:#?}");
        let session = &sessions[0];
        assert_eq!(session.project_key.as_deref(), Some("memoprism"));
        assert_eq!(session.project_name.as_deref(), Some("Memoprism"));
        assert_eq!(ids(session, Attribution::Direct), [1, 2, 6, 7, 8]);
        assert_eq!(ids(session, Attribution::Contextual), [3, 5, 4]);
        assert_eq!(session.event_count, 8);
        assert_eq!(
            (session.started_at, session.ended_at),
            (T + 2 * MIN, T + 35 * MIN)
        );
        assert_eq!(
            session.facts.headline,
            "Edited collector.rs and permissions.rs while researching macOS accessibility permissions (developer.apple.com)."
        );
        assert_eq!(session.facts.files[0].relative_path, "src/collector.rs");
        assert_eq!(session.facts.files[0].edit_count, 2);
        assert_eq!(session.facts.workspaces, ["memoprism"]);
        assert_eq!(
            session.facts.pages[0].url.as_deref(),
            Some("https://developer.apple.com/documentation/accessibility")
        );
        assert_eq!(session.facts.searches[0].event_ids, [3]);
        // Code 2–6 and 18–28, Chrome 10–18.
        assert_eq!(session.active_seconds, 22 * MIN);
        let serialized = serde_json::to_string(&session.facts).unwrap();
        assert!(!serialized.contains("q=macos"), "{serialized}");
    }

    #[test]
    fn interleaved_projects_in_the_same_apps_stay_apart() {
        let mut events = Vec::new();
        for step in 0..6 {
            let at = T + step * 5 * MIN;
            events.push(if step % 2 == 0 {
                focus(step + 1, at, 4 * MIN, "Code", "main.rs — memoprism")
            } else {
                focus(step + 1, at, 4 * MIN, "Code", "app.ts — orion")
            });
        }
        let sessions = rebuild(events, &["Memoprism", "Orion"]);
        let summary = sessions
            .iter()
            .map(|session| {
                (
                    session.project_key.clone(),
                    ids(session, Attribution::Direct),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            [
                (Some("memoprism".to_string()), vec![1, 3, 5]),
                (Some("orion".to_string()), vec![2, 4, 6]),
            ]
        );
        assert!(sessions
            .iter()
            .all(|session| ids(session, Attribution::Interruption).is_empty()));
    }

    #[test]
    fn a_short_unrelated_video_is_an_interruption_not_a_split() {
        let events = vec![
            focus(1, T, 10 * MIN, "Code", "main.rs — memoprism"),
            tab(
                2,
                T + 10 * MIN,
                5 * MIN,
                "lofi hip hop radio - YouTube",
                "https://www.youtube.com/watch?v=abc",
            ),
            focus(3, T + 15 * MIN, 10 * MIN, "Code", "main.rs — memoprism"),
        ];
        let sessions = rebuild(events, &["Memoprism"]);
        assert_eq!(sessions.len(), 1, "{sessions:#?}");
        assert_eq!(ids(&sessions[0], Attribution::Direct), [1, 3]);
        assert_eq!(ids(&sessions[0], Attribution::Interruption), [2]);
        assert_eq!(sessions[0].event_count, 2);
        assert_eq!(sessions[0].facts.interruption_seconds, 5 * MIN);
        assert!(sessions[0].facts.pages.is_empty());
        assert_eq!(sessions[0].active_seconds, 20 * MIN);
    }

    #[test]
    fn idle_gaps_over_thirty_minutes_and_nights_split_sessions() {
        let events = vec![
            focus(1, T, 10 * MIN, "Code", "main.rs — memoprism"),
            // 25 idle minutes: same session.
            focus(2, T + 35 * MIN, 5 * MIN, "Code", "main.rs — memoprism"),
            // 31 idle minutes after 10:40: a new session.
            focus(3, T + 71 * MIN, 5 * MIN, "Code", "lib.rs — memoprism"),
            // The next morning.
            focus(
                4,
                T + 86_400 - 60 * MIN,
                5 * MIN,
                "Code",
                "lib.rs — memoprism",
            ),
        ];
        let sessions = rebuild(events, &["Memoprism"]);
        let groups = sessions
            .iter()
            .map(|session| ids(session, Attribution::Direct))
            .collect::<Vec<_>>();
        assert_eq!(groups, [vec![1, 2], vec![3], vec![4]]);
        let unique = sessions
            .iter()
            .map(|session| &session.id)
            .collect::<HashSet<_>>();
        assert_eq!(unique.len(), 3);
    }

    #[test]
    fn unmatched_activity_far_from_projects_forms_unassigned_sessions() {
        let events = vec![
            focus(1, T, 10 * MIN, "Code", "main.rs — memoprism"),
            focus(2, T + 3 * 3_600, 10 * MIN, "Figma", "Brand refresh"),
        ];
        let sessions = rebuild(events, &["Memoprism"]);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[1].project_key, None);
        assert_eq!(sessions[1].facts.headline, "Used Figma for 10 min.");
        assert_ne!(sessions[0].id, sessions[1].id);
    }

    #[test]
    fn ids_are_stable_across_rebuilds_and_later_evidence() {
        let first = rebuild(research_morning(), &["Memoprism"]);
        let again = rebuild(research_morning(), &["Memoprism"]);
        assert_eq!(first, again);
        let mut more = research_morning();
        more.push(save(9, T + 40 * MIN, "memoprism", "src/lib.rs"));
        let extended = rebuild(more, &["Memoprism"]);
        assert_eq!(extended[0].id, first[0].id);
        assert_ne!(extended[0].input_hash, first[0].input_hash);
        assert_eq!(session_id(1), first[0].id);
    }

    #[test]
    fn ids_survive_a_rename_and_an_earlier_item_turning_contextual() {
        let events = || {
            vec![
                // Unmatched at first: the search names nothing of the project yet.
                visit(
                    1,
                    T,
                    "retry backoff jitter - Google Search",
                    "https://www.google.com/search?q=retry+backoff+jitter",
                    Some("retry backoff jitter"),
                ),
                focus(2, T + 2 * MIN, 10 * MIN, "Code", "retry.rs — memoprism"),
            ]
        };
        let before = rebuild(events(), &["Memoprism"]);
        let memoprism = before
            .iter()
            .find(|session| session.project_key.is_some())
            .unwrap();
        assert_eq!(ids(memoprism, Attribution::Direct), [2]);
        // The search joins once the project's own evidence mentions retries.
        let mut more = events();
        more.push(save(3, T + 6 * MIN, "memoprism", "src/retry_backoff.rs"));
        let after = rebuild(more, &["Memoprism"]);
        assert_eq!(after.len(), 1, "{after:#?}");
        assert_eq!(ids(&after[0], Attribution::Contextual), [1]);
        assert_eq!(
            after[0].id, memoprism.id,
            "anchored on the first direct event"
        );

        // A renamed project keeps ids and input hashes.
        let renamed = vec![Project {
            name: "Memoprism Desktop".into(),
            aliases: vec!["Memoprism".into()],
            ..Default::default()
        }];
        let evidence = EvidenceSet::from_parts(events(), Vec::new(), &Exclusions::default());
        let renamed = reconstruct(&evidence, &renamed, T + 86_400);
        let renamed = renamed
            .iter()
            .find(|session| session.project_key.is_some())
            .unwrap();
        assert_eq!(renamed.project_key.as_deref(), Some("memoprism desktop"));
        assert_eq!(
            (&renamed.id, &renamed.input_hash),
            (&memoprism.id, &memoprism.input_hash)
        );
    }

    #[test]
    fn a_rename_keeps_the_stored_summary() {
        let db = Database::in_memory().unwrap();
        let conn = db.conn();
        let first = rebuild(research_morning(), &["Memoprism"]);
        store(&conn, &first, 0, T).unwrap();
        conn.execute(
            "UPDATE work_sessions SET summary_status='done',summary_json='{}',summary_input_hash=input_hash",
            [],
        )
        .unwrap();
        let evidence =
            EvidenceSet::from_parts(research_morning(), Vec::new(), &Exclusions::default());
        let projects = vec![Project {
            name: "Memoprism Desktop".into(),
            aliases: vec!["Memoprism".into()],
            ..Default::default()
        }];
        let renamed = reconstruct(&evidence, &projects, T + 86_400);
        let counts = store(&conn, &renamed, 0, T + MIN).unwrap();
        assert_eq!((counts.updated, counts.inserted, counts.deleted), (1, 0, 0));
        let row: (String, String, Option<String>) = conn
            .query_row(
                "SELECT project_name,summary_status,summary_json FROM work_sessions",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            row,
            ("Memoprism Desktop".into(), "done".into(), Some("{}".into()))
        );
        // Unchanged evidence under the same name: nothing written.
        assert_eq!(store(&conn, &renamed, 0, T + 2 * MIN).unwrap().unchanged, 1);
    }

    #[test]
    fn contextual_reach_is_measured_from_the_projects_own_evidence() {
        let events = vec![
            focus(1, T, 10 * MIN, "Code", "retry.rs — orbit"),
            // 5 minutes after: joins through "retry".
            visit(
                2,
                T + 15 * MIN,
                "rust retry crate - Google Search",
                "https://www.google.com/search?q=rust+retry+crate",
                Some("rust retry crate"),
            ),
            // 14 minutes after the project's own evidence: shares words with
            // the search only, and must not chain through it.
            visit(
                3,
                T + 24 * MIN,
                "backoff crate docs - retry helpers",
                "https://docs.rs/backoff",
                None,
            ),
        ];
        let sessions = rebuild(events, &["Orbit"]);
        let orbit = sessions
            .iter()
            .find(|session| session.project_key.is_some())
            .unwrap();
        assert_eq!(ids(orbit, Attribution::Contextual), [2]);
        assert_eq!(orbit.ended_at, T + 15 * MIN);
        assert!(sessions.iter().any(
            |session| session.project_key.is_none() && ids(session, Attribution::Direct) == [3]
        ));
    }

    #[test]
    fn an_unrelated_search_on_the_same_engine_does_not_join() {
        let search = |id, at, title: &str, query: &str| {
            visit(
                id,
                at,
                title,
                &format!(
                    "https://www.google.com/search?q={}",
                    query.replace(' ', "+")
                ),
                Some(query),
            )
        };
        let events = vec![
            focus(1, T, 10 * MIN, "Code", "retry.rs — orbit"),
            search(
                2,
                T + 11 * MIN,
                "orbit retry crate - Google Search",
                "orbit retry crate",
            ),
            search(
                3,
                T + 12 * MIN,
                "pizza near station - Google Search",
                "pizza near station",
            ),
            focus(4, T + 14 * MIN, 10 * MIN, "Code", "retry.rs — orbit"),
        ];
        let sessions = rebuild(events, &["Orbit"]);
        assert_eq!(ids(&sessions[0], Attribution::Direct), [1, 2, 4]);
        assert_eq!(ids(&sessions[0], Attribution::Contextual), [0_i64; 0]);
        assert_eq!(ids(&sessions[0], Attribution::Interruption), [3]);
    }

    /// The project's session with the event `id` in it.
    fn session_with(sessions: &[WorkSession], id: i64) -> &WorkSession {
        sessions
            .iter()
            .find(|session| session.members.iter().any(|member| member.event_id == id))
            .unwrap()
    }

    #[test]
    fn an_evening_game_between_edits_is_not_project_work() {
        let page = |id, at, title: &str, url: &str| visit(id, at, title, url, None);
        let events = vec![
            focus(1, T, 6 * MIN, "Code", "next-env.d.ts — orbit"),
            focus(2, T + 7 * MIN, 13, "GeForceNOW", ""),
            focus(3, T + 8 * MIN, 11, "GeForceNOW", "GeForce NOW"),
            // Linking the accounts passes through a page without a title.
            page(4, T + 9 * MIN, "", "https://www.nvidia.com/gfn-steam-sync"),
            page(
                5,
                T + 10 * MIN,
                "GeForce NOW",
                "https://www.nvidia.com/gfn-steam-sync",
            ),
            page(
                6,
                T + 11 * MIN,
                "Steam：Counter-Strike 2",
                "https://store.steampowered.com/app/730",
            ),
            focus(7, T + 12 * MIN, 6, "Code", "next-env.d.ts — orbit"),
            focus(
                8,
                T + 13 * MIN,
                54 * MIN,
                "GeForceNOW",
                "GeForce NOW のCounter-Strike 2",
            ),
            focus(9, T + 72 * MIN, 5, "Code", "next-env.d.ts — orbit"),
        ];
        let sessions = rebuild(events, &["Orbit"]);
        let orbit = session_with(&sessions, 1);
        assert_eq!(ids(orbit, Attribution::Direct), [1, 7]);
        // The untitled page is taken for a pause in the work, and nothing else.
        assert_eq!(ids(orbit, Attribution::Contextual), [4]);
        assert_eq!(ids(orbit, Attribution::Interruption), [2, 3, 5, 6]);
        assert_eq!(orbit.active_seconds, 6 * MIN + 6);
        assert_eq!(session_with(&sessions, 8).project_key, None);
        // The game does not hold two sittings together either.
        assert_eq!(ids(session_with(&sessions, 9), Attribution::Direct), [9]);
    }

    #[test]
    fn a_game_joins_only_a_project_that_links_its_site() {
        let events = || {
            vec![
                focus(1, T, 10 * MIN, "Code", "store.md — one piece"),
                visit(
                    2,
                    T + 5 * MIN,
                    "ONE PIECE Odyssey on Steam",
                    "https://store.steampowered.com/app/814000",
                    None,
                ),
            ]
        };
        let sessions = rebuild(events(), &["One Piece"]);
        assert_eq!(ids(&sessions[0], Attribution::Interruption), [2]);
        // The browser window that holds the time has only the page's title.
        let mut played = events();
        played.push(focus(
            3,
            T + 6 * MIN,
            3 * MIN,
            "Google Chrome",
            "ONE PIECE Odyssey on Steam - Google Chrome",
        ));
        let sessions = rebuild(played, &["One Piece"]);
        assert_eq!(ids(&sessions[0], Attribution::Interruption), [2, 3]);
        let mut linked = projects(&["One Piece"]);
        linked[0].associations = vec![crate::projects::AssociationRule {
            kind: "domain".into(),
            value: "store.steampowered.com".into(),
            include: true,
        }];
        let evidence = EvidenceSet::from_parts(events(), Vec::new(), &Exclusions::default());
        let sessions = reconstruct(&evidence, &linked, T + 86_400);
        assert_eq!(ids(&sessions[0], Attribution::Direct), [1, 2]);
    }

    #[test]
    fn an_untitled_page_brings_in_nothing_else() {
        let events = vec![
            focus(1, T, 5 * MIN, "Code", "main.rs — orbit"),
            visit(2, T + 6 * MIN, "", "https://www.example.com/redirect", None),
            visit(
                3,
                T + 7 * MIN,
                "Garden furniture",
                "https://www.example.com/chairs",
                None,
            ),
            focus(4, T + 8 * MIN, MIN, "Notes", "Garden party"),
            focus(5, T + 10 * MIN, 5 * MIN, "Code", "main.rs — orbit"),
        ];
        let sessions = rebuild(events, &["Orbit"]);
        assert_eq!(ids(&sessions[0], Attribution::Contextual), [2]);
        assert_eq!(ids(&sessions[0], Attribution::Interruption), [3, 4]);
    }

    #[test]
    fn a_long_stretch_joins_only_by_the_projects_own_words() {
        // The search shares "retry" and brings in "backoff".
        let evening = |title: &str, minutes: i64| {
            vec![
                focus(1, T, 10 * MIN, "Code", "retry.rs — orbit"),
                visit(
                    2,
                    T + 11 * MIN,
                    "retry backoff - Google Search",
                    "https://www.google.com/search?q=retry+backoff",
                    Some("retry backoff"),
                ),
                focus(3, T + 12 * MIN, minutes * MIN, "Preview", title),
            ]
        };
        let joined = |title: &str, minutes: i64| {
            let sessions = rebuild(evening(title, minutes), &["Orbit"]);
            session_with(&sessions, 3).project_key.is_some()
        };
        assert!(joined("backoff.pdf", 5));
        assert!(!joined("backoff.pdf", 55));
        assert!(joined("retry strategies.pdf", 55));
    }

    #[test]
    fn the_name_of_a_video_site_joins_nothing() {
        // A work tool's name does: see the Greenhouse window below.
        let joined = |demo: ActivityEvent| {
            let events = vec![
                focus(1, T, 10 * MIN, "Code", "main.rs — orbit"),
                demo,
                focus(
                    3,
                    T + 12 * MIN,
                    55 * MIN,
                    "Google Chrome",
                    "Some film - YouTube",
                ),
            ];
            let sessions = rebuild(events, &["Orbit"]);
            session_with(&sessions, 3).project_key.is_some()
        };
        let title = "Orbit demo - YouTube";
        let url = "https://www.youtube.com/watch?v=abc";
        assert!(!joined(visit(2, T + 10 * MIN, title, url, None)));
        assert!(!joined(focus(2, T + 10 * MIN, MIN, "Google Chrome", title)));

        // The home page is not a pause between two edits either.
        let events = vec![
            focus(1, T, 10 * MIN, "Code", "main.rs — orbit"),
            focus(2, T + 10 * MIN, 5 * MIN, "Google Chrome", "(1) YouTube"),
            focus(3, T + 15 * MIN, 10 * MIN, "Code", "main.rs — orbit"),
        ];
        let sessions = rebuild(events, &["Orbit"]);
        assert_eq!(ids(&sessions[0], Attribution::Interruption), [2]);
    }

    #[test]
    fn org_words_and_bare_app_windows_do_not_join() {
        let events = vec![
            focus(1, T, 10 * MIN, "Code", "session.ts — ledger-api"),
            visit(
                2,
                T + 11 * MIN,
                "Login redirect loop · Issue #482 · acme/ledger-api",
                "https://github.com/acme/ledger-api/issues/482",
                None,
            ),
            focus(
                3,
                T + 13 * MIN,
                2 * MIN,
                "Slack",
                "#lunch-orders - Acme - Slack",
            ),
            focus(4, T + 15 * MIN, 90, "Messages", "Messages"),
            // Word-less but not an app's bare window: a fresh terminal.
            focus(5, T + 17 * MIN, MIN, "Terminal", ""),
            focus(6, T + 19 * MIN, 10 * MIN, "Code", "cookies.ts — ledger-api"),
        ];
        let sessions = rebuild(events, &["Ledger API"]);
        assert_eq!(sessions.len(), 1, "{sessions:#?}");
        assert_eq!(ids(&sessions[0], Attribution::Direct), [1, 2, 6]);
        assert_eq!(ids(&sessions[0], Attribution::Contextual), [5]);
        assert_eq!(ids(&sessions[0], Attribution::Interruption), [3, 4]);
    }

    #[test]
    fn words_common_across_the_day_do_not_join() {
        let mut events = vec![
            focus(1, T, 10 * MIN, "Code", "main.rs — memoprism"),
            save(2, T + 5 * MIN, "memoprism", "src/platform.rs"),
            // "platform" recurs all day away from the project.
            focus(3, T + 12 * MIN, 2 * MIN, "Slack", "platform channel"),
        ];
        for (step, id) in (10..13).enumerate() {
            let at = T + (3 + step as i64) * 3_600;
            events.push(focus(id, at, 5 * MIN, "Slack", "platform team"));
        }
        let sessions = rebuild(events, &["Memoprism"]);
        let memoprism = sessions
            .iter()
            .find(|session| session.project_key.is_some())
            .unwrap();
        assert!(
            ids(memoprism, Attribution::Contextual).is_empty(),
            "{memoprism:#?}"
        );
    }

    #[test]
    fn stems_and_site_names_join_related_evidence() {
        let events = vec![
            focus(
                1,
                T,
                20 * MIN,
                "Visual Studio Code",
                "billing-service — src/webhooks/stripe.ts",
            ),
            visit(
                2,
                T + 22 * MIN,
                "Check the webhook signatures | Stripe Documentation",
                "https://docs.stripe.com/webhooks/signature",
                None,
            ),
            visit(
                3,
                T + 24 * MIN,
                "BILL-208 Duplicate invoice events",
                "https://linear.app/acme/issue/BILL-208",
                None,
            ),
            visit(
                4,
                T + 2 * 3_600,
                "Founding Engineer — Hiring Pipeline — Greenhouse",
                "https://app.greenhouse.io/plans/4412/jobs",
                None,
            ),
            focus(
                5,
                T + 2 * 3_600 + 2 * MIN,
                10 * MIN,
                "Google Chrome",
                "Candidate scorecard: Priya N. — Greenhouse",
            ),
        ];
        let sessions = rebuild(events, &["Billing Service", "Hiring Pipeline"]);
        let contextual = sessions
            .iter()
            .filter(|session| session.project_key.is_some())
            .map(|session| ids(session, Attribution::Contextual))
            .collect::<Vec<_>>();
        assert_eq!(contextual, [vec![2, 3], vec![5]], "{sessions:#?}");
        assert_eq!(stem("webhooks"), stem("webhook"));
        assert_eq!(stem("billing"), "bill");
        assert_eq!(stem("invoices"), stem("invoice"));
        assert_eq!(stem("process"), "process");
    }

    #[test]
    fn excluded_evidence_never_reaches_sessions() {
        let settings = crate::models::Settings {
            excluded_apps: vec!["Slack".into()],
            excluded_domains: vec!["private.example".into()],
            ..Default::default()
        };
        let rules = Exclusions::from_settings(&settings);
        let events = vec![
            focus(1, T, 10 * MIN, "Code", "main.rs — memoprism"),
            focus(
                2,
                T + 10 * MIN,
                2 * MIN,
                "Slack",
                "memoprism launch — Slack",
            ),
            tab(
                3,
                T + 12 * MIN,
                2 * MIN,
                "Memoprism roadmap",
                "https://private.example/memoprism",
            ),
            focus(4, T + 14 * MIN, 5 * MIN, "Code", "main.rs — memoprism"),
        ];
        let evidence = EvidenceSet::from_parts(events, Vec::new(), &rules);
        let sessions = reconstruct(&evidence, &projects(&["Memoprism"]), T + 86_400);
        let members = sessions
            .iter()
            .flat_map(|session| session.members.iter().map(|member| member.event_id))
            .collect::<Vec<_>>();
        assert_eq!(members, [1, 4]);
        let text = format!("{sessions:?}");
        assert!(!text.contains("Slack") && !text.contains("private.example"));
    }

    #[test]
    fn stored_facts_naming_an_exclusion_are_hidden() {
        let sessions = rebuild(research_morning(), &["Memoprism"]);
        let facts = &sessions[0].facts;
        assert!(session_allowed(
            Some("Memoprism"),
            facts,
            &Exclusions::default()
        ));
        let rules = Exclusions::new(&[], &["developer.apple.com".into()], &[]);
        assert!(!session_allowed(Some("Memoprism"), facts, &rules));
        let rules = Exclusions::new(&["Google Chrome".into()], &[], &[]);
        assert!(!session_allowed(Some("Memoprism"), facts, &rules));
    }

    #[test]
    fn screen_segments_attach_only_to_the_project_on_screen() {
        let segment = |id: i64, start: i64, end: i64, app: &str, title: &str| {
            crate::screen_context::Segment {
                id,
                started_at: start,
                ended_at: end,
                apps: vec![app.into()],
                title: title.into(),
                summary: format!("{title}."),
                artifacts: Vec::new(),
                actions: Vec::new(),
            }
        };
        let events = vec![
            focus(1, T, 10 * MIN, "Code", "collector.rs — memoprism"),
            save(2, T + 5 * MIN, "memoprism", "src/collector.rs"),
            tab(
                3,
                T + 15 * MIN,
                10 * MIN,
                "Payroll run — Gusto",
                "https://app.gusto.com/payroll",
            ),
            focus(
                4,
                T + 26 * MIN,
                10 * MIN,
                "Code",
                "collector.rs — memoprism",
            ),
            save(5, T + 30 * MIN, "memoprism", "src/collector.rs"),
        ];
        let segments = vec![
            segment(
                10,
                T + 2 * MIN,
                T + 8 * MIN,
                "Code",
                "Editing the memoprism collector",
            ),
            segment(
                11,
                T + 16 * MIN,
                T + 24 * MIN,
                "Google Chrome",
                "Running payroll in Gusto",
            ),
        ];
        // Payroll is not a project here: its tab interrupts the Memoprism session.
        let evidence =
            EvidenceSet::from_parts(events.clone(), segments.clone(), &Exclusions::default());
        let sessions = reconstruct(&evidence, &projects(&["Memoprism"]), T + 86_400);
        let memoprism = sessions
            .iter()
            .find(|session| session.project_name.as_deref() == Some("Memoprism"))
            .unwrap();
        assert!(ids(memoprism, Attribution::Interruption).contains(&3));
        assert_eq!(memoprism.facts.segment_ids, vec![10]);
        // As a project of its own, Payroll gets its segment.
        let evidence = EvidenceSet::from_parts(events, segments, &Exclusions::default());
        let sessions = reconstruct(&evidence, &projects(&["Memoprism", "Payroll"]), T + 86_400);
        let segments_of = |name: &str| {
            sessions
                .iter()
                .filter(|session| session.project_name.as_deref() == Some(name))
                .flat_map(|session| session.facts.segment_ids.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(segments_of("Memoprism"), vec![10]);
        assert_eq!(segments_of("Payroll"), vec![11]);
    }

    #[test]
    fn a_segment_spanning_two_projects_in_one_app_attaches_to_neither() {
        let segment = |id: i64, start: i64, end: i64, title: &str| crate::screen_context::Segment {
            id,
            started_at: start,
            ended_at: end,
            apps: vec!["Code".into()],
            title: title.into(),
            summary: format!("{title}."),
            artifacts: Vec::new(),
            actions: Vec::new(),
        };
        let events = vec![
            focus(1, T, 10 * MIN, "Code", "collector.rs — memoprism"),
            save(2, T + 5 * MIN, "memoprism", "src/collector.rs"),
            focus(3, T + 10 * MIN, 10 * MIN, "Code", "ledger.py — payroll"),
            save(4, T + 15 * MIN, "payroll", "src/ledger.py"),
        ];
        let segments = vec![
            // Only Memoprism's window.
            segment(
                10,
                T + 2 * MIN,
                T + 8 * MIN,
                "Editing the memoprism collector",
            ),
            // Memoprism's window, then Payroll's.
            segment(11, T + 8 * MIN, T + 14 * MIN, "Switching editor windows"),
            // Only Payroll's window.
            segment(12, T + 12 * MIN, T + 18 * MIN, "Editing the payroll ledger"),
        ];
        let evidence = EvidenceSet::from_parts(events, segments, &Exclusions::default());
        let sessions = reconstruct(&evidence, &projects(&["Memoprism", "Payroll"]), T + 86_400);
        let segments_of = |name: &str| {
            sessions
                .iter()
                .filter(|session| session.project_name.as_deref() == Some(name))
                .flat_map(|session| session.facts.segment_ids.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(segments_of("Memoprism"), vec![10]);
        assert_eq!(segments_of("Payroll"), vec![12]);
    }
}
