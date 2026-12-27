//! The one exclusion matcher. Every collector, the database write path, the
//! retroactive purge and the MCP server use it, so "excluded" means the same
//! thing everywhere.
//!
//! Matching rules:
//! - **Apps**: trimmed, case-insensitive, a trailing `.app` ignored; `Code`
//!   and `Visual Studio Code` are the same app. An entry may also be a bundle
//!   id (`com.apple.Safari`): collectors that know the bundle id pass it to
//!   [`Exclusions::excludes_app`] as well.
//! - **Sites**: only `http`/`https` URLs. The host is lowercased, punycoded
//!   (via the `url` crate), and loses a trailing dot and a leading `www.`; an
//!   entry matches that host and every subdomain of it, never a lookalike
//!   (`example.com` does not match `notexample.com`). Ports and userinfo are
//!   ignored (`http://example.com@evil.com` is `evil.com`). IP literals match
//!   exactly.
//! - **Times**: recurring windows in LOCAL time, `[start, end)`. A window whose
//!   end is not after its start runs overnight and belongs to the day it starts
//!   on (Fri 22:00–07:00 covers Friday night into Saturday morning). Pauses are
//!   absolute spans that are matched the same way. Across a DST change a
//!   window follows the wall clock; a start that falls into the skipped hour
//!   begins when the clock resumes.
//! - **Overlap rule** (write path, [`Exclusions::apply`]): an event is clipped
//!   to its first allowed stretch, so no stored second falls inside a window; an
//!   event wholly inside a window, or a point event (no duration) at an excluded
//!   instant, is dropped. Readers and the purge ([`Exclusions::matches_event`])
//!   treat any overlap as a match.
//! - **Title-leak rule**: a browser event (a browser app, a URL, or a browser
//!   source) is dropped when its window title, page title or search query names
//!   an excluded site, either as the domain (`example.com`, `mail.example.com`)
//!   or, conservatively, as the site's registrable name as a whole word
//!   (`Example` for `example.com`; names under four characters are not used).
//!   This catches a foreground "Example Bank – Google Chrome" window that has no
//!   URL. Non-browser apps are not title-matched.

use std::net::IpAddr;

use chrono::{DateTime, Datelike, Duration, Local, LocalResult, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::{
    error::{AppError, AppResult},
    models::{ActivityEvent, ActivitySource, Settings},
};

pub const MINUTES_PER_DAY: u16 = 24 * 60;
/// Window occurrences are enumerated per day; longer spans are not scanned
/// beyond this (a weekly window always occurs well within it).
const MAX_WINDOW_SCAN_DAYS: i64 = 400;
const MIN_REGISTRABLE_NAME_CHARS: usize = 4;
const MAX_APP_NAME_CHARS: usize = 128;
const MAX_DOMAIN_CHARS: usize = 253;

const BROWSER_APPS: &[&str] = &[
    "google chrome",
    "google chrome beta",
    "google chrome canary",
    "chromium",
    "safari",
    "safari technology preview",
    "firefox",
    "firefox developer edition",
    "firefox nightly",
    "arc",
    "brave browser",
    "microsoft edge",
    "opera",
    "vivaldi",
    "orion",
    "zen browser",
    "dia",
];

/// A recurring excluded period in local time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeWindow {
    /// Weekdays the window starts on: 0 = Sunday … 6 = Saturday (the
    /// numbering of JavaScript's `Date.getDay()`).
    pub days: Vec<u8>,
    /// Minutes after local midnight, inclusive.
    pub start_minute: u16,
    /// Minutes after local midnight, exclusive. `end_minute <= start_minute`
    /// means the window ends on the next day.
    pub end_minute: u16,
}

impl TimeWindow {
    pub fn is_overnight(&self) -> bool {
        self.end_minute <= self.start_minute
    }

    fn starts_on(&self, day: NaiveDate) -> bool {
        self.days
            .contains(&(day.weekday().num_days_from_sunday() as u8))
    }

    /// Sorted, deduplicated days; rejects empty day sets, out-of-range values
    /// and zero-length windows.
    pub fn normalized(&self) -> AppResult<Self> {
        let mut days = self.days.clone();
        days.sort_unstable();
        days.dedup();
        if days.is_empty() {
            return Err(AppError::InvalidInput(
                "Choose at least one day for the time window.".into(),
            ));
        }
        if days.iter().any(|day| *day > 6) {
            return Err(AppError::InvalidInput(
                "A time window day is out of range.".into(),
            ));
        }
        if self.start_minute >= MINUTES_PER_DAY || self.end_minute >= MINUTES_PER_DAY {
            return Err(AppError::InvalidInput(
                "A time window time is out of range.".into(),
            ));
        }
        if self.start_minute == self.end_minute {
            return Err(AppError::InvalidInput(
                "A time window must start and end at different times.".into(),
            ));
        }
        Ok(Self {
            days,
            start_minute: self.start_minute,
            end_minute: self.end_minute,
        })
    }
}

