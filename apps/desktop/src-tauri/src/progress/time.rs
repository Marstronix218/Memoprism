//! Foreground time per project, each second counted once.

use std::{
    cmp::Reverse,
    collections::{hash_map::Entry, BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use chrono::TimeZone;
use rusqlite::Connection;
use serde::Serialize;

use super::{
    classify::{self, FileKind, Place},
    deliverables::{catalog, own_words, version_in, Catalog, Piece, Saved},
    keyed_id,
    period::midnight,
    projects_in,
    report::spoken,
    snapshot::{self, Revision},
    Period, PeriodKey, ProjectRef, WorkType,
};
use crate::{
    agent::normalize::canonical_app_name,
    db::{map_activity, read_settings, Database},
    error::{AppError, AppResult},
    exclusions::{event_interval, same_app, Exclusions},
    intelligence::{
        dates::ACTIVITY_DAYS,
        evidence::{EvidenceItem, EvidenceKind, EvidenceSet},
        memory_store::tombstone_secret,
    },
    models::{ActivityEvent, ActivitySource, Settings},
    private_browsing::answers_when_allowed,
    projects::Project,
    threading::semantic_topics,
    work_threads::{attribute_some_events, normalized_words, EventTopics},
};

/// A stretch of one event that no other event claims, inside the period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Slice {
    pub event_id: i64,
    pub session_id: Option<String>,
    /// Active, suggested or archived project; `None` is unassigned.
    pub project_id: Option<String>,
    pub start: i64,
    pub end: i64,
    pub app: String,
    /// Cleaned title: no account, no local path.
    pub title: Option<String>,
    /// File named by the title ("Pricing v4.pdf").
    pub file_name: Option<String>,
    pub work_type: WorkType,
    /// `None` is "Other project work".
    pub deliverable_id: Option<String>,
    /// The user corrected this event's project, deliverable or work type.
    pub corrected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkTypeTime {
    pub work_type: WorkType,
    pub seconds: i64,
    pub previous_seconds: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeliverableTime {
    /// `None` is "Other project work".
    pub id: Option<String>,
    pub name: String,
    pub seconds: i64,
    pub previous_seconds: i64,
    /// The user named it.
    pub renamed: bool,
    /// Why this is a deliverable, for the user to check.
    pub why: Vec<String>,
    /// End of its last recorded time in either range.
    pub last_at: Option<i64>,
    /// Apps its time in the period was recorded in, most time first.
    pub apps: Vec<String>,
    /// Different versions ("v2", "v3") seen in the period; 0 when titles name
    /// none. "Other project work" is no one thing, so it has none.
    pub versions: usize,
}

/// Both breakdowns sum to `seconds`, and to `previous_seconds`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProjectTime {
    pub seconds: i64,
    pub previous_seconds: i64,
    /// Most time first; types without time in either range are left out.
    pub work_types: Vec<WorkTypeTime>,
    /// Most time first, "Other project work" last.
    pub deliverables: Vec<DeliverableTime>,
    /// End of the project's last recorded time in the period.
    pub last_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Comparison {
    Full,
    /// Part of the earlier range has no recording Memoprism can vouch for.
    Partial,
    /// Nothing to compare with: do not show a difference.
    Unavailable,
}

/// What the totals may be missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Coverage {
    /// First retained foreground event, if any.
    pub recorded_since: Option<i64>,
    pub collection_enabled: bool,
    /// Seconds of the period with capture paused or collection off.
    pub paused_seconds: i64,
    pub previous_paused_seconds: i64,
    /// Local days of the period (as their first second) with no recording at
    /// all before today, from the first retained event on.
    pub empty_days: Vec<i64>,
    pub comparison: Comparison,
    /// Why the comparison is not full, in one sentence.
    pub comparison_note: Option<String>,
    /// Foreground time was recorded, but no window title: Accessibility
    /// permission is likely missing and most work cannot be matched.
    pub titles_missing: bool,
    /// Browsers whose latest windows mostly have no title, though they could
    /// say that a window is not private: Automation permission is likely off.
    pub untitled_browsers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TimeReport {
    pub period: Period,
    /// By project id: every project with time in either range.
    pub projects: BTreeMap<String, ProjectTime>,
    pub unassigned_seconds: i64,
    pub previous_unassigned_seconds: i64,
    /// Current period only, oldest first, never overlapping.
    pub slices: Vec<Slice>,
    pub coverage: Coverage,
}

/// Consecutive slices of the same work, as the user corrects them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TimeBlock {
    /// Stable while its first event is: a hash of that event id.
    pub id: String,
    pub event_ids: Vec<i64>,
    pub start: i64,
    pub end: i64,
    /// Counted seconds; at most `end - start`.
    pub seconds: i64,
    pub title: Option<String>,
    pub app: String,
    pub work_type: WorkType,
    pub deliverable_id: Option<String>,
    pub deliverable_name: Option<String>,
    pub corrected: bool,
}

/// What time without a deliverable is called.
pub(super) const OTHER_WORK: &str = "Other project work";
/// Time away that ends a sitting: what follows is another one.
pub(super) const SITTING_GAP_SECONDS: i64 = 5 * 60;
/// Other work this short inside a sitting does not split it.
const GLANCE_SECONDS: i64 = 60;
/// Suggestions rest on everything retained. Activity is kept
/// [`ACTIVITY_DAYS`]; a day more covers a clock change.
pub(super) const EVIDENCE_SECONDS: i64 = (ACTIVITY_DAYS + 1) * 86_400;
/// A paused or switched-off share of either range (one in this many seconds)
/// that makes the comparison partial: about a working day of a week.
const PAUSED_SHARE: i64 = 20;
/// Untitled time that says window titles cannot be read.
const UNTITLED_SECONDS: i64 = 5 * 60;
/// How much of a browser's latest time decides whether its titles are missing.
const BROWSER_SAMPLE_SECONDS: i64 = 30 * 60;

// ---------------------------------------------------------------- reading

/// One recorded, allowed event with the work it belongs to. Its texts are
/// shared with the other events that have the same ones.
#[derive(Debug, Clone)]
struct Recording {
    id: i64,
    start: i64,
    end: i64,
    app: Arc<str>,
    focus: bool,
    title: Option<Arc<str>>,
    file: Option<Arc<(String, FileKind)>>,
    /// The version its title names, when it belongs to a deliverable.
    version: Option<Arc<str>>,
    place: Place,
    session_id: Option<Arc<str>>,
    /// Index into [`Recorded::projects`].
    project: Option<usize>,
    /// The user said which project it belongs to, or that it has none.
    explicit: bool,
    direct: bool,
    /// The user's deliverable for it; `Some(None)` is none.
    said: Option<Option<String>>,
    work_type: WorkType,
    deliverable_id: Option<String>,
    corrected: bool,
}

impl Recording {
    /// Who a second belongs to when several events cover it; the highest wins.
    fn rank(&self) -> Rank {
        let attribution = match (self.explicit || self.project.is_some(), self.direct) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => 2,
        };
        (
            self.explicit,
            self.focus,
            attribution,
            self.start,
            Reverse(self.id),
        )
    }
}

type Rank = (bool, bool, u8, i64, Reverse<i64>);

/// Everything retained, matched to projects and deliverables. Independent of
/// the range on screen, so a deliverable is the same one in all of them.
#[derive(Debug, Default)]
pub(super) struct Recorded {
    projects: Vec<ProjectRef>,
    /// Oldest first.
    events: Vec<Recording>,
    /// By index into `projects`.
    deliverables: HashMap<usize, Catalog>,
    /// Every stored foreground interval, also what is excluded by now: that
    /// something was recorded, not what.
    pub(super) intervals: Vec<(i64, i64)>,
    /// Start, seconds, app and whether it has a title, of allowed focus
    /// events. Browsers are kept apart: their titles are withheld on purpose
    /// when a window may be private.
    titled: Vec<(i64, i64, Arc<str>, bool)>,
    /// The same of the browsers that say whether a window is private.
    browsers: Vec<(i64, i64, Arc<str>, bool)>,
}

/// A work session as stored.
#[derive(Debug, Default)]
struct Session {
    id: Arc<str>,
    key: Option<String>,
    /// A moved session: its project, or none.
    moved: Option<Option<String>>,
}

/// An event's session, if it belongs to one, and whether it matched itself.
type Member = (Arc<Session>, bool);

/// An event's corrections as stored.
#[derive(Debug, Default)]
struct Said {
    /// A corrected event: its project, or none.
    project: Option<Option<String>>,
    said: Option<Option<String>>,
    work_type: Option<WorkType>,
}

impl Said {
    fn is_anything(&self) -> bool {
        self.project.is_some() || self.said.is_some() || self.work_type.is_some()
    }
}

/// What [`resolve`] needs from the database, so that the lock is released
/// before the work.
pub(super) struct Stored {
    now: i64,
    rules: Exclusions,
    projects: Vec<ProjectRef>,
    archived: Vec<Project>,
    events: Vec<ActivityEvent>,
    /// By event id, like `said`: most events have a session, few a correction.
    members: HashMap<i64, Member>,
    said: HashMap<i64, Said>,
    saved: Saved,
    secret: String,
}

/// Events that take time and overlap `[?1, ?2)`, with their corrections.
/// Nearly everything stored is in range, so it is read in the order it is
/// stored in: an index would only add a lookup and a sort.
const EVENTS_SQL: &str = "
  SELECT a.id,a.occurred_at,a.ended_at,a.duration_seconds,a.app_name,a.window_title,a.url,
         a.page_title,a.search_query,a.browser_profile_id,a.source,a.is_bootstrap,
         COALESCE(c.project_set,0),c.project_id,COALESCE(c.deliverable_set,0),c.deliverable_id,c.work_type
  FROM activity_events a NOT INDEXED
  LEFT JOIN activity_corrections c ON c.event_id=a.id
  WHERE a.source IN ('app_focus','chrome_extension') AND a.occurred_at<?2
    AND COALESCE(a.ended_at,a.occurred_at+MAX(a.duration_seconds,0))>?1
  ORDER BY a.id";

/// The session each event belongs to. An interruption belongs to none. An
/// event in more than one session counts for the one that knows most. Read
/// session by session, so each is only made once.
fn members(conn: &Connection) -> AppResult<HashMap<i64, Member>> {
    let mut statement = conn.prepare(
        "SELECT s.id,e.event_id,e.attribution='direct',s.project_key,o.session_id IS NOT NULL,
                o.project_id
         FROM work_sessions s
         LEFT JOIN work_session_overrides o ON o.session_id=s.id
         CROSS JOIN work_session_events e ON e.session_id=s.id
         WHERE e.attribution<>'interruption'",
    )?;
    let mut rows = statement.query([])?;
    let mut members: HashMap<i64, Member> = HashMap::new();
    let mut last: Option<Arc<Session>> = None;
    let order = |(session, direct): &Member| (session.key.is_none(), !direct, session.id.clone());
    while let Some(row) = rows.next()? {
        let id = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
        let session = match last.take().filter(|session| *session.id == *id) {
            Some(session) => session,
            None => Arc::new(Session {
                id: id.into(),
                key: row.get(3)?,
                moved: if row.get(4)? { Some(row.get(5)?) } else { None },
            }),
        };
        last = Some(session.clone());
        let member = (session, row.get(2)?);
        match members.entry(row.get(1)?) {
            Entry::Vacant(entry) => {
                entry.insert(member);
            }
            Entry::Occupied(mut entry) if order(&member) < order(entry.get()) => {
                entry.insert(member);
            }
            Entry::Occupied(_) => {}
        }
    }
    Ok(members)
}

/// Everything that takes time after `from`, with what it is matched to.
pub(super) fn read(conn: &Connection, from: i64, now: i64) -> AppResult<Stored> {
    let rules = Exclusions::from_settings(&read_settings(conn)?);
    let projects = projects_in(conn)?;
    let archived = if projects
        .iter()
        .any(|project| project.lifecycle == "archived")
    {
        crate::project_registry::entries_in(conn)?
            .into_iter()
            .filter(|entry| entry.status == "archived" && !rules.mentions_excluded(&entry.name))
            .map(|entry| Project {
                id: entry.id,
                name: entry.name,
                aliases: entry.aliases,
                associations: entry.associations,
                ..Default::default()
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut events: Vec<ActivityEvent> = Vec::new();
    let mut said = HashMap::new();
    {
        let mut statement = conn.prepare(EVENTS_SQL)?;
        let mut rows = statement.query([from, now])?;
        while let Some(row) = rows.next()? {
            events.push(map_activity(row)?);
            let answer = |set: usize| -> rusqlite::Result<Option<Option<String>>> {
                Ok(if row.get(set)? {
                    Some(row.get(set + 1)?)
                } else {
                    None
                })
            };
            let corrected = Said {
                project: answer(12)?,
                said: answer(14)?,
                work_type: row
                    .get::<_, Option<String>>(16)?
                    .and_then(|value| WorkType::parse(&value)),
            };
            if corrected.is_anything() {
                said.insert(row.get(0)?, corrected);
            }
        }
    }
    Ok(Stored {
        now,
        saved: Saved::read(conn, &rules)?,
        secret: tombstone_secret(conn)?,
        rules,
        projects,
        archived,
        events,
        members: members(conn)?,
        said,
    })
}

/// What a change to recorded time is about.
#[derive(Debug, Clone, Copy)]
pub(super) struct Scope<'a> {
    /// The project whose deliverables it chooses from; `None` is the one
    /// `events` belong to.
    pub project: Option<&'a str>,
    pub events: &'a [i64],
}

/// [`recording`] on `conn`, inside the transaction that rests on it. Others
/// wait for that, so only `scope` is matched: its events, its project and
/// the deliverables of that one are as in the whole recording.
pub(super) fn recorded(conn: &Connection, now: i64, scope: Scope) -> AppResult<Recorded> {
    let stored = read(conn, now - EVIDENCE_SECONDS, now)?;
    Ok(resolve_only(stored, Some(scope)))
}

/// What one kind of window says about the work in it. The same app shows the
/// same title for many events, so each is only looked at once.
struct Seen {
    app: Arc<str>,
    browser: bool,
    /// `None` also when it names something excluded.
    title: Option<Arc<str>>,
    file: Option<Arc<(String, FileKind)>>,
    file_kind: Option<FileKind>,
    place: Place,
    /// By project, whose own name says nothing about the kind of work.
    work_types: HashMap<Option<usize>, WorkType>,
}

/// What [`Seen`] depends on: app, title, page and whether it is a search.
type Window<'a> = (&'a str, Option<&'a str>, Option<&'a str>, bool);

fn window(item: &EvidenceItem) -> Window<'_> {
    (
        &item.app,
        item.title.as_deref(),
        item.url.as_deref(),
        item.kind == EvidenceKind::Search,
    )
}

impl Seen {
    fn new(item: &EvidenceItem, rules: &Exclusions) -> Self {
        let place = classify::place(item);
        let title = item
            .title
            .as_deref()
            .filter(|title| !rules.mentions_excluded(title));
        let file = item
            .title
            .as_deref()
            .and_then(|title| classify::file_in(title, place));
        Self {
            app: item.app.as_str().into(),
            browser: classify::is_browser(&item.app),
            title: title.map(Arc::from),
            file_kind: file.as_ref().map(|(_, kind)| *kind),
            file: file.filter(|_| title.is_some()).map(Arc::new),
            place,
            work_types: HashMap::new(),
        }
    }
}

/// What [`EvidenceSet::from_parts`] finds events to be about, as far as it
/// matches projects. Those read here are never files or commits, which would
/// have their workspace.
fn topics(events: &[ActivityEvent], rules: &Exclusions) -> Vec<EventTopics> {
    let semantic = semantic_topics(events);
    let mut allowed: HashMap<&str, bool> = HashMap::new();
    events
        .iter()
        .map(|event| {
            let topic = event.id.and_then(|id| semantic.get(&id)).filter(|topic| {
                *allowed
                    .entry(topic)
                    .or_insert_with(|| !rules.mentions_excluded(topic))
            });
            EventTopics {
                display: None,
                matchable: topic.cloned(),
            }
        })
        .collect()
}

/// Matches what was read to projects and deliverables. Needs no database.
pub(super) fn resolve(stored: Stored) -> Recorded {
    resolve_only(stored, None)
}

fn resolve_only(stored: Stored, scope: Option<Scope>) -> Recorded {
    let Stored {
        now,
        rules,
        projects,
        archived,
        events,
        members: in_sessions,
        said: corrections,
        saved,
        secret,
    } = stored;
    let mut events = events;
    let intervals = events.iter().map(event_interval).collect();

    let by_id = projects
        .iter()
        .enumerate()
        .map(|(index, project)| (project.id.as_str(), index))
        .collect::<HashMap<_, _>>();
    let mut by_key: HashMap<&str, usize> = HashMap::new();
    for (index, project) in projects.iter().enumerate() {
        for key in &project.keys {
            by_key.entry(key).or_insert(index);
        }
    }
    let project_of = |event: i64| {
        let session = in_sessions.get(&event).map(|(session, _)| session);
        // The user's word comes first, for one event before its session, and
        // also for a project archived since.
        let answer = [
            corrections
                .get(&event)
                .and_then(|corrected| corrected.project.as_ref()),
            session.and_then(|session| session.moved.as_ref()),
        ]
        .into_iter()
        .flatten()
        .find_map(|answer| match answer {
            None => Some(None),
            Some(id) => by_id.get(id.as_str()).map(|index| Some(*index)),
        });
        let in_session = session
            .and_then(|session| by_key.get(session.key.as_deref()?))
            .copied();
        (answer, in_session)
    };
    let open = |event: &ActivityEvent| {
        event
            .id
            .is_some_and(|id| matches!(project_of(id), (None, None)))
    };
    let chosen = |event: &ActivityEvent| {
        let id = event.id.unwrap_or_default();
        scope.is_some_and(|scope| scope.events.contains(&id))
    };
    // The one project to look at, unless that takes matching to say.
    let only = scope.and_then(|scope| match scope.project {
        Some(id) => by_id.get(id).copied(),
        None => {
            let (answer, in_session) = project_of(*scope.events.first()?);
            answer.unwrap_or(in_session)
        }
    });
    if let Some(only) = only {
        // Pages stay: what their site adds to every title is learned from them.
        events.retain(|event| {
            let (answer, in_session) = project_of(event.id.unwrap_or_default());
            event.url.is_some() || chosen(event) || answer.unwrap_or(in_session) == Some(only)
        });
    }
    let set = EvidenceSet::without_topics(events, &rules);
    // Sessions leave the work of archived projects unassigned. It still is
    // that project's, so its own words claim it here, and nothing else's.
    // Only that needs to know what the events are about.
    let archived_match = if archived.is_empty() || only.is_some() || !set.events.iter().any(open) {
        vec![None; set.events.len()]
    } else {
        let topics = topics(&set.events, &rules);
        attribute_some_events(&set.events, &topics, &archived, open)
    };

    let mut seen: HashMap<Window<'_>, Seen> = HashMap::new();
    let own = projects.iter().map(own_words).collect::<Vec<_>>();
    let nobody = HashSet::new();
    let unsaid = Said::default();
    let mut titled = Vec::new();
    let mut browsers = Vec::new();
    let mut events = Vec::with_capacity(set.items.len());
    for ((item, event), in_archived) in set.items.iter().zip(&set.events).zip(archived_match) {
        let seen = seen
            .entry(window(item))
            .or_insert_with(|| Seen::new(item, &rules));
        let focus = event.source == ActivitySource::AppFocus;
        let end = item.ended_at.min(now);
        if focus && (!seen.browser || answers_when_allowed(&seen.app)) {
            let has_title = [&event.window_title, &event.page_title]
                .into_iter()
                .flatten()
                .any(|title| !title.trim().is_empty());
            let list = if seen.browser {
                &mut browsers
            } else {
                &mut titled
            };
            list.push((
                item.occurred_at,
                end - item.occurred_at,
                seen.app.clone(),
                has_title,
            ));
        }
        let (answer, in_session) = project_of(item.event_id);
        let corrected = corrections.get(&item.event_id).unwrap_or(&unsaid);
        let member = in_sessions.get(&item.event_id);
        let in_archived = in_archived
            .and_then(|found| by_id.get(archived[found].id.as_str()))
            .copied();
        let project = answer.unwrap_or_else(|| in_session.or(in_archived));
        let work_type = corrected.work_type.unwrap_or_else(|| {
            *seen.work_types.entry(project).or_insert_with(|| {
                let own = project.map_or(&nobody, |project| &own[project]);
                classify::work_type(seen.place, seen.file_kind, item.title.as_deref(), own)
            })
        });
        events.push(Recording {
            id: item.event_id,
            start: item.occurred_at,
            end,
            app: seen.app.clone(),
            focus,
            title: seen.title.clone(),
            file: seen.file.clone(),
            version: None,
            place: seen.place,
            session_id: member.map(|(session, _)| session.id.clone()),
            project,
            explicit: answer.is_some(),
            direct: answer.is_some()
                || in_session.is_none()
                || member.is_some_and(|(_, direct)| *direct),
            corrected: answer.is_some()
                || corrected.said.is_some()
                || corrected.work_type.is_some(),
            said: corrected.said.clone(),
            work_type,
            deliverable_id: None,
        });
    }
    drop(seen);
    drop(set);

    let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, event) in events.iter().enumerate() {
        let project = event.project.filter(|_| event.end > event.start);
        if let Some(project) = project.filter(|project| only.is_none_or(|only| only == *project)) {
            members.entry(project).or_default().push(index);
        }
    }
    let mut deliverables = HashMap::new();
    for (project, members) in members {
        let pieces = members
            .iter()
            .map(|&index| {
                let event = &events[index];
                Piece {
                    title: event.title.as_deref(),
                    file: event.file.as_deref(),
                    app: &event.app,
                    place: event.place,
                    start: event.start,
                    end: event.end,
                    said: event.said.as_ref().map(Option::as_deref),
                    counts: event.end > now - EVIDENCE_SECONDS,
                }
            })
            .collect::<Vec<_>>();
        let others = projects
            .iter()
            .enumerate()
            // A suggestion may be named after a deliverable; nobody accepted it.
            .filter(|(index, other)| *index != project && other.lifecycle != "suggested")
            .flat_map(|(_, other)| other.keys.iter().map(String::as_str))
            .collect::<Vec<_>>();
        let mut catalog = catalog(&projects[project], &others, &pieces, &saved, &secret);
        let assigned = std::mem::take(&mut catalog.assigned);
        for (index, id) in members.into_iter().zip(assigned) {
            events[index].deliverable_id = id;
        }
        deliverables.insert(project, catalog);
    }
    let mut versions: HashMap<Arc<str>, Option<Arc<str>>> = HashMap::new();
    for event in events
        .iter_mut()
        .filter(|event| event.deliverable_id.is_some())
    {
        if let Some(title) = &event.title {
            let version = versions.entry(title.clone());
            event.version = version
                .or_insert_with(|| version_in(title).map(Arc::from))
                .clone();
        }
    }
    // Named ahead of any time, or its time is gone by now.
    for (index, project) in projects.iter().enumerate() {
        deliverables
            .entry(index)
            .or_insert_with(|| catalog(project, &[], &[], &saved, &secret));
    }
    Recorded {
        projects,
        events,
        deliverables,
        intervals,
        titled,
        browsers,
    }
}

