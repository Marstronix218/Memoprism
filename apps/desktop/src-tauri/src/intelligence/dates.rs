//! Dates a question names: "on December 3", "in September", "last Friday",
//! "3 days ago". Read by rule. A date without a year is the latest one that
//! has begun, because questions about activity look back. A question that
//! looks ahead ("What should I pack for April?") names no date here.

use chrono::{Datelike, Duration, Local, Months, NaiveDate, TimeZone};

/// Activity is kept this long, see [`crate::db::Database::purge_expired`].
pub(crate) const ACTIVITY_DAYS: i64 = 30;

/// The time a question names, and the question without it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Named {
    pub start: i64,
    pub end: i64,
    /// "December 3", "September 2025", "the time since December 3".
    pub label: String,
    /// The day, when it is a single one; a clock time goes with it.
    pub day: Option<NaiveDate>,
    /// What the question says besides, for matching by words.
    pub rest: String,
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const NUMBERS: [&str; 10] = [
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
];

/// Asks about what happened.
const PAST: &[&str] = &[
    "did", "was", "were", "had", "have", "has", "went", "worked", "i've", "we've", "ago",
];
/// Asks about now, what is ahead, or things in general.
const NOT_PAST: &[&str] = &[
    "will", "shall", "going", "upcoming", "next", "should", "need", "must", "tomorrow", "is",
    "are", "am", "does", "do", "can", "could", "would", "i'll", "i'm", "due", "deadline",
];

/// What can follow a day that nothing introduces: "What did I do December 3 at
/// 3pm?", but not "December 3 report".
const LEADS_ON: &[&str] = &[
    "what", "which", "where", "when", "how", "i", "at", "from", "between", "after", "before",
    "around", "about", "in", "on", "with", "for", "and",
];

/// Days `from..=to`, and how to say them.
struct Days {
    from: NaiveDate,
    to: NaiveDate,
    label: String,
}

/// The time `question` names, seen from `now`.
pub(crate) fn named(question: &str, now: i64) -> Option<Named> {
    let today = Local.timestamp_opt(now, 0).single()?.date_naive();
    let original = question.split_whitespace().collect::<Vec<_>>();
    let words = original
        .iter()
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
                .replace('’', "'")
        })
        .collect::<Vec<_>>();
    let words = words.iter().map(String::as_str).collect::<Vec<_>>();
    let past = words.iter().any(|word| PAST.contains(word));
    if !past && words.iter().any(|word| NOT_PAST.contains(word)) {
        return None;
    }
    (0..words.len()).find_map(|index| {
        let (days, next) = days_at(&words, index, today)?;
        // "In the last 3 days" is led by "in".
        let of_the = matches!(words[index], "last" | "past")
            && index
                .checked_sub(1)
                .is_some_and(|before| words[before] == "the");
        let index = index - usize::from(of_the);
        let before = index.checked_sub(1).map(|index| words[index]);
        let ends = next == words.len();
        let goes_on = original[next - 1].ends_with([',', ':', '?', '.', ';'])
            || words.get(next).is_some_and(|word| LEADS_ON.contains(word));
        // "The December 3 launch" names a thing, and so does "December 3
        // report"; "What did I do December 3?" names a day.
        let introduced = matches!(
            before,
            Some(
                "on" | "in"
                    | "from"
                    | "since"
                    | "during"
                    | "of"
                    | "between"
                    | "before"
                    | "until"
                    | "till"
                    | "after"
                    | "over"
            ) // "Recap for December 3", but not what I prepared for it.
        ) || (before == Some("for") && !past);
        let names_thing = matches!(before, Some("the" | "my" | "our" | "a" | "every" | "by"))
            || (before == Some("for") && past);
        if names_thing || !(introduced || ends || goes_on) {
            return None;
        }
        let start = midnight(days.from)?;
        let end = midnight(days.to.succ_opt()?)? - 1;
        let (start, end, label) = match before {
            Some("since") if start <= now => (start, now, format!("the time since {}", days.label)),
            Some("after") if end < now => (end + 1, now, format!("the time after {}", days.label)),
            Some("before") => (
                now - ACTIVITY_DAYS * 86_400,
                start - 1,
                format!("the time before {}", days.label),
            ),
            Some("until" | "till") => (
                now - ACTIVITY_DAYS * 86_400,
                end.min(now),
                format!("the time until {}", days.label),
            ),
            _ if start > now => (start, end, days.label.clone()),
            _ => (start, end.min(now), days.label.clone()),
        };
        // A bound older than anything kept: all of it is gone.
        let start = start.min(end);
        let single = days.from == days.to && !label.starts_with("the time");
        let removed = if introduced { index - 1 } else { index };
        let rest = original[..removed]
            .iter()
            .chain(&original[next..])
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        // "What did I write today for December 3?" is about today.
        if rest
            .to_lowercase()
            .split(|character: char| !character.is_alphanumeric())
            .any(|word| matches!(word, "today" | "yesterday"))
        {
            return None;
        }
        Some(Named {
            start,
            end,
            label,
            day: single.then_some(days.from),
            rest,
        })
    })
}