/// An absolute excluded span (a capture pause), `[start, end)` in Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PauseSpan {
    pub start: i64,
    pub end: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Exclusions {
    apps: Vec<String>,
    domains: Vec<String>,
    windows: Vec<TimeWindow>,
    spans: Vec<PauseSpan>,
}

impl Exclusions {
    /// Apps, sites, time windows, pauses (current and recent) and
    /// collection-off periods (current and recent) from settings. Invalid stored entries are ignored rather than matching
    /// everything.
    pub fn from_settings(settings: &Settings) -> Self {
        let mut exclusions = Self::new(
            &settings.excluded_apps,
            &settings.excluded_domains,
            &settings.excluded_time_windows,
        );
        exclusions.spans = settings.capture_pause_history.clone();
        if let (Some(start), Some(end)) =
            (settings.capture_paused_at, settings.capture_paused_until)
        {
            exclusions.spans.push(PauseSpan { start, end });
        }
        // Collection is off: nothing from then on may be stored.
        if let (false, Some(start)) = (settings.collection_enabled, settings.collection_off_since) {
            exclusions.spans.push(PauseSpan {
                start,
                end: i64::MAX,
            });
        }
        exclusions
    }

    /// Apps, sites and time windows only (no pauses), e.g. a single new
    /// exclusion whose stored matches the user may purge.
    pub fn new(apps: &[String], domains: &[String], windows: &[TimeWindow]) -> Self {
        let mut apps = apps
            .iter()
            .filter_map(|app| canonical_app(app))
            .collect::<Vec<_>>();
        apps.sort();
        apps.dedup();
        let mut domains = domains
            .iter()
            .filter_map(|domain| normalize_domain(domain).ok())
            .collect::<Vec<_>>();
        domains.sort();
        domains.dedup();
        Self {
            apps,
            domains,
            windows: windows
                .iter()
                .filter_map(|window| window.normalized().ok())
                .collect(),
            spans: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.apps.is_empty()
            && self.domains.is_empty()
            && self.windows.is_empty()
            && self.spans.is_empty()
    }

    /// Normalized excluded sites, e.g. for the browser extension's policy.
    pub fn domains(&self) -> &[String] {
        &self.domains
    }

    /// An app name or bundle id.
    pub fn excludes_app(&self, name: &str) -> bool {
        canonical_app(name).is_some_and(|name| self.apps.contains(&name))
    }

    pub fn excludes_url(&self, url: &str) -> bool {
        let Some((host, is_ip)) = url_host(url) else {
            return false;
        };
        self.domains
            .iter()
            .any(|domain| host == *domain || (!is_ip && host.ends_with(&format!(".{domain}"))))
    }

    pub fn excludes_time(&self, at: DateTime<Local>) -> bool {
        self.excludes_timestamp(at.timestamp())
    }

    pub fn excludes_timestamp(&self, at: i64) -> bool {
        self.blocked_ranges(at, at)
            .iter()
            .any(|(start, end)| *start <= at && at < *end)
    }

    /// Whether any second of `[start, end)` (Unix seconds) is excluded; an
    /// empty interval is the instant `start`.
    pub fn excludes_interval(&self, start: i64, end: i64) -> bool {
        if end <= start {
            return self.excludes_timestamp(start);
        }
        self.blocked_ranges(start, end - 1)
            .iter()
            .any(|(from, to)| *from < end && *to > start)
    }

    /// The first stretch of `[start, end)` outside every excluded time, or
    /// `None` when nothing of it may be kept.
    pub fn allowed_interval(&self, start: i64, end: i64) -> Option<(i64, i64)> {
        if end <= start {
            return (!self.excludes_timestamp(start)).then_some((start, start));
        }
        let mut cursor = start;
        for (from, to) in self.blocked_ranges(start, end - 1) {
            if from > cursor {
                return Some((cursor, from.min(end)));
            }
            cursor = cursor.max(to);
            if cursor >= end {
                return None;
            }
        }
        Some((cursor, end))
    }

    /// The single read-side test (Phase 5 MCP filtering, purge): true when the
    /// event's app, site or title is excluded or any of its time is.
    pub fn matches_event(&self, event: &ActivityEvent) -> bool {
        if self.matches_content(event) {
            return true;
        }
        let (start, end) = event_interval(event);
        self.excludes_interval(start, end)
    }

    /// App, site and title-leak rules, ignoring time.
    pub fn matches_content(&self, event: &ActivityEvent) -> bool {
        self.excludes_app(&event.app_name)
            || event
                .url
                .as_deref()
                .is_some_and(|url| self.excludes_url(url))
            || self.title_leaks(event)
    }

    /// The write-side rule: `None` drops the event; otherwise it is returned,
    /// clipped to its first allowed stretch when it overlaps an excluded time.
    pub fn apply(&self, event: &ActivityEvent) -> Option<ActivityEvent> {
        if self.is_empty() {
            return Some(event.clone());
        }
        if self.matches_content(event) {
            return None;
        }
        let (start, end) = event_interval(event);
        let (allowed_start, allowed_end) = self.allowed_interval(start, end)?;
        let mut kept = event.clone();
        if (allowed_start, allowed_end) != (start, end) {
            kept.occurred_at = allowed_start;
            kept.ended_at = Some(allowed_end);
            kept.duration_seconds =
                (allowed_end - allowed_start).min(event.duration_seconds.max(0));
        }
        Some(kept)
    }

    /// Whether free text (a profile line, a workflow title) names an excluded
    /// app or site. Used to drop derived strings.
    pub fn mentions_excluded(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        self.apps.iter().any(|app| contains_token(&text, app))
            || self
                .domains
                .iter()
                .any(|domain| contains_domain(&text, domain))
    }

    /// Whether free text names an excluded site: its domain, or its
    /// registrable name as a whole word ("moneyhouse" for moneyhouse.com),
    /// as [`Self::title_leaks`] checks titles. Excluded apps are not
    /// checked: for text the user wrote, an app name ("the terminal") is an
    /// ordinary word, not a sign the text came from that app.
    pub fn mentions_excluded_site(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        self.domains.iter().any(|domain| {
            contains_domain(&text, domain)
                || registrable_name(domain).is_some_and(|name| contains_site_name(&text, &name))
        })
    }

    /// Browser titles, and Git commit subjects (free text the user wrote),
    /// that name an excluded site.
    fn title_leaks(&self, event: &ActivityEvent) -> bool {
        if self.domains.is_empty()
            || !(is_browser_event(event) || event.source == ActivitySource::GitCommit)
        {
            return false;
        }
        let texts = [
            event.window_title.as_deref(),
            event.page_title.as_deref(),
            event.search_query.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
        if texts.is_empty() {
            return false;
        }
        self.domains.iter().any(|domain| {
            let name = registrable_name(domain);
            texts.iter().any(|text| {
                contains_domain(text, domain)
                    || name
                        .as_deref()
                        .is_some_and(|name| contains_site_name(text, name))
            })
        })
    }

    /// Excluded ranges (merged, sorted) that intersect `[from, to]`.
    fn blocked_ranges(&self, from: i64, to: i64) -> Vec<(i64, i64)> {
        let mut ranges = self
            .spans
            .iter()
            .filter(|span| span.end > from && span.start <= to)
            .map(|span| (span.start, span.end))
            .collect::<Vec<_>>();
        if !self.windows.is_empty() {
            if let (Some(first), Some(last)) = (local_date(from), local_date(to)) {
                let first = first.pred_opt().unwrap_or(first);
                let days = (last - first).num_days().clamp(0, MAX_WINDOW_SCAN_DAYS);
                for offset in 0..=days {
                    let Some(day) = first.checked_add_signed(Duration::days(offset)) else {
                        break;
                    };
                    for window in self.windows.iter().filter(|window| window.starts_on(day)) {
                        let end_day = if window.is_overnight() {
                            day.succ_opt().unwrap_or(day)
                        } else {
                            day
                        };
                        ranges.extend(
                            local_window_ranges(
                                day,
                                window.start_minute,
                                end_day,
                                window.end_minute,
                            )
                            .into_iter()
                            .filter(|(start, end)| *end > from && *start <= to),
                        );
                    }
                }
            }
        }
        ranges.sort_unstable();
        let mut merged: Vec<(i64, i64)> = Vec::with_capacity(ranges.len());
        for (start, end) in ranges {
            match merged.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        merged
    }
}

/// `[start, end)` of an event in Unix seconds.
pub fn event_interval(event: &ActivityEvent) -> (i64, i64) {
    let start = event.occurred_at;
    let end = event
        .ended_at
        .unwrap_or_else(|| start.saturating_add(event.duration_seconds.max(0)));
    (start, end.max(start))
}

/// Settings input: an app name or bundle id, trimmed, without `.app`.
pub fn normalize_app(value: &str) -> AppResult<String> {
    let trimmed = value.trim();
    let trimmed = strip_app_suffix(trimmed).trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Enter an app name.".into()));
    }
    if trimmed.chars().count() > MAX_APP_NAME_CHARS || trimmed.chars().any(char::is_control) {
        return Err(AppError::InvalidInput(format!(
            "\"{}\" is not a valid app name.",
            trimmed.chars().take(40).collect::<String>()
        )));
    }
    Ok(trimmed.to_string())
}

/// Settings input: a domain, or a URL whose host is used. Lowercase,
/// punycode, no trailing dot, no leading `www.` or `*.`.
pub fn normalize_domain(value: &str) -> AppResult<String> {
    let invalid = || {
        AppError::InvalidInput(format!(
            "\"{}\" is not a valid site.",
            value.trim().chars().take(60).collect::<String>()
        ))
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Enter a site.".into()));
    }
    let trimmed = trimmed.strip_prefix("*.").unwrap_or(trimmed);
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return Ok(ip.to_string());
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let (host, _) = url_host(&candidate).ok_or_else(invalid)?;
    if host.is_empty() || host.len() > MAX_DOMAIN_CHARS {
        return Err(invalid());
    }
    Ok(host)
}

/// Validates and deduplicates the three exclusion lists from settings input.
pub fn normalize_exclusion_lists(
    apps: &[String],
    domains: &[String],
    windows: &[TimeWindow],
) -> AppResult<(Vec<String>, Vec<String>, Vec<TimeWindow>)> {
    let mut seen_apps = Vec::new();
    let mut normalized_apps = Vec::new();
    for app in apps {
        let app = normalize_app(app)?;
        if let Some(key) = canonical_app(&app) {
            if !seen_apps.contains(&key) {
                seen_apps.push(key);
                normalized_apps.push(app);
            }
        }
    }
    let mut normalized_domains = Vec::new();
    for domain in domains {
        let domain = normalize_domain(domain)?;
        if !normalized_domains.contains(&domain) {
            normalized_domains.push(domain);
        }
    }
    let mut normalized_windows = Vec::new();
    for window in windows {
        let window = window.normalized()?;
        if !normalized_windows.contains(&window) {
            normalized_windows.push(window);
        }
    }
    Ok((normalized_apps, normalized_domains, normalized_windows))
}

/// Whether two app names refer to the same app under the matching rules.
pub fn same_app(left: &str, right: &str) -> bool {
    canonical_app(left).is_some_and(|left| canonical_app(right) == Some(left))
}

fn strip_app_suffix(value: &str) -> &str {
    let lower = value.to_ascii_lowercase();
    if lower.ends_with(".app") && value.len() > 4 {
        &value[..value.len() - 4]
    } else {
        value
    }
}

fn canonical_app(value: &str) -> Option<String> {
    let name = strip_app_suffix(value.trim()).trim().to_lowercase();
    match name.as_str() {
        "" => None,
        "code" => Some("visual studio code".into()),
        _ => Some(name),
    }
}

pub(crate) fn is_browser_event(event: &ActivityEvent) -> bool {
    matches!(
        event.source,
        ActivitySource::ChromeHistory | ActivitySource::ChromeExtension
    ) || event.url.is_some()
        || canonical_app(&event.app_name).is_some_and(|app| BROWSER_APPS.contains(&app.as_str()))
}

/// Normalized host of an http(s) URL and whether it is an IP literal.
fn url_host(value: &str) -> Option<(String, bool)> {
    let url = Url::parse(value.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    match url.host()? {
        Host::Domain(domain) => {
            let host = domain.to_ascii_lowercase();
            let host = host.trim_end_matches('.');
            let host = host.strip_prefix("www.").unwrap_or(host);
            (!host.is_empty()).then(|| (host.to_string(), false))
        }
        Host::Ipv4(ip) => Some((ip.to_string(), true)),
        Host::Ipv6(ip) => Some((ip.to_string(), true)),
    }
}

/// The name a site is known by: `example` for `example.com` or
/// `example.co.uk`. Short names are skipped to keep the rule from matching
/// ordinary words.
fn registrable_name(domain: &str) -> Option<String> {
    if domain.parse::<IpAddr>().is_ok() {
        return None;
    }
    let labels = domain.split('.').collect::<Vec<_>>();
    let name = match labels.len() {
        0 => return None,
        1 => labels[0],
        count => {
            let second = labels[count - 2];
            let top = labels[count - 1];
            let two_level_suffix = count >= 3
                && top.len() == 2
                && matches!(
                    second,
                    "co" | "com" | "net" | "org" | "gov" | "edu" | "ac" | "ne" | "or" | "go"
                );
            if two_level_suffix {
                labels[count - 3]
            } else {
                second
            }
        }
    };
    (name.chars().count() >= MIN_REGISTRABLE_NAME_CHARS && !name.starts_with("xn--"))
        .then(|| name.to_string())
}

/// `needle` occurs in `text` not glued to other word characters; a dot
/// before it is allowed so `mail.example.com` contains `example.com`.
fn contains_token(text: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    text.match_indices(needle).any(|(index, _)| {
        let before = text[..index].chars().next_back();
        let after = text[index + needle.len()..].chars().next();
        before.is_none_or(|c| !is_word(c)) && after.is_none_or(|c| !is_word(c))
    })
}

/// Host tokens in titles and derived text obey the same exact/subdomain
/// rule as URLs, including Unicode spellings of IDN hosts.
fn contains_domain(text: &str, domain: &str) -> bool {
    if domain.parse::<std::net::Ipv6Addr>().is_ok() {
        return contains_token(text, domain);
    }
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '-' | '_')))
        .filter(|word| word.contains('.') || *word == domain)
        .filter_map(|word| normalize_domain(word.trim_matches('.')).ok())
        .any(|host| host == domain || host.ends_with(&format!(".{domain}")))
}

