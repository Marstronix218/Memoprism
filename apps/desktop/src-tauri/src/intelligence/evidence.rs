//! The one filtered read path from stored activity to intelligence evidence.
//!
//! Every reader in [`crate::intelligence`] starts here: events the current
//! exclusions match and Memoprism's own windows are dropped, and what remains is
//! normalized into [`EvidenceItem`]s with cleaned titles, sanitized URLs and
//! workspace-relative file paths. Absolute local paths never leave this module.

use std::collections::HashMap;

use serde::Serialize;

use crate::{
    commands::{paged_history, safe_web_url, thread_event_topics},
    db::Database,
    error::AppResult,
    exclusions::{event_interval, Exclusions},
    models::{ActivityEvent, ActivitySource},
    platform::is_memoprism_app,
    screen_context,
    threading::semantic_topics,
    work_threads::{clean_titles, is_navigation_event, page_text, EventTopics, PageText},
};

/// Most events one load reads (newest first); older ones in the range are left out.
pub(crate) const EVIDENCE_EVENT_CEILING: usize = 20_000;
const MAX_TITLE_CHARS: usize = 300;
const MAX_QUERY_CHARS: usize = 200;
const MAX_PATH_CHARS: usize = 300;
const MAX_SEGMENT_TEXT_CHARS: usize = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EvidenceKind {
    /// An app or window in the foreground.
    Focus,
    /// A browser-history page visit.
    Page,
    /// A browser visit that carried a search query.
    Search,
    /// An editor file save.
    Edit,
    /// A live browser tab reported by the extension.
    Extension,
    /// A Git commit by the user (opt-in): a change was committed, which is
    /// not evidence that the work was verified or finished.
    Commit,
}

/// One stored event, normalized and sanitized.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EvidenceItem {
    pub event_id: i64,
    pub occurred_at: i64,
    /// End of observed foreground time; history visits and saves are instants.
    pub ended_at: i64,
    pub duration_seconds: i64,
    /// Whether `occurred_at..ended_at` is observed foreground time (focus and live tabs).
    pub observed: bool,
    pub app: String,
    pub kind: EvidenceKind,
    /// Page or window title without account and site chrome; the file name for saves.
    pub title: Option<String>,
    /// URL host without `www.`.
    pub domain: Option<String>,
    /// http(s) URL without credentials, query or fragment.
    pub url: Option<String>,
    pub search_query: Option<String>,
    /// Editor saves: path relative to the workspace root.
    pub relative_path: Option<String>,
    pub file_name: Option<String>,
    pub workspace: Option<String>,
    /// Commits: the branch and changed repo-relative file names.
    pub branch: Option<String>,
    pub changed_files: Vec<String>,
    /// A mail or calendar navigation view: kept for timing, never a page fact.
    pub navigation: bool,
}

/// A screen-context summary overlapping the range. Its text was written by
/// the model, so it never counts as observed evidence on its own.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EvidenceSegment {
    pub id: i64,
    pub started_at: i64,
    pub ended_at: i64,
    pub apps: Vec<String>,
    pub title: String,
    pub summary: String,
    pub model_derived: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct EvidenceSet {
    /// Oldest first.
    pub items: Vec<EvidenceItem>,
    /// The stored events behind `items`, in the same order; project matching reads them.
    pub events: Vec<ActivityEvent>,
    /// Local topics of `events`, in the same order.
    pub topics: Vec<EventTopics>,
    /// Newest first.
    pub segments: Vec<EvidenceSegment>,
    /// The user's corrections of single events: event id → index of the
    /// project it belongs to, or `None` for no project. They beat any match.
    pub corrected: HashMap<i64, Option<usize>>,
}

/// Allowed evidence for `[start, end]` under the current exclusions.
pub(crate) fn load(db: &Database, start: i64, end: i64) -> AppResult<EvidenceSet> {
    let events = paged_history(db, start, end, EVIDENCE_EVENT_CEILING)?;
    from_events(db, events, start, end)
}