impl Recorded {
    pub(super) fn find_project(&self, id: &str) -> Option<&ProjectRef> {
        self.projects.iter().find(|project| project.id == id)
    }

    fn catalog(&self, project: &str) -> Option<(&ProjectRef, &Catalog)> {
        let index = self.projects.iter().position(|known| known.id == project)?;
        Some((&self.projects[index], self.deliverables.get(&index)?))
    }

    pub(super) fn has_deliverable(&self, project: &str, id: &str) -> bool {
        self.catalog(project)
            .is_some_and(|(_, catalog)| catalog.known.contains_key(id))
    }

    /// See [`Catalog::named`].
    pub(super) fn deliverables_named(&self, project: &str, name: &str) -> Vec<(String, String)> {
        self.catalog(project)
            .map(|(project, catalog)| catalog.named(project, name))
            .unwrap_or_default()
    }

    /// The one project all of `events` belong to, if they have one.
    pub(super) fn project_of(&self, events: &[i64]) -> AppResult<Option<String>> {
        let mut found = self
            .events
            .iter()
            .filter(|event| events.binary_search(&event.id).is_ok())
            .map(|event| event.project)
            .collect::<Vec<_>>();
        found.sort_unstable();
        found.dedup();
        match found[..] {
            [project] => Ok(project.map(|index| self.projects[index].id.clone())),
            [] => Err(AppError::InvalidInput(
                "Some of this time is no longer recorded. Refresh and try again.".into(),
            )),
            _ => Err(AppError::InvalidInput(
                "This time belongs to more than one project. Choose one first.".into(),
            )),
        }
    }
}

