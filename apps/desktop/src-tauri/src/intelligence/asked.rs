//! What a question asks for besides its words: a clock time, the app used
//! before Memoprism, recent work in general, or oldest-first order. Read from
//! the question by rule, with the evidence that answers it.

use std::collections::HashSet;

use chrono::{Duration, Local, NaiveDate, TimeZone};
use rusqlite::params;

use super::{
    dates::{self, Deleted},
    evidence::segment_allowed,
    period::{asks_about_period, has_no_topic},
    personal_facts::{decided_between, SharedFact},
};
use crate::{
    db::{map_activity, metadata_contains_query_term, query_relevance, Database},
    error::AppResult,
    exclusions::Exclusions,
    models::ActivitySource,
    platform::is_memoprism_app,
    screen_context::{segments_between, Segment},
};

const MAX_SCREENS: usize = 4;
const MAX_DECIDED: usize = 8;
const MAX_MOMENTS: usize = 12;
const MAX_APP_SWITCHES: usize = 8;
/// "At 3pm" means around then.
const CLOCK_MARGIN_SECONDS: i64 = 15 * 60;
const APP_SWITCH_LOOKBACK_SECONDS: i64 = 86_400;
/// The same window again after a longer break is a new stretch.
const STRETCH_GAP_SECONDS: i64 = 10 * 60;
const DAY_MINUTES: i64 = 24 * 60;

/// The time a question is about, and how to say it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Span {
    pub start: i64,
    pub end: i64,
    pub label: String,
    /// The question states this time; otherwise it is the default range.
    pub stated: bool,
    /// The question names a clock time.
    pub clock: bool,
    /// The question names this time and no topic: the answer is all it held.
    pub whole_period: bool,
}

pub(crate) fn span(question: &str, today_start: i64, now: i64) -> Span {
    if let Some(named) = dates::named(question, now) {
        let clock = named
            .day
            .and_then(|day| clock_span(&named.rest, now, Some(day)));
        return clock.unwrap_or_else(|| Span {
            start: named.start,
            end: named.end,
            whole_period: has_no_topic(&named.rest),
            label: named.label,
            stated: true,
            clock: false,
        });
    }
    if let Some(span) = clock_span(question, now, None) {
        return span;
    }
    let stated = crate::commands::states_time(question);
    // "Recap my recent work" states no time; a week is recent.
    let recent = !stated && asks_recent_work(question);
    let range = if recent { "past week" } else { question };
    let (start, end) = crate::commands::query_activity_range(range, today_start, now);
    Span {
        start,
        end,
        label: crate::commands::query_range_label(range).into(),
        stated,
        clock: false,
        whole_period: recent || asks_about_period(question),
    }
}

/// One stretch in front (or one page visit, save or commit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Moment {
    /// The newest activity event of the stretch.
    pub event_id: Option<i64>,
    pub app_name: String,
    pub title: Option<String>,
    pub url: Option<String>,
    pub source: ActivitySource,
    pub started_at: i64,
    pub ended_at: i64,
}

/// Evidence chosen by what the question asks for.
#[derive(Debug, Default)]
pub(crate) struct Asked {
    /// Screen summaries, best match first.
    pub screens: Vec<Segment>,
    /// The clock time asked about and what was recorded then, oldest first.
    pub clock: Option<(String, Vec<Moment>)>,
    /// Apps in front before Memoprism, newest first, when asked for.
    pub app_switches: Option<Vec<Moment>>,
    pub oldest_first: bool,
    pub now: Option<i64>,
    /// What the time asked about lost to the days activity is kept.
    pub deleted: Option<Deleted>,
    /// Decisions saved in the time asked about, oldest first, when they are
    /// asked for or its activity has been deleted.
    pub decided: Vec<SharedFact>,
}