/// The stored events of `[start, end]` (any exclusion state) and the start
/// of the range they cover completely. Under [`EVIDENCE_EVENT_CEILING`] that
/// is `start`; when the ceiling cuts the range (newest kept), it is the
/// second after the oldest loaded event, and events of that second are
/// dropped too, since some of them may be missing.
pub(crate) fn load_events(
    db: &Database,
    start: i64,
    end: i64,
) -> AppResult<(Vec<ActivityEvent>, i64)> {
    let mut events = paged_history(db, start, end, EVIDENCE_EVENT_CEILING)?;
    if events.len() < EVIDENCE_EVENT_CEILING {
        return Ok((events, start));
    }
    let cut = events
        .iter()
        .map(|event| event.occurred_at)
        .min()
        .unwrap_or(start);
    events.retain(|event| event.occurred_at > cut);
    Ok((events, cut.saturating_add(1).max(start)))
}

/// Evidence from already loaded stored `events`, with the screen segments
/// of `[start, end]`, under the current exclusions.
pub(crate) fn from_events(
    db: &Database,
    events: Vec<ActivityEvent>,
    start: i64,
    end: i64,
) -> AppResult<EvidenceSet> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let segments = screen_context::segments_between(db, start, end)?;
    Ok(EvidenceSet::from_parts(events, segments, &rules))
}

/// The registrable name of a host: "greenhouse" for `app.greenhouse.io`,
/// "bbc" for `www.bbc.co.uk`. `None` for IP addresses and single-label hosts.
pub(crate) fn site_label(domain: &str) -> Option<String> {
    let labels = domain
        .trim_end_matches('.')
        .split('.')
        .filter(|label| !label.is_empty())
        .collect::<Vec<_>>();
    if labels.len() < 2
        || labels
            .iter()
            .all(|label| label.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let tld = labels[labels.len() - 1];
    let second = labels[labels.len() - 2];
    // "co.uk", "com.au": a short second-level label under a country code.
    let label = if labels.len() >= 3
        && tld.len() == 2
        && matches!(
            second,
            "co" | "com" | "net" | "org" | "ac" | "gov" | "edu" | "ne" | "or"
        ) {
        labels[labels.len() - 3]
    } else {
        second
    };
    Some(label.to_ascii_lowercase())
}

impl EvidenceSet {
    /// Filters and normalizes stored `events` (any order) and screen `segments`.
    pub(crate) fn from_parts(
        events: Vec<ActivityEvent>,
        segments: Vec<screen_context::Segment>,
        rules: &Exclusions,
    ) -> Self {
        let mut set = Self::without_topics(events, rules);
        let semantic = semantic_topics(&set.events);
        set.topics = thread_event_topics(&set.events, &semantic, rules);
        set.segments = segments
            .into_iter()
            .filter(|segment| segment_allowed(segment, rules))
            .filter_map(|segment| {
                Some(EvidenceSegment {
                    id: segment.id,
                    started_at: segment.started_at,
                    ended_at: segment.ended_at,
                    apps: segment
                        .apps
                        .iter()
                        .filter_map(|app| clean_text(app, MAX_TITLE_CHARS))
                        .collect(),
                    title: clean_text(&segment.title, MAX_TITLE_CHARS)?,
                    summary: clean_text(&segment.summary, MAX_SEGMENT_TEXT_CHARS)
                        .unwrap_or_default(),
                    model_derived: true,
                })
            })
            .collect();
        set
    }

    /// [`Self::from_parts`] with `topics` left empty, for readers that match
    /// no projects: finding topics takes longer than all the rest.
    pub(crate) fn without_topics(mut events: Vec<ActivityEvent>, rules: &Exclusions) -> Self {
        events.retain(|event| {
            event.id.is_some()
                && !rules.matches_event(event)
                && !is_memoprism_app(&event.app_name, None)
        });
        events.sort_by_key(|event| (event.occurred_at, event.id));
        let titles = clean_titles(&events);
        let mut memo = Memo::default();
        let items = events
            .iter()
            .zip(titles)
            .map(|(event, title)| normalize(event, title, &mut memo))
            .collect();
        Self {
            items,
            events,
            ..Default::default()
        }
    }
}

pub(crate) fn segment_allowed(segment: &screen_context::Segment, rules: &Exclusions) -> bool {
    let text = format!(
        "{} {} {} {}",
        segment.title,
        segment.summary,
        segment.artifacts.join(" "),
        segment.actions.join(" ")
    );
    !segment.apps.iter().any(|app| rules.excludes_app(app))
        && !(!segment.apps.is_empty() && segment.apps.iter().all(|app| is_memoprism_app(app, None)))
        && !rules.mentions_excluded(&text)
        && !rules.excludes_interval(segment.started_at, segment.ended_at)
}

/// Results of the pure per-string cleaning in [`normalize`], reused within
/// one load: app names, titles and URLs repeat across many events.
#[derive(Default)]
struct Memo<'a> {
    /// By `max_chars`, then by input.
    text: HashMap<usize, HashMap<String, Option<String>>>,
    urls: HashMap<String, (Option<String>, Option<String>)>,
    navigation: HashMap<PageText<'a>, bool>,
}