// -------------------------------------------------------------- measuring

/// Gives every second of `[from, to)` to one event: `(index, start, end)`,
/// oldest first. A sweep over starts and ends, O(n log n).
fn claimed(events: &[Recording], from: i64, to: i64) -> Vec<(usize, i64, i64)> {
    let browser = |event: &Recording| canonical_app_name(&event.app).to_lowercase();
    let mut bounds = Vec::new();
    for (index, event) in events.iter().enumerate() {
        let (start, end) = (event.start.max(from), event.end.min(to));
        if start < end {
            bounds.push((start, true, index));
            bounds.push((end, false, index));
        }
    }
    bounds.sort_unstable();
    let mut open: BTreeSet<(Rank, usize)> = BTreeSet::new();
    // Live tabs of each browser: they say what its own window cannot.
    let mut tabs: HashMap<String, BTreeSet<(Rank, usize)>> = HashMap::new();
    let mut slices: Vec<(usize, i64, i64)> = Vec::new();
    let mut at = 0;
    while at < bounds.len() {
        let time = bounds[at].0;
        while let Some(&(_, starts, index)) = bounds.get(at).filter(|bound| bound.0 == time) {
            let event = &events[index];
            let entry = (event.rank(), index);
            for set in [
                Some(&mut open),
                (!event.focus).then(|| tabs.entry(browser(event)).or_default()),
            ]
            .into_iter()
            .flatten()
            {
                if starts {
                    set.insert(entry);
                } else {
                    set.remove(&entry);
                }
            }
            at += 1;
        }
        let (Some(&(_, mut winner)), Some(&(next, ..))) = (open.last(), bounds.get(at)) else {
            continue;
        };
        let event = &events[winner];
        if event.focus && !event.explicit && event.project.is_none() && !tabs.is_empty() {
            if let Some((_, tab)) = tabs.get(&browser(event)).and_then(BTreeSet::last) {
                winner = *tab;
            }
        }
        match slices.last_mut() {
            Some((index, _, end)) if *index == winner && *end == time => *end = next,
            _ => slices.push((winner, time, next)),
        }
    }
    slices
}

/// Seconds in the period, seconds in the earlier range, last end.
#[derive(Debug, Clone, Copy, Default)]
struct Sum {
    now: i64,
    before: i64,
    last_at: Option<i64>,
}

impl Sum {
    fn add(&mut self, seconds: i64, end: i64, current: bool) {
        if current {
            self.now += seconds;
        } else {
            self.before += seconds;
        }
        self.last_at = self.last_at.max(Some(end));
    }
}

/// What a deliverable's time in the period was spent in.
#[derive(Default)]
struct MadeIn<'a> {
    apps: HashMap<&'a str, i64>,
    versions: HashSet<&'a str>,
}

/// Time over the local range `range`, from the one recording every view of
/// this state of the database shares. Never call it holding the connection.
pub(crate) fn shared(db: &Database, range: PeriodKey, now: i64) -> AppResult<Arc<TimeReport>> {
    Ok(snapshot::measured(db, now)?.report(range))
}

/// Everything retained, matched to projects and deliverables, and the state
/// of the database it is from. A change that rests on it is made in a later
/// transaction, once [`Revision::is_current`] says so there.
pub(super) fn recording(db: &Database, now: i64) -> AppResult<(Arc<Recorded>, Revision)> {
    let snapshot = snapshot::measured(db, now)?;
    Ok((snapshot.recorded.clone(), snapshot.revision))
}

/// Measures both ranges of `period` on their own: what [`shared`] has to
/// agree with.
#[cfg(test)]
pub(crate) fn measure(db: &Database, period: &Period, now: i64) -> AppResult<TimeReport> {
    let from = period.previous_start.min(now - EVIDENCE_SECONDS);
    let (stored, settings) = {
        let conn = db.conn();
        (read(&conn, from, now)?, read_settings(&conn)?)
    };
    Ok(report(&resolve(stored), &settings, period, now))
}

/// Both ranges of `period`, out of everything recorded.
pub(super) fn report(
    recorded: &Recorded,
    settings: &Settings,
    period: &Period,
    now: i64,
) -> TimeReport {
    let end = period.end.min(now);
    let coverage = coverage(recorded, settings, period, now, &chrono::Local);

    let current = claimed(&recorded.events, period.start, end);
    let previous = claimed(
        &recorded.events,
        period.previous_start,
        period.previous_end.min(end),
    );
    let mut unassigned = Sum::default();
    let mut totals: BTreeMap<usize, Sum> = BTreeMap::new();
    let mut last_at: HashMap<usize, i64> = HashMap::new();
    let mut work_types: BTreeMap<(usize, WorkType), Sum> = BTreeMap::new();
    let mut deliverables: BTreeMap<(usize, Option<&str>), Sum> = BTreeMap::new();
    let mut made_in: HashMap<(usize, Option<&str>), MadeIn> = HashMap::new();
    for (slices, is_current) in [(&current, true), (&previous, false)] {
        for &(index, start, end) in slices {
            let event = &recorded.events[index];
            let seconds = end - start;
            let Some(project) = event.project else {
                unassigned.add(seconds, end, is_current);
                continue;
            };
            totals
                .entry(project)
                .or_default()
                .add(seconds, end, is_current);
            if is_current {
                last_at.insert(project, end);
            }
            work_types
                .entry((project, event.work_type))
                .or_default()
                .add(seconds, end, is_current);
            deliverables
                .entry((project, event.deliverable_id.as_deref()))
                .or_default()
                .add(seconds, end, is_current);
            if is_current {
                let made = made_in
                    .entry((project, event.deliverable_id.as_deref()))
                    .or_default();
                *made.apps.entry(&event.app).or_default() += seconds;
                made.versions.extend(event.version.as_deref());
            }
        }
    }
    let mut projects: BTreeMap<String, ProjectTime> = BTreeMap::new();
    for (&project, sum) in &totals {
        let mut types = work_types
            .range((project, WorkType::Design)..=(project, WorkType::Unclassified))
            .map(|((_, work_type), sum)| WorkTypeTime {
                work_type: *work_type,
                seconds: sum.now,
                previous_seconds: sum.before,
            })
            .collect::<Vec<_>>();
        types.sort_by_key(|time| (Reverse(time.seconds), Reverse(time.previous_seconds)));
        let known = recorded.deliverables.get(&project);
        let mut made = deliverables
            .iter()
            .filter(|((owner, _), _)| *owner == project)
            .map(|((_, id), sum)| {
                let known = id.and_then(|id| known?.known.get(id));
                let made = made_in.remove(&(project, *id)).unwrap_or_default();
                let mut apps = made.apps.into_iter().collect::<Vec<_>>();
                apps.sort_by_key(|&(app, seconds)| (Reverse(seconds), app));
                DeliverableTime {
                    id: id.map(str::to_string),
                    name: known.map_or_else(|| OTHER_WORK.into(), |known| known.name.clone()),
                    seconds: sum.now,
                    previous_seconds: sum.before,
                    renamed: known.is_some_and(|known| known.renamed),
                    why: known.map(|known| known.why.clone()).unwrap_or_default(),
                    last_at: sum.last_at,
                    apps: apps.into_iter().map(|(app, _)| app.to_string()).collect(),
                    versions: id.map_or(0, |_| made.versions.len()),
                }
            })
            .collect::<Vec<_>>();
        made.sort_by(|left, right| {
            (left.id.is_none(), right.seconds, right.previous_seconds)
                .cmp(&(right.id.is_none(), left.seconds, left.previous_seconds))
                .then_with(|| (&left.name, &left.id).cmp(&(&right.name, &right.id)))
        });
        projects.insert(
            recorded.projects[project].id.clone(),
            ProjectTime {
                seconds: sum.now,
                previous_seconds: sum.before,
                work_types: types,
                deliverables: made,
                last_at: last_at.get(&project).copied(),
            },
        );
    }
    let slices = current
        .into_iter()
        .map(|(index, start, end)| {
            let event = &recorded.events[index];
            Slice {
                event_id: event.id,
                session_id: event.session_id.as_deref().map(str::to_string),
                project_id: event
                    .project
                    .map(|project| recorded.projects[project].id.clone()),
                start,
                end,
                app: event.app.to_string(),
                title: event
                    .title
                    .as_deref()
                    .map(|title| without_app(title, &event.app)),
                file_name: event.file.as_ref().map(|file| file.0.clone()),
                work_type: event.work_type,
                deliverable_id: event.deliverable_id.clone(),
                corrected: event.corrected,
            }
        })
        .collect();
    TimeReport {
        period: *period,
        projects,
        unassigned_seconds: unassigned.now,
        previous_unassigned_seconds: unassigned.before,
        slices,
        coverage,
    }
}

