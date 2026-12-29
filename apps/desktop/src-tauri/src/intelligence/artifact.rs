//! The last thing worked on in a project that is worth going back to.

use std::collections::HashMap;

use rusqlite::Connection;
use serde::Serialize;

use super::{
    evidence::{clean_text, is_search_event, site_label, EvidenceItem, EvidenceKind, EvidenceSet},
    period::is_sign_in,
    sessions::OF_PROJECTS,
    summary::{looks_like_document, window_title},
};
use crate::{
    agent::normalize::{
        app_category, canonical_app_name, domain_category, domain_matches, is_noise_app,
        is_sensitive_domain,
    },
    db::Database,
    error::AppResult,
    exclusions::Exclusions,
    games::Games,
    models::ActivityEvent,
    platform::normalized_application_name,
    projects::project_key,
};

/// What was seen, never what it was for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LastArtifact {
    /// Cleaned title of the page, document or window, or a relative file path.
    pub label: String,
    /// App or browser it was seen in.
    pub app: String,
    pub at: i64,
    /// `edited` only for a recorded save or commit, otherwise `viewed`.
    pub verb: &'static str,
    /// The page itself, only when it was recorded and may be opened again.
    pub url: Option<String>,
    /// Whether `app` may be opened by name.
    pub can_open_app: bool,
}

/// Newest sessions looked at for one project.
const MAX_SESSIONS: usize = 16;
/// Newest events read of one session.
const MAX_EVENTS: usize = 150;
/// A window in front for less was only passed.
const MIN_FOCUS_SECONDS: i64 = 10;
/// In front for this long in a session, something was worked on.
const WORKED_SECONDS: i64 = 60;
const DAY: i64 = 86_400;
const LABEL_MAX_CHARS: usize = 160;

/// Title parts, lowercase and without a number after them, of a window or
/// page nobody has named.
const UNNAMED: &[&str] = &[
    "untitled",
    "untitled document",
    "untitled spreadsheet",
    "untitled presentation",
    "new tab",
    "new window",
    "start page",
    "about:blank",
    "loading",
    "loading…",
    "loading...",
    "無題",
    "無題のドキュメント",
    "無題のスプレッドシート",
    "無題のプレゼンテーション",
    "名称未設定",
    "新しいタブ",
    "新規タブ",
    "新しいウィンドウ",
];
/// Title parts that name a place in an app rather than a thing.
const PLACES: &[&str] = &[
    "home",
    "welcome",
    "inbox",
    "settings",
    "preferences",
    "dashboard",
    "drafts",
    "recents",
    "ホーム",
    "設定",
    "受信トレイ",
];
/// Services that end the title of their own pages.
const SERVICES: &[&str] = &[
    "figma",
    "miro",
    "canva",
    "notion",
    "linear",
    "google docs",
    "google sheets",
    "google slides",
    "google ドキュメント",
    "google スプレッドシート",
    "google スライド",
];
/// Places to scroll, as hosts and as the last part of a window's title.
const FEEDS: &[&str] = &[
    "facebook.com",
    "instagram.com",
    "x.com",
    "twitter.com",
    "tiktok.com",
    "reddit.com",
    "netflix.com",
    "twitch.tv",
    "news.ycombinator.com",
];
const FEED_TITLES: &[&str] = &[
    "youtube",
    "facebook",
    "instagram",
    "x",
    "twitter",
    "tiktok",
    "reddit",
    "netflix",
    "twitch",
    "hacker news",
];

/// By registry project id, from all retained and allowed work sessions,
/// whatever period is on screen.
pub(crate) fn last_artifacts(
    db: &Database,
    projects: &[(String, Vec<String>)],
) -> AppResult<HashMap<String, LastArtifact>> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let mut found = HashMap::new();
    for (id, keys) in projects {
        if let Some(artifact) = last_artifact(db, &rules, id, keys)? {
            found.insert(id.clone(), artifact);
        }
    }
    Ok(found)
}