impl<'a> Memo<'a> {
    fn clean(&mut self, value: &str, max_chars: usize) -> Option<String> {
        let known = self.text.entry(max_chars).or_default();
        if let Some(cleaned) = known.get(value) {
            return cleaned.clone();
        }
        let cleaned = clean_text(value, max_chars);
        known.insert(value.to_string(), cleaned.clone());
        cleaned
    }

    fn is_navigation(&mut self, event: &'a ActivityEvent) -> bool {
        *self
            .navigation
            .entry(page_text(event))
            .or_insert_with(|| is_navigation_event(event))
    }

    /// The sanitized URL and its host without `www.`.
    fn url(&mut self, value: &str) -> (Option<String>, Option<String>) {
        if let Some(parsed) = self.urls.get(value) {
            return parsed.clone();
        }
        let url = safe_web_url(value);
        let domain = url
            .as_deref()
            .and_then(|value| url::Url::parse(value).ok())
            .and_then(|value| value.host_str().map(str::to_string))
            .map(|host| host.trim_start_matches("www.").to_string());
        self.urls
            .insert(value.to_string(), (url.clone(), domain.clone()));
        (url, domain)
    }
}

fn normalize<'a>(
    event: &'a ActivityEvent,
    clean_title: Option<String>,
    memo: &mut Memo<'a>,
) -> EvidenceItem {
    let (start, end) = event_interval(event);
    let observed = matches!(
        event.source,
        ActivitySource::AppFocus | ActivitySource::ChromeExtension
    );
    let (url, domain) = event
        .url
        .as_deref()
        .map_or((None, None), |value| memo.url(value));
    let search_query = event
        .search_query
        .as_deref()
        .and_then(|query| memo.clean(query, MAX_QUERY_CHARS));
    let kind = match event.source {
        ActivitySource::EditorHistory => EvidenceKind::Edit,
        ActivitySource::GitCommit => EvidenceKind::Commit,
        _ if search_query.is_some() => EvidenceKind::Search,
        ActivitySource::AppFocus => EvidenceKind::Focus,
        ActivitySource::ChromeHistory => EvidenceKind::Page,
        ActivitySource::ChromeExtension => EvidenceKind::Extension,
    };
    let mut item = EvidenceItem {
        event_id: event.id.unwrap_or_default(),
        occurred_at: start,
        ended_at: if observed { end } else { start },
        duration_seconds: event.duration_seconds.max(0),
        observed,
        app: memo
            .clean(&event.app_name, MAX_TITLE_CHARS)
            .unwrap_or_default(),
        kind,
        title: None,
        domain,
        url,
        search_query,
        relative_path: None,
        file_name: None,
        workspace: None,
        branch: None,
        changed_files: Vec::new(),
        navigation: memo.is_navigation(event),
    };
    if kind == EvidenceKind::Edit {
        // Editor saves: window title "{workspace} — {relative path}", page title the path.
        let (workspace, title_path) = event
            .window_title
            .as_deref()
            .and_then(|title| title.split_once(" — "))
            .map_or((None, None), |(workspace, path)| {
                (Some(workspace), Some(path))
            });
        item.relative_path = event
            .page_title
            .as_deref()
            .or(title_path)
            .and_then(relative_path);
        item.file_name = item
            .relative_path
            .as_deref()
            .and_then(|path| path.rsplit('/').next())
            .map(str::to_string);
        item.workspace = workspace.and_then(|value| memo.clean(value, MAX_TITLE_CHARS));
        item.title = item.file_name.clone();
    } else if kind == EvidenceKind::Commit {
        // Commits: page title the subject, window title
        // "{workspace} — {subject} · {branch} · {files}". The subject is
        // untrusted text the user wrote; it is cleaned like any title.
        let subject = event.page_title.as_deref().unwrap_or_default();
        let parsed = event
            .window_title
            .as_deref()
            .and_then(|title| crate::platform::git_commits::parse_commit_title(title, subject));
        item.title = memo.clean(subject, MAX_TITLE_CHARS);
        if let Some(parsed) = parsed {
            item.workspace = memo.clean(&parsed.workspace, MAX_TITLE_CHARS);
            item.branch = memo.clean(&parsed.branch, MAX_TITLE_CHARS);
            item.changed_files = parsed
                .files
                .iter()
                .filter_map(|file| relative_path(file))
                .collect();
        }
    } else {
        item.title = clean_title.and_then(|title| memo.clean(&title, MAX_TITLE_CHARS));
    }
    item
}