/// What of the time asked about is past the days activity is kept. History
/// imported for a first profile can reach further back for a while.
pub(crate) fn deleted(db: &Database, span: &Span, now: i64) -> AppResult<Option<Deleted>> {
    if !span.stated {
        return Ok(None);
    }
    let Some(deleted) = dates::deleted(span.start, span.end, &span.label, now) else {
        return Ok(None);
    };
    // Rows a day past the window only wait for the next clean-up.
    let kept_from = now - (dates::ACTIVITY_DAYS + 1) * 86_400;
    let imported: bool = db.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM activity_events
         WHERE occurred_at>=?1 AND occurred_at<=?2)",
        params![span.start, span.end.min(kept_from)],
        |row| row.get(0),
    )?;
    Ok((!imported).then_some(deleted))
}

/// Words that ask for decisions, not what they are about.
const DECIDING: &[&str] = &[
    "decide",
    "decided",
    "decision",
    "decisions",
    "choose",
    "chose",
    "chosen",
    "choice",
    "choices",
    "settle",
    "settled",
    "agree",
    "agreed",
];

/// `scope` limits activity to one project's events. Screen summaries carry no
/// project, so a scoped question gets none here.
pub(crate) fn load(
    db: &Database,
    rules: &Exclusions,
    question: &str,
    terms: &[String],
    span: &Span,
    now: i64,
    scope: Option<&HashSet<i64>>,
) -> AppResult<Asked> {
    let mut asked = Asked {
        oldest_first: wants_oldest_first(question),
        now: Some(now),
        ..Default::default()
    };
    if scope.is_none() && !span.clock && asks_previous_app(question) {
        let mut switches = moments(
            db,
            rules,
            now - APP_SWITCH_LOOKBACK_SECONDS,
            now,
            None,
            true,
        )?;
        switches.reverse();
        switches.truncate(MAX_APP_SWITCHES);
        asked.app_switches = Some(switches);
        return Ok(asked);
    }
    asked.deleted = deleted(db, span, now)?;
    let (deciding, about): (Vec<&String>, Vec<&String>) = terms
        .iter()
        .partition(|term| DECIDING.contains(&term.as_str()));
    if scope.is_none() && span.stated && (asked.deleted.is_some() || !deciding.is_empty()) {
        asked.decided = decided_between(
            db,
            rules,
            (span.start, span.end),
            &about.into_iter().cloned().collect::<Vec<_>>(),
            MAX_DECIDED,
            now,
        )?;
    }
    if span.clock {
        let seen = moments(db, rules, span.start, span.end, scope, false)?;
        asked.clock = Some((span.label.clone(), most_telling(seen, span)));
    }
    if scope.is_none() {
        let segments = segments_between(db, span.start, span.end)?;
        asked.screens = matching_screens(&segments, terms, rules);
        if asked.screens.is_empty() && span.clock {
            asked.screens = segments
                .into_iter()
                .filter(|segment| segment_allowed(segment, rules))
                .take(MAX_SCREENS)
                .collect();
        }
    }
    Ok(asked)
}

pub(crate) fn segment_text(segment: &Segment) -> String {
    format!(
        "{} {} {} {}",
        segment.title,
        segment.summary,
        segment.artifacts.join(" "),
        segment.actions.join(" ")
    )
}

/// Allowed screen summaries holding a query term as a whole word, best match
/// first, then newest.
pub(crate) fn matching_screens(
    segments: &[Segment],
    terms: &[String],
    rules: &Exclusions,
) -> Vec<Segment> {
    let matched = segments
        .iter()
        .filter(|segment| {
            let text = segment_text(segment).to_lowercase();
            segment_allowed(segment, rules)
                && terms
                    .iter()
                    .any(|term| metadata_contains_query_term(&text, term))
        })
        .collect::<Vec<_>>();
    let texts = matched
        .iter()
        .map(|segment| segment_text(segment))
        .collect::<Vec<_>>();
    let mut ranked = query_relevance(&texts, terms)
        .into_iter()
        .zip(matched)
        .collect::<Vec<_>>();
    ranked.sort_by(|(left_score, left), (right_score, right)| {
        right_score
            .total_cmp(left_score)
            .then_with(|| right.ended_at.cmp(&left.ended_at))
    });
    ranked
        .into_iter()
        .take(MAX_SCREENS)
        .map(|(_, segment)| segment.clone())
        .collect()
}