/// The newest document, page, design or file; without one, the newest window
/// that at least has a title of its own.
fn last_artifact(
    db: &Database,
    rules: &Exclusions,
    project: &str,
    keys: &[String],
) -> AppResult<Option<LastArtifact>> {
    // The database is held for one short read at a time: others wait for it.
    let sessions = {
        let conn = db.conn();
        let mut statement = conn.prepare_cached(&format!(
            "SELECT id,ended_at FROM work_sessions WHERE {OF_PROJECTS}
             ORDER BY ended_at DESC,id LIMIT {MAX_SESSIONS}"
        ))?;
        let rows = statement.query_map([serde_json::to_string(keys)?], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        rows.collect::<Result<Vec<(String, i64)>, _>>()?
    };
    let mut fallback: Option<(LastArtifact, Worth)> = None;
    for (session, ended_at) in sessions {
        // Nothing this old takes the place of what was looked at since.
        if matches!(&fallback, Some((seen, Worth::Seen)) if seen.at - ended_at > DAY) {
            break;
        }
        let events = session_events(&db.conn(), &session, project)?;
        let Some((artifact, worth)) = in_session(events, rules, keys) else {
            continue;
        };
        if worth == Worth::Worked {
            // A look at something else gives way to work of about that time,
            // not to work of weeks before.
            let looked = fallback
                .filter(|(seen, worth)| *worth == Worth::Seen && seen.at - artifact.at > DAY);
            return Ok(Some(looked.map_or(artifact, |(seen, _)| seen)));
        }
        if fallback.as_ref().is_none_or(|(_, best)| worth > *best) {
            fallback = Some((artifact, worth));
        }
    }
    Ok(fallback.map(|(artifact, _)| artifact))
}

/// How much says that an artifact was worked on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Worth {
    /// Only a window with a title of its own.
    Titled,
    /// A document, page or design that was visited or in front for a moment.
    Seen,
    /// One that was saved, or in front for a while.
    Worked,
}

/// The session's newest events, without interruptions and without those the
/// user moved to another project or none.
fn session_events(
    conn: &Connection,
    session: &str,
    project: &str,
) -> AppResult<Vec<ActivityEvent>> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT a.id,a.occurred_at,a.ended_at,a.duration_seconds,a.app_name,a.window_title,a.url,
                a.page_title,a.search_query,a.browser_profile_id,a.source,a.is_bootstrap
         FROM work_session_events e JOIN activity_events a ON a.id=e.event_id
         LEFT JOIN activity_corrections c ON c.event_id=a.id
         WHERE e.session_id=?1 AND e.attribution<>'interruption'
           AND (COALESCE(c.project_set,0)=0 OR c.project_id IS ?2)
         ORDER BY a.occurred_at DESC,a.id DESC LIMIT {MAX_EVENTS}"
    ))?;
    let rows = statement.query_map([session, project], crate::db::map_activity)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The newest artifact of one session that was worked on, else the newest seen.