/// A workspace-relative path, or `None` for anything absolute or unsafe.
fn relative_path(value: &str) -> Option<String> {
    let value = value.trim().replace('\\', "/");
    let absolute = value.starts_with('/')
        || value.starts_with('~')
        || value.contains("://")
        || value.as_bytes().get(1) == Some(&b':')
        || value.split('/').any(|part| part == "..");
    if absolute || value.is_empty() {
        return None;
    }
    clean_text(&value, MAX_PATH_CHARS).filter(|clean| *clean == value)
}

/// Title endings of search engines' result pages ("rust retry - Google Search").
const SEARCH_TITLE_ENDINGS: &[&str] = &[
    " - google search",
    " - google 検索",
    " - google 검색",
    " - google 搜索",
    " - google 搜尋",
    " - google-suche",
    " - google zoeken",
    " - recherche google",
    " - buscar con google",
    " - pesquisa google",
    " - cerca con google",
    " - bing",
    " - search",
    " at duckduckgo",
    " - duckduckgo",
    " - brave search",
    " - kagi search",
    " - ecosia",
    " - startpage search results",
    " - yahoo search results",
];

/// Whether a page or window title is a search engine's results page, so it
/// carries the query in its text.
pub(crate) fn is_search_title(title: &str) -> bool {
    let lower = title.trim().to_lowercase();
    SEARCH_TITLE_ENDINGS
        .iter()
        .any(|ending| lower.ends_with(ending) || lower.contains(&format!("{ending} ")))
}

/// Whether a URL is a search engine's results page.
pub(crate) fn is_search_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let host = parsed
        .host_str()
        .unwrap_or_default()
        .trim_start_matches("www.")
        .to_ascii_lowercase();
    let engine = host == "google.com"
        || host.starts_with("google.")
        || matches!(
            host.as_str(),
            "bing.com"
                | "duckduckgo.com"
                | "html.duckduckgo.com"
                | "search.brave.com"
                | "kagi.com"
                | "ecosia.org"
                | "startpage.com"
                | "search.yahoo.com"
        );
    let youtube = matches!(host.as_str(), "youtube.com" | "m.youtube.com")
        && parsed.path().starts_with("/results");
    youtube
        || (engine
            && matches!(
                parsed.path().trim_end_matches('/'),
                "" | "/search" | "/html"
            ))
}

/// Whether a stored event shows a search: a query, or a results page by
/// URL or title.
pub(crate) fn is_search_event(event: &ActivityEvent) -> bool {
    event.search_query.is_some()
        || event.url.as_deref().is_some_and(is_search_url)
        || [event.page_title.as_deref(), event.window_title.as_deref()]
            .into_iter()
            .flatten()
            .any(is_search_title)
}

