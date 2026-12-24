//! Capture pause state, shared by the collectors, the tray menu, the UI
//! commands and the browser-extension policy.
//!
//! Settings shape: `capture_paused_until: Option<i64>` — `None` is not paused,
//! [`PAUSE_UNTIL_RESUMED`] (`i64::MAX`) is paused until the user resumes, any
//! other value is a Unix timestamp. `capture_paused_at` records when the
//! pause began. A pause whose end has passed no longer stops capture even
//! before [`settle_expired`] moves it into `capture_pause_history`, so resume
//! on expiry never depends on a timer having run.

use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone};
use serde::Serialize;

use crate::{
    exclusions::{Exclusions, PauseSpan},
    models::Settings,
};

pub const PAUSE_UNTIL_RESUMED: i64 = i64::MAX;
/// Finished pauses are remembered longer than the longest Chrome history
/// import (90 days), so a backfill never imports paused activity.
const PAUSE_HISTORY_SECONDS: i64 = 100 * 86_400;
/// "Pause until tomorrow" ends at this local hour.
const TOMORROW_HOUR: u32 = 6;
/// Before this local hour, "tomorrow" means this morning: pausing at 01:00
/// resumes at 06:00 the same day rather than 29 hours later.
const SAME_NIGHT_BEFORE_HOUR: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseDuration {
    OneHour,
    UntilTomorrow,
    UntilResumed,
}

impl std::str::FromStr for PauseDuration {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "1h" => Ok(Self::OneHour),
            "tomorrow" => Ok(Self::UntilTomorrow),
            "indefinite" => Ok(Self::UntilResumed),
            _ => Err(format!("unknown pause duration: {value}")),
        }
    }
}

pub fn is_paused(settings: &Settings, now: i64) -> bool {
    settings
        .capture_paused_until
        .is_some_and(|until| until > now)
}

/// Whether any collector may record activity at `now` (time windows are
/// checked separately, per event).
pub fn capture_allowed(settings: &Settings, now: i64) -> bool {
    settings.collection_enabled && !is_paused(settings, now)
}

/// When a pause requested at `now` ends.
pub fn pause_end(duration: PauseDuration, now: DateTime<Local>) -> i64 {
    match duration {
        PauseDuration::OneHour => now.timestamp() + 3_600,
        PauseDuration::UntilResumed => PAUSE_UNTIL_RESUMED,
        PauseDuration::UntilTomorrow => {
            let today = now.date_naive();
            let day = if now.time() < hour(SAME_NIGHT_BEFORE_HOUR) {
                today
            } else {
                today.succ_opt().unwrap_or(today)
            };
            let morning = day.and_time(hour(TOMORROW_HOUR));
            Local
                .from_local_datetime(&morning)
                .earliest()
                .or_else(|| {
                    Local
                        .from_local_datetime(&(morning + Duration::hours(1)))
                        .earliest()
                })
                .map(|time| time.timestamp())
                .unwrap_or(now.timestamp() + 86_400)
        }
    }
}

fn hour(value: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(value, 0, 0).unwrap_or(NaiveTime::MIN)
}

/// Starts or extends a pause. An existing pause keeps its start.
pub fn pause(settings: &mut Settings, duration: PauseDuration, now: DateTime<Local>) {
    let timestamp = now.timestamp();
    settle_expired(settings, timestamp);
    if !is_paused(settings, timestamp) {
        settings.capture_paused_at = Some(timestamp);
    }
    settings.capture_paused_until = Some(pause_end(duration, now));
}

/// Ends the current pause now, remembering the paused span.
pub fn resume(settings: &mut Settings, now: i64) {
    if let (Some(start), Some(until)) = (settings.capture_paused_at, settings.capture_paused_until)
    {
        let end = until.min(now);
        if end > start {
            settings
                .capture_pause_history
                .push(PauseSpan { start, end });
        }
    }
    settings.capture_paused_at = None;
    settings.capture_paused_until = None;
    prune_history(settings, now);
}

/// Turns collection on or off at `now`. Turning it off starts an open span
/// (an existing one keeps its start); turning it on moves that span into
/// `capture_pause_history`, so a later backfill skips it like a pause.
pub fn set_collection_enabled(settings: &mut Settings, enabled: bool, now: i64) {
    if enabled {
        if let Some(start) = settings.collection_off_since.take() {
            if now > start {
                settings
                    .capture_pause_history
                    .push(PauseSpan { start, end: now });
            }
        }
        prune_history(settings, now);
    } else if settings.collection_enabled || settings.collection_off_since.is_none() {
        settings.collection_off_since = Some(now);
    }
    settings.collection_enabled = enabled;
}

/// Moves an expired pause into history. Returns whether anything changed.
pub fn settle_expired(settings: &mut Settings, now: i64) -> bool {
    let expired = settings
        .capture_paused_until
        .is_some_and(|until| until <= now);
    if expired {
        resume(settings, now);
    }
    expired
}

fn prune_history(settings: &mut Settings, now: i64) {
    let cutoff = now - PAUSE_HISTORY_SECONDS;
    settings
        .capture_pause_history
        .retain(|span| span.end > cutoff);
}

/// What the tray, the UI and the extension show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureState {
    /// "capturing", "paused" or "off".
    pub state: &'static str,
    /// Set for a timed pause; absent for "until I resume".
    pub paused_until: Option<i64>,
    /// Capturing, but the current time is inside an excluded time window.
    pub in_excluded_window: bool,
    pub label: String,
}

impl CaptureState {
    /// Whether activity at this moment may be recorded at all.
    #[cfg(any(feature = "chrome-extension", test))]
    pub fn recording(&self) -> bool {
        self.state == "capturing" && !self.in_excluded_window
    }
}