fn in_session(
    events: Vec<ActivityEvent>,
    rules: &Exclusions,
    keys: &[String],
) -> Option<(LastArtifact, Worth)> {
    let set = EvidenceSet::without_topics(events, rules);
    let games = Games::learn(&set.events);
    // Newest first.
    let known = set
        .items
        .iter()
        .zip(&set.events)
        .rev()
        .filter(|(item, event)| !(item.navigation || games.has(event)))
        .map(|(item, event)| {
            let found = if is_search_event(event) {
                Err(Withheld::Page)
            } else {
                candidate(item, event, rules, keys)
            };
            (item, found)
        })
        .collect::<Vec<_>>();
    // The browser window of a page that may not be named shows its title too.
    let refused = known
        .iter()
        .filter(|(item, _)| item.url.is_some())
        .filter_map(|(item, found)| {
            Some((plain_title(item.title.as_deref()?), found.as_ref().err()?))
        })
        .collect::<Vec<_>>();
    let found = known
        .iter()
        .filter_map(|(item, found)| Some((*item, found.clone().ok()??)))
        .filter(|(item, _)| {
            item.url.is_some()
                || app_category(canonical_app_name(&item.app)) != "browser"
                || !item.title.as_deref().map(plain_title).is_some_and(|title| {
                    refused.iter().any(|(page, why)| {
                        let rest = title.strip_prefix(page.as_str());
                        rest.is_some_and(|rest| match (rest.strip_prefix(" - "), why) {
                            (None, _) => rest.is_empty(),
                            (Some(_), Withheld::Page) => true,
                            (Some(rest), Withheld::SignIn) => rest == item.app,
                        })
                    })
                })
        })
        .collect::<Vec<_>>();
    // A visit has no time of its own, but the page's window has its title.
    let mut focused: HashMap<&str, i64> = HashMap::new();
    for (item, (artifact, _)) in found.iter().filter(|(item, _)| item.observed) {
        *focused.entry(&artifact.label).or_default() += item.duration_seconds;
    }
    let worth = |artifact: &LastArtifact, real: bool| {
        let seconds = focused.get(artifact.label.as_str());
        if !real {
            Worth::Titled
        } else if artifact.verb == "edited" || seconds.is_some_and(|it| *it >= WORKED_SECONDS) {
            Worth::Worked
        } else {
            Worth::Seen
        }
    };
    let mut best: Option<(&EvidenceItem, &LastArtifact, Worth)> = None;
    for (item, (artifact, real)) in &found {
        let worth = worth(artifact, *real);
        if best.is_none_or(|(_, _, known)| worth > known) {
            best = Some((item, artifact, worth));
        }
    }
    let (item, artifact, worth) = best?;
    if worth == Worth::Titled {
        return Some((artifact.clone(), worth));
    }
    // A window of a file saved in the same session: the save says more.
    let saved = found.iter().find(|(save, _)| {
        save.kind == EvidenceKind::Edit
            && item.url.is_none()
            && save.file_name.as_ref().is_some_and(|name| {
                artifact
                    .label
                    .split_whitespace()
                    .any(|word| word.trim_matches(['●', '*', '•']) == name)
            })
    });
    if let Some((_, (edited, _))) = saved {
        return Some((edited.clone(), Worth::Worked));
    }
    // A browser window has no address of its own; a visit to the page has.
    let url = artifact.url.clone().or_else(|| {
        found
            .iter()
            .filter(|(visit, _)| visit.url.is_some())
            .find(|(_, (visit, _))| visit.label == artifact.label)
            .and_then(|(_, (visit, _))| visit.url.clone())
    });
    Some((
        LastArtifact {
            url,
            ..artifact.clone()
        },
        worth,
    ))
}

/// Something whose title says what may not be shown, as opposed to nothing.
#[derive(Debug, Clone, Copy)]
enum Withheld {
    Page,
    /// Often titled like the app behind it, whose windows are fine.
    SignIn,
}