/// What was recorded in `[start, end]`, oldest first, without Memoprism itself.
/// Neighbouring rows of the same app (`apps_only`) or window are one stretch.
fn moments(
    db: &Database,
    rules: &Exclusions,
    start: i64,
    end: i64,
    scope: Option<&HashSet<i64>>,
    apps_only: bool,
) -> AppResult<Vec<Moment>> {
    let events = {
        let conn = db.conn();
        let mut statement = conn.prepare(
            "SELECT id,occurred_at,ended_at,duration_seconds,app_name,window_title,url,page_title,
                    search_query,browser_profile_id,source,is_bootstrap
             FROM activity_events
             WHERE occurred_at<=?2 AND (occurred_at>=?1 OR
                   (source IN ('app_focus','chrome_extension')
                    AND MAX(COALESCE(ended_at,occurred_at),
                            occurred_at + MAX(duration_seconds,0))>=?1))
             ORDER BY occurred_at,id",
        )?;
        let rows = statement.query_map(params![start, end], map_activity)?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut found = Vec::<Moment>::new();
    for event in events {
        if (apps_only && event.source != ActivitySource::AppFocus)
            || is_memoprism_app(&event.app_name, None)
            || rules.matches_event(&event)
            || scope.is_some_and(|scope| event.id.is_none_or(|id| !scope.contains(&id)))
        {
            continue;
        }
        let live = matches!(
            event.source,
            ActivitySource::AppFocus | ActivitySource::ChromeExtension
        );
        let ended_at = if live {
            event
                .ended_at
                .unwrap_or(event.occurred_at)
                .max(event.occurred_at + event.duration_seconds.max(0))
                .min(end)
        } else {
            event.occurred_at
        };
        let title = [event.page_title, event.window_title]
            .into_iter()
            .flatten()
            .find(|title| !title.trim().is_empty());
        if let Some(last) = found.last_mut().filter(|last| {
            last.app_name == event.app_name
                && last.source == event.source
                && event.occurred_at - last.ended_at <= STRETCH_GAP_SECONDS
                && (apps_only || (last.title == title && last.url == event.url))
        }) {
            last.event_id = event.id;
            last.title = title;
            last.url = event.url;
            last.ended_at = last.ended_at.max(ended_at);
            continue;
        }
        found.push(Moment {
            event_id: event.id,
            app_name: event.app_name,
            title,
            url: event.url,
            source: event.source,
            started_at: event.occurred_at.max(start),
            ended_at,
        });
    }
    Ok(found)
}

/// The rows nearest the asked time, or the longest of a longer span, in order.
fn most_telling(mut found: Vec<Moment>, span: &Span) -> Vec<Moment> {
    let point = span.end - span.start <= 2 * CLOCK_MARGIN_SECONDS;
    let middle = span.start + (span.end - span.start) / 2;
    found.sort_by_key(|moment| {
        if point {
            (moment.started_at - middle)
                .max(middle - moment.ended_at)
                .max(0)
        } else {
            moment.started_at - moment.ended_at
        }
    });
    found.truncate(MAX_MOMENTS);
    found.sort_by_key(|moment| (moment.started_at, moment.ended_at));
    found
}

fn normalized(question: &str) -> String {
    let words = question
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    format!(" {} ", words.join(" "))
}

fn names_any(text: &str, phrases: &[&str]) -> bool {
    phrases
        .iter()
        .any(|phrase| text.contains(&format!(" {phrase} ")))
}

/// "Which app was I in before this?", with no time and nothing else asked.
fn asks_previous_app(question: &str) -> bool {
    /// Words that phrase this question, besides those of any recap.
    const PHRASING: &[&str] = &[
        "application",
        "window",
        "program",
        "previous",
        "prior",
        "right",
        "immediately",
        "one",
        "now",
        "open",
        "opening",
        "opened",
        "using",
        "switched",
        "memoprism",
    ];
    /// Lengths and dates `states_time` does not read.
    const TIMES: &[&str] = &[
        "day", "days", "hour", "hours", "minute", "minutes", "week", "month", "time",
    ];
    let text = normalized(question);
    let previous = names_any(
        &text,
        &[
            "before this",
            "before now",
            "before memoprism",
            "before opening memoprism",
            "before i opened memoprism",
            "previous app",
            "previous application",
            "prior app",
            "last app",
            "last application",
        ],
    ) || text.ends_with(" before ");
    let other_words = text
        .split_whitespace()
        .filter(|word| !PHRASING.contains(word))
        .collect::<Vec<_>>()
        .join(" ");
    ((previous && names_any(&text, &["app", "application", "window", "program"]))
        || names_any(&text, &["was i doing before this", "was i in before this"]))
        && !crate::commands::states_time(question)
        && !crate::db::activity_metric_intent(question)
        && !names_any(&text, TIMES)
        && has_no_topic(&other_words)
}

pub(crate) fn wants_oldest_first(question: &str) -> bool {
    let text = normalized(question);
    names_any(
        &text,
        &[
            "chronological",
            "chronologically",
            "oldest first",
            "earliest first",
            "oldest to newest",
            "first to last",
            "in time order",
            "in the order i",
        ],
    ) && !names_any(&text, &["reverse chronological", "newest first"])
}

/// "Recap my recent work": no topic and no stated time, only the latest work.
fn asks_recent_work(question: &str) -> bool {
    has_no_topic(question)
        && !crate::db::activity_metric_intent(question)
        && names_any(
            &normalized(question),
            &[
                "recap", "recent", "recently", "lately", "latest", "worked", "working", "doing",
            ],
        )
}

// ------------------------------------------------------------ clock times

#[derive(Debug, Clone, Copy)]
struct Clock {
    hour: i64,
    minute: i64,
    pm: Option<bool>,
    /// Readable as a time without a second one beside it ("3pm", "15:30").
    alone: bool,
    /// "09:38" is a 24-hour time; "9:38" may be the evening.
    padded: bool,
}

impl Clock {
    fn minutes(self, pm: Option<bool>) -> i64 {
        let hour = match pm {
            Some(pm) => self.hour % 12 + if pm { 12 } else { 0 },
            None => self.hour,
        };
        hour * 60 + self.minute
    }
}

fn clock_at(words: &[&str], index: usize) -> Option<(Clock, usize)> {
    let word = *words.get(index)?;
    if matches!(word, "noon" | "midnight") {
        let clock = Clock {
            hour: 12,
            minute: 0,
            pm: Some(word == "noon"),
            alone: true,
            padded: true,
        };
        return Some((clock, index + 1));
    }
    let mut next = index + 1;
    let (digits, mut pm) = match (word.strip_suffix("am"), word.strip_suffix("pm")) {
        (Some(digits), _) => (digits, Some(false)),
        (_, Some(digits)) => (digits, Some(true)),
        _ => (word, None),
    };
    let (hour, minute) = match digits.split_once(':') {
        Some((hour, minute)) if minute.len() == 2 => (hour, Some(minute)),
        Some(_) => return None,
        None => (digits, None),
    };
    let number = |text: &str| {
        ((1..=2).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| text.parse::<i64>().ok())
            .flatten()
    };
    let hour_value = number(hour)?;
    let minute_value = minute.map_or(Some(0), number)?;
    if pm.is_none() {
        if let Some(suffix) = words.get(next).filter(|word| matches!(**word, "am" | "pm")) {
            pm = Some(*suffix == "pm");
            next += 1;
        }
    }
    let hours = if pm.is_some() { 1..=12 } else { 0..=23 };
    (hours.contains(&hour_value) && minute_value < 60).then_some((
        Clock {
            hour: hour_value,
            minute: minute_value,
            pm,
            alone: pm.is_some() || minute.is_some(),
            padded: hour.starts_with('0'),
        },
        next,
    ))
}

/// Days the range parser does not know: a clock time on one of them must not
/// be answered with today's.
fn names_another_day(words: &[&str]) -> bool {
    const DAYS: &[&str] = &[
        "sunday",
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "week",
        "month",
        "days",
        "ago",
    ];
    const MONTHS: &[&str] = &[
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let numbered = |index: Option<usize>| {
        index
            .and_then(|index| words.get(index))
            .is_some_and(|word| word.starts_with(|character: char| character.is_ascii_digit()))
    };
    words.iter().enumerate().any(|(index, word)| {
        DAYS.contains(word)
            || (word.contains(['/', '-']) && word.bytes().any(|byte| byte.is_ascii_digit()))
            || (MONTHS.iter().any(|month| word.starts_with(month))
                && (numbered(Some(index + 1)) || numbered(index.checked_sub(1))))
    })
}

/// The clock time a question names, on `day` when a date was read from it,
/// otherwise today unless it says yesterday.
fn clock_span(question: &str, now: i64, day: Option<NaiveDate>) -> Option<Span> {
    let text = question
        .to_lowercase()
        .replace("a.m.", "am")
        .replace("p.m.", "pm")
        .replace(['–', '—'], " to ");
    let words = text
        .split_whitespace()
        .map(|word| word.trim_matches(|character: char| !character.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        // "2-3pm" is a range; "2026-12-22" is a date.
        .flat_map(|word| match word.split_once('-') {
            Some((from, to))
                if clock_at(&[from], 0).is_some()
                    && clock_at(&[to], 0).is_some_and(|(clock, _)| clock.alone) =>
            {
                vec![from, "to", to]
            }
            _ => vec![word],
        })
        .collect::<Vec<_>>();
    if names_another_day(&words) {
        return None;
    }
    let (index, first, second, to_now) = (0..words.len()).find_map(|index| {
        let (first, next) = clock_at(&words, index)?;
        let before = index.checked_sub(1).map(|index| words[index]);
        // "From 5pm yesterday to now": the day may sit before the joining word.
        let next = match words.get(next) {
            Some(&("yesterday" | "today")) => next + 1,
            _ => next,
        };
        let joined = match words.get(next).copied() {
            Some("to" | "until" | "till") => true,
            Some("and") => before == Some("between"),
            _ => false,
        };
        let to_now = joined && words.get(next + 1) == Some(&"now");
        let second = joined
            .then(|| clock_at(&words, next + 1))
            .flatten()
            .map(|(second, _)| second)
            .filter(|second| first.alone || second.alone);
        // "The 3pm standup" names a thing, not when to look.
        let names_thing = matches!(before, Some("the" | "my" | "our" | "a"));
        (second.is_some() || (first.alone && !names_thing))
            .then_some((index, first, second, to_now))
    })?;

    let today = Local.timestamp_opt(now, 0).single()?.date_naive();
    let another_day = day.filter(|day| *day != today);
    let yesterday = words.contains(&"yesterday") || another_day.is_some();
    let before = index.checked_sub(1).map(|index| words[index]);
    // "Yesterday from 9am" is the rest of yesterday.
    let before = match before {
        Some("from") if yesterday => Some("after"),
        other => other,
    };
    // "Since 5pm", "from 9am" and "2pm to now" run up to now.
    let to_now = second.is_none() && (to_now || matches!(before, Some("since" | "from")));
    let mut day = match another_day {
        Some(day) => day,
        None if yesterday => today.pred_opt()?,
        None => today,
    };
    let (mut from, mut to) = match second {
        Some(second) => {
            let mut from = first.minutes(first.pm.or(second.pm));
            let mut to = second.minutes(second.pm.or(first.pm));
            if from > to {
                if second.pm.is_none() && first.pm.is_some() {
                    to += DAY_MINUTES / 2;
                } else if first.pm.is_none() && second.pm.is_some() {
                    from -= DAY_MINUTES / 2;
                } else if first.pm.is_none()
                    && first.hour <= 12
                    && !second.padded
                    && second.hour < 12
                    && to + DAY_MINUTES / 2 > from
                {
                    // "9:00 to 5:00" is a working day, not a night.
                    to += DAY_MINUTES / 2;
                } else {
                    to += DAY_MINUTES;
                }
            }
            (from, to)
        }
        None => (first.minutes(first.pm), first.minutes(first.pm)),
    };
    // Without am or pm, "at 8:41" asked in the evening means this evening.
    let either_half = first.pm.is_none()
        && second.is_none_or(|second| second.pm.is_none() && first.hour <= second.hour)
        // "Since 9" is the morning at any hour; "since 2:30" is not the night.
        && (!to_now || first.hour < 7)
        && !first.padded
        && (1..12).contains(&first.hour);
    if either_half && !yesterday && local_minute(day, from + DAY_MINUTES / 2)? <= now {
        from += DAY_MINUTES / 2;
        to += DAY_MINUTES / 2;
    }
    if !yesterday && !words.contains(&"today") && local_minute(day, from)? > now {
        day = day.pred_opt()?;
    }
    let (start, end) = match (second, before) {
        _ if to_now => {
            let start = local_minute(day, from)?;
            (start, now.max(start))
        }
        (Some(_), _) => (local_minute(day, from)?, local_minute(day, to)?),
        (None, Some("after")) => (
            local_minute(day, from)?,
            local_minute(day, DAY_MINUTES)? - 1,
        ),
        (None, Some("before" | "until" | "till" | "by")) => {
            (local_minute(day, 0)?, local_minute(day, from)?)
        }
        (None, _) => {
            let at = local_minute(day, from)?;
            (at - CLOCK_MARGIN_SECONDS, at + CLOCK_MARGIN_SECONDS)
        }
    };
    let end = if start <= now { end.min(now) } else { end };
    // Each end with its own day, said once when both share it.
    let named = |at: i64| {
        let time = Local.timestamp_opt(at, 0).single()?;
        let day = if time.date_naive() == today {
            "today".to_string()
        } else if Some(time.date_naive()) == today.pred_opt() {
            "yesterday".into()
        } else {
            time.format("%b %-d").to_string()
        };
        Some((day, time.format("%H:%M").to_string()))
    };
    let ((from_day, from), (to_day, to)) = (named(start)?, named(end)?);
    Some(Span {
        start,
        end,
        label: if from_day == to_day {
            format!("{from_day}, {from}–{to}")
        } else {
            format!("{from_day}, {from} to {to_day}, {to}")
        },
        stated: true,
        clock: true,
        whole_period: false,
    })
}

/// The instant `minutes` after local midnight of `day` on the wall clock.
fn local_minute(day: NaiveDate, minutes: i64) -> Option<i64> {
    let time = day.and_hms_opt(0, 0, 0)? + Duration::minutes(minutes);
    Local
        .from_local_datetime(&time)
        .earliest()
        .map(|time| time.timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ActivityEvent;

    /// 20:55 on a winter evening, local time.
    fn evening() -> i64 {
        local_minute(today(), 20 * 60 + 55).unwrap()
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 23).unwrap()
    }

    fn focus(db: &Database, at: i64, seconds: i64, app: &str, title: Option<&str>) {
        let event = ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at + seconds),
            duration_seconds: seconds,
            app_name: app.into(),
            window_title: title.map(str::to_owned),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        };
        db.insert_event(&event, &format!("{app}-{at}")).unwrap();
    }

    fn ask(db: &Database, rules: &Exclusions, question: &str) -> Asked {
        let now = evening();
        let span = span(question, local_minute(today(), 0).unwrap(), now);
        let terms = crate::db::meaningful_query_terms(question);
        load(db, rules, question, &terms, &span, now, None).unwrap()
    }

    #[test]
    fn clock_times_in_questions_name_a_window_on_the_right_day() {
        for (question, label) in [
            ("What was I doing at 3pm?", "today, 14:45–15:15"),
            ("What was I doing at 3:30 p.m. today?", "today, 15:15–15:45"),
            (
                "What was open yesterday at 9:38 AM?",
                "yesterday, 09:23–09:53",
            ),
            ("What was I doing at 15:00", "today, 14:45–15:15"),
            // The evening is the 8:41 that just passed.
            ("What was I doing at 8:41?", "today, 20:26–20:55"),
            ("What was I doing at 08:41?", "today, 08:26–08:56"),
            // Today's 11 pm is still ahead.
            ("What was I doing at 11pm?", "yesterday, 22:45–23:15"),
            ("What did I do between 2 and 3pm?", "today, 14:00–15:00"),
            ("What did I do 11-1pm yesterday", "yesterday, 11:00–13:00"),
            ("What did I do from 9am to 5?", "today, 09:00–17:00"),
            ("What did I read after 6 pm", "today, 18:00–20:55"),
            ("What did I read before noon", "today, 00:00–12:00"),
            (
                "What did I do since 5pm yesterday?",
                "yesterday, 17:00 to today, 20:55",
            ),
            (
                "What did I do after 5pm yesterday?",
                "yesterday, 17:00–23:59",
            ),
            ("What did I do from 2pm to now?", "today, 14:00–20:55"),
            ("What did I do from 2pm until now?", "today, 14:00–20:55"),
            ("What did I do between 2pm and now?", "today, 14:00–20:55"),
            ("What did I do from 9am?", "today, 09:00–20:55"),
            (
                "What did I do yesterday from 9am?",
                "yesterday, 09:00–23:59",
            ),
            ("What did I do from 9:00 to 5:00?", "today, 09:00–17:00"),
            ("What have I done since 2:30?", "today, 14:30–20:55"),
            ("What have I done since 9:00?", "today, 09:00–20:55"),
            (
                "What did I do yesterday from 20:00 to 9:00?",
                "yesterday, 20:00 to today, 09:00",
            ),
            (
                "What did I do from 5pm yesterday to now?",
                "yesterday, 17:00 to today, 20:55",
            ),
            (
                "What did I do between 5pm yesterday and now?",
                "yesterday, 17:00 to today, 20:55",
            ),
            (
                "What did I do yesterday from 22:00 to 6:00?",
                "yesterday, 22:00 to today, 06:00",
            ),
        ] {
            let span = clock_span(question, evening(), None).expect(question);
            assert_eq!(span.label, label, "{question}");
            assert!(span.stated && span.clock);
        }
        for question in [
            "What did I do on Monday at 3pm?",
            "What did I do Dec 20 at 3pm?",
            "What did I do 2026-12-20 at 3pm?",
            "Notes from the 3pm standup",
            "Which 16:9 videos did I watch?",
            "Did I read 5 files or 10-15 pages?",
            "What am I working on",
        ] {
            assert_eq!(clock_span(question, evening(), None), None, "{question}");
        }
    }

    #[test]
    fn since_a_late_hour_asked_after_midnight_runs_to_now() {
        let one = local_minute(today(), 60).unwrap();
        let span = clock_span("What did I do since 11pm?", one, None).unwrap();
        assert_eq!(span.start, one - 2 * 3_600);
        assert_eq!(span.end, one);
        assert_eq!(span.label, "yesterday, 23:00 to today, 01:00");
        // "After" keeps to its own day.
        let span = clock_span("What did I do after 11pm?", one, None).unwrap();
        assert_eq!(span.end, one - 3_600 - 1);
        assert_eq!(span.label, "yesterday, 23:00–23:59");
        // A working day asked about late at night is still that day.
        let night = local_minute(today(), 23 * 60).unwrap();
        let span = clock_span("What did I do from 9:00 to 5:00?", night, None).unwrap();
        assert_eq!(span.label, "today, 09:00–17:00");
    }

    #[test]
    fn a_clock_question_finds_app_only_rows_and_honours_exclusions() {
        let db = Database::in_memory().unwrap();
        let three = local_minute(today(), 15 * 60).unwrap();
        focus(&db, three - 7_200, 600, "Code", Some("earlier.rs"));
        focus(&db, three - 60, 90, "Finder", None);
        focus(&db, three + 40, 30, "Signal", Some("Secret chat"));
        let rules = Exclusions::new(&["Signal".into()], &[], &[]);

        let asked = ask(&db, &rules, "What was I doing at 3pm?");

        let (label, seen) = asked.clock.unwrap();
        assert_eq!(label, "today, 14:45–15:15");
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].app_name, "Finder");
        assert_eq!(seen[0].started_at, three - 60);
        assert!(seen[0].event_id.is_some());
    }

    #[test]
    fn the_previous_app_is_the_last_one_before_memoprism() {
        let db = Database::in_memory().unwrap();
        let now = evening();
        focus(&db, now - 900, 300, "Claude", Some("New chat"));
        focus(&db, now - 600, 200, "Finder", None);
        focus(&db, now - 400, 100, "Finder", Some("Downloads"));
        focus(&db, now - 300, 100, "Signal", Some("Secret chat"));
        focus(&db, now - 200, 200, "Memoprism", Some("Memoprism"));
        let rules = Exclusions::new(&["Signal".into()], &[], &[]);

        for question in [
            "Which app was I in before this?",
            "What was my previous app?",
            "What was I doing before this?",
            "Which window was I in just before this?",
            "Which app was I using right before Memoprism?",
            "What app was I in just before?",
        ] {
            let switches = ask(&db, &rules, question).app_switches.expect(question);
            let apps = switches
                .iter()
                .map(|moment| moment.app_name.as_str())
                .collect::<Vec<_>>();
            assert_eq!(apps, ["Finder", "Claude"], "{question}");
            assert_eq!(switches[0].started_at, now - 600);
        }
        for question in [
            "What was I reading before lunch?",
            "Which app did I use most this week?",
            "What was the last app I used yesterday?",
            "Which window did I have open right before lunch?",
            "What did I write in my last application?",
            "What was the last app I used 3 days ago?",
        ] {
            assert!(!asks_previous_app(question), "{question}");
        }
    }

    #[test]
    fn recent_work_without_a_time_is_the_last_7_days() {
        let now = evening();
        for question in [
            "Recap my recent work",
            "What have I been working on lately?",
            "What was I working on?",
        ] {
            let span = span(question, 0, now);
            assert!(span.whole_period && !span.stated, "{question}");
            assert_eq!(span.label, "the last 7 days");
            assert_eq!(span.start, now - 7 * 86_400);
        }
        for question in [
            "What was I working on in Figma recently?",
            "How long have I been working?",
            "What next?",
        ] {
            assert!(!span(question, 0, now).whole_period, "{question}");
        }
        assert!(!span("What was I doing yesterday at 3pm?", 0, now).whole_period);
    }

    #[test]
    fn oldest_first_is_only_for_questions_that_ask_for_it() {
        for question in [
            "Give me a chronological list of today",
            "List my work, oldest first",
        ] {
            assert!(wants_oldest_first(question), "{question}");
        }
        for question in [
            "What did I read in order to fix this?",
            "Reverse chronological list please",
            "What did I do today?",
        ] {
            assert!(!wants_oldest_first(question), "{question}");
        }
    }
}