/// Display text without secrets, email addresses or absolute local paths.
pub(crate) fn clean_text(value: &str, max_chars: usize) -> Option<String> {
    let safe = crate::context::safe_detail(value, max_chars)?;
    let words = safe
        .split_whitespace()
        .map(|word| {
            let bare = word.trim_matches(|character: char| {
                matches!(
                    character,
                    '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '<' | '>'
                )
            });
            let email = bare
                .split_once('@')
                .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'));
            let local_path = (bare.starts_with('/') && bare[1..].contains('/'))
                || bare.starts_with("~/")
                || bare.to_ascii_lowercase().starts_with("file:");
            if email {
                "[email]"
            } else if local_path {
                "[local-path-redacted]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    (!words.is_empty()).then_some(words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Settings;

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

    #[test]
    fn site_labels_name_the_registrable_domain() {
        assert_eq!(
            site_label("app.greenhouse.io").as_deref(),
            Some("greenhouse")
        );
        assert_eq!(site_label("docs.stripe.com").as_deref(), Some("stripe"));
        assert_eq!(site_label("www.bbc.co.uk").as_deref(), Some("bbc"));
        assert_eq!(site_label("localhost"), None);
        assert_eq!(site_label("127.0.0.1"), None);
    }

    #[test]
    fn a_cut_load_never_leaves_a_partial_second() {
        let db = Database::in_memory().unwrap();
        let start = 1_000_000;
        let total = EVIDENCE_EVENT_CEILING + 50;
        let events = (0..total)
            .map(|index| {
                let at = start + (index as i64 / 2) * 10;
                (
                    event(
                        0,
                        at,
                        5,
                        ActivitySource::AppFocus,
                        "Code",
                        "main.rs — memoprism",
                    ),
                    format!("cut-{index}"),
                )
            })
            .map(|(mut event, fingerprint)| {
                event.id = None;
                (event, fingerprint)
            })
            .collect::<Vec<_>>();
        db.insert_events(&events).unwrap();
        let end = start + (total as i64 - 1) / 2 * 10;
        let (loaded, from) = load_events(&db, start, end).unwrap();
        assert!(from > start);
        assert!(loaded.iter().all(|event| event.occurred_at >= from));
        // Every stored event from `from` on was loaded.
        let stored: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM activity_events WHERE occurred_at >= ?1",
                [from],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(loaded.len() as i64, stored);
        let (all, from) = load_events(&db, end - 95, end).unwrap();
        assert_eq!((all.len(), from), (20, end - 95));
    }

    #[test]
    fn editor_saves_carry_relative_paths_and_never_absolute_ones() {
        let mut save = event(
            1,
            100,
            0,
            ActivitySource::EditorHistory,
            "Code",
            "memoprism — src/collector.rs",
        );
        save.page_title = Some("src/collector.rs".into());
        let mut absolute = event(
            2,
            200,
            0,
            ActivitySource::EditorHistory,
            "Code",
            "memoprism — /Users/someone/memoprism/src/main.rs",
        );
        absolute.page_title = Some("/Users/someone/memoprism/src/main.rs".into());
        let terminal = event(
            3,
            300,
            60,
            ActivitySource::AppFocus,
            "Terminal",
            "/Users/someone/memoprism — zsh /opt/tools/bin",
        );
        let set = EvidenceSet::from_parts(
            vec![terminal, absolute, save],
            Vec::new(),
            &Exclusions::default(),
        );
        assert_eq!(set.items[0].kind, EvidenceKind::Edit);
        assert_eq!(
            set.items[0].relative_path.as_deref(),
            Some("src/collector.rs")
        );
        assert_eq!(set.items[0].file_name.as_deref(), Some("collector.rs"));
        assert_eq!(set.items[0].workspace.as_deref(), Some("memoprism"));
        assert_eq!(set.items[1].relative_path, None);
        assert_eq!(set.items[1].file_name, None);
        let serialized = serde_json::to_string(&set.items).unwrap();
        assert!(!serialized.contains("/Users/"), "{serialized}");
        assert!(!serialized.contains("/opt/tools"), "{serialized}");
    }

    #[test]
    fn commits_become_unobserved_commit_evidence_with_workspace_branch_and_files() {
        let mut commit = event(
            1,
            100,
            0,
            ActivitySource::GitCommit,
            "Code",
            "memoprism — Switch auth to passkeys · feature/passkeys · src/auth.rs, docs/auth.md",
        );
        commit.ended_at = None;
        commit.page_title = Some("Switch auth to passkeys".into());
        let set = EvidenceSet::from_parts(vec![commit], Vec::new(), &Exclusions::default());
        let item = &set.items[0];
        assert_eq!(item.kind, EvidenceKind::Commit);
        assert!(!item.observed);
        assert_eq!(item.ended_at, item.occurred_at);
        assert_eq!(item.title.as_deref(), Some("Switch auth to passkeys"));
        assert_eq!(item.workspace.as_deref(), Some("memoprism"));
        assert_eq!(item.branch.as_deref(), Some("feature/passkeys"));
        assert_eq!(item.changed_files, ["src/auth.rs", "docs/auth.md"]);
    }

    #[test]
    fn pages_lose_queries_accounts_and_navigation_views() {
        let mut search = event(
            1,
            100,
            30,
            ActivitySource::ChromeHistory,
            "Google Chrome",
            "macOS accessibility permissions - Google Search",
        );
        search.url = Some("https://www.google.com/search?q=macOS+accessibility".into());
        search.search_query = Some("macOS accessibility permissions".into());
        let mut inbox = event(
            2,
            200,
            30,
            ActivitySource::ChromeHistory,
            "Google Chrome",
            "Inbox (12) - me@example.com - Gmail",
        );
        inbox.url = Some("https://mail.google.com/mail/u/0/#inbox".into());
        let mut mail = event(
            3,
            300,
            30,
            ActivitySource::ChromeExtension,
            "Google Chrome",
            "Release notes - me@example.com - Gmail",
        );
        mail.url = Some("https://mail.google.com/mail/u/0/#inbox/abc".into());
        let set = EvidenceSet::from_parts(
            vec![search, inbox, mail],
            Vec::new(),
            &Exclusions::default(),
        );
        assert_eq!(set.items[0].kind, EvidenceKind::Search);
        assert_eq!(
            set.items[0].url.as_deref(),
            Some("https://www.google.com/search")
        );
        assert_eq!(set.items[0].domain.as_deref(), Some("google.com"));
        assert!(set.items[1].navigation);
        assert_eq!(set.items[1].title, None);
        assert_eq!(set.items[2].title.as_deref(), Some("Release notes"));
        assert!(!set.items[2].navigation);
        // History visits are instants; live tabs are observed time.
        assert_eq!(set.items[0].ended_at, 100);
        assert_eq!(set.items[2].ended_at, 330);
    }

    #[test]
    fn excluded_apps_sites_times_and_memoprism_never_become_evidence() {
        let settings = Settings {
            excluded_apps: vec!["Slack".into()],
            excluded_domains: vec!["secret.example".into()],
            ..Default::default()
        };
        let rules = Exclusions::from_settings(&settings);
        let mut page = event(
            2,
            200,
            30,
            ActivitySource::ChromeHistory,
            "Google Chrome",
            "Plan",
        );
        page.url = Some("https://secret.example/plan".into());
        let segment = |id: i64, apps: &[&str], title: &str| screen_context::Segment {
            id,
            started_at: 100,
            ended_at: 400,
            apps: apps.iter().map(|app| app.to_string()).collect(),
            title: title.into(),
            summary: String::new(),
            artifacts: Vec::new(),
            actions: Vec::new(),
        };
        let set = EvidenceSet::from_parts(
            vec![
                event(1, 100, 60, ActivitySource::AppFocus, "Slack", "general"),
                page,
                event(3, 300, 60, ActivitySource::AppFocus, "Memoprism", "Now"),
                event(
                    4,
                    400,
                    60,
                    ActivitySource::AppFocus,
                    "Code",
                    "main.rs — memoprism",
                ),
            ],
            vec![
                segment(1, &["Slack"], "Chat"),
                segment(2, &["Code"], "Reviewing secret.example notes"),
                segment(3, &["Code"], "Editing main.rs"),
            ],
            &rules,
        );
        assert_eq!(
            set.items
                .iter()
                .map(|item| item.event_id)
                .collect::<Vec<_>>(),
            [4]
        );
        assert_eq!(
            set.segments
                .iter()
                .map(|segment| segment.id)
                .collect::<Vec<_>>(),
            [3]
        );
        assert!(set.segments[0].model_derived);
    }
}
