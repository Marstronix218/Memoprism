//! What a stretch of time held, for questions that name a time but no topic
//! ("What was I working on yesterday?"). There is no word to match, so the
//! answer is the period itself: its work sessions, apps, pages and screen
//! summaries, under the current exclusions.

use std::collections::{HashMap, HashSet};

use chrono::{Local, TimeZone};

use super::{
    evidence::segment_allowed,
    sessions::{sessions_between, StoredSession},
    summary::{display_headline, duration},
    understanding::{clean, session_narrative},
};
use crate::{
    db::{is_activity_query_stopword, merged_interval_seconds, Database},
    error::AppResult,
    exclusions::Exclusions,
    models::RecentActivityItem,
    progress::classify::names_file,
    screen_context::{segments_between, Segment},
};

const MAX_SESSIONS: usize = 6;
const MAX_SCREENS: usize = 6;
const MAX_APPS: usize = 5;
const MAX_PAGES: usize = 8;
const TEXT_MAX_CHARS: usize = 280;
/// Apps in front for less than this say nothing about the period.
const MIN_APP_SECONDS: i64 = 60;

/// Words that only phrase a question about a period, besides the activity
/// stopwords. They apply only when nothing else is asked for, so "research
/// notes yesterday" still searches for its words.
const PHRASING: &str =
    "a all am an and any anything app apps are at been being busy by can d day did \
    didn do everything finish finished focus focused for get going got had happen happened has \
    give hey how i in is just lately latest list ll look looked looking m main mainly make me \
    most mostly my of on \
    or our out over past read reading research researched researching s see seen so some something \
    stuff summarise summarize summary t task tasks the there things to up us use used ve was we \
    went were what whats work yesterdays todays";

/// Whether the question names a time and nothing else to look for. A word it
/// does not know ("AWS yesterday") is a topic, however short.
pub(crate) fn asks_about_period(query: &str) -> bool {
    crate::commands::states_time(query) && has_no_topic(query)
}

/// Whether every word only phrases a question about a time or recent work.
pub(crate) fn has_no_topic(query: &str) -> bool {
    let query = &super::dates::without(query);
    let phrasing = PHRASING.split_whitespace().collect::<HashSet<_>>();
    // "In chronological order" says how to list the work, not what to find.
    let ordered = super::asked::wants_oldest_first(query);
    query
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .all(|word| {
            word.chars().all(|character| character.is_ascii_digit())
                || phrasing.contains(word.as_str())
                || (ordered && matches!(word.as_str(), "order" | "newest"))
                || (is_activity_query_stopword(&word) && !SUBJECTS.contains(&word.as_str()))
        })
}

/// Whether the question asks what was seen or done ("When did I read about
/// zebras?", "What was I working on yesterday?"), not for help with something
/// ("What should I read next?"). A decision is not activity.
pub(crate) fn asks_what_happened(question: &str) -> bool {
    let words = question
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    let any = |listed: &str| {
        words
            .iter()
            .any(|word| listed.split_whitespace().any(|known| known == word))
    };
    any("i") && any(PAST) && !any(AHEAD) && (any(OBSERVED) || asks_about_period(question))
}

const PAST: &str = "did was have had ve been";
/// What Memoprism can see someone do.
const OBSERVED: &str = "\
    read see seen open opened visit visited view viewed watch watched browse browsed \
    search searched google googled edit edited spend spent";
/// The answer is about what comes next, or is advice.
const AHEAD: &str = "\
    should would could can will shall may might must need next tomorrow recommend suggest \
    enough else similar like instead better best";

/// Activity stopwords that can still be the thing asked about ("in Chrome").
const SUBJECTS: &[&str] = &["architecture", "browser", "chrome"];

/// One project's share of a period.
pub(crate) struct Scope<'a> {
    pub event_ids: &'a HashSet<i64>,
    pub project_keys: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PeriodSession {
    pub title: String,
    pub project: Option<String>,
    pub narrative: Option<String>,
    pub started_at: i64,
    pub ended_at: i64,
}