/// `question` without the time [`named`] finds in it. Which words name a time
/// does not depend on when it is asked.
pub(crate) fn without(question: &str) -> String {
    named(question, Local::now().timestamp())
        .map_or_else(|| question.to_string(), |named| named.rest)
}

/// Whether [`named`] finds a time in `question`.
pub(crate) fn names_time(question: &str) -> bool {
    named(question, Local::now().timestamp()).is_some()
}

/// What a time asked about lost to the rolling window activity is kept in.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Deleted {
    /// Nothing of that time is left; otherwise only its beginning is gone.
    pub all: bool,
    pub note: String,
}

/// What of `[start, end]` is past the time Memoprism keeps activity; `None`
/// when it keeps the whole span.
pub(crate) fn deleted(start: i64, end: i64, label: &str, now: i64) -> Option<Deleted> {
    let kept_from = now - ACTIVITY_DAYS * 86_400;
    // A range that starts 30 days ago starts right here.
    if start >= kept_from - 60 {
        return None;
    }
    let all = end < kept_from;
    let gone = if all {
        label.to_string()
    } else {
        let today = Local.timestamp_opt(now, 0).single()?.date_naive();
        let first = Local.timestamp_opt(kept_from, 0).single()?.date_naive();
        format!("before {}", day_label(first, today))
    };
    Some(Deleted {
        all,
        note: format!(
            "Memoprism keeps activity for {ACTIVITY_DAYS} days, so any activity from {gone} has \
             been deleted."
        ),
    })
}

fn midnight(day: NaiveDate) -> Option<i64> {
    Local
        .from_local_datetime(&day.and_hms_opt(0, 0, 0)?)
        .earliest()
        .map(|time| time.timestamp())
        // Some zones skip midnight when their clocks change.
        .or_else(|| {
            Local
                .from_local_datetime(&day.and_hms_opt(1, 0, 0)?)
                .earliest()
                .map(|time| time.timestamp())
        })
}

fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    let month = MONTHS[day.month0() as usize];
    if day.year() == today.year() {
        format!("{month} {}", day.day())
    } else {
        format!("{month} {}, {}", day.day(), day.year())
    }
}

fn one_day(day: NaiveDate, today: NaiveDate) -> Days {
    Days {
        from: day,
        to: day,
        label: day_label(day, today),
    }
}

/// The month a word names. Short forms and the words "may" and "march" count
/// only `beside` a day or a year, or after "in" and the like.
fn month(word: &str, beside: bool) -> Option<u32> {
    let short = matches!(
        word,
        "jan"
            | "feb"
            | "mar"
            | "apr"
            | "jun"
            | "jul"
            | "aug"
            | "sep"
            | "sept"
            | "oct"
            | "nov"
            | "dec"
    );
    if (short || matches!(word, "may" | "march")) && !beside {
        return None;
    }
    MONTHS
        .iter()
        .position(|month| {
            month.eq_ignore_ascii_case(word)
                || (short && month.to_lowercase().starts_with(&word[..3]))
        })
        .map(|index| index as u32 + 1)
}

/// "3", "3rd", "21st".
fn day_number(word: &str) -> Option<u32> {
    let digits = ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|suffix| word.strip_suffix(suffix))
        .unwrap_or(word);
    (digits.len() <= 2)
        .then(|| digits.parse::<u32>().ok())
        .flatten()
        .filter(|day| (1..=31).contains(day))
}

fn year(word: &str) -> Option<i32> {
    (word.len() == 4)
        .then(|| word.parse::<i32>().ok())
        .flatten()
        .filter(|year| (2000..2100).contains(year))
}

