//! Local calendar ranges and the equivalent earlier range each is compared with.

use chrono::{DateTime, Days, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub(crate) enum PeriodKey {
    #[serde(rename = "today")]
    Today,
    #[default]
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
}

impl PeriodKey {
    /// Local calendar days covered, today included.
    pub(crate) fn days(self) -> u64 {
        match self {
            Self::Today => 1,
            Self::Week => 7,
            Self::Month => 30,
        }
    }
}

/// `[start, end)` and the range just as long before it: it ends at the same
/// local time of day, that many days earlier. All Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Period {
    pub range: PeriodKey,
    pub start: i64,
    /// Now: today is always partial.
    pub end: i64,
    pub previous_start: i64,
    pub previous_end: i64,
}

impl Period {
    pub(crate) fn at<Tz: TimeZone>(range: PeriodKey, now: &DateTime<Tz>) -> Self {
        let zone = now.timezone();
        let today = now.date_naive();
        let days = range.days();
        let day = |back: u64| today.checked_sub_days(Days::new(back)).unwrap_or(today);
        let start = midnight(&zone, day(days - 1));
        let previous_start = midnight(&zone, day(2 * days - 1));
        let previous_end =
            local_second(&zone, day(days).and_time(now.time())).clamp(previous_start, start);
        Self {
            range,
            start,
            end: now.timestamp(),
            previous_start,
            previous_end,
        }
    }

    pub(crate) fn local(range: PeriodKey, now: i64) -> Self {
        let now = match chrono::Local.timestamp_opt(now, 0) {
            LocalResult::Single(at) | LocalResult::Ambiguous(at, _) => at,
            LocalResult::None => chrono::Local::now(),
        };
        Self::at(range, &now)
    }
}

/// The first instant of `day`; some zones skip midnight when clocks change.
pub(super) fn midnight<Tz: TimeZone>(zone: &Tz, day: NaiveDate) -> i64 {
    local_second(zone, day.and_time(NaiveTime::MIN))
}