pub fn capture_state(settings: &Settings, now: DateTime<Local>) -> CaptureState {
    let timestamp = now.timestamp();
    if !settings.collection_enabled {
        return CaptureState {
            state: "off",
            paused_until: None,
            in_excluded_window: false,
            label: "Capture off".into(),
        };
    }
    if is_paused(settings, timestamp) {
        let until = settings
            .capture_paused_until
            .filter(|until| *until != PAUSE_UNTIL_RESUMED);
        let label = match until.and_then(|until| Local.timestamp_opt(until, 0).earliest()) {
            Some(end) if end.date_naive() == now.date_naive() => {
                format!("Paused until {}", end.format("%H:%M"))
            }
            Some(end) => format!("Paused until {}", end.format("%a %H:%M")),
            None => "Paused".into(),
        };
        return CaptureState {
            state: "paused",
            paused_until: until,
            in_excluded_window: false,
            label,
        };
    }
    let mut window_only = settings.clone();
    window_only.capture_pause_history.clear();
    window_only.capture_paused_at = None;
    window_only.capture_paused_until = None;
    let in_excluded_window = Exclusions::from_settings(&window_only).excludes_time(now);
    CaptureState {
        state: "capturing",
        paused_until: None,
        in_excluded_window,
        label: if in_excluded_window {
            "Not recording (excluded time)".into()
        } else {
            "Capturing".into()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exclusions::TimeWindow;
    use chrono::{Datelike, Timelike};

    fn at(day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 1, day, hour, minute, 0)
            .earliest()
            .unwrap()
    }

    fn enabled() -> Settings {
        Settings {
            collection_enabled: true,
            ..Settings::default()
        }
    }

    #[test]
    fn timed_pause_expires_on_its_own() {
        let mut settings = enabled();
        let now = at(9, 14, 30);
        pause(&mut settings, PauseDuration::OneHour, now);
        let until = now.timestamp() + 3_600;
        assert_eq!(settings.capture_paused_until, Some(until));
        assert!(!capture_allowed(&settings, until - 1));
        // Expiry resumes capture without any timer running.
        assert!(capture_allowed(&settings, until));
        assert_eq!(capture_state(&settings, now).label, "Paused until 15:30");

        assert!(settle_expired(&mut settings, until + 5));
        assert_eq!(settings.capture_paused_until, None);
        assert_eq!(
            settings.capture_pause_history,
            [PauseSpan {
                start: now.timestamp(),
                end: until
            }]
        );
        assert!(!settle_expired(&mut settings, until + 10));
    }

    #[test]
    fn indefinite_pause_lasts_until_resumed() {
        let mut settings = enabled();
        let now = at(9, 10, 0);
        pause(&mut settings, PauseDuration::UntilResumed, now);
        assert_eq!(settings.capture_paused_until, Some(PAUSE_UNTIL_RESUMED));
        assert!(!capture_allowed(&settings, now.timestamp() + 400 * 86_400));
        let state = capture_state(&settings, now);
        assert_eq!(
            (state.state, state.paused_until, state.label.as_str()),
            ("paused", None, "Paused")
        );

        resume(&mut settings, now.timestamp() + 60);
        assert!(capture_allowed(&settings, now.timestamp() + 61));
        assert_eq!(
            settings.capture_pause_history,
            [PauseSpan {
                start: now.timestamp(),
                end: now.timestamp() + 60
            }]
        );
    }

    #[test]
    fn extending_a_pause_keeps_its_start() {
        let mut settings = enabled();
        let start = at(9, 10, 0);
        pause(&mut settings, PauseDuration::OneHour, start);
        pause(&mut settings, PauseDuration::UntilResumed, at(9, 10, 30));
        assert_eq!(settings.capture_paused_at, Some(start.timestamp()));
    }

    #[test]
    fn tomorrow_means_six_in_the_morning() {
        let evening = pause_end(PauseDuration::UntilTomorrow, at(9, 18, 0));
        let evening = Local.timestamp_opt(evening, 0).unwrap();
        assert_eq!((evening.day0() + 1, evening.hour()), (10, 6));
        // Shortly after midnight it is the same calendar morning.
        let night = pause_end(PauseDuration::UntilTomorrow, at(10, 1, 0));
        let night = Local.timestamp_opt(night, 0).unwrap();
        assert_eq!((night.day0() + 1, night.hour()), (10, 6));
        let late = pause_end(PauseDuration::UntilTomorrow, at(10, 3, 0));
        let late = Local.timestamp_opt(late, 0).unwrap();
        assert_eq!((late.day0() + 1, late.hour()), (11, 6));
    }

    #[test]
    fn state_reports_off_and_excluded_windows() {
        let mut settings = enabled();
        settings.excluded_time_windows = vec![TimeWindow {
            days: vec![5],
            start_minute: 22 * 60,
            end_minute: 7 * 60,
        }];
        let inside = capture_state(&settings, at(9, 23, 0));
        assert!(inside.in_excluded_window && !inside.recording());
        assert_eq!(inside.label, "Not recording (excluded time)");
        assert!(capture_state(&settings, at(9, 12, 0)).recording());
        settings.collection_enabled = false;
        assert_eq!(capture_state(&settings, at(9, 12, 0)).label, "Capture off");
    }

    #[test]
    fn pause_history_is_pruned() {
        let mut settings = enabled();
        settings.capture_pause_history = vec![PauseSpan { start: 0, end: 10 }];
        pause(&mut settings, PauseDuration::OneHour, at(9, 10, 0));
        resume(&mut settings, at(9, 10, 30).timestamp());
        assert_eq!(settings.capture_pause_history.len(), 1);
        assert_eq!(
            settings.capture_pause_history[0].start,
            at(9, 10, 0).timestamp()
        );
    }
}