/// How many, as a digit or a word.
fn count(word: &str) -> Option<i64> {
    if matches!(word, "a" | "an") {
        return Some(1);
    }
    NUMBERS
        .iter()
        .position(|number| *number == word)
        .map(|index| index as i64 + 1)
        .or_else(|| {
            (word.len() <= 3)
                .then(|| word.parse::<i64>().ok())
                .flatten()
        })
        .filter(|count| (1..=400).contains(count))
}

/// The latest day of this month and number that has begun, or that of `year`.
fn month_day(month: u32, day: u32, year: Option<i32>, today: NaiveDate) -> Option<NaiveDate> {
    if let Some(year) = year {
        return NaiveDate::from_ymd_opt(year, month, day);
    }
    // Four years back reach the last February 29.
    (0..=4)
        .filter_map(|back| NaiveDate::from_ymd_opt(today.year() - back, month, day))
        .find(|date| *date <= today)
}

fn whole_month(year: i32, month: u32, today: NaiveDate) -> Option<Days> {
    let from = NaiveDate::from_ymd_opt(year, month, 1)?;
    let name = MONTHS[month as usize - 1];
    Some(Days {
        from,
        to: from.checked_add_months(Months::new(1))?.pred_opt()?,
        label: if year == today.year() {
            name.to_string()
        } else {
            format!("{name} {year}")
        },
    })
}

/// The three months from `from`, the first day of a quarter.
fn quarter(from: NaiveDate, today: NaiveDate) -> Option<Days> {
    let name = format!("Q{}", from.month0() / 3 + 1);
    Some(Days {
        from,
        to: from.checked_add_months(Months::new(3))?.pred_opt()?,
        label: if from.year() == today.year() {
            name
        } else {
            format!("{name} {}", from.year())
        },
    })
}

/// The Sunday that starts the week of `day`, as in the Activity day picker.
fn week_of(day: NaiveDate) -> NaiveDate {
    day - Duration::days(i64::from(day.weekday().num_days_from_sunday()))
}