fn contains_site_name(text: &str, name: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '-' | '_')))
        .any(|word| word.trim_end_matches('.') == name)
}

fn local_date(at: i64) -> Option<NaiveDate> {
    Local
        .timestamp_opt(at, 0)
        .earliest()
        .map(|time| time.date_naive())
}

fn local_window_ranges(
    start_day: NaiveDate,
    start_minute: u16,
    end_day: NaiveDate,
    end_minute: u16,
) -> Vec<(i64, i64)> {
    let wall_time = |day: NaiveDate, minute: u16| {
        let minute = u32::from(minute);
        day.and_hms_opt(minute / 60, minute % 60, 0).unwrap()
    };
    let start = wall_time(start_day, start_minute);
    let end = wall_time(end_day, end_minute);
    let resolves_to = |time: DateTime<Local>, wall_time| {
        Local
            .timestamp_opt(time.timestamp(), 0)
            .single()
            .is_some_and(|resolved| resolved.naive_local() == wall_time)
    };
    if let (LocalResult::Single(first), LocalResult::Single(last)) = (
        Local.from_local_datetime(&start),
        Local.from_local_datetime(&end),
    ) {
        if resolves_to(first, start) && resolves_to(last, end) {
            return vec![(first.timestamp(), last.timestamp())];
        }
    }
    // A boundary may fall inside a skipped or repeated hour. Resolve each
    // wall-clock minute explicitly so missing minutes contribute no interval
    // and repeated minutes contribute both occurrences.
    let mut ranges = Vec::new();
    let mut minute = start;
    while minute < end {
        let mut push = |time: DateTime<Local>| {
            let timestamp = time.timestamp();
            if resolves_to(time, minute) {
                ranges.push((timestamp, timestamp + 60));
            }
        };
        match Local.from_local_datetime(&minute) {
            LocalResult::Single(time) => push(time),
            LocalResult::Ambiguous(first, second) => {
                push(first);
                push(second);
            }
            LocalResult::None => {}
        }
        minute += Duration::minutes(1);
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    fn exclusions(apps: &[&str], domains: &[&str], windows: &[TimeWindow]) -> Exclusions {
        let apps = apps
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>();
        let domains = domains
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>();
        Exclusions::new(&apps, &domains, windows)
    }

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .earliest()
            .unwrap()
    }

    fn event(app: &str, url: Option<&str>, title: Option<&str>) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: 1_700_000_000,
            ended_at: Some(1_700_000_060),
            duration_seconds: 60,
            app_name: app.into(),
            window_title: title.map(Into::into),
            url: url.map(Into::into),
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        }
    }

    fn window(days: &[u8], start: (u16, u16), end: (u16, u16)) -> TimeWindow {
        TimeWindow {
            days: days.to_vec(),
            start_minute: start.0 * 60 + start.1,
            end_minute: end.0 * 60 + end.1,
        }
    }

    // 2026-01-09 is a Friday (day 5), 2026-01-10 a Saturday (day 6).
    const FRIDAY: u8 = 5;

    #[test]
    fn apps_match_case_and_whitespace_insensitively() {
        let rules = exclusions(&["  1Password ", "Slack.app"], &[], &[]);
        assert!(rules.excludes_app("1password"));
        assert!(rules.excludes_app("1PASSWORD  "));
        assert!(rules.excludes_app("Slack"));
        assert!(rules.excludes_app("slack.app"));
        assert!(!rules.excludes_app("1Password Helper"));
        assert!(!rules.excludes_app(""));
    }

    #[test]
    fn apps_match_bundle_ids_and_the_code_alias() {
        let rules = exclusions(&["com.apple.Safari", "Code"], &[], &[]);
        assert!(rules.excludes_app("com.apple.safari"));
        assert!(rules.excludes_app("Visual Studio Code"));
        assert!(!rules.excludes_app("Safari"));
        assert!(same_app("code", "Visual Studio Code"));
        assert!(!same_app("Cursor", "Visual Studio Code"));
    }

    #[test]
    fn sites_match_the_host_and_subdomains_but_not_lookalikes() {
        let rules = exclusions(&[], &["example.com"], &[]);
        assert!(rules.excludes_url("https://example.com/path"));
        assert!(rules.excludes_url("https://mail.example.com/"));
        assert!(rules.excludes_url("http://a.b.example.com"));
        assert!(!rules.excludes_url("https://notexample.com/"));
        assert!(!rules.excludes_url("https://example.com.evil.org/"));
        assert!(!rules.excludes_url("https://example.org/"));
    }

    #[test]
    fn sites_ignore_www_case_trailing_dots_and_ports() {
        let rules = exclusions(&[], &["WWW.Example.COM."], &[]);
        assert_eq!(rules.domains(), ["example.com"]);
        assert!(rules.excludes_url("https://WWW.EXAMPLE.COM/"));
        assert!(rules.excludes_url("https://example.com./x"));
        assert!(rules.excludes_url("https://example.com:8443/x"));
        assert!(rules.excludes_url("https://www.example.com:80"));
    }

    #[test]
    fn userinfo_does_not_disguise_the_host() {
        let rules = exclusions(&[], &["example.com"], &[]);
        assert!(!rules.excludes_url("http://example.com@evil.com/"));
        let rules = exclusions(&[], &["evil.com"], &[]);
        assert!(rules.excludes_url("http://example.com@evil.com/"));
        assert!(rules.excludes_url("http://user:pass@evil.com/"));
    }

    #[test]
    fn idn_hosts_are_compared_as_punycode() {
        let rules = exclusions(&[], &["bücher.de"], &[]);
        assert_eq!(rules.domains(), ["xn--bcher-kva.de"]);
        assert!(rules.excludes_url("https://BÜCHER.de/"));
        assert!(rules.excludes_url("https://shop.xn--bcher-kva.de/"));
        assert!(!rules.excludes_url("https://buecher.de/"));
    }

    #[test]
    fn ip_literals_match_exactly() {
        let rules = exclusions(&[], &["192.168.1.10", "http://[::1]:8080/"], &[]);
        assert!(rules.excludes_url("http://192.168.1.10:3000/admin"));
        assert!(!rules.excludes_url("http://192.168.1.100/"));
        assert!(rules.excludes_url("http://[::1]/"));
        let restored = Exclusions::new(&[], rules.domains(), &[]);
        assert!(restored.excludes_url("http://[::1]/"));
    }

    #[test]
    fn non_http_urls_never_match() {
        let rules = exclusions(&[], &["example.com"], &[]);
        assert!(!rules.excludes_url("ftp://example.com/file"));
        assert!(!rules.excludes_url("file:///Users/me/example.com"));
        assert!(!rules.excludes_url("chrome://settings"));
        assert!(!rules.excludes_url("not a url"));
    }

    #[test]
    fn empty_rules_exclude_nothing() {
        let rules = Exclusions::default();
        assert!(rules.is_empty());
        assert!(!rules.excludes_app("Slack"));
        assert!(!rules.excludes_url("https://example.com"));
        assert!(!rules.excludes_time(Local::now()));
        let original = event("Slack", Some("https://example.com"), Some("example.com"));
        assert!(!rules.matches_event(&original));
        assert_eq!(
            rules.apply(&original).unwrap().occurred_at,
            original.occurred_at
        );
    }

    #[test]
    fn same_day_window_is_start_inclusive_and_end_exclusive() {
        let rules = exclusions(&[], &[], &[window(&[FRIDAY], (9, 0), (17, 0))]);
        assert!(!rules.excludes_time(at(2026, 1, 9, 8, 59)));
        assert!(rules.excludes_time(at(2026, 1, 9, 9, 0)));
        assert!(rules.excludes_time(at(2026, 1, 9, 16, 59)));
        assert!(!rules.excludes_time(at(2026, 1, 9, 17, 0)));
        // Other weekdays are untouched.
        assert!(!rules.excludes_time(at(2026, 1, 8, 12, 0)));
        assert!(!rules.excludes_time(at(2026, 1, 10, 12, 0)));
    }

    #[test]
    fn overnight_window_belongs_to_its_start_day() {
        let rules = exclusions(&[], &[], &[window(&[FRIDAY], (22, 0), (7, 0))]);
        assert!(!rules.excludes_time(at(2026, 1, 9, 21, 59)));
        assert!(rules.excludes_time(at(2026, 1, 9, 22, 0)));
        assert!(rules.excludes_time(at(2026, 1, 9, 23, 59)));
        assert!(rules.excludes_time(at(2026, 1, 10, 0, 0)));
        assert!(rules.excludes_time(at(2026, 1, 10, 6, 59)));
        assert!(!rules.excludes_time(at(2026, 1, 10, 7, 0)));
        // Saturday night is not covered; neither is Friday early morning
        // (that belongs to Thursday's window, which does not exist).
        assert!(!rules.excludes_time(at(2026, 1, 10, 23, 0)));
        assert!(!rules.excludes_time(at(2026, 1, 9, 3, 0)));
    }

    #[test]
    fn weekday_edges_wrap_from_saturday_to_sunday() {
        // Saturday 23:00 – 01:00 covers the first hour of Sunday.
        let rules = exclusions(&[], &[], &[window(&[6], (23, 0), (1, 0))]);
        assert!(rules.excludes_time(at(2026, 1, 10, 23, 30)));
        assert!(rules.excludes_time(at(2026, 1, 11, 0, 30)));
        assert!(!rules.excludes_time(at(2026, 1, 11, 1, 0)));
        assert!(!rules.excludes_time(at(2026, 1, 11, 23, 30)));
        let every_day = exclusions(&[], &[], &[window(&[0, 1, 2, 3, 4, 5, 6], (0, 0), (0, 30))]);
        for day in 4..=10 {
            assert!(every_day.excludes_time(at(2026, 1, day, 0, 15)));
            assert!(!every_day.excludes_time(at(2026, 1, day, 0, 30)));
        }
    }

    #[test]
    fn overlapping_events_are_clipped_to_their_first_allowed_stretch() {
        let rules = exclusions(&[], &[], &[window(&[FRIDAY], (22, 0), (7, 0))]);
        let before = at(2026, 1, 9, 21, 30).timestamp();
        let window_start = at(2026, 1, 9, 22, 0).timestamp();
        let window_end = at(2026, 1, 10, 7, 0).timestamp();

        // Straddles the start: keeps the part before 22:00.
        let mut straddle = event("Notes", None, None);
        straddle.occurred_at = before;
        straddle.ended_at = Some(window_start + 600);
        straddle.duration_seconds = window_start + 600 - before;
        let kept = rules.apply(&straddle).unwrap();
        assert_eq!(
            (kept.occurred_at, kept.ended_at),
            (before, Some(window_start))
        );
        assert_eq!(kept.duration_seconds, window_start - before);
        assert!(!rules.excludes_interval(kept.occurred_at, kept.ended_at.unwrap()));
        assert!(rules.matches_event(&straddle));

        // Straddles the end: keeps the part from 07:00.
        let mut morning = straddle.clone();
        morning.occurred_at = window_end - 600;
        morning.ended_at = Some(window_end + 300);
        morning.duration_seconds = 900;
        let kept = rules.apply(&morning).unwrap();
        assert_eq!(
            (kept.occurred_at, kept.ended_at),
            (window_end, Some(window_end + 300))
        );
        assert_eq!(kept.duration_seconds, 300);

        // Wholly inside: dropped. A point event at the start instant: dropped.
        let mut inside = straddle.clone();
        inside.occurred_at = window_start + 60;
        inside.ended_at = Some(window_start + 120);
        assert!(rules.apply(&inside).is_none());
        let mut point = straddle.clone();
        point.occurred_at = window_start;
        point.ended_at = None;
        point.duration_seconds = 0;
        assert!(rules.apply(&point).is_none());
        point.occurred_at = window_end;
        assert!(rules.apply(&point).is_some());
    }

    #[test]
    fn pause_spans_exclude_like_windows() {
        let settings = Settings {
            capture_pause_history: vec![PauseSpan {
                start: 1_000,
                end: 2_000,
            }],
            capture_paused_at: Some(5_000),
            capture_paused_until: Some(i64::MAX),
            ..Settings::default()
        };
        let rules = Exclusions::from_settings(&settings);
        assert!(!rules.excludes_timestamp(999));
        assert!(rules.excludes_timestamp(1_000));
        assert!(!rules.excludes_timestamp(2_000));
        assert!(rules.excludes_timestamp(5_000));
        assert!(rules.excludes_timestamp(i64::MAX - 1));
        assert_eq!(rules.allowed_interval(1_500, 2_500), Some((2_000, 2_500)));
        assert_eq!(rules.allowed_interval(4_000, 6_000), Some((4_000, 5_000)));
        assert_eq!(rules.allowed_interval(500, 6_000), Some((500, 1_000)));
        assert_eq!(rules.allowed_interval(5_000, 6_000), None);
    }

    #[test]
    fn browser_titles_naming_an_excluded_site_are_dropped() {
        let rules = exclusions(&[], &["examplebank.com"], &[]);
        assert!(rules.matches_event(&event(
            "Google Chrome",
            None,
            Some("Sign in – ExampleBank - Google Chrome")
        )));
        assert!(rules.matches_event(&event("Safari", None, Some("login.examplebank.com"))));
        assert!(!rules.matches_event(&event("Google Chrome", None, Some("NotExampleBank deals"))));
        assert!(!rules.matches_event(&event("Google Chrome", None, Some("examplebank.com.evil"))));
        let idn = exclusions(&[], &["bücher.de"], &[]);
        assert!(idn.matches_event(&event("Safari", None, Some("BÜCHER.de – Account"))));
        assert!(idn.mentions_excluded("Read shop.bücher.de"));
        // Not a browser: titles are not matched.
        assert!(!rules.matches_event(&event("Notes", None, Some("ExampleBank budget"))));
        // A search query naming the site is dropped too.
        let mut search = event(
            "Google Chrome",
            Some("https://www.google.com/search?q=x"),
            None,
        );
        search.search_query = Some("examplebank.com login".into());
        assert!(rules.matches_event(&search));
        // Short registrable names are not word-matched.
        let short = exclusions(&[], &["x.com"], &[]);
        assert!(!short.matches_event(&event("Google Chrome", None, Some("X marks the spot"))));
        assert!(short.matches_event(&event("Google Chrome", None, Some("x.com / home"))));
    }

    #[test]
    fn registrable_names_skip_two_level_suffixes() {
        assert_eq!(registrable_name("bank.co.uk"), Some("bank".into()));
        assert_eq!(registrable_name("mail.example.com"), Some("example".into()));
        assert_eq!(registrable_name("10.0.0.1"), None);
    }

    #[test]
    fn mentions_detect_apps_and_sites_in_free_text() {
        let rules = exclusions(&["Slack"], &["example.com"], &[]);
        assert!(rules.mentions_excluded("Reviewing threads in Slack"));
        assert!(rules.mentions_excluded("Read docs on docs.example.com"));
        assert!(!rules.mentions_excluded("Slacking off at notexample.com"));
        // Sites only: app names are ordinary words in what the user wrote.
        assert!(!rules.mentions_excluded_site("Reviewing threads in Slack"));
        assert!(rules.mentions_excluded_site("Read docs on docs.example.com"));
        assert!(rules.mentions_excluded_site("Ask Example support"));
        assert!(!rules.mentions_excluded_site("Slacking off at notexample.com"));
    }

    #[test]
    fn settings_input_is_validated_and_deduplicated() {
        let (apps, domains, windows) = normalize_exclusion_lists(
            &[" Slack ".into(), "slack.app".into(), "Code".into()],
            &[
                "https://www.Example.com/login?x=1".into(),
                "example.com".into(),
                "*.corp.example".into(),
            ],
            &[
                window(&[5, 5, 1], (22, 0), (7, 0)),
                window(&[1, 5], (22, 0), (7, 0)),
            ],
        )
        .unwrap();
        assert_eq!(apps, ["Slack", "Code"]);
        assert_eq!(domains, ["example.com", "corp.example"]);
        assert_eq!(windows, [window(&[1, 5], (22, 0), (7, 0))]);

        assert!(normalize_exclusion_lists(&["  ".into()], &[], &[]).is_err());
        assert!(normalize_exclusion_lists(&[], &["".into()], &[]).is_err());
        assert!(normalize_exclusion_lists(&[], &["ftp://example.com".into()], &[]).is_err());
        assert!(normalize_exclusion_lists(&[], &["exa mple.com".into()], &[]).is_err());
        assert!(normalize_exclusion_lists(&[], &[], &[window(&[], (1, 0), (2, 0))]).is_err());
        assert!(normalize_exclusion_lists(&[], &[], &[window(&[7], (1, 0), (2, 0))]).is_err());
        assert!(normalize_exclusion_lists(&[], &[], &[window(&[1], (9, 0), (9, 0))]).is_err());
        assert!(normalize_exclusion_lists(
            &[],
            &[],
            &[TimeWindow {
                days: vec![1],
                start_minute: 0,
                end_minute: MINUTES_PER_DAY
            }]
        )
        .is_err());
    }

    #[test]
    fn dst_change_keeps_windows_on_the_wall_clock() {
        // Whatever the local zone, a window's boundaries are local wall-clock
        // times on every day, including around DST changes.
        let rules = exclusions(
            &[],
            &[],
            &[window(&[0, 1, 2, 3, 4, 5, 6], (12, 0), (13, 0))],
        );
        for (month, day) in [(3, 8), (3, 29), (10, 25), (11, 1)] {
            let noon = at(2026, month, day, 12, 0);
            assert_eq!(noon.hour(), 12);
            assert!(rules.excludes_time(noon));
            assert!(!rules.excludes_time(at(2026, month, day, 13, 0)));
        }
    }

    #[test]
    fn dst_skipped_and_repeated_boundaries() {
        // In zones with the US Pacific transition dates, test both offsets
        // explicitly. Run with TZ=America/Los_Angeles to exercise this case.
        let skipped = Local.with_ymd_and_hms(2026, 3, 8, 2, 30, 0);
        let repeated = Local.with_ymd_and_hms(2026, 11, 1, 1, 20, 0);
        if matches!(skipped, LocalResult::None) {
            let rules = exclusions(&[], &[], &[window(&[0], (1, 30), (2, 30))]);
            assert!(rules.excludes_time(at(2026, 3, 8, 1, 45)));
            assert!(!rules.excludes_time(at(2026, 3, 8, 3, 0)));
        }
        if let LocalResult::Ambiguous(first, second) = repeated {
            let rules = exclusions(&[], &[], &[window(&[0], (1, 15), (1, 30))]);
            assert!(rules.excludes_time(first));
            assert!(rules.excludes_time(second));
            assert!(!rules.excludes_time(first + Duration::minutes(15)));
            assert!(!rules.excludes_time(second + Duration::minutes(15)));
        }
    }
}