impl PeriodSession {
    /// "Dec 23, 14:10–15:40", with the project ahead when it has one.
    pub(crate) fn label(&self) -> String {
        let format = |at: i64, format: &str| {
            Local
                .timestamp_opt(at, 0)
                .single()
                .map(|time| time.format(format).to_string())
                .unwrap_or_default()
        };
        let time = format!(
            "{}–{}",
            format(self.started_at, "%b %-d, %H:%M"),
            format(self.ended_at, "%H:%M")
        );
        match &self.project {
            Some(project) => format!("{project}, {time}"),
            None => time,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Period {
    /// Most observed work first.
    pub sessions: Vec<PeriodSession>,
    /// Spread over the period, newest first.
    pub screens: Vec<Segment>,
    /// Foreground seconds per app, most first.
    pub apps: Vec<(String, i64)>,
    /// Distinct pages and windows, most often seen first.
    pub pages: Vec<RecentActivityItem>,
}

impl Period {
    pub(crate) fn is_empty(&self) -> bool {
        self.sessions.is_empty()
            && self.screens.is_empty()
            && self.apps.is_empty()
            && self.pages.is_empty()
    }

    /// "Code 2 h 5 min, Figma 40 min".
    pub(crate) fn apps_label(&self) -> Option<String> {
        (!self.apps.is_empty()).then(|| {
            self.apps
                .iter()
                .map(|(app, seconds)| format!("{app} {}", duration(*seconds)))
                .collect::<Vec<_>>()
                .join(", ")
        })
    }
}

pub(crate) fn load(
    db: &Database,
    rules: &Exclusions,
    start: i64,
    end: i64,
    scope: Option<&Scope>,
) -> AppResult<Period> {
    let mut stored = sessions_between(db, start, end)?;
    stored.retain(|session| {
        // A session across midnight belongs to the day that holds its middle.
        let middle = session.started_at + (session.ended_at - session.started_at) / 2;
        (start..=end).contains(&middle)
            && scope.is_none_or(|scope| {
                session
                    .project_key
                    .as_ref()
                    .is_some_and(|key| scope.project_keys.contains(key))
            })
    });
    stored.sort_by_key(|session| {
        std::cmp::Reverse((
            session.active_seconds,
            session.event_count,
            session.ended_at,
        ))
    });
    let mut titles = HashSet::new();
    let sessions = stored
        .iter()
        .filter_map(|session| period_session(rules, session))
        .filter(|session| titles.insert((session.project.clone(), session.title.clone())))
        .take(MAX_SESSIONS)
        .collect();

    // Screen summaries carry no project, so a project's answer leaves them out.
    let mut screens = match scope {
        Some(_) => Vec::new(),
        None => segments_between(db, start, end)?,
    };
    screens.retain(|segment| {
        (start..=end).contains(&segment.ended_at) && segment_allowed(segment, rules)
    });
    screens.sort_by_key(|segment| std::cmp::Reverse(segment.ended_at));
    let mut titles = HashSet::new();
    screens.retain(|segment| titles.insert(segment.title.to_lowercase()));
    let screens = spread(screens, MAX_SCREENS);

    let seen = db.period_activity(start, end, rules, scope.map(|scope| scope.event_ids))?;
    let mut apps = app_seconds(seen.app_intervals);
    apps.retain(|(app, seconds)| *seconds >= MIN_APP_SECONDS && !rules.mentions_excluded(app));
    apps.truncate(MAX_APPS);
    let mut pages = seen.items;
    pages.retain(|item| {
        // An app without a title is in the app times.
        (item.title.is_some() || item.url.is_some())
            && !is_sign_in(item.title.as_deref(), item.url.as_deref())
            && item.title.as_deref().is_none_or(|title| {
                !title.eq_ignore_ascii_case(&item.app_name) && !rules.mentions_excluded(title)
            })
    });
    pages.sort_by(|left, right| {
        (right.occurrences, right.last_seen_at)
            .cmp(&(left.occurrences, left.last_seen_at))
            .then_with(|| left.title.cmp(&right.title))
    });
    pages.truncate(MAX_PAGES);

    Ok(Period {
        sessions,
        screens,
        apps,
        pages,
    })
}

/// `count` items evenly from first to last: the newest alone would show only
/// the last hour of a week.
fn spread<T>(items: Vec<T>, count: usize) -> Vec<T> {
    let last = items.len().saturating_sub(1);
    if items.len() <= count {
        return items;
    }
    let kept = (0..count)
        .map(|index| index * last / (count - 1))
        .collect::<HashSet<_>>();
    items
        .into_iter()
        .enumerate()
        .filter(|(index, _)| kept.contains(index))
        .map(|(_, item)| item)
        .collect()
}

/// Sign-in pages are passed through often and say nothing about the work.
pub(crate) fn is_sign_in(title: Option<&str>, url: Option<&str>) -> bool {
    const TITLES: &[&str] = &[
        "sign in",
        "signing in",
        "signin",
        "log in",
        "logging in",
        "login",
        "ログイン",
    ];
    let titled = title.is_some_and(|title| {
        let title = title.trim().to_lowercase();
        // "login.ts" is a file someone works on.
        if title.split_whitespace().next().is_some_and(names_file) {
            return false;
        }
        TITLES.iter().any(|start| {
            title.strip_prefix(start).is_some_and(|rest| {
                // "Login - Site", "Sign in…", not "Login flow redesign".
                let rest = rest.trim_start();
                rest.is_empty()
                    || rest.starts_with(['-', '–', '—', '|', '·', ':', '…', '.'])
                    || rest.starts_with("to ")
            })
        })
    });
    let address = url
        .and_then(|url| url::Url::parse(url).ok())
        .is_some_and(|url| {
            url.host_str().is_some_and(|host| {
                ["accounts.", "login.", "auth.", "sso."]
                    .iter()
                    .any(|start| host.starts_with(start))
            }) || url.path_segments().is_some_and(|mut segments| {
                segments.any(|segment| {
                    matches!(
                        segment.to_ascii_lowercase().as_str(),
                        "login" | "signin" | "sign-in" | "sign_in" | "oauth"
                    )
                })
            })
        });
    // A page on the user's own machine is work, also when it is a login page.
    let local = url.is_some_and(|url| {
        url::Url::parse(url).is_ok_and(|url| {
            url.host_str()
                .is_some_and(|host| host == "localhost" || host == "127.0.0.1")
        })
    });
    (titled || address) && !local
}

fn period_session(rules: &Exclusions, session: &StoredSession) -> Option<PeriodSession> {
    Some(PeriodSession {
        title: clean(
            rules,
            &display_headline(&session.facts, session.active_seconds),
            TEXT_MAX_CHARS,
        )?,
        project: session
            .project_name
            .as_deref()
            .and_then(|name| clean(rules, name, 100)),
        narrative: session_narrative(rules, session),
        started_at: session.started_at,
        ended_at: session.ended_at,
    })
}

fn app_seconds(intervals: HashMap<String, Vec<(i64, i64)>>) -> Vec<(String, i64)> {
    let mut apps = intervals
        .into_iter()
        .map(|(app, mut intervals)| (app, merged_interval_seconds(&mut intervals)))
        .collect::<Vec<_>>();
    apps.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    apps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ActivityEvent, ActivitySource};

    #[test]
    fn what_was_seen_or_done_is_told_from_asking_for_help() {
        for question in [
            "What was I working on yesterday?",
            "When did I read about zebras?",
            "Have I seen this invoice before?",
            "How much time did I spend in Slack this week?",
            "Which videos have I watched about sourdough?",
            "What did I do on December 3?",
        ] {
            assert!(asks_what_happened(question), "{question}");
        }
        for question in [
            "What should I read next?",
            "I read the visa rules, what do I need?",
            "What did I decide about hosting?",
            "Why did I pick Hetzner?",
            "What should I do on Saturday?",
            "Which film did I watch that is like the ones I love?",
            "Who won the football last night?",
            "Where did I leave off on Atlas?",
        ] {
            assert!(!asks_what_happened(question), "{question}");
        }
    }

    #[test]
    fn only_questions_without_a_topic_ask_about_the_period() {
        for question in [
            "What was I working on yesterday?",
            "What have I been researching this week?",
            "what did I do today",
            "What happened in the past 7 days?",
            "How long did I work yesterday?",
            "yesterday",
            "Recap this week in chronological order",
            "What did I do last week, oldest first?",
            "What was I doing in the past 17 days?",
            "What did I do on December 3?",
            "What did I do in September?",
        ] {
            assert!(asks_about_period(question), "{question}");
        }
        for question in [
            "What was I working on?",
            "What did I do on Memoprism yesterday?",
            "AWS yesterday",
            "research notes yesterday",
            "What did I do in Chrome yesterday?",
            "Go project yesterday",
            "昨日 yesterday",
            "my order yesterday",
            "What did I read about Kyoto on December 3?",
        ] {
            assert!(!asks_about_period(question), "{question}");
        }
    }

    #[test]
    fn screen_summaries_from_excluded_hours_stay_out() {
        let segment = Segment {
            id: 1,
            started_at: 1_000,
            ended_at: 1_600,
            apps: vec!["Code".into()],
            title: "Late work".into(),
            summary: "Edited a file".into(),
            artifacts: vec![],
            actions: vec![],
        };
        assert!(segment_allowed(&segment, &Exclusions::default()));
        let paused = Exclusions::from_settings(&crate::models::Settings {
            excluded_time_windows: vec![crate::exclusions::TimeWindow {
                days: (0..7).collect(),
                start_minute: 0,
                end_minute: 23 * 60 + 59,
            }],
            ..Default::default()
        });
        assert!(!segment_allowed(&segment, &paused));
    }

    #[test]
    fn screens_are_spread_over_the_period() {
        assert_eq!(spread((0..3).collect(), 6), [0, 1, 2]);
        assert_eq!(spread((0..51).collect(), 6), [0, 10, 20, 30, 40, 50]);
    }

    #[test]
    fn sign_in_pages_are_not_work() {
        for (title, url) in [
            ("Sign in - Google Accounts", None),
            ("ログイン - Google アカウント", None),
            ("Signing in…", None),
            ("Signing in...", None),
            ("login.example.com - Google Chrome", None),
            ("login.example.com/start/index.html", None),
            ("HubSpot", Some("https://app.hubspot.com/login/sso")),
            ("Continue", Some("https://accounts.google.com/v3")),
        ] {
            assert!(is_sign_in(Some(title), url), "{title}");
        }
        for (title, url) in [
            ("Login flow redesign – Figma", None),
            ("login.ts - Acme", None),
            ("Login.tsx — Acme", None),
            ("Sign in", Some("http://localhost:3000/login")),
            ("Quarterly plan", Some("https://docs.example.com/plan")),
        ] {
            assert!(!is_sign_in(Some(title), url), "{title}");
        }
    }

    fn event(at: i64, app: &str, title: &str, seconds: i64) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at + seconds),
            duration_seconds: seconds,
            app_name: app.into(),
            window_title: Some(title.into()),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        }
    }

    #[test]
    fn a_period_holds_its_own_apps_and_pages_and_honours_exclusions_and_scope() {
        let db = Database::in_memory().unwrap();
        for (index, event) in [
            // Runs 100 s into the period.
            event(900, "Code", "early.rs", 200),
            event(1_200, "Code", "main.rs", 300),
            event(1_600, "Code", "main.rs", 100),
            event(2_000, "Signal", "Private chat", 500),
            event(9_000, "Figma", "Later", 500),
        ]
        .iter()
        .enumerate()
        {
            db.insert_event(event, &format!("event-{index}")).unwrap();
        }
        let rules = Exclusions::new(&["Signal".into()], &[], &[]);

        let period = load(&db, &rules, 1_000, 5_000, None).unwrap();

        assert_eq!(period.apps, [("Code".to_string(), 500)]);
        let titles = |period: &Period| {
            period
                .pages
                .iter()
                .filter_map(|item| item.title.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(&period), ["main.rs", "early.rs"]);

        let nothing = HashSet::new();
        let scope = Scope {
            event_ids: &nothing,
            project_keys: &[],
        };
        assert!(load(&db, &rules, 1_000, 5_000, Some(&scope))
            .unwrap()
            .is_empty());
    }
}