/// The days the words from `index` name, and the word after them.
fn days_at(words: &[&str], index: usize, today: NaiveDate) -> Option<(Days, usize)> {
    let word = *words.get(index)?;
    let at = |offset: usize| words.get(index + offset).copied();
    let before = index.checked_sub(1).map(|index| words[index]);

    // "2026-12-03", "12/3", "12/3/2026".
    if let Some(day) = numeric_date(word, before, today) {
        return Some((one_day(day, today), index + 1));
    }

    // "3 days ago", "two weeks ago", "a month ago".
    if let (Some(many), Some(unit), Some("ago")) = (count(word), at(1), at(2)) {
        let days = match unit {
            "day" | "days" => one_day(today - Duration::days(many), today),
            "week" | "weeks" => {
                let from = week_of(today) - Duration::days(7 * many);
                Days {
                    from,
                    to: from + Duration::days(6),
                    label: format!("the week of {}", day_label(from, today)),
                }
            }
            "month" | "months" => {
                let month = today.checked_sub_months(Months::new(many as u32))?;
                whole_month(month.year(), month.month(), today)?
            }
            _ => return None,
        };
        return Some((days, index + 3));
    }

    // "last month", "this month", "last weekend", "last Friday", "last 3 days".
    if matches!(word, "last" | "this" | "past") {
        let last = word != "this";
        let unit = at(1)?;
        if let (true, Some(many), Some(unit)) = (last, count(unit), at(2)) {
            let days = match unit {
                "day" | "days" => many,
                "week" | "weeks" => many * 7,
                _ => return None,
            };
            // Has its own name and start: see `commands::query_range`.
            if days == 7 {
                return None;
            }
            let days = Days {
                from: today - Duration::days(days - 1),
                to: today,
                label: format!("the last {many} {unit}"),
            };
            return Some((days, index + 3));
        }
        let days = match unit {
            "month" if word == "past" => Days {
                from: today - Duration::days(ACTIVITY_DAYS - 1),
                to: today,
                label: "the past month".into(),
            },
            "month" => {
                let month = today.checked_sub_months(Months::new(u32::from(last)))?;
                whole_month(month.year(), month.month(), today)?
            }
            "weekend" => {
                let sunday = week_of(today);
                // On a weekend, "last weekend" is the one before it.
                let sunday = match (last, today.weekday().num_days_from_sunday()) {
                    (true, 0) => sunday - Duration::days(7),
                    (false, 6) => sunday + Duration::days(7),
                    _ => sunday,
                };
                Days {
                    from: sunday - Duration::days(1),
                    to: sunday,
                    label: format!(
                        "the weekend of {}",
                        day_label(sunday - Duration::days(1), today)
                    ),
                }
            }
            "quarter" => {
                let start = today.with_day(1)?;
                let back = start.month0() % 3 + if last { 3 } else { 0 };
                quarter(start.checked_sub_months(Months::new(back))?, today)?
            }
            "year" => {
                let year = today.year() - i32::from(last);
                Days {
                    from: NaiveDate::from_ymd_opt(year, 1, 1)?,
                    to: NaiveDate::from_ymd_opt(year, 12, 31)?,
                    label: year.to_string(),
                }
            }
            _ => {
                if let Some(days) = weekday(unit, today) {
                    days
                } else {
                    let month = month(unit, true)?;
                    let latest = month_day(month, 1, None, today)?;
                    // "Last September" asked in September is last year's.
                    let year = latest.year()
                        - i32::from(
                            last && (latest.year(), month) == (today.year(), today.month()),
                        );
                    whole_month(year, month, today)?
                }
            }
        };
        return Some((days, index + 2));
    }

    // "the day before yesterday" is introduced by "the", so it starts there.
    if words[index..].starts_with(&["the", "day", "before", "yesterday"]) {
        return Some((one_day(today - Duration::days(2), today), index + 4));
    }

    if let Some(days) = weekday(word, today) {
        // "On Friday, December 18": the date says which one.
        if let Some((dated, next)) = days_at(words, index + 1, today)
            .filter(|(dated, _)| dated.from == dated.to && weekday(word, dated.from).is_some())
        {
            return Some((dated, next));
        }
        // "On Friday last week", asked on a Saturday, is not yesterday.
        let last_week = words.windows(2).any(|pair| pair == ["last", "week"]);
        let days = if last_week && days.from >= week_of(today) {
            named_weekday(days.from - Duration::days(7), today)
        } else {
            days
        };
        return Some(through(words, index + 1, days, today));
    }

    // "3 December 2025", "the 3rd of December".
    let start = index + usize::from(word == "the");
    if let Some(day) = words.get(start).and_then(|word| day_number(word)) {
        let of = usize::from(words.get(start + 1) == Some(&"of"));
        let month_at = start + 1 + of;
        if let Some(month) = words.get(month_at).and_then(|word| month(word, true)) {
            let year = words.get(month_at + 1).and_then(|word| year(word));
            let date = month_day(month, day, year, today)?;
            let next = month_at + 1 + usize::from(year.is_some());
            return Some((one_day(date, today), next));
        }
    }

    // "On the 3rd".
    if word == "the" && before == Some("on") {
        let ordinal = at(1).filter(|word| word.ends_with(char::is_alphabetic));
        let day = ordinal.and_then(day_number)?;
        if at(2).is_some_and(|word| !LEADS_ON.contains(&word)) {
            return None;
        }
        let date = (0..=12).find_map(|back| {
            let month = today.with_day(1)?.checked_sub_months(Months::new(back))?;
            month.with_day(day).filter(|date| *date <= today)
        })?;
        return Some((one_day(date, today), index + 2));
    }

    // "in Q3", "in Q3 2025".
    if let Some(number) = word
        .strip_prefix('q')
        .and_then(|number| number.parse::<u32>().ok())
        .filter(|number| (1..=4).contains(number))
    {
        let month = number * 3 - 2;
        let stated = at(1).and_then(year);
        let from = match stated {
            Some(year) => NaiveDate::from_ymd_opt(year, month, 1)?,
            None => month_day(month, 1, None, today)?,
        };
        return Some((
            quarter(from, today)?,
            index + 1 + usize::from(stated.is_some()),
        ));
    }

    let introduced = matches!(
        before,
        Some("in" | "since" | "during" | "from" | "until" | "of")
    );
    let beside = at(1).is_some_and(|word| day_number(word).is_some() || year(word).is_some());
    if let Some(month) = month(word, introduced || beside) {
        let Some(day) = at(1).and_then(day_number) else {
            // "December 32" is no date.
            if at(1).is_some_and(|word| word.len() <= 2 && word.parse::<u32>().is_ok()) {
                return None;
            }
            // "September", "September 2025".
            let stated = at(1).and_then(year);
            let year = match stated {
                Some(year) => year,
                None => month_day(month, 1, None, today)?.year(),
            };
            let next = index + 1 + usize::from(stated.is_some());
            return Some((whole_month(year, month, today)?, next));
        };
        // "December 3 to 5", "December 3 to December 5", "Dec 30 and Jan 2".
        let stated = at(2).and_then(year);
        let from = month_day(month, day, stated, today)?;
        let next = index + 2 + usize::from(stated.is_some());
        return Some(through(words, next, one_day(from, today), today));
    }

    // "in 2025".
    if let (Some(year), Some("in" | "during" | "since")) = (year(word), before) {
        let days = Days {
            from: NaiveDate::from_ymd_opt(year, 1, 1)?,
            to: NaiveDate::from_ymd_opt(year, 12, 31)?,
            label: year.to_string(),
        };
        // "The best laptops in 2025" is not about the user's time.
        return words
            .iter()
            .any(|word| PAST.contains(word))
            .then_some((days, index + 1));
    }
    None
}