/// "Pricing v3 - Figma" without the "- Google Chrome" its window adds.
fn without_app(title: &str, app: &str) -> String {
    title
        .rsplit_once(" - ")
        .filter(|(rest, last)| !rest.trim().is_empty() && same_app(last, app))
        .map_or(title, |(rest, _)| rest)
        .to_string()
}

// ---------------------------------------------------------------- coverage

fn overlaps(intervals: &[(i64, i64)], from: i64, to: i64) -> bool {
    intervals
        .iter()
        .any(|&(start, end)| start < to && end.max(start + 1) > from)
}

/// Seconds of `[from, to)` capture was paused or collection switched off.
/// Settings keep finished pauses for 100 days, so both ranges are covered.
/// Recurring excluded hours are the user's choice of what not to measure and
/// are not counted.
fn paused_seconds(settings: &Settings, from: i64, to: i64) -> i64 {
    let finished = settings
        .capture_pause_history
        .iter()
        .map(|span| (span.start, span.end));
    let paused = settings
        .capture_paused_at
        .zip(settings.capture_paused_until);
    let off = settings
        .collection_off_since
        .filter(|_| !settings.collection_enabled)
        .map(|since| (since, i64::MAX));
    let mut spans = finished
        .chain(paused)
        .chain(off)
        .map(|(start, end)| (start.max(from), end.min(to)))
        .collect::<Vec<_>>();
    crate::db::merged_interval_seconds(&mut spans)
}

fn coverage<Tz: TimeZone>(
    recorded: &Recorded,
    settings: &Settings,
    period: &Period,
    now: i64,
    zone: &Tz,
) -> Coverage
where
    Tz::Offset: std::fmt::Display,
{
    let date = |at: i64| {
        zone.timestamp_opt(at, 0)
            .earliest()
            .map(|at| at.date_naive())
    };
    let named = |at: i64| {
        zone.timestamp_opt(at, 0)
            .earliest()
            .map(|at| at.format("%b %-d").to_string())
            .unwrap_or_default()
    };
    let end = period.end.min(now);
    // Something older may still be stored, for the longest range.
    let oldest = period.previous_start.min(now - EVIDENCE_SECONDS);
    let intervals = recorded
        .intervals
        .iter()
        .copied()
        .filter(|(_, end)| *end > oldest)
        .collect::<Vec<_>>();
    let titled = || {
        recorded
            .titled
            .iter()
            .filter(|(start, seconds, ..)| start + seconds > oldest)
    };
    let since = intervals.iter().map(|(start, _)| *start).min();
    let paused = paused_seconds(settings, period.start, end);
    let previous_paused = paused_seconds(settings, period.previous_start, period.previous_end);

    let mut empty_days = Vec::new();
    if let (Some(since), Some(first), Some(today)) = (since, date(period.start), date(end)) {
        for day in first.iter_days().take_while(|day| *day < today) {
            let start = midnight(zone, day);
            let next = midnight(zone, day.succ_opt().unwrap_or(day));
            if start > since && !overlaps(&intervals, start, next) {
                empty_days.push(start);
            }
        }
    }

    let (from, to) = (period.previous_start, period.previous_end);
    let (comparison, comparison_note) = if from < now - EVIDENCE_SECONDS {
        (
            Comparison::Unavailable,
            Some(format!(
                "Memoprism keeps activity for {ACTIVITY_DAYS} days, so there is nothing to compare this range with."
            )),
        )
    } else if !overlaps(&intervals, from, to) {
        (
            Comparison::Unavailable,
            Some(match since {
                Some(since) if since >= to => format!(
                    "Recording began on {}, so there is no earlier range to compare with.",
                    named(since)
                ),
                _ => "Nothing was recorded in the earlier range, so there is nothing to compare with."
                    .into(),
            }),
        )
    } else if let Some(since) = since.filter(|since| *since > from) {
        (
            Comparison::Partial,
            Some(format!(
                "Recording began on {}, part of the way through the earlier range.",
                named(since)
            )),
        )
    } else if previous_paused * PAUSED_SHARE >= (to - from).max(1) {
        (
            Comparison::Partial,
            Some(format!(
                "Capture was paused or off for {} of the earlier range, so the two aren't compared.",
                spoken(previous_paused)
            )),
        )
    } else if paused * PAUSED_SHARE >= (end - period.start).max(1) {
        (
            Comparison::Partial,
            Some("Too much of this range was paused to compare it with the earlier one.".into()),
        )
    } else {
        (Comparison::Full, None)
    };

    // The latest work decides: permission may have been lost in between. One
    // app may simply have no window titles, unless nothing ever had one.
    let latest = titled()
        .rev()
        .take_while(|(start, _, _, has_title)| !has_title && *start >= period.start)
        .collect::<Vec<_>>();
    let untitled = latest
        .iter()
        .map(|(_, seconds, ..)| seconds.max(&0))
        .sum::<i64>();
    let apps = latest
        .iter()
        .map(|(_, _, app, _)| app)
        .collect::<HashSet<_>>();
    let titles_missing = untitled >= UNTITLED_SECONDS
        && (apps.len() >= 2 || titled().all(|(.., has_title)| !has_title));
    Coverage {
        recorded_since: since,
        collection_enabled: settings.collection_enabled,
        paused_seconds: paused_seconds(settings, period.start, end),
        previous_paused_seconds: previous_paused,
        empty_days,
        comparison,
        comparison_note,
        titles_missing,
        untitled_browsers: untitled_browsers(&recorded.browsers, period.start),
    }
}

/// The browsers that mostly had no title when last used, by name. Only the
/// latest time counts, so the note goes away soon after titles come back.
fn untitled_browsers(browsers: &[(i64, i64, Arc<str>, bool)], from: i64) -> Vec<String> {
    let mut latest: BTreeMap<&str, (i64, i64)> = BTreeMap::new();
    for (_, seconds, app, has_title) in browsers.iter().rev().filter(|(at, ..)| *at >= from) {
        let (all, untitled) = latest.entry(app).or_default();
        if *all < BROWSER_SAMPLE_SECONDS {
            *all += seconds.max(&0);
            *untitled += if *has_title { 0 } else { *seconds.max(&0) };
        }
    }
    latest
        .into_iter()
        .filter(|(_, (all, untitled))| *untitled >= UNTITLED_SECONDS && untitled * 2 > *all)
        .map(|(app, _)| app.to_string())
        .collect()
}

// ------------------------------------------------------------------ blocks