fn candidate(
    item: &EvidenceItem,
    event: &ActivityEvent,
    rules: &Exclusions,
    keys: &[String],
) -> Result<Option<(LastArtifact, bool)>, Withheld> {
    let edited = matches!(item.kind, EvidenceKind::Edit | EvidenceKind::Commit);
    let app = canonical_app_name(&item.app);
    let app_kind = app_category(app);
    let host = item.domain.as_deref().unwrap_or_default();
    let path = item
        .url
        .as_deref()
        .and_then(|url| url::Url::parse(url).ok())
        .map(|url| url.path().to_string())
        .unwrap_or_default();
    let site_kind = item
        .domain
        .as_deref()
        .map(|host| domain_category(host, &path));
    let kind = site_kind.unwrap_or_else(|| {
        // A browser window has no address, but its title may end with the service.
        let service = item.title.as_deref().filter(|_| app_kind == "browser");
        let service = service
            .and_then(|title| {
                title
                    .rsplit(" - ")
                    .find(|part| !part.eq_ignore_ascii_case(app))
            })
            .unwrap_or_default();
        match app_category(service) {
            _ if service == "Gmail" => "email",
            private @ ("communication" | "email" | "calendar" | "ai" | "sensitive") => private,
            _ => app_kind,
        }
    });
    if is_noise_app(&item.app)
        || kind == "sensitive"
        || is_sensitive_domain(host)
        || domain_matches(host, FEEDS)
    {
        return Err(Withheld::Page);
    }
    // A commit about signing in is work.
    if !edited && is_sign_in(item.title.as_deref(), event.url.as_deref()) {
        return Err(Withheld::SignIn);
    }
    let label = if item.kind == EvidenceKind::Edit {
        item.relative_path.clone()
    } else if item.kind == EvidenceKind::Commit {
        item.changed_files.first().cloned()
    } else {
        named(item, app_kind == "browser")
    };
    let Some(label) = label.and_then(|label| clean_text(&label, LABEL_MAX_CHARS)) else {
        return Ok(None);
    };
    if rules.mentions_excluded(&label) {
        return Err(Withheld::Page);
    }
    if !edited && keys.contains(&project_key(&label)) {
        return Ok(None);
    }
    let real = edited
        || match kind {
            "terminal" | "communication" | "email" | "calendar" | "ai" | "video" | "search" => {
                false
            }
            _ if item.observed && item.duration_seconds < MIN_FOCUS_SECONDS => false,
            "other" => looks_like_document(&label, &item.app),
            _ => true,
        };
    // Without its query an address can lead to another page, except where the
    // path alone names the document.
    let whole = event
        .url
        .as_deref()
        .is_some_and(|url| !url.contains(['?', '#']) && !has_token(&path))
        || matches!(
            site_kind,
            Some("code-hosting" | "design" | "notes" | "spreadsheet" | "project")
        );
    let url = item.url.clone().filter(|_| whole);
    Ok(Some((
        LastArtifact {
            label,
            app: item.app.clone(),
            at: if item.observed {
                item.ended_at
            } else {
                item.occurred_at
            },
            verb: if edited { "edited" } else { "viewed" },
            url,
            can_open_app: item.kind != EvidenceKind::Commit
                && normalized_application_name(&item.app).is_ok(),
        },
        real,
    )))
}

/// `title` with one kind of dash and without an unread count: "(3) Home".
fn plain_title(title: &str) -> String {
    let title = title.replace(" – ", " - ").replace(" — ", " - ");
    title
        .strip_prefix('(')
        .and_then(|rest| rest.split_once(") "))
        .filter(|(count, _)| count.chars().all(|c| c.is_ascii_digit() || c == '+'))
        .map_or(title.as_str(), |(_, rest)| rest)
        .to_string()
}

/// Whether an address path has a long mix of letters and digits in it, as in
/// a link that signs someone in or resets a password.
fn has_token(path: &str) -> bool {
    path.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| {
            part.len() >= 12
                && part.bytes().any(|c| c.is_ascii_digit())
                && part.bytes().any(|c| c.is_ascii_alphabetic())
        })
}