/// `first`, or everything from it to the day that `next` joins to it: "December 3
/// to 5", "Monday to Wednesday", "December 3 and December 5".
fn through(words: &[&str], next: usize, first: Days, today: NaiveDate) -> (Days, usize) {
    let joined = matches!(
        words.get(next),
        Some(&("to" | "until" | "till" | "through" | "and"))
    );
    let same_month = words.get(next + 1).and_then(|word| day_number(word));
    let last = match same_month {
        _ if !joined => None,
        Some(day) => {
            // "December 3 to 5 pm" is no range of days.
            let clock = matches!(words.get(next + 2), Some(&("am" | "pm")));
            NaiveDate::from_ymd_opt(first.from.year(), first.from.month(), day)
                .filter(|_| !clock)
                .map(|day| (one_day(day, today), next + 2))
        }
        None => days_at(words, next + 1, today).filter(|(days, _)| days.from == days.to),
    };
    match last {
        Some((last, next)) if last.from > first.from => (
            Days {
                from: first.from,
                to: last.to,
                label: format!("{} to {}", first.label, last.label),
            },
            next,
        ),
        _ => (first, next),
    }
}

fn named_weekday(day: NaiveDate, today: NaiveDate) -> Days {
    let name = WEEKDAYS[day.weekday().num_days_from_monday() as usize];
    Days {
        label: format!("{name}, {}", day_label(day, today)),
        ..one_day(day, today)
    }
}

/// The latest such day before `today`: on a Friday, "on Friday" is a week ago.
fn weekday(word: &str, today: NaiveDate) -> Option<Days> {
    let index = WEEKDAYS
        .iter()
        .position(|weekday| weekday.eq_ignore_ascii_case(word))?;
    let back = (i64::from(today.weekday().num_days_from_monday()) - index as i64 - 1).rem_euclid(7);
    Some(named_weekday(today - Duration::days(back + 1), today))
}