/// The Unix second of a local wall-clock time: the first of two, or the
/// instant the clock resumes when it was skipped.
fn local_second<Tz: TimeZone>(zone: &Tz, wall: NaiveDateTime) -> i64 {
    let mut at = wall;
    // Real transitions skip at most a few hours; a quarter-hour grid finds the end.
    for _ in 0..(24 * 4) {
        match zone.from_local_datetime(&at) {
            LocalResult::Single(time) | LocalResult::Ambiguous(time, _) => return time.timestamp(),
            LocalResult::None => {
                let minute = 15 - i64::from(chrono::Timelike::minute(&at) % 15);
                at = chrono::Timelike::with_second(&at, 0).unwrap_or(at)
                    + chrono::Duration::minutes(minute);
            }
        }
    }
    wall.and_utc().timestamp()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use chrono::{FixedOffset, Offset, Utc};

    /// A zone east of UTC by 60 minutes that moves to 120 at `spring` (a UTC
    /// second) and back at `autumn`.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct Shifting {
        pub spring: i64,
        pub autumn: i64,
    }
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct ShiftingOffset(Shifting, FixedOffset);
    impl std::fmt::Display for ShiftingOffset {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            self.1.fmt(f)
        }
    }
    impl Offset for ShiftingOffset {
        fn fix(&self) -> FixedOffset {
            self.1
        }
    }
    impl TimeZone for Shifting {
        type Offset = ShiftingOffset;
        fn from_offset(offset: &ShiftingOffset) -> Self {
            offset.0
        }
        fn offset_from_local_date(&self, day: &NaiveDate) -> LocalResult<ShiftingOffset> {
            self.offset_from_local_datetime(&day.and_time(NaiveTime::MIN))
        }
        fn offset_from_local_datetime(&self, wall: &NaiveDateTime) -> LocalResult<ShiftingOffset> {
            let fits = |hours: i32| {
                let offset = FixedOffset::east_opt(hours * 3_600).unwrap();
                let utc = *wall - chrono::Duration::hours(i64::from(hours));
                let found = self.offset_from_utc_datetime(&utc);
                (found.1 == offset).then_some(found)
            };
            // Summer time first: it is the earlier instant.
            match (fits(2), fits(1)) {
                (Some(first), Some(second)) => LocalResult::Ambiguous(first, second),
                (Some(only), None) | (None, Some(only)) => LocalResult::Single(only),
                (None, None) => LocalResult::None,
            }
        }
        fn offset_from_utc_date(&self, day: &NaiveDate) -> ShiftingOffset {
            self.offset_from_utc_datetime(&day.and_time(NaiveTime::MIN))
        }
        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> ShiftingOffset {
            let at = utc.and_utc().timestamp();
            let hours = if at >= self.spring && at < self.autumn {
                2
            } else {
                1
            };
            ShiftingOffset(*self, FixedOffset::east_opt(hours * 3_600).unwrap())
        }
    }

    fn utc(text: &str) -> i64 {
        DateTime::parse_from_rfc3339(text).unwrap().timestamp()
    }

    #[test]
    fn each_range_is_compared_with_the_same_span_up_to_the_same_time_of_day() {
        let now = Utc.with_ymd_and_hms(2026, 12, 27, 15, 30, 0).unwrap();
        let week = Period::at(PeriodKey::Week, &now);
        assert_eq!(week.start, utc("2026-12-21T00:00:00Z"));
        assert_eq!(week.end, now.timestamp());
        assert_eq!(week.previous_start, utc("2026-12-14T00:00:00Z"));
        assert_eq!(week.previous_end, utc("2026-12-20T15:30:00Z"));
        let today = Period::at(PeriodKey::Today, &now);
        assert_eq!(today.start, utc("2026-12-27T00:00:00Z"));
        assert_eq!(today.previous_start, utc("2026-12-26T00:00:00Z"));
        assert_eq!(today.previous_end, utc("2026-12-26T15:30:00Z"));
        let month = Period::at(PeriodKey::Month, &now);
        assert_eq!(month.start, utc("2026-11-28T00:00:00Z"));
        assert_eq!(month.previous_start, utc("2026-10-29T00:00:00Z"));
    }

    #[test]
    fn ranges_follow_the_local_calendar_when_clocks_change() {
        // Clocks go 02:00 → 03:00 on Mar 29 and 03:00 → 02:00 on Oct 25.
        let zone = Shifting {
            spring: utc("2026-03-29T01:00:00Z"),
            autumn: utc("2026-10-25T01:00:00Z"),
        };
        let now = zone.from_utc_datetime(
            &Utc.with_ymd_and_hms(2026, 3, 30, 8, 0, 0)
                .unwrap()
                .naive_utc(),
        );
        // 10:00 local. The day before lasted 23 hours.
        let today = Period::at(PeriodKey::Today, &now);
        assert_eq!(today.start, utc("2026-03-29T22:00:00Z"));
        assert_eq!(today.previous_start, utc("2026-03-28T23:00:00Z"));
        assert_eq!(today.start - today.previous_start, 23 * 3_600);
        assert_eq!(
            today.previous_end,
            utc("2026-03-29T08:00:00Z"),
            "10:00 yesterday"
        );

        // The same time a day earlier did not exist: it starts when clocks resume.
        let skipped = zone.from_utc_datetime(
            &Utc.with_ymd_and_hms(2026, 3, 30, 0, 30, 0)
                .unwrap()
                .naive_utc(),
        );
        assert_eq!(
            Period::at(PeriodKey::Today, &skipped).previous_end,
            utc("2026-03-29T01:00:00Z")
        );

        let autumn = zone.from_utc_datetime(
            &Utc.with_ymd_and_hms(2026, 10, 25, 9, 0, 0)
                .unwrap()
                .naive_utc(),
        );
        let long_day = Period::at(PeriodKey::Today, &autumn);
        assert_eq!(
            long_day.end - long_day.start,
            11 * 3_600,
            "10:00 after a repeated hour"
        );
        assert_eq!(long_day.previous_end - long_day.previous_start, 10 * 3_600);
    }

    #[test]
    fn a_range_never_overlaps_the_one_it_is_compared_with() {
        for hour in [0, 12, 23] {
            let now = Utc.with_ymd_and_hms(2026, 3, 1, hour, 59, 59).unwrap();
            for range in [PeriodKey::Today, PeriodKey::Week, PeriodKey::Month] {
                let period = Period::at(range, &now);
                assert!(period.previous_start <= period.previous_end);
                assert!(period.previous_end <= period.start && period.start <= period.end);
            }
        }
    }
}