/// The item's title without the app, the site and generic places in it, or
/// `None` when that leaves no name.
fn named(item: &EvidenceItem, in_browser: bool) -> Option<String> {
    let title = plain_title(item.title.as_deref()?);
    let app = item.app.to_lowercase();
    let site = item.domain.as_deref().and_then(site_label);
    let mut parts = title
        .split(" - ")
        .map(str::trim)
        .filter(|part| {
            let lower = part.to_lowercase();
            part.chars().any(char::is_alphanumeric)
                && lower != app
                && Some(&lower) != site.as_ref()
                && Some(lower.as_str()) != item.domain.as_deref()
        })
        .collect::<Vec<_>>();
    let last = parts.last()?.to_lowercase();
    if in_browser && FEED_TITLES.contains(&last.as_str()) {
        return None;
    }
    if in_browser && SERVICES.contains(&last.as_str()) {
        parts.pop();
    }
    let bare = |part: &str| {
        part.to_lowercase()
            .trim_end_matches(|c: char| c.is_ascii_digit() || c.is_whitespace())
            .to_string()
    };
    if parts
        .iter()
        .any(|part| UNNAMED.contains(&bare(part).as_str()))
    {
        return None;
    }
    parts.retain(|part| !PLACES.contains(&bare(part).as_str()));
    window_title(&parts.join(" - "), &item.app)
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::{
        models::{ActivityEvent, ActivitySource},
        project_registry::create_project,
    };

    const NOW: i64 = 1_798_538_400;

    fn event(at: i64, app: &str, title: &str, source: ActivitySource) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at),
            duration_seconds: 0,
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

    fn window(at: i64, app: &str, title: &str) -> ActivityEvent {
        ActivityEvent {
            ended_at: Some(at + 60),
            duration_seconds: 60,
            ..event(at, app, title, ActivitySource::AppFocus)
        }
    }

    fn page(at: i64, url: &str, title: &str) -> ActivityEvent {
        ActivityEvent {
            url: Some(url.into()),
            page_title: Some(title.into()),
            ..event(at, "Google Chrome", title, ActivitySource::ChromeHistory)
        }
    }

    fn save(at: i64, path: &str) -> ActivityEvent {
        ActivityEvent {
            page_title: Some(path.into()),
            ..event(
                at,
                "Code",
                &format!("acme — {path}"),
                ActivitySource::EditorHistory,
            )
        }
    }

    /// Stores `events` as one session of the project with `key`; returns their ids.
    fn session(db: &Database, id: &str, key: &str, events: &[ActivityEvent]) -> Vec<i64> {
        let start = events.iter().map(|event| event.occurred_at).min().unwrap();
        let end = events.iter().filter_map(|event| event.ended_at).max();
        db.conn()
            .execute(
                "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
                   facts_json,input_hash,updated_at) VALUES(?1,?2,?2,?3,?4,'{}','h',1)",
                params![id, key, start, end],
            )
            .unwrap();
        let mut ids = Vec::new();
        for (index, event) in events.iter().enumerate() {
            db.insert_event(event, &format!("{id}-{index}")).unwrap();
            let conn = db.conn();
            let event_id: i64 = conn
                .query_row("SELECT MAX(id) FROM activity_events", [], |row| row.get(0))
                .unwrap();
            conn.execute(
                "INSERT INTO work_session_events(session_id,event_id,attribution)
                 VALUES(?1,?2,'direct')",
                params![id, event_id],
            )
            .unwrap();
            ids.push(event_id);
        }
        ids
    }

    fn acme() -> (Database, String) {
        let db = Database::in_memory().unwrap();
        let id = create_project(&db, "Acme", None).unwrap().id;
        (db, id)
    }

    fn last(db: &Database, id: &str, key: &str) -> Option<LastArtifact> {
        last_artifacts(db, &[(id.into(), vec![key.into()])])
            .unwrap()
            .remove(id)
    }

    fn label(db: &Database, id: &str) -> Option<String> {
        last(db, id, "acme").map(|artifact| artifact.label)
    }

    #[test]
    fn a_design_from_three_weeks_ago_is_found_past_newer_noise() {
        let (db, id) = acme();
        let then = NOW - 21 * DAY;
        session(
            &db,
            "old",
            "acme",
            &[
                window(then, "Figma", "Pricing v3 – Figma"),
                window(then + 100, "Figma", "Homepage v2 – Figma"),
                window(then + 200, "Terminal", "acme — zsh"),
            ],
        );
        session(
            &db,
            "noise",
            "acme",
            &[
                window(NOW - 900, "Google Chrome", "New Tab - Google Chrome"),
                page(
                    NOW - 800,
                    "https://www.google.com/search?q=acme+secret",
                    "acme secret - Google Search",
                ),
                page(
                    NOW - 700,
                    "https://www.reddit.com/r/acme/",
                    "What Acme got wrong",
                ),
                page(NOW - 650, "https://www.chess.com/play", "Play Acme chess"),
                page(
                    NOW - 600,
                    "https://accounts.acme.com/login",
                    "Sign in - Acme",
                ),
                window(NOW - 500, "Steam", "Acme Tycoon"),
            ],
        );
        assert_eq!(
            last(&db, &id, "acme"),
            Some(LastArtifact {
                label: "Homepage v2".into(),
                app: "Figma".into(),
                at: then + 160,
                verb: "viewed",
                url: None,
                can_open_app: true,
            })
        );
    }

    #[test]
    fn a_passing_look_does_not_displace_the_work() {
        let (db, id) = acme();
        let focus = |at: i64, seconds: i64, title: &str| ActivityEvent {
            ended_at: Some(at + seconds),
            duration_seconds: seconds,
            ..window(at, "Figma", title)
        };
        let lunch = |at| page(at, "https://food.example/acme", "Best lunch near Acme");
        let start = NOW - 7_200;
        session(
            &db,
            "work",
            "acme",
            &[
                focus(start, 5_400, "価格ページ v3 – Figma"),
                lunch(start + 5_500),
                focus(start + 5_600, 11, "Cookie banner – Figma"),
            ],
        );
        assert_eq!(label(&db, &id).as_deref(), Some("価格ページ v3"));
        // Also when the look came a little later, by itself.
        session(&db, "later", "acme", &[lunch(NOW - 60)]);
        assert_eq!(label(&db, &id).as_deref(), Some("価格ページ v3"));
        // After days without other work, it is the last thing seen.
        session(&db, "days", "acme", &[lunch(NOW + 3 * DAY)]);
        assert_eq!(label(&db, &id).as_deref(), Some("Best lunch near Acme"));
        // Something worked on for less time than the longest is still newer work.
        session(
            &db,
            "newest",
            "acme",
            &[focus(NOW + 4 * DAY, 180, "Homepage v2 – Figma")],
        );
        assert_eq!(label(&db, &id).as_deref(), Some("Homepage v2"));
    }

    #[test]
    fn titles_that_name_nothing_are_passed_over() {
        let (db, id) = acme();
        let titles = [
            ("Figma", "Untitled – Figma"),
            ("Figma", "Untitled 2"),
            ("Figma", "無題"),
            ("Pages", "名称未設定 3"),
            ("Google Chrome", "新しいタブ - Google Chrome"),
            ("Google Chrome", "(3) Home"),
            ("Figma", "Figma"),
            ("Notes", ""),
            ("Code", "Acme"),
        ];
        let events = titles
            .iter()
            .enumerate()
            .map(|(index, (app, title))| window(NOW - 900 + index as i64, app, title))
            .collect::<Vec<_>>();
        session(&db, "s1", "acme", &events);
        assert_eq!(last(&db, &id, "acme"), None);
        // Mail in a browser is no document, by its address or by its title.
        session(
            &db,
            "mail",
            "acme",
            &[
                window(
                    NOW - 9_900,
                    "Google Chrome",
                    "Acme invoice - Gmail - Google Chrome",
                ),
                page(
                    NOW - 9_800,
                    "https://acme.slack.com/archives/C1",
                    "Acme launch",
                ),
            ],
        );
        assert_eq!(label(&db, &id).as_deref(), Some("Acme launch"));
        // A terminal's title is better than nothing, a document better still.
        session(
            &db,
            "s2",
            "acme",
            &[window(NOW - 9_000, "Terminal", "acme deploy script")],
        );
        assert_eq!(label(&db, &id).as_deref(), Some("acme deploy script"));
        session(
            &db,
            "s3",
            "acme",
            &[window(NOW - 90_000, "Pages", "料金改定の提案書")],
        );
        assert_eq!(label(&db, &id).as_deref(), Some("料金改定の提案書"));
    }

    #[test]
    fn a_file_named_after_signing_in_is_work_and_a_page_to_sign_in_is_not() {
        let (db, id) = acme();
        session(
            &db,
            "s1",
            "acme",
            &[
                window(NOW - 900, "Cursor", "login.ts - Acme"),
                window(NOW - 800, "Google Chrome", "Log in - Acme - Google Chrome"),
                window(NOW - 750, "Google Chrome", "login.acme.com - Google Chrome"),
                window(NOW - 720, "Figma", "Sign in to Figma"),
                page(NOW - 700, "https://acme.com/login", "Log in - Acme"),
            ],
        );
        assert_eq!(label(&db, &id).as_deref(), Some("login.ts - Acme"));
    }

    #[test]
    fn only_a_saved_file_was_edited() {
        let (db, id) = acme();
        session(
            &db,
            "s1",
            "acme",
            &[
                window(NOW - 900, "Code", "totals.rs — acme"),
                save(NOW - 800, "src/totals.rs"),
                window(NOW - 700, "Code", "totals.rs — acme"),
            ],
        );
        assert_eq!(
            last(&db, &id, "acme"),
            Some(LastArtifact {
                label: "src/totals.rs".into(),
                app: "Code".into(),
                at: NOW - 800,
                verb: "edited",
                url: None,
                can_open_app: true,
            })
        );
        session(
            &db,
            "s2",
            "acme",
            &[window(NOW - 600, "Code", "notes.md — acme")],
        );
        let seen = last(&db, &id, "acme").unwrap();
        assert_eq!(
            (seen.label.as_str(), seen.verb),
            ("notes.md - acme", "viewed")
        );
    }

    #[test]
    fn a_page_opens_only_at_an_address_that_still_leads_to_it() {
        let (db, id) = acme();
        let at = |index: i64| NOW - 9_000 + index * 100;
        for (index, url, title, expected) in [
            (
                0,
                "https://wiki.acme.com/pricing",
                "Pricing options",
                Some("https://wiki.acme.com/pricing"),
            ),
            (
                1,
                "https://www.figma.com/design/abc/Homepage?node-id=1-2",
                "Homepage v3 – Figma",
                Some("https://www.figma.com/design/abc/Homepage"),
            ),
            // Without its query this is another page.
            (2, "https://app.acme.com/view?id=5", "Plan 5", None),
            // An address that may be a key.
            (
                3,
                "https://app.acme.com/invite/8f3ab61c90de47",
                "Launch workspace",
                None,
            ),
        ] {
            session(
                &db,
                &format!("s{index}"),
                "acme",
                &[page(at(index), url, title)],
            );
            let seen = last(&db, &id, "acme").unwrap();
            assert!(title.starts_with(&seen.label), "{seen:?}");
            assert_eq!(seen.url.as_deref(), expected, "{title}");
            assert!(seen.can_open_app);
        }
        // A browser window has no address of its own; the visit has.
        session(
            &db,
            "s9",
            "acme",
            &[
                page(at(9), "https://wiki.acme.com/launch", "Launch plan"),
                window(at(9) + 10, "Google Chrome", "Launch plan - Google Chrome"),
            ],
        );
        let seen = last(&db, &id, "acme").unwrap();
        assert_eq!(seen.label, "Launch plan");
        assert_eq!(seen.at, at(9) + 70);
        assert_eq!(seen.url.as_deref(), Some("https://wiki.acme.com/launch"));
    }

    #[test]
    fn the_window_of_a_page_that_may_not_be_named_is_not_named_either() {
        let (db, id) = acme();
        session(
            &db,
            "s1",
            "acme",
            &[
                window(NOW - 900, "Pages", "Launch brief"),
                page(NOW - 800, "https://www.reddit.com/r/acme/", "Acme gossip"),
                window(NOW - 790, "Google Chrome", "Acme gossip - Google Chrome"),
                window(
                    NOW - 600,
                    "Google Chrome",
                    "acme 評判 - Google 検索 - Google Chrome",
                ),
            ],
        );
        // With an unread count, and a search in a language nobody listed.
        session(
            &db,
            "s2",
            "acme",
            &[
                page(NOW - 500, "https://www.instagram.com/acme", "Acme party"),
                window(NOW - 490, "Google Chrome", "(2) Acme party - Google Chrome"),
                page(
                    NOW - 400,
                    "https://www.google.com/search?q=acme+layoffs",
                    "acme layoffs - Szukaj w Google",
                ),
                window(
                    NOW - 390,
                    "Google Chrome",
                    "acme layoffs - Szukaj w Google - Google Chrome",
                ),
            ],
        );
        assert_eq!(label(&db, &id).as_deref(), Some("Launch brief"));
        // The project's own site only has a title that says nothing.
        session(
            &db,
            "s3",
            "acme",
            &[
                page(NOW - 300, "https://acme.com/", "Acme"),
                page(NOW - 295, "https://app.acme.com/login", "Acme pricing plan"),
                window(NOW - 290, "Figma", "Logo sketch"),
                window(
                    NOW - 200,
                    "Google Chrome",
                    "Acme pricing plan - Google Docs - Google Chrome",
                ),
            ],
        );
        assert_eq!(label(&db, &id).as_deref(), Some("Acme pricing plan"));
    }

    #[test]
    fn excluded_activity_is_passed_over() {
        let (db, id) = acme();
        session(
            &db,
            "s1",
            "acme",
            &[
                window(NOW - 900, "Pages", "Launch brief"),
                window(NOW - 800, "Figma", "Homepage v2"),
                page(
                    NOW - 700,
                    "https://moneyhouse.com/acme",
                    "Acme fee schedule",
                ),
                window(NOW - 600, "Pages", "Notes on moneyhouse.com"),
            ],
        );
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Figma".into()];
            settings.excluded_domains = vec!["moneyhouse.com".into()];
            Ok(())
        })
        .unwrap();
        assert_eq!(label(&db, &id).as_deref(), Some("Launch brief"));
    }

    #[test]
    fn what_the_user_moved_counts_where_they_moved_it() {
        let (db, id) = acme();
        let vega = create_project(&db, "Vega", None).unwrap().id;
        session(
            &db,
            "stays",
            "acme",
            &[window(NOW - 9_000, "Pages", "Launch brief")],
        );
        let ids = session(
            &db,
            "moved",
            "acme",
            &[window(NOW - 900, "Figma", "Homepage v2")],
        );
        assert_eq!(label(&db, &id).as_deref(), Some("Homepage v2"));
        // One activity moved on its own.
        db.conn()
            .execute(
                "INSERT INTO activity_corrections(event_id,project_set,project_id,created_at)
                 VALUES(?1,1,?2,1)",
                params![ids[0], vega],
            )
            .unwrap();
        assert_eq!(label(&db, &id).as_deref(), Some("Launch brief"));
        db.conn()
            .execute("DELETE FROM activity_corrections", [])
            .unwrap();
        // The whole session.
        db.conn()
            .execute(
                "INSERT INTO work_session_overrides(session_id,project_id,created_at)
                 VALUES('moved',?1,1)",
                [&vega],
            )
            .unwrap();
        let both = last_artifacts(
            &db,
            &[
                (id.clone(), vec!["acme".into()]),
                (vega.clone(), vec!["vega".into()]),
            ],
        )
        .unwrap();
        assert_eq!(both[&id].label, "Launch brief");
        assert_eq!(both[&vega].label, "Homepage v2");
    }
}