/// The recorded work of `project` (`None`: unassigned) in the period, newest
/// first. A block is one sitting: the same work in the same app, split where
/// the user was away or did something else. An event is in one block only,
/// because it can only be corrected whole.
pub(crate) fn blocks(report: &TimeReport, project: Option<&str>) -> Vec<TimeBlock> {
    struct Open {
        block: TimeBlock,
        /// Seconds by title, for the one to show.
        titles: BTreeMap<Option<String>, i64>,
        /// Seconds recorded anywhere up to its end.
        counted: i64,
    }
    let names = project
        .and_then(|project| report.projects.get(project))
        .map(|time| {
            time.deliverables
                .iter()
                .filter_map(|time| Some((time.id.as_deref()?, time.name.as_str())))
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();
    let mut open: Vec<Open> = Vec::new();
    let mut latest: HashMap<(Option<&str>, WorkType, &str, String), usize> = HashMap::new();
    let mut of_event: HashMap<i64, usize> = HashMap::new();
    let mut counted = 0;
    for slice in &report.slices {
        let seconds = slice.end - slice.start;
        let before = counted;
        counted += seconds;
        if slice.project_id.as_deref() != project {
            continue;
        }
        // One deliverable is one work whatever its versions are called.
        let subject = match &slice.deliverable_id {
            Some(_) => String::new(),
            None => without_numbers(slice.title.as_deref().unwrap_or_default()),
        };
        let key = (
            slice.deliverable_id.as_deref(),
            slice.work_type,
            slice.app.as_str(),
            subject,
        );
        let same_sitting = latest.get(&key).copied().filter(|&at| {
            slice.start - open[at].block.end < SITTING_GAP_SECONDS
                && before - open[at].counted < GLANCE_SECONDS
        });
        let at = of_event
            .get(&slice.event_id)
            .copied()
            .or(same_sitting)
            .unwrap_or_else(|| {
                open.push(Open {
                    block: TimeBlock {
                        id: keyed_id("block", "", &[&slice.event_id.to_string()]),
                        event_ids: Vec::new(),
                        start: slice.start,
                        end: slice.end,
                        seconds: 0,
                        title: None,
                        app: slice.app.clone(),
                        work_type: slice.work_type,
                        deliverable_id: slice.deliverable_id.clone(),
                        deliverable_name: slice
                            .deliverable_id
                            .as_deref()
                            .and_then(|id| names.get(id))
                            .map(|name| name.to_string()),
                        corrected: false,
                    },
                    titles: BTreeMap::new(),
                    counted: 0,
                });
                open.len() - 1
            });
        latest.insert(key, at);
        if of_event.insert(slice.event_id, at).is_none() {
            open[at].block.event_ids.push(slice.event_id);
        }
        let entry = &mut open[at];
        entry.block.end = slice.end;
        entry.block.seconds += seconds;
        entry.block.corrected |= slice.corrected;
        *entry.titles.entry(slice.title.clone()).or_default() += seconds;
        entry.counted = counted;
    }
    let mut blocks = open
        .into_iter()
        .map(|open| TimeBlock {
            title: open
                .titles
                .into_iter()
                .max_by(|(left, a), (right, b)| a.cmp(b).then_with(|| right.cmp(left)))
                .and_then(|(title, _)| title),
            ..open.block
        })
        .collect::<Vec<_>>();
    blocks.sort_by(|left, right| {
        (right.start, right.end, &right.id).cmp(&(left.start, left.end, &left.id))
    });
    blocks
}

/// "Inbox (3)" and "Inbox (4)" are one window.
fn without_numbers(title: &str) -> String {
    normalized_words(title)
        .split(' ')
        .filter(|word| !word.chars().all(|c| c.is_ascii_digit()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use chrono::{Local, NaiveDate};

    use super::*;
    use crate::{
        exclusions::PauseSpan,
        progress::{
            deliverables::{
                correct_time, undo_time, DeliverableTarget, ProjectTarget, TimeCorrection,
            },
            period::tests::Shifting,
            refresh,
            tests::focus,
            PeriodKey,
        },
        project_registry::{create_project, set_project_status},
        work_threads::attribute_events,
    };

    const MINUTE: i64 = 60;
    const HOUR: i64 = 3_600;

    /// Local wall-clock time `back` days before Wednesday, December 16, 2026.
    fn at(back: u64, hour: u32, minute: u32) -> i64 {
        let day = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap() - chrono::Days::new(back);
        Local
            .from_local_datetime(&day.and_hms_opt(hour, minute, 0).unwrap())
            .earliest()
            .unwrap()
            .timestamp()
    }

    fn now() -> i64 {
        at(0, 15, 0)
    }

    fn report(db: &Database, range: PeriodKey) -> TimeReport {
        refresh(db, now()).unwrap();
        let report = measure(db, &Period::local(range, now()), now()).unwrap();
        check(&report);
        report
    }

    /// What holds for every report, whatever was recorded.
    fn check(report: &TimeReport) {
        for time in report.projects.values() {
            for (total, sums) in [
                (
                    time.seconds,
                    [
                        time.work_types.iter().map(|t| t.seconds).sum::<i64>(),
                        time.deliverables.iter().map(|t| t.seconds).sum(),
                    ],
                ),
                (
                    time.previous_seconds,
                    [
                        time.work_types.iter().map(|t| t.previous_seconds).sum(),
                        time.deliverables.iter().map(|t| t.previous_seconds).sum(),
                    ],
                ),
            ] {
                assert_eq!(sums, [total, total]);
            }
            let other = time.deliverables.iter().position(|time| time.id.is_none());
            assert!(other.is_none_or(|at| at + 1 == time.deliverables.len()));
        }
        assert!(report
            .slices
            .windows(2)
            .all(|two| two[0].end <= two[1].start));
        let measured = report.slices.iter().map(|s| s.end - s.start).sum::<i64>();
        assert_eq!(measured, total(report));
        let mut in_blocks = 0;
        let owners = report.projects.keys().map(|id| Some(id.as_str()));
        for project in owners.chain([None]) {
            let blocks = blocks(report, project);
            let ids = blocks.iter().map(|block| &block.id).collect::<HashSet<_>>();
            assert_eq!(ids.len(), blocks.len());
            assert!(blocks
                .iter()
                .all(|block| block.seconds <= block.end - block.start));
            in_blocks += blocks.iter().map(|block| block.seconds).sum::<i64>();
        }
        assert_eq!(in_blocks, measured);
    }

    fn total(report: &TimeReport) -> i64 {
        report
            .projects
            .values()
            .map(|time| time.seconds)
            .sum::<i64>()
            + report.unassigned_seconds
    }

    fn seconds(report: &TimeReport, project: &str) -> i64 {
        report.projects.get(project).map_or(0, |time| time.seconds)
    }

    fn deliverable(report: &TimeReport, project: &str, name: &str) -> i64 {
        report.projects[project]
            .deliverables
            .iter()
            .find(|time| time.name == name)
            .map_or(0, |time| time.seconds)
    }

    /// An event of any source, as a collector stores it.
    fn insert(
        db: &Database,
        source: ActivitySource,
        app: &str,
        title: &str,
        url: Option<&str>,
        start: i64,
        seconds: i64,
    ) -> i64 {
        let event = ActivityEvent {
            id: None,
            occurred_at: start,
            ended_at: Some(start + seconds),
            duration_seconds: seconds,
            app_name: app.into(),
            window_title: Some(title.into()),
            url: url.map(Into::into),
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source,
            is_bootstrap: false,
        };
        let fingerprint = format!("{source:?}|{app}|{title}|{start}");
        assert!(db.insert_event(&event, &fingerprint).unwrap());
        db.conn()
            .query_row("SELECT MAX(id) FROM activity_events", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn every_session_counts_and_overlaps_count_once() {
        let db = Database::in_memory().unwrap();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        for back in 0..7 {
            focus(
                &db,
                "Figma",
                &format!("Acme sketch {back}"),
                at(back, 9, 0),
                10 * MINUTE,
            );
        }
        assert_eq!(seconds(&report(&db, PeriodKey::Week), &acme), 70 * MINUTE);

        let db = Database::in_memory().unwrap();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        focus(&db, "Figma", "Acme pricing", at(0, 9, 0), 30 * MINUTE);
        focus(&db, "Figma", "Acme homepage", at(0, 9, 20), 30 * MINUTE);
        assert_eq!(seconds(&report(&db, PeriodKey::Today), &acme), 50 * MINUTE);
        // Another project on top changes whose time it is, not how much.
        focus(&db, "Figma", "Atlas map", at(0, 9, 40), 20 * MINUTE);
        let both = report(&db, PeriodKey::Today);
        assert_eq!(seconds(&both, &acme), 40 * MINUTE);
        assert_eq!(seconds(&both, &atlas), 20 * MINUTE);
        assert_eq!(total(&both), HOUR);
    }

    #[test]
    fn ranges_clip_at_midnight_and_at_the_same_time_of_day() {
        let db = Database::in_memory().unwrap();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        focus(&db, "Figma", "Acme pricing", at(1, 23, 30), 90 * MINUTE);
        // 14:30 to 15:30 yesterday; now is 15:00.
        focus(&db, "Figma", "Acme homepage", at(1, 14, 30), HOUR);
        focus(&db, "Figma", "Acme old", at(2, 9, 0), HOUR);
        let today = report(&db, PeriodKey::Today);
        assert_eq!(seconds(&today, &acme), HOUR);
        assert_eq!(today.projects[&acme].previous_seconds, 30 * MINUTE);
        assert_eq!(today.projects[&acme].last_at, Some(at(0, 1, 0)));
        assert_eq!(today.coverage.comparison, Comparison::Full);
        // An event still open is counted up to now.
        focus(&db, "Figma", "Acme live", at(0, 14, 50), HOUR);
        assert_eq!(seconds(&report(&db, PeriodKey::Today), &acme), 70 * MINUTE);
    }

    #[test]
    fn a_day_with_a_repeated_or_skipped_hour_counts_real_seconds() {
        let utc = |text| {
            chrono::DateTime::parse_from_rfc3339(text)
                .unwrap()
                .timestamp()
        };
        let zone = Shifting {
            spring: utc("2026-03-29T01:00:00Z"),
            autumn: utc("2026-10-25T01:00:00Z"),
        };
        let db = Database::in_memory().unwrap();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let now = utc("2026-10-25T09:00:00Z");
        // From 02:30 to 02:45 the clock shows twice: 75 minutes.
        focus(
            &db,
            "Figma",
            "Acme pricing",
            utc("2026-10-25T00:30:00Z"),
            75 * MINUTE,
        );
        focus(
            &db,
            "Figma",
            "Acme pricing",
            utc("2026-10-24T07:30:00Z"),
            HOUR,
        );
        refresh(&db, now).unwrap();
        let period = Period::at(PeriodKey::Today, &zone.timestamp_opt(now, 0).unwrap());
        let report = measure(&db, &period, now).unwrap();
        check(&report);
        assert_eq!(seconds(&report, &acme), 75 * MINUTE);
        // 09:30 to 10:30 the day before, up to 10:00.
        assert_eq!(report.projects[&acme].previous_seconds, 30 * MINUTE);

        // The week around the 23-hour day: each empty day is named once.
        let now = utc("2026-03-31T08:00:00Z");
        let recorded = Recorded {
            intervals: vec![
                (utc("2026-03-27T09:00:00Z"), utc("2026-03-27T10:00:00Z")),
                (utc("2026-03-29T21:30:00Z"), utc("2026-03-29T21:59:00Z")),
            ],
            ..Default::default()
        };
        let week = Period::at(PeriodKey::Week, &zone.timestamp_opt(now, 0).unwrap());
        assert_eq!(
            coverage(&recorded, &Settings::default(), &week, now, &zone).empty_days,
            [utc("2026-03-27T23:00:00Z"), utc("2026-03-29T22:00:00Z")]
        );
    }

    #[test]
    fn idle_time_excluded_time_and_imports_add_nothing() {
        let db = Database::in_memory().unwrap();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let idle = focus(&db, "Figma", "Acme pricing", at(0, 9, 0), HOUR);
        // The collector closes an idle event where the user left.
        db.conn()
            .execute(
                "UPDATE activity_events SET ended_at=?2 WHERE id=?1",
                rusqlite::params![idle, at(0, 9, 10)],
            )
            .unwrap();
        focus(&db, "Memoprism", "Acme", at(0, 10, 0), HOUR);
        for (source, app) in [
            (ActivitySource::ChromeHistory, "Google Chrome"),
            (ActivitySource::EditorHistory, "Code"),
            (ActivitySource::GitCommit, "Code"),
        ] {
            let url = (source == ActivitySource::ChromeHistory).then_some("https://acme.dev/");
            insert(
                &db,
                source,
                app,
                "Acme — src/pricing.ts",
                url,
                at(0, 11, 0),
                HOUR,
            );
        }
        let secret = focus(&db, "Notes", "Acme secret plan", at(0, 12, 0), 20 * MINUTE);
        let before = report(&db, PeriodKey::Today);
        assert_eq!(seconds(&before, &acme), 30 * MINUTE);
        assert_eq!(total(&before), 30 * MINUTE);

        db.update_settings(|settings| {
            settings.excluded_apps.push("Notes".into());
            Ok(())
        })
        .unwrap();
        let after = report(&db, PeriodKey::Today);
        assert_eq!(total(&after), 10 * MINUTE);
        assert!(after.slices.iter().all(|slice| slice.event_id != secret));
        assert!(!format!("{:?}{:?}", after.slices, after.projects).contains("secret"));
        assert!(!after.projects[&acme]
            .work_types
            .iter()
            .any(|time| time.work_type == WorkType::Planning));
    }

    #[test]
    fn a_live_tab_says_what_an_unmatched_browser_window_was() {
        let db = Database::in_memory().unwrap();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let tab = |title: &str, start| {
            insert(
                &db,
                ActivitySource::ChromeExtension,
                "Google Chrome",
                title,
                Some("https://example.org/a"),
                start,
                30 * MINUTE,
            )
        };
        focus(
            &db,
            "Google Chrome",
            "Google Chrome",
            at(0, 9, 0),
            30 * MINUTE,
        );
        tab("Acme layout", at(0, 9, 0));
        // A window that names its own project keeps it, and so does another app.
        focus(
            &db,
            "Google Chrome",
            "Atlas map - Google Chrome",
            at(0, 11, 0),
            30 * MINUTE,
        );
        tab("Acme layout two", at(0, 11, 0));
        focus(&db, "Finder", "Downloads", at(0, 13, 0), 30 * MINUTE);
        tab("Acme layout three", at(0, 13, 0));
        let report = report(&db, PeriodKey::Today);
        assert_eq!(seconds(&report, &acme), 30 * MINUTE);
        assert_eq!(seconds(&report, &atlas), 30 * MINUTE);
        assert_eq!(report.unassigned_seconds, 30 * MINUTE);
        assert_eq!(
            blocks(&report, Some(&atlas))[0].title.as_deref(),
            Some("Atlas map")
        );
    }

    #[test]
    fn coverage_says_what_is_missing() {
        let db = Database::in_memory().unwrap();
        let none = report(&db, PeriodKey::Week).coverage;
        assert_eq!(none.recorded_since, None);
        assert!(!none.collection_enabled && none.empty_days.is_empty() && !none.titles_missing);
        assert_eq!(none.comparison, Comparison::Unavailable);

        focus(&db, "Figma", "Acme", at(4, 9, 0), HOUR);
        focus(&db, "Figma", "Acme", at(1, 9, 0), HOUR);
        let new = report(&db, PeriodKey::Week).coverage;
        assert_eq!(new.recorded_since, Some(at(4, 9, 0)));
        assert_eq!(new.empty_days, [at(3, 0, 0), at(2, 0, 0)]);
        assert_eq!(new.comparison, Comparison::Unavailable);
        assert_eq!(
            new.comparison_note.as_deref(),
            Some("Recording began on Dec 12, so there is no earlier range to compare with.")
        );

        focus(&db, "Figma", "Acme", at(10, 9, 0), HOUR);
        let partial = report(&db, PeriodKey::Week).coverage;
        assert_eq!(partial.comparison, Comparison::Partial);
        assert!(partial.comparison_note.unwrap().contains("Dec 6"));
        assert_eq!(
            report(&db, PeriodKey::Today).coverage.comparison,
            Comparison::Full
        );

        focus(&db, "Figma", "Acme", at(20, 9, 0), HOUR);
        assert_eq!(
            report(&db, PeriodKey::Week).coverage.comparison,
            Comparison::Full
        );
        let month = report(&db, PeriodKey::Month).coverage;
        assert_eq!(month.comparison, Comparison::Unavailable);
        assert!(month.comparison_note.unwrap().contains("30 days"));

        db.update_settings(|settings| {
            settings.collection_enabled = false;
            settings.collection_off_since = Some(at(0, 14, 0));
            // Overlapping pauses count once; yesterday afternoon is in neither range.
            settings.capture_pause_history = vec![
                PauseSpan {
                    start: at(0, 10, 0),
                    end: at(0, 11, 0),
                },
                PauseSpan {
                    start: at(0, 10, 30),
                    end: at(0, 11, 30),
                },
                PauseSpan {
                    start: at(1, 13, 0),
                    end: at(1, 18, 0),
                },
            ];
            Ok(())
        })
        .unwrap();
        let paused = report(&db, PeriodKey::Today).coverage;
        assert!(!paused.collection_enabled);
        assert_eq!(paused.paused_seconds, 150 * MINUTE);
        assert_eq!(paused.previous_paused_seconds, 2 * HOUR);
        assert_eq!(paused.comparison, Comparison::Partial);

        // A pause in the range shown makes the comparison unfair as well.
        db.update_settings(|settings| {
            settings.collection_enabled = true;
            settings.collection_off_since = None;
            settings.capture_pause_history.truncate(2);
            Ok(())
        })
        .unwrap();
        let paused = report(&db, PeriodKey::Today).coverage;
        assert_eq!(paused.previous_paused_seconds, 0);
        assert_eq!(paused.comparison, Comparison::Partial);
        assert!(paused.comparison_note.unwrap().contains("this range"));
    }

    #[test]
    fn lost_window_titles_are_reported_once_enough_time_has_none() {
        let db = Database::in_memory().unwrap();
        let missing = |db: &Database| report(db, PeriodKey::Week).coverage.titles_missing;
        focus(&db, "Figma", "", at(2, 9, 0), HOUR);
        assert!(missing(&db));
        focus(&db, "Figma", "Acme", at(1, 9, 0), HOUR);
        focus(&db, "Safari", "", at(0, 9, 0), HOUR);
        assert!(!missing(&db), "a browser may be private");
        focus(&db, "Chess", "", at(0, 10, 0), HOUR);
        assert!(!missing(&db), "one app may have no titles");
        focus(&db, "Notes", "", at(0, 11, 0), MINUTE);
        assert!(missing(&db));
        focus(&db, "Figma", "Acme", at(0, 12, 0), MINUTE);
        assert!(!missing(&db));
    }

    #[test]
    fn a_browser_that_does_not_answer_is_named_until_its_titles_return() {
        let db = Database::in_memory().unwrap();
        let named = |db: &Database| report(db, PeriodKey::Week).coverage.untitled_browsers;
        focus(&db, "Google Chrome", "", at(1, 9, 0), 2 * MINUTE);
        // These show no title for other reasons, or cannot be asked.
        focus(&db, "Safari", "", at(1, 10, 0), HOUR);
        focus(&db, "Arc", "", at(1, 11, 0), HOUR);
        assert!(named(&db).is_empty());
        focus(&db, "Google Chrome", "", at(1, 12, 0), HOUR);
        focus(&db, "Google Chrome", "Acme", at(1, 13, 0), MINUTE);
        assert_eq!(named(&db), ["Google Chrome"]);
        focus(&db, "Google Chrome", "Acme", at(0, 9, 0), 30 * MINUTE);
        assert!(named(&db).is_empty());
    }

    /// The scenario every view is checked against.
    #[test]
    fn work_before_a_project_exists_is_counted_and_a_correction_moves_only_itself() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("memoprism.sqlite3");
        let (acme, atlas, moved);
        {
            let db = Database::open(&path).unwrap();
            // 90 minutes on pricing in four sittings, one of them 10 minutes.
            focus(
                &db,
                "Figma",
                "Acme pricing page v2",
                at(3, 9, 0),
                40 * MINUTE,
            );
            focus(
                &db,
                "Figma",
                "Acme pricing page v3",
                at(2, 9, 0),
                30 * MINUTE,
            );
            moved = focus(
                &db,
                "Figma",
                "Acme pricing page v3",
                at(1, 10, 0),
                10 * MINUTE,
            );
            focus(
                &db,
                "Preview",
                "Acme Pricing v4.pdf",
                at(1, 16, 0),
                10 * MINUTE,
            );
            focus(&db, "Figma", "Acme homepage", at(1, 13, 0), 20 * MINUTE);
            focus(&db, "Figma", "Acme homepage", at(0, 13, 0), 10 * MINUTE);
            focus(&db, "Cursor", "map.rs — atlas", at(2, 14, 0), 45 * MINUTE);
            focus(&db, "Finder", "Downloads", at(0, 9, 0), 15 * MINUTE);
            assert_eq!(
                report(&db, PeriodKey::Week).unassigned_seconds,
                180 * MINUTE
            );

            acme = create_project(&db, "Acme", None).unwrap().id;
            atlas = create_project(&db, "Atlas", None).unwrap().id;
            let first = report(&db, PeriodKey::Week);
            assert_eq!(seconds(&first, &acme), 2 * HOUR);
            assert_eq!(seconds(&first, &atlas), 45 * MINUTE);
            assert_eq!(first.unassigned_seconds, 15 * MINUTE);
            assert_eq!(deliverable(&first, &acme, "Pricing"), 90 * MINUTE);
            assert_eq!(deliverable(&first, &acme, "Homepage"), 30 * MINUTE);

            let block = blocks(&first, Some(&acme))
                .into_iter()
                .find(|block| block.event_ids == [moved])
                .expect("a sitting of its own");
            assert_eq!(block.seconds, 10 * MINUTE);
            assert_eq!(block.deliverable_name.as_deref(), Some("Pricing"));
            let correction = TimeCorrection {
                event_ids: block.event_ids,
                project: Some(ProjectTarget {
                    id: Some(atlas.clone()),
                }),
                ..Default::default()
            };
            let undo = correct_time(&db, &correction, now()).unwrap();
            assert_eq!(seconds(&report(&db, PeriodKey::Week), &acme), 110 * MINUTE);
            undo_time(&db, &undo).unwrap();
            assert_eq!(report(&db, PeriodKey::Week), first);
            correct_time(&db, &correction, now()).unwrap();
        }
        let db = Database::open(&path).unwrap();
        let after = report(&db, PeriodKey::Week);
        assert_eq!(seconds(&after, &acme), 110 * MINUTE);
        assert_eq!(seconds(&after, &atlas), 55 * MINUTE);
        assert_eq!(after.unassigned_seconds, 15 * MINUTE);
        assert_eq!(total(&after), 180 * MINUTE);
        assert_eq!(deliverable(&after, &acme, "Pricing"), 80 * MINUTE);
        assert!(blocks(&after, Some(&atlas))
            .iter()
            .any(|block| block.event_ids == [moved] && block.corrected));
    }

    #[test]
    fn an_archived_project_keeps_its_time_and_no_project_stays_no_project() {
        let db = Database::in_memory().unwrap();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        focus(&db, "Figma", "Atlas map", at(1, 9, 0), HOUR);
        let loose = focus(&db, "Figma", "Atlas party", at(1, 13, 0), 20 * MINUTE);
        let moved = focus(&db, "Figma", "Acme pricing", at(0, 9, 0), 10 * MINUTE);
        focus(&db, "Figma", "Acme homepage", at(0, 11, 0), 30 * MINUTE);
        let to = |id: Option<&str>, event| TimeCorrection {
            event_ids: vec![event],
            project: Some(ProjectTarget {
                id: id.map(Into::into),
            }),
            ..Default::default()
        };
        correct_time(&db, &to(None, loose), now()).unwrap();
        correct_time(&db, &to(Some(&atlas), moved), now()).unwrap();
        let before = report(&db, PeriodKey::Week);
        assert_eq!(seconds(&before, &atlas), 70 * MINUTE);
        set_project_status(&db, &atlas, "archived").unwrap();
        let after = report(&db, PeriodKey::Week);
        assert_eq!(seconds(&after, &atlas), 70 * MINUTE);
        assert_eq!(seconds(&after, &acme), 30 * MINUTE);
        assert_eq!(after.unassigned_seconds, 20 * MINUTE);
    }

    #[test]
    fn a_block_is_one_sitting_of_the_same_work() {
        let db = Database::in_memory().unwrap();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let first = focus(&db, "Figma", "Acme sketch", at(0, 9, 0), 10 * MINUTE);
        // A glance at something else, then straight on.
        focus(&db, "Finder", "Downloads", at(0, 9, 10), 30);
        let second = focus(&db, "Figma", "Acme sketch", at(0, 9, 10) + 30, 10 * MINUTE);
        // Five minutes away, and ten in another app.
        let third = focus(&db, "Figma", "Acme sketch", at(0, 9, 25) + 30, 10 * MINUTE);
        focus(
            &db,
            "Slack",
            "Acme - general",
            at(0, 9, 35) + 30,
            2 * MINUTE,
        );
        let fourth = focus(&db, "Figma", "Acme sketch", at(0, 9, 37) + 30, 10 * MINUTE);
        let report = report(&db, PeriodKey::Today);
        let blocks = blocks(&report, Some(&acme));
        let of_figma = blocks
            .iter()
            .filter(|block| block.app == "Figma")
            .map(|block| (block.event_ids.clone(), block.seconds))
            .collect::<Vec<_>>();
        assert_eq!(
            of_figma,
            [
                (vec![fourth], 10 * MINUTE),
                (vec![third], 10 * MINUTE),
                (vec![first, second], 20 * MINUTE),
            ]
        );
    }

    /// Repeatable pseudo-random numbers (xorshift).
    struct Random(u64);
    impl Random {
        fn below(&mut self, limit: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % limit
        }
    }

    #[test]
    fn totals_equal_the_union_of_what_was_recorded() {
        for seed in 1..=8 {
            let mut random = Random(seed * 7_919);
            let db = Database::in_memory().unwrap();
            let projects =
                ["Acme", "Atlas", "Orion"].map(|name| create_project(&db, name, None).unwrap().id);
            let mut intervals = Vec::new();
            for index in 0..150 {
                let start = at(2, 0, 0) + random.below(2 * 86_400 + 15 * 3_600) as i64;
                let length = random.below(3 * 3_600) as i64;
                let subject = ["Acme pricing v2", "Atlas map", "Orion spec", "Downloads"]
                    [random.below(4) as usize];
                let title = format!("{subject} {}", ["draft", "table"][random.below(2) as usize]);
                let id = if random.below(3) == 0 {
                    let url = Some("https://example.org/a");
                    insert(
                        &db,
                        ActivitySource::ChromeExtension,
                        "Google Chrome",
                        &title,
                        url,
                        start,
                        length,
                    )
                } else {
                    let app = ["Figma", "Google Chrome", "Notes"][random.below(3) as usize];
                    focus(&db, app, &title, start, length)
                };
                intervals.push((start.max(at(1, 0, 0)), (start + length).min(now())));
                if index % 9 == 0 {
                    correct_time(
                        &db,
                        &TimeCorrection {
                            event_ids: vec![id],
                            project: Some(ProjectTarget {
                                id: projects.get(random.below(4) as usize).cloned(),
                            }),
                            work_type: Some(WorkType::Research),
                            ..Default::default()
                        },
                        now(),
                    )
                    .unwrap();
                }
            }
            refresh(&db, now()).unwrap();
            let period = Period {
                start: at(1, 0, 0),
                ..Period::local(PeriodKey::Today, now())
            };
            let measured = measure(&db, &period, now()).unwrap();
            check(&measured);
            assert_eq!(
                total(&measured),
                crate::db::merged_interval_seconds(&mut intervals),
                "seed {seed}"
            );
            assert_eq!(measured, measure(&db, &period, now()).unwrap());
        }
    }

    /// An event as [`straightforward`] and [`resolve`] both have to see it.
    type Seen = (
        (i64, i64, i64, String, bool),
        (Option<String>, Option<(String, FileKind)>, Place, WorkType),
        (Option<String>, Option<String>, bool, bool),
        (Option<Option<String>>, bool),
    );

    /// What [`resolve`] works out for each event, one at a time: with one
    /// query over everything, topics for all, and nothing remembered.
    fn straightforward(conn: &Connection, from: i64, now: i64) -> Vec<Seen> {
        let rules = Exclusions::from_settings(&read_settings(conn).unwrap());
        let projects = projects_in(conn).unwrap();
        let archived = crate::project_registry::entries_in(conn)
            .unwrap()
            .into_iter()
            .filter(|entry| entry.status == "archived" && !rules.mentions_excluded(&entry.name))
            .map(|entry| Project {
                id: entry.id,
                name: entry.name,
                aliases: entry.aliases,
                associations: entry.associations,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let mut statement = conn
            .prepare(
                "SELECT a.id,a.occurred_at,a.ended_at,a.duration_seconds,a.app_name,a.window_title,
                   a.url,a.page_title,a.search_query,a.browser_profile_id,a.source,a.is_bootstrap,
                   e.session_id,e.attribution='direct',s.project_key,o.session_id IS NOT NULL,
                   o.project_id,COALESCE(c.project_set,0),c.project_id,
                   COALESCE(c.deliverable_set,0),c.deliverable_id,c.work_type
                 FROM activity_events a
                 LEFT JOIN work_session_events e ON e.event_id=a.id AND e.attribution<>'interruption'
                 LEFT JOIN work_sessions s ON s.id=e.session_id
                 LEFT JOIN work_session_overrides o ON o.session_id=e.session_id
                 LEFT JOIN activity_corrections c ON c.event_id=a.id
                 WHERE a.source IN ('app_focus','chrome_extension') AND a.occurred_at<?2
                   AND COALESCE(a.ended_at,a.occurred_at+MAX(a.duration_seconds,0))>?1
                 ORDER BY a.id,s.project_key IS NULL,e.attribution DESC,e.session_id",
            )
            .unwrap();
        type Stored = (
            Option<String>,
            bool,
            Option<String>,
            [Option<Option<String>>; 3],
            Option<String>,
        );
        let mut events: Vec<ActivityEvent> = Vec::new();
        let mut stored: HashMap<i64, Stored> = HashMap::new();
        let mut rows = statement.query([from, now]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let id: i64 = row.get(0).unwrap();
            if stored.contains_key(&id) {
                continue;
            }
            events.push(map_activity(row).unwrap());
            let answer = |set: usize| {
                let said: bool = row.get(set).unwrap();
                said.then(|| row.get::<_, Option<String>>(set + 1).unwrap())
            };
            let direct = row.get::<_, Option<bool>>(13).unwrap().unwrap_or_default();
            let answers = [answer(15), answer(17), answer(19)];
            stored.insert(
                id,
                (
                    row.get(12).unwrap(),
                    direct,
                    row.get(14).unwrap(),
                    answers,
                    row.get(21).unwrap(),
                ),
            );
        }
        let set = EvidenceSet::from_parts(events, Vec::new(), &rules);
        let in_archived = attribute_events(&set.events, &set.topics, &archived);
        set.items
            .iter()
            .zip(&set.events)
            .zip(in_archived)
            .map(|((item, event), in_archived)| {
                let (session, direct, key, [moved, project, said], work_type) =
                    stored[&item.event_id].clone();
                let known = |id: &String| projects.iter().find(|project| project.id == *id);
                let answer =
                    [&project, &moved]
                        .into_iter()
                        .flatten()
                        .find_map(|answer| match answer {
                            None => Some(None),
                            Some(id) => known(id).map(Some),
                        });
                let in_session =
                    key.and_then(|key| projects.iter().find(|project| project.keys.contains(&key)));
                let in_archived = in_archived.and_then(|found| known(&archived[found].id));
                let project = answer.unwrap_or(in_session.or(in_archived));
                let place = classify::place(item);
                let file = item
                    .title
                    .as_deref()
                    .and_then(|title| classify::file_in(title, place));
                let work_type = work_type.and_then(|value| WorkType::parse(&value));
                let title = item
                    .title
                    .clone()
                    .filter(|title| !rules.mentions_excluded(title));
                (
                    (
                        item.event_id,
                        item.occurred_at,
                        item.ended_at.min(now),
                        item.app.clone(),
                        event.source == ActivitySource::AppFocus,
                    ),
                    (
                        title.clone(),
                        file.clone().filter(|_| title.is_some()),
                        place,
                        work_type.unwrap_or_else(|| {
                            classify::work_type(
                                place,
                                file.map(|(_, kind)| kind),
                                item.title.as_deref(),
                                &project.map(own_words).unwrap_or_default(),
                            )
                        }),
                    ),
                    (
                        session,
                        project.map(|project| project.id.clone()),
                        answer.is_some(),
                        answer.is_some() || in_session.is_none() || direct,
                    ),
                    (
                        said.clone(),
                        answer.is_some() || said.is_some() || work_type.is_some(),
                    ),
                )
            })
            .collect()
    }

    fn seen(recorded: &Recorded) -> Vec<Seen> {
        recorded
            .events
            .iter()
            .map(|event| {
                (
                    (
                        event.id,
                        event.start,
                        event.end,
                        event.app.to_string(),
                        event.focus,
                    ),
                    (
                        event.title.as_deref().map(str::to_string),
                        event.file.as_deref().cloned(),
                        event.place,
                        event.work_type,
                    ),
                    (
                        event.session_id.as_deref().map(str::to_string),
                        event
                            .project
                            .map(|index| recorded.projects[index].id.clone()),
                        event.explicit,
                        event.direct,
                    ),
                    (event.said.clone(), event.corrected),
                )
            })
            .collect()
    }

    /// What a change is about looks the same when only that is worked out.
    fn scoped_is_the_same(conn: &Connection) {
        let whole = resolve(read(conn, now() - EVIDENCE_SECONDS, now()).unwrap());
        let known = |recorded: &Recorded, project: &str| {
            let (_, catalog) = recorded.catalog(project).unwrap();
            catalog.known.clone()
        };
        let mut found = 0;
        for project in &whole.projects {
            let scope = Scope {
                project: Some(&project.id),
                events: &[],
            };
            let scoped = recorded(conn, now(), scope).unwrap();
            assert_eq!(known(&scoped, &project.id), known(&whole, &project.id));
            found += known(&whole, &project.id).len();
        }
        assert!(found > 0);
        for pair in whole.events.windows(2).step_by(11) {
            let mut events = [pair[0].id, pair[1].id];
            events.sort_unstable();
            for events in [&events[..], &events[..1]] {
                let scope = Scope {
                    project: None,
                    events,
                };
                let scoped = recorded(conn, now(), scope).unwrap();
                let owner = whole.project_of(events).ok();
                assert_eq!(scoped.project_of(events).ok(), owner);
                if let Some(owner) = owner.flatten() {
                    assert_eq!(known(&scoped, &owner), known(&whole, &owner));
                }
            }
        }
    }

    #[test]
    fn looking_at_each_window_once_changes_nothing() {
        for seed in 1..=6 {
            let mut random = Random(seed * 104_729);
            let db = Database::in_memory().unwrap();
            let projects = ["Acme", "Atlas", "Orion", "Plan Copilot"]
                .map(|name| create_project(&db, name, None).unwrap().id);
            let mut ids = Vec::new();
            for index in 0..220 {
                // Some of it older than what suggestions rest on.
                let back = [0, 1, 2, 9, 30, 34][random.below(6) as usize] * 86_400;
                let start = at(0, 0, 0) - back + random.below(15 * 3_600) as i64;
                let length = random.below(2 * 3_600) as i64;
                let title = [
                    "Acme pricing v2",
                    "Acme pricing v2.pdf – Page 1 of 3",
                    "map.ts — Atlas",
                    "Orion spec.docx",
                    "Plan Copilot plan",
                    "Plan Copilot plan",
                    "Plan Copilot plan",
                    "Moneyhouse login",
                    "Inbox (3) - me@example.org - Example Mail",
                    "rust retry - Google Search",
                    "Atlas board | Example Hub",
                    "Acme board | Example Hub",
                    "Orion board | Example Hub",
                    "Downloads",
                ][random.below(14) as usize];
                let app = [
                    "Figma",
                    "Google Chrome",
                    "Notes",
                    "Preview",
                    "Cursor",
                    "Notes",
                    "Notes",
                    "Slack",
                ][random.below(8) as usize];
                let page = [
                    "https://hub.example.org/board?id=1",
                    "https://mail.example.org/u/0",
                    "https://www.google.com/search?q=rust",
                    "https://docs.google.com/presentation/d/1",
                    "https://moneyhouse.com/login",
                ][random.below(5) as usize];
                let (source, app, url) = if random.below(3) == 0 {
                    (ActivitySource::ChromeExtension, "Google Chrome", Some(page))
                } else {
                    (ActivitySource::AppFocus, app, None)
                };
                ids.push(insert(&db, source, app, title, url, start + index, length));
            }
            refresh(&db, now()).unwrap();
            for session in crate::intelligence::sessions::sessions_between(&db, 0, now()).unwrap() {
                if random.below(6) == 0 {
                    let project = projects.get(random.below(5) as usize);
                    crate::project_registry::reassign_work_session(
                        &db,
                        &session.id,
                        project.map(String::as_str),
                    )
                    .unwrap();
                }
            }
            for _ in 0..60 {
                let correction = TimeCorrection {
                    event_ids: vec![ids[random.below(ids.len() as u64) as usize]],
                    project: (random.below(2) == 0).then(|| ProjectTarget {
                        id: projects.get(random.below(5) as usize).cloned(),
                    }),
                    work_type: (random.below(2) == 0).then_some(WorkType::Planning),
                    ..Default::default()
                };
                // One without anything to change is refused.
                let _ = correct_time(&db, &correction, now());
            }
            // Half the time topics are needed, for the archived project.
            if seed % 2 == 0 {
                set_project_status(&db, &projects[2], "archived").unwrap();
            }
            db.update_settings(|settings| {
                settings.excluded_apps = vec!["Slack".into()];
                settings.excluded_domains = vec!["moneyhouse.com".into()];
                Ok(())
            })
            .unwrap();
            refresh(&db, now()).unwrap();
            // Twice in two sessions, which only a damaged file has: the one
            // that knows its project counts.
            db.conn()
                .execute(
                    "INSERT OR IGNORE INTO work_session_events(session_id,event_id,attribution)
                     SELECT s.id,e.event_id,'contextual' FROM work_sessions s,work_session_events e
                     WHERE (e.event_id+s.started_at)%17=0",
                    [],
                )
                .unwrap();

            let from = now() - 60 * 86_400;
            let conn = db.conn();
            let expected = straightforward(&conn, from, now());
            let found = resolve(read(&conn, from, now()).unwrap());
            assert!(expected.len() > 100);
            assert_eq!(seen(&found), expected, "seed {seed}");
            scoped_is_the_same(&conn);
            drop(conn);
            for range in [PeriodKey::Today, PeriodKey::Week, PeriodKey::Month] {
                check(&shared(&db, range, now()).unwrap());
            }
        }
    }

    unsafe extern "C" fn count_statement(
        _: std::ffi::c_uint,
        count: *mut std::ffi::c_void,
        _: *mut std::ffi::c_void,
        _: *mut std::ffi::c_void,
    ) -> std::ffi::c_int {
        // SAFETY: `count` is the counter `statements` keeps alive.
        unsafe { *count.cast::<usize>() += 1 };
        0
    }

    /// How many statements `work` runs on the database.
    fn statements(db: &Database, work: impl FnOnce()) -> usize {
        use rusqlite::ffi::{sqlite3_trace_v2, SQLITE_TRACE_STMT};
        let count: *mut usize = Box::into_raw(Box::new(0));
        // SAFETY: tracing stops before the counter is freed.
        unsafe {
            let handle = db.conn().handle();
            sqlite3_trace_v2(
                handle,
                SQLITE_TRACE_STMT as _,
                Some(count_statement),
                count.cast(),
            );
            work();
            sqlite3_trace_v2(handle, 0, None, std::ptr::null_mut());
            *Box::from_raw(count)
        }
    }

    #[test]
    fn many_projects_and_events_take_a_fixed_number_of_statements() {
        let build = |projects: usize, events: i64| {
            let db = Database::in_memory().unwrap();
            for project in 0..projects {
                create_project(&db, &format!("Client{project} Studio"), None).unwrap();
            }
            let topics = [
                "pricing",
                "homepage",
                "logo",
                "checkout",
                "newsletter",
                "atlas",
            ];
            let apps = [
                "Figma",
                "Notion",
                "Google Chrome",
                "Slack",
                "Cursor",
                "Terminal",
            ];
            let step = 14 * 86_400 / events;
            let batch = (0..events)
                .map(|index| {
                    let start = now() - (index + 1) * step;
                    let project = (index / 40) as usize % (projects + 1);
                    let topic = topics[(index / 7) as usize % topics.len()];
                    let app = apps[(index / 3) as usize % apps.len()];
                    let title = if project == projects {
                        format!("Window {}", index % 500)
                    } else {
                        format!("Client{project} {topic} v{}", index % 9)
                    };
                    let event = ActivityEvent {
                        id: None,
                        occurred_at: start,
                        ended_at: Some(start + step),
                        duration_seconds: step,
                        app_name: app.into(),
                        window_title: Some(title),
                        url: None,
                        page_title: None,
                        search_query: None,
                        browser_profile_id: None,
                        source: ActivitySource::AppFocus,
                        is_bootstrap: false,
                    };
                    (event, format!("event-{index}"))
                })
                .collect::<Vec<_>>();
            assert_eq!(db.insert_events(&batch).unwrap() as i64, events);
            refresh(&db, now()).unwrap();
            // Creates the local secret once.
            measure(&db, &Period::local(PeriodKey::Today, now()), now()).unwrap();
            db
        };
        let period = Period::local(PeriodKey::Week, now());
        let count = |db: &Database| {
            statements(db, || {
                measure(db, &period, now()).unwrap();
            })
        };
        let small = count(&build(2, 200));
        let db = build(15, 15_000);
        let started = std::time::Instant::now();
        let large = count(&db);
        let took = started.elapsed();
        eprintln!("measured 15,000 events in {took:?} with {large} statements");
        assert_eq!(small, large);
        assert!(large <= 12, "{large} statements");
        assert!(took.as_secs() < 5, "{took:?}");
        check(&measure(&db, &period, now()).unwrap());
    }

    #[test]
    fn a_new_deliverable_can_be_named_while_time_moves() {
        let db = Database::in_memory().unwrap();
        create_project(&db, "Acme", None).unwrap();
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let event = focus(&db, "Finder", "Downloads", at(0, 9, 0), 10 * MINUTE);
        refresh(&db, now()).unwrap();
        correct_time(
            &db,
            &TimeCorrection {
                event_ids: vec![event],
                project: Some(ProjectTarget {
                    id: Some(atlas.clone()),
                }),
                deliverable: Some(DeliverableTarget {
                    id: None,
                    name: Some("Field map".into()),
                }),
                work_type: Some(WorkType::Research),
            },
            now(),
        )
        .unwrap();
        let report = report(&db, PeriodKey::Today);
        assert_eq!(deliverable(&report, &atlas, "Field map"), 10 * MINUTE);
        assert_eq!(
            report.projects[&atlas].work_types[0].work_type,
            WorkType::Research
        );
    }
}