/// "2026-12-03", or "12/3" and "12/3/2026" after a word such as "on". The
/// month comes first unless that is impossible.
fn numeric_date(word: &str, before: Option<&str>, today: NaiveDate) -> Option<NaiveDate> {
    if let Ok(day) = NaiveDate::parse_from_str(word, "%Y-%m-%d") {
        return (word.len() == 10).then_some(day);
    }
    let parts = word.split('/').collect::<Vec<_>>();
    if !(2..=3).contains(&parts.len())
        || !matches!(
            before,
            Some("on" | "since" | "from" | "between" | "before" | "after")
        )
    {
        return None;
    }
    let (first, second) = (day_number(parts[0])?, day_number(parts[1])?);
    let year = match parts.get(2) {
        Some(part) => Some(year(part)?),
        None => None,
    };
    let (month, day) = if first <= 12 {
        (first, second)
    } else {
        (second, first)
    };
    month_day(month, day, year, today)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 20:55 on Wednesday, December 23, 2026, local time.
    fn now() -> i64 {
        Local
            .with_ymd_and_hms(2026, 12, 23, 20, 55, 0)
            .single()
            .unwrap()
            .timestamp()
    }

    fn date(at: i64) -> String {
        Local
            .timestamp_opt(at, 0)
            .single()
            .unwrap()
            .format("%Y-%m-%d %H:%M")
            .to_string()
    }

    #[test]
    fn a_named_date_is_the_one_asked_about() {
        for (question, label, start, end) in [
            (
                "What did I do from Monday to Tuesday?",
                "Monday, December 21 to Tuesday, December 22",
                "2026-12-21",
                "2026-12-22",
            ),
            (
                "What did I do on December 3 and 5?",
                "December 3 to December 5",
                "2026-12-03",
                "2026-12-05",
            ),
            (
                "What did I do on December 3 and why?",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            ("What did I do in Q3?", "Q3", "2026-07-01", "2026-09-30"),
            (
                "What did I do last quarter?",
                "Q3",
                "2026-07-01",
                "2026-09-30",
            ),
            (
                "What did I do on the 3rd?",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            (
                "What did I do on the 30th?",
                "November 30",
                "2026-11-30",
                "2026-11-30",
            ),
            (
                "What did I do December 3 in Figma?",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            (
                "What did I do on Tuesday last week?",
                "Tuesday, December 15",
                "2026-12-15",
                "2026-12-15",
            ),
            (
                "Recap for December 3",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            (
                "What did I do on December 3, 2027?",
                "December 3, 2027",
                "2027-12-03",
                "2027-12-03",
            ),
            (
                "What did I do on December 3?",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            (
                "What did I do on Dec 3rd?",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            (
                "What did I do December 3",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            (
                "What did I read on 3 December?",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            (
                "What did I do on the 3rd of December?",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            (
                "What did I do on 2026-12-03?",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            (
                "What did I do on 12/3?",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            (
                "What did I do on 23/11?",
                "November 23",
                "2026-11-23",
                "2026-11-23",
            ),
            (
                "December 3: what did I do?",
                "December 3",
                "2026-12-03",
                "2026-12-03",
            ),
            ("December 3", "December 3", "2026-12-03", "2026-12-03"),
            // Not yet reached this year.
            (
                "What did I do on December 28?",
                "December 28, 2025",
                "2025-12-28",
                "2025-12-28",
            ),
            (
                "What did I do on December 3, 2024?",
                "December 3, 2024",
                "2024-12-03",
                "2024-12-03",
            ),
            (
                "What was I doing on February 29?",
                "February 29, 2024",
                "2024-02-29",
                "2024-02-29",
            ),
            (
                "What did I do in September?",
                "September",
                "2026-09-01",
                "2026-09-30",
            ),
            (
                "What did I work on in Sept?",
                "September",
                "2026-09-01",
                "2026-09-30",
            ),
            ("What did I do in May?", "May", "2026-05-01", "2026-05-31"),
            ("Recap March 2025", "March 2025", "2025-03-01", "2025-03-31"),
            (
                "What did I do last December?",
                "December 2025",
                "2025-12-01",
                "2025-12-31",
            ),
            (
                "What did I do last month?",
                "November",
                "2026-11-01",
                "2026-11-30",
            ),
            ("What did I do in 2025?", "2025", "2025-01-01", "2025-12-31"),
            (
                "What did I do last year?",
                "2025",
                "2025-01-01",
                "2025-12-31",
            ),
            (
                "What did I do on Friday?",
                "Friday, December 18",
                "2026-12-18",
                "2026-12-18",
            ),
            (
                "What did I do last Tuesday?",
                "Tuesday, December 22",
                "2026-12-22",
                "2026-12-22",
            ),
            // Today is a Wednesday.
            (
                "What did I do on Wednesday?",
                "Wednesday, December 16",
                "2026-12-16",
                "2026-12-16",
            ),
            (
                "What did I do on Friday, December 11?",
                "December 11",
                "2026-12-11",
                "2026-12-11",
            ),
            (
                "What did I do 3 days ago?",
                "December 20",
                "2026-12-20",
                "2026-12-20",
            ),
            (
                "What did I do two weeks ago?",
                "the week of December 6",
                "2026-12-06",
                "2026-12-12",
            ),
            (
                "What did I do a month ago?",
                "November",
                "2026-11-01",
                "2026-11-30",
            ),
            (
                "What did I do last weekend?",
                "the weekend of December 19",
                "2026-12-19",
                "2026-12-20",
            ),
            (
                "What did I do the day before yesterday?",
                "December 21",
                "2026-12-21",
                "2026-12-21",
            ),
            (
                "What did I do from December 3 to 5?",
                "December 3 to December 5",
                "2026-12-03",
                "2026-12-05",
            ),
            (
                "What did I do between November 30 and December 2?",
                "November 30 to December 2",
                "2026-11-30",
                "2026-12-02",
            ),
        ] {
            let named = named(question, now()).unwrap_or_else(|| panic!("{question}"));
            assert_eq!(named.label, label, "{question}");
            assert_eq!(date(named.start), format!("{start} 00:00"), "{question}");
            assert_eq!(date(named.end), format!("{end} 23:59"), "{question}");
            assert_eq!(named.day.is_some(), start == end, "{question}");
        }
    }

    #[test]
    fn a_span_that_reaches_today_ends_now() {
        for (question, label, start) in [
            (
                "What did I do in the last 30 days?",
                "the last 30 days",
                "2026-11-24",
            ),
            (
                "What did I do in the past month?",
                "the past month",
                "2026-11-24",
            ),
            (
                "What have I done since December 3?",
                "the time since December 3",
                "2026-12-03",
            ),
            (
                "What did I do after December 3?",
                "the time after December 3",
                "2026-12-04",
            ),
            ("What did I do this month?", "December", "2026-12-01"),
            ("What did I do in December?", "December", "2026-12-01"),
            (
                "What did I do in the last 3 days?",
                "the last 3 days",
                "2026-12-21",
            ),
            ("What did I do on December 23?", "December 23", "2026-12-23"),
        ] {
            let named = named(question, now()).unwrap_or_else(|| panic!("{question}"));
            assert_eq!(named.label, label, "{question}");
            assert_eq!(date(named.start), format!("{start} 00:00"), "{question}");
            assert_eq!(named.end, now(), "{question}");
        }
        let before = named("What did I do before December 3?", now()).unwrap();
        assert_eq!(before.label, "the time before December 3");
        assert_eq!(date(before.end), "2026-12-02 23:59");
        assert_eq!(before.start, now() - 30 * 86_400);
    }

    #[test]
    fn what_is_left_of_the_question_is_its_topic() {
        for (question, rest) in [
            (
                "What did I read about pricing on December 3?",
                "What did I read about pricing",
            ),
            (
                "In September, what did I do in Figma?",
                "what did I do in Figma?",
            ),
            ("What did I do on Dec 3 at 3pm?", "What did I do at 3pm?"),
            ("Snowflake notes since last Friday", "Snowflake notes"),
        ] {
            assert_eq!(without(question), rest, "{question}");
        }
        assert_eq!(without("What did I do today?"), "What did I do today?");
    }

    #[test]
    fn a_date_that_is_not_about_past_activity_is_left_alone() {
        for question in [
            "What should I pack for Kyoto in April?",
            "What do I need before January 5?",
            "Is the library open on December 25?",
            "What will I do on Friday?",
            "What did we decide about the December 3 launch?",
            "December 3 report",
            "Friday standup notes",
            "What did I change in the March release?",
            "What may I have read?",
            "Which march did I sign up for?",
            "How do I use monday.com?",
            "best laptops in 2026",
            "What did I do yesterday?",
            "What did I do last week?",
            "invoices in the past 7 days",
            "What did I write today for December 3?",
            "What did I prepare for December 3?",
            "Who worked on the 3rd floor?",
            "What did I do on December 32?",
            "version 3.12 of 24/7 support",
            "",
        ] {
            assert_eq!(named(question, now()), None, "{question}");
        }
    }

    #[test]
    fn deleted_activity_is_said_to_be_deleted() {
        let deleted = |question: &str| {
            let named = named(question, now()).unwrap();
            super::deleted(named.start, named.end, &named.label, now())
                .map(|deleted| (deleted.all, deleted.note))
        };
        let note = |gone: &str| {
            format!(
                "Memoprism keeps activity for 30 days, so any activity from {gone} has been \
                 deleted."
            )
        };
        assert_eq!(
            deleted("What did I do in September?"),
            Some((true, note("September")))
        );
        // Kept from November 23 at 20:55.
        assert_eq!(
            deleted("What did I do in November?"),
            Some((false, note("before November 23")))
        );
        assert_eq!(
            deleted("What did I do before November 20?"),
            Some((true, note("the time before November 20")))
        );
        for kept in [
            "What did I do on December 3?",
            "What did I do before December 3?",
            "What did I do in the last 30 days?",
        ] {
            assert_eq!(deleted(kept), None, "{kept}");
        }
    }
}
