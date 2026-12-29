//! One reading of the recorded activity, shared by every progress view.
//!
//! Matching everything retained to projects is the slow part of every view
//! and the same for all of them, so it is done once per state of the
//! database. The list, details, unassigned time, questions, review and
//! hand-off are derived from that one [`Snapshot`], each range once.
//!
//! A snapshot is only used while the database is unchanged and the clock says
//! nearly the same ([`Snapshot::fits`]). What was computed while something was
//! written is thrown away: it may hold what the user just excluded. The cache
//! belongs to its [`Database`], keeps one snapshot, and is for the app's own
//! views. Nothing served to agents reads it.
//!
//! Locks, in the order they are taken; none is waited for while holding a
//! later one:
//! 1. `Cache::views`: one view is derived at a time.
//! 2. The session refresh guard, released before the next one, or
//!    `Cache::scan`: one reading at a time, so requests at once share it.
//! 3. The database connection, for reading only. Never held while matching.
//! 4. `Cache::state`, for a moment.

use std::{
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    time::Duration,
};

use rusqlite::Connection;

use super::{
    overview::Loaded,
    time::{self, Recorded, TimeReport, EVIDENCE_SECONDS},
    Period, PeriodKey,
};
use crate::{
    db::{read_settings, Database},
    error::{AppError, AppResult},
    intelligence::memory_store::tombstone_secret,
    models::Settings,
};

/// What a view shows as "now" is at most this old.
const MAX_AGE_SECONDS: i64 = 15;
/// Requests made together can read the clock on either side of a second.
const AHEAD_SECONDS: i64 = 2;
/// Waits between attempts while something else keeps writing. Capture writes
/// every few seconds, an import in bursts.
const WAITS: [Duration; 7] = [
    Duration::from_millis(0),
    Duration::from_millis(10),
    Duration::from_millis(25),
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(250),
    Duration::from_millis(500),
];
const RANGES: [PeriodKey; 3] = [PeriodKey::Today, PeriodKey::Week, PeriodKey::Month];

/// The contents of the database as one connection sees them: writes made on
/// it, and commits made on any other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Revision {
    own_changes: u64,
    others_version: i64,
}

impl Revision {
    fn of(conn: &Connection) -> AppResult<Self> {
        Ok(Self {
            own_changes: conn.total_changes(),
            others_version: conn.query_row("PRAGMA data_version", [], |row| row.get(0))?,
        })
    }

    /// Whether nothing was written since. Inside a transaction, ask before
    /// changing anything in it.
    pub(super) fn is_current(&self, conn: &Connection) -> AppResult<bool> {
        Ok(Self::of(conn)? == *self)
    }
}

/// What was recorded up to `now`, in one state of the database.
pub(super) struct Snapshot {
    pub(super) revision: Revision,
    /// Everything derived from it is as of this moment.
    pub(super) now: i64,
    /// By [`place`], like the next two.
    periods: [Period; 3],
    /// When the first event passes out of the window suggestions rest on.
    expires_at: i64,
    /// Until then, later moments find the same events and lengths: `now` when
    /// one was still going on, otherwise when the next one stored begins.
    settled_until: i64,
    pub(super) recorded: Arc<Recorded>,
    settings: Settings,
    reports: [OnceLock<Arc<TimeReport>>; 3],
    /// Only of sessions matched in this very state.
    views: [OnceLock<Arc<Loaded>>; 3],
}

fn place(range: PeriodKey) -> usize {
    match range {
        PeriodKey::Today => 0,
        PeriodKey::Week => 1,
        PeriodKey::Month => 2,
    }
}

fn is_recent(then: i64, now: i64) -> bool {
    (then - AHEAD_SECONDS..=then + MAX_AGE_SECONDS).contains(&now)
}

/// Whether `later` are the same calendar ranges as `earlier`, only read a
/// little later: false past midnight, when the clocks change and in another
/// time zone.
fn same_days(earlier: &[Period; 3], later: &[Period; 3]) -> bool {
    earlier.iter().zip(later).all(|(earlier, later)| {
        let passed = later.end - earlier.end;
        Period {
            end: earlier.end + passed,
            previous_end: earlier.previous_end + passed,
            ..*earlier
        } == *later
    })
}

impl Snapshot {
    fn take(db: &Database, now: i64) -> AppResult<Self> {
        let periods = RANGES.map(|range| Period::local(range, now));
        // As far back as the longest range looks, so all of them share it.
        let from = periods
            .iter()
            .map(|period| period.previous_start)
            .fold(now - EVIDENCE_SECONDS, i64::min);
        let (revision, stored, settings, next) = {
            let conn = db.conn();
            // Creates it the first time, which is a change.
            tombstone_secret(&conn)?;
            // Another process may write between two statements otherwise.
            let tx = conn.unchecked_transaction()?;
            (
                Revision::of(&tx)?,
                time::read(&tx, from, now)?,
                read_settings(&tx)?,
                next_start(&tx, now)?,
            )
        };
        let recorded = time::resolve(stored);
        let expires_at = recorded
            .intervals
            .iter()
            .map(|(_, end)| end + EVIDENCE_SECONDS)
            .filter(|expires_at| *expires_at > now)
            .min()
            .unwrap_or(i64::MAX);
        let going_on = recorded.intervals.iter().any(|(_, end)| *end > now);
        Ok(Self {
            revision,
            now,
            periods,
            expires_at,
            settled_until: if going_on { now } else { next },
            recorded: Arc::new(recorded),
            settings,
            reports: Default::default(),
            views: Default::default(),
        })
    }

    /// What one taken at `now` would be, when time alone changed nothing in
    /// the recording: then only what is derived from it is worked out again.
    fn moved_to(&self, conn: &Connection, now: i64) -> AppResult<Option<Self>> {
        let periods = RANGES.map(|range| Period::local(range, now));
        let same = (self.now..self.settled_until).contains(&now)
            && now < self.expires_at
            && same_days(&self.periods, &periods)
            && self.revision.is_current(conn)?;
        Ok(same.then(|| Self {
            revision: self.revision,
            now,
            periods,
            expires_at: self.expires_at,
            settled_until: self.settled_until,
            recorded: self.recorded.clone(),
            settings: self.settings.clone(),
            reports: Default::default(),
            views: Default::default(),
        }))
    }

    /// Whether it still says what one taken at `now` would, but for a few
    /// seconds.
    fn fits(&self, now: i64) -> bool {
        is_recent(self.now, now)
            && now < self.expires_at
            && same_days(
                &self.periods,
                &RANGES.map(|range| Period::local(range, now)),
            )
    }

    pub(super) fn report(&self, range: PeriodKey) -> Arc<TimeReport> {
        let place = place(range);
        self.reports[place]
            .get_or_init(|| {
                let period = &self.periods[place];
                Arc::new(time::report(
                    &self.recorded,
                    &self.settings,
                    period,
                    self.now,
                ))
            })
            .clone()
    }

    /// Any range's view: most of what is in it is the same in all of them.
    pub(super) fn any_view(&self) -> Option<&Arc<Loaded>> {
        self.views.iter().find_map(OnceLock::get)
    }
}

/// When the first event stored for after `now` begins.
fn next_start(conn: &Connection, now: i64) -> AppResult<i64> {
    let next: Option<i64> = conn.query_row(
        "SELECT MIN(occurred_at) FROM activity_events WHERE occurred_at>=?1",
        [now],
        |row| row.get(0),
    )?;
    Ok(next.unwrap_or(i64::MAX))
}

#[derive(Default)]
struct State {
    snapshot: Option<Arc<Snapshot>>,
    /// When, and in which state, all sessions were last found up to date.
    matched: Option<(Revision, i64)>,
    /// How often a view was given up because something kept writing.
    given_up: u64,
}

/// The [`Snapshot`] of one [`Database`].
#[derive(Default)]
pub(crate) struct Cache {
    views: Mutex<()>,
    scan: Mutex<()>,
    state: Mutex<State>,
    #[cfg(test)]
    scans: std::sync::atomic::AtomicUsize,
    /// Requests that got as far as waiting for their turn.
    #[cfg(test)]
    waiting: std::sync::atomic::AtomicUsize,
}

/// These guard no data that a panic could leave half changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

impl Cache {
    /// Frees what is kept, so that nothing deleted or excluded stays in
    /// memory. Call it after the change is committed: what is computed
    /// meanwhile is then no longer current and is not kept either.
    pub(crate) fn forget(&self) {
        let forgotten = lock(&self.state).snapshot.take();
        // Large, so freed without the lock.
        drop(forgotten);
    }

    fn current(&self, db: &Database, now: i64) -> AppResult<Option<Arc<Snapshot>>> {
        let kept = lock(&self.state).snapshot.clone();
        Ok(match kept.filter(|snapshot| snapshot.fits(now)) {
            Some(snapshot) if snapshot.revision.is_current(&db.conn())? => Some(snapshot),
            _ => None,
        })
    }

    /// Keeps `snapshot` unless something was written since it was read.
    /// Checked and kept under the connection, so that [`Self::forget`] after
    /// a change always comes later.
    fn keep(&self, db: &Database, snapshot: &Arc<Snapshot>) -> AppResult<bool> {
        let conn = db.conn();
        let current = snapshot.revision.is_current(&conn)?;
        if current {
            lock(&self.state).snapshot = Some(snapshot.clone());
        }
        Ok(current)
    }
}

fn out_of_date() -> AppError {
    AppError::ProgressOutOfDate(Box::new(AppError::Conflict(
        "Activity kept changing while it was measured. Try again.".into(),
    )))
}

/// Tries until an attempt finds that nothing was written meanwhile.
fn patiently<T>(mut attempt: impl FnMut() -> AppResult<Option<T>>) -> AppResult<T> {
    for wait in WAITS {
        if let Some(value) = attempt()? {
            return Ok(value);
        }
        std::thread::sleep(wait);
    }
    attempt()?.ok_or_else(out_of_date)
}

/// The recording as of `now`, read when the one kept does not fit. `None`
/// when something was written meanwhile.
fn measured_once(db: &Database, now: i64) -> AppResult<Option<Arc<Snapshot>>> {
    let cache = db.progress();
    if let Some(snapshot) = cache.current(db, now)? {
        return Ok(Some(snapshot));
    }
    let _scan = lock(&cache.scan);
    // Another request may just have read it.
    if let Some(snapshot) = cache.current(db, now)? {
        return Ok(Some(snapshot));
    }
    // Never two of them in memory.
    let old = lock(&cache.state).snapshot.take();
    if let Some(old) = old {
        let moved = old.moved_to(&db.conn(), now)?;
        if let Some(moved) = moved {
            let snapshot = Arc::new(moved);
            return Ok(cache.keep(db, &snapshot)?.then_some(snapshot));
        }
    }
    #[cfg(test)]
    cache
        .scans
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let snapshot = Arc::new(Snapshot::take(db, now)?);
    #[cfg(test)]
    tests::run(&tests::AFTER_SCAN, db);
    Ok(cache.keep(db, &snapshot)?.then_some(snapshot))
}

pub(super) fn measured(db: &Database, now: i64) -> AppResult<Arc<Snapshot>> {
    patiently(|| measured_once(db, now))
}

/// Matches new activity to projects. Returns the state in which nothing was
/// left to match, or `None` when something was written meanwhile.
fn match_once(db: &Database, now: i64) -> AppResult<Option<Revision>> {
    // The first call may write sessions; the second then finds nothing to do.
    for _ in 0..2 {
        let before = Revision::of(&db.conn())?;
        let stats = match super::refresh_sessions(db, now) {
            Err(AppError::Conflict(_)) => return Ok(None),
            stats => stats?,
        };
        if stats.skipped && before.is_current(&db.conn())? {
            return Ok(Some(before));
        }
    }
    Ok(None)
}

/// The state in which all sessions are up to date as of `now`.
fn matched_state(db: &Database, now: i64) -> AppResult<Option<Revision>> {
    let cache = db.progress();
    let known = lock(&cache.state).matched;
    if let Some((revision, at)) = known {
        if is_recent(at, now) && revision.is_current(&db.conn())? {
            return Ok(Some(revision));
        }
    }
    let revision = match_once(db, now).map_err(|error| {
        cache.forget();
        AppError::ProgressOutOfDate(Box::new(error))
    })?;
    if let Some(revision) = revision {
        lock(&cache.state).matched = Some((revision, now));
    }
    Ok(revision)
}

fn matched_once(db: &Database, now: i64) -> AppResult<Option<Arc<Snapshot>>> {
    let Some(revision) = matched_state(db, now)? else {
        return Ok(None);
    };
    // What was written since has to be matched before it is measured.
    let snapshot = measured_once(db, now)?;
    Ok(snapshot.filter(|snapshot| snapshot.revision == revision))
}

/// [`measured`], of sessions that are up to date.
pub(super) fn matched(db: &Database, now: i64) -> AppResult<Arc<Snapshot>> {
    patiently(|| matched_once(db, now))
}

/// The view of `range`, derived by `derive` unless it is kept. All it reads
/// belongs to one state of the database.
pub(super) fn view(
    db: &Database,
    range: PeriodKey,
    now: i64,
    derive: impl Fn(&Snapshot) -> AppResult<Loaded>,
) -> AppResult<Arc<Loaded>> {
    let cache = db.progress();
    let kept = || {
        let snapshot = cache.current(db, now)?;
        AppResult::Ok(snapshot.and_then(|it| it.views[place(range)].get().cloned()))
    };
    if let Some(view) = kept()? {
        return Ok(view);
    }
    let given_up = lock(&cache.state).given_up;
    #[cfg(test)]
    cache
        .waiting
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let _views = lock(&cache.views);
    if lock(&cache.state).given_up != given_up {
        // It waited for one that found no pause. Trying as long again would
        // only add up, one request after the other.
        return Err(out_of_date());
    }
    let result = patiently(|| {
        if let Some(view) = kept()? {
            return Ok(Some(view));
        }
        let Some(snapshot) = matched_once(db, now)? else {
            return Ok(None);
        };
        let view = Arc::new(derive(&snapshot)?);
        #[cfg(test)]
        tests::run(&tests::AFTER_VIEW, db);
        if !snapshot.revision.is_current(&db.conn())? {
            return Ok(None);
        }
        let view = snapshot.views[place(range)].get_or_init(|| view);
        Ok(Some(view.clone()))
    });
    if matches!(&result, Err(AppError::ProgressOutOfDate(_))) {
        lock(&cache.state).given_up += 1;
    }
    result
}

#[cfg(test)]
pub(super) mod tests {
    use std::{cell::RefCell, sync::atomic::Ordering};

    use chrono::{Local, NaiveDate, TimeZone};

    use super::*;
    use crate::{
        exclusions::Exclusions,
        progress::{
            deliverables::{correct_time, DeliverableTarget, ProjectTarget, TimeCorrection},
            overview::{self, ProjectDetail, ProjectsProgress},
            period::tests::Shifting,
            report::{self, Handoff, HandoffRequest, ProgressReport, ReportRequest},
            review::{self, Decision, ReviewAnswer},
            tasks::{self, TaskRow},
            tests::{fail_refresh, focus},
            time::TimeBlock,
            WorkType,
        },
        project_registry::{create_project, delete_project, update_project, ProjectPatch},
    };

    type Hook = RefCell<Option<Box<dyn FnOnce(&Database)>>>;
    thread_local! {
        /// Run once, after everything was read and before it is kept.
        pub(super) static AFTER_SCAN: Hook = const { RefCell::new(None) };
        pub(super) static AFTER_VIEW: Hook = const { RefCell::new(None) };
    }

    pub(super) fn run(hook: &'static std::thread::LocalKey<Hook>, db: &Database) {
        if let Some(hook) = hook.with(|slot| slot.borrow_mut().take()) {
            hook(db);
        }
    }

    fn after(hook: &'static std::thread::LocalKey<Hook>, work: impl FnOnce(&Database) + 'static) {
        hook.with(|slot| *slot.borrow_mut() = Some(Box::new(work)));
    }

    const MINUTE: i64 = 60;
    const DAY: i64 = 86_400;

    /// 15:00 local time on a fixed day.
    fn now() -> i64 {
        local(15, 0, 0)
    }

    fn local(hour: u32, minute: u32, second: u32) -> i64 {
        let day = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        Local
            .from_local_datetime(&day.and_hms_opt(hour, minute, second).unwrap())
            .earliest()
            .unwrap()
            .timestamp()
    }

    struct Sample {
        db: Database,
        acme: String,
        atlas: String,
        /// Today's 20 minutes of Acme.
        today: i64,
    }

    /// Acme's pricing was designed and exported five days ago, and its list
    /// says it is in progress. Today has work on both projects and neither.
    fn seed(db: Database) -> Sample {
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let past = now() - 5 * DAY;
        focus(&db, "Figma", "Acme Pricing page v1", past, 30 * MINUTE);
        let exported = past + 40 * MINUTE;
        focus(
            &db,
            "Preview",
            "Acme Pricing draft.pdf",
            exported,
            5 * MINUTE,
        );
        let today = now() - 200 * MINUTE;
        let today = focus(&db, "Figma", "Acme Homepage v1", today, 20 * MINUTE);
        focus(
            &db,
            "Cursor",
            "map.ts — Atlas",
            now() - 90 * MINUTE,
            10 * MINUTE,
        );
        focus(&db, "Notes", "Groceries", now() - 60 * MINUTE, 15 * MINUTE);
        let sample = Sample {
            db,
            acme,
            atlas,
            today,
        };
        sample.import("Pricing draft");
        sample
    }

    fn sample() -> Sample {
        seed(Database::in_memory().unwrap())
    }

    impl Sample {
        fn import(&self, title: &str) {
            let row = TaskRow {
                title: title.into(),
                source_id: Some("ACM-1".into()),
                status: Some("In progress".into()),
                ..Default::default()
            };
            tasks::import(&self.db, &self.acme, "Plan", &[row], now() - 6 * DAY).unwrap();
        }

        fn list(&self, range: PeriodKey) -> ProjectsProgress {
            overview::load(&self.db, range, now()).unwrap()
        }

        fn detail(&self, project: &str) -> ProjectDetail {
            overview::detail(&self.db, project, PeriodKey::Week, now()).unwrap()
        }

        /// Minutes of Acme, Atlas and no project in the last 7 days.
        fn minutes(&self) -> [i64; 3] {
            let list = self.list(PeriodKey::Week);
            let of = |id: &str| {
                let row = list.projects.iter().find(|row| row.project_id == id);
                row.map_or(0, |row| row.seconds)
            };
            [
                of(&self.acme),
                of(&self.atlas),
                list.totals.unassigned_seconds,
            ]
            .map(|seconds| seconds / MINUTE)
        }

        fn scans(&self) -> usize {
            self.db.progress().scans.load(Ordering::SeqCst)
        }

        /// Full reads of the activity while `work` runs.
        fn scans_of<T>(&self, work: impl FnOnce() -> T) -> (usize, T) {
            let before = self.scans();
            let value = work();
            (self.scans() - before, value)
        }

        fn kept(&self) -> Option<Arc<Snapshot>> {
            lock(&self.db.progress().state).snapshot.clone()
        }

        /// The page with three expanded rows, asked for all at once.
        fn dashboard(&self) -> ProjectsProgress {
            std::thread::scope(|scope| {
                for project in [&self.acme, &self.atlas, &self.acme] {
                    scope.spawn(|| self.detail(project));
                }
                self.list(PeriodKey::Week)
            })
        }
    }

    #[test]
    fn a_list_and_three_details_read_the_activity_once() {
        let sample = sample();
        assert_eq!(sample.scans_of(|| sample.dashboard()).0, 1);
        assert_eq!(sample.scans_of(|| sample.dashboard()).0, 0);
        let before = sample.minutes();
        focus(
            &sample.db,
            "Figma",
            "Acme Logo",
            now() - 20 * MINUTE,
            5 * MINUTE,
        );
        let (scans, _) = sample.scans_of(|| sample.dashboard());
        assert_eq!(scans, 1, "again after a new event");
        assert_eq!(sample.minutes(), [before[0] + 5, before[1], before[2]]);
        // Everything else about the same state shares it too.
        let (scans, _) = sample.scans_of(|| {
            for range in RANGES {
                sample.list(range);
                overview::unassigned(&sample.db, range, now()).unwrap();
            }
            report::report(&sample.db, &ReportRequest::default(), now()).unwrap();
            handoff(&sample).unwrap();
            time::recording(&sample.db, now()).unwrap();
        });
        assert_eq!(scans, 0);
    }

    #[test]
    fn every_range_says_what_measuring_it_alone_says() {
        let sample = sample();
        for range in RANGES {
            let alone = time::measure(&sample.db, &Period::local(range, now()), now()).unwrap();
            let shared = time::shared(&sample.db, range, now()).unwrap();
            assert_eq!(*shared, alone);
        }
        // Whichever range was asked for first.
        let lists = RANGES.map(|range| sample.list(range));
        for range in RANGES {
            sample.db.progress().forget();
            assert_eq!(sample.list(range), lists[place(range)]);
        }
    }

    #[test]
    fn a_question_about_last_week_is_asked_whatever_range_is_shown() {
        let sample = sample();
        for first in RANGES {
            sample.db.progress().forget();
            sample.list(first);
            for range in RANGES {
                let asked = sample.list(range).reviews;
                assert_eq!(asked.len(), 1, "{first:?} {range:?}");
                assert_eq!(asked[0].question, "Is the pricing draft finished?");
            }
        }
    }

    #[test]
    fn whatever_is_changed_is_read_again() {
        let sample = sample();
        let db = &sample.db;
        // What each change does to the minutes, or leaves alone.
        let mut expected = [55, 10, 15];
        assert_eq!(sample.minutes(), expected);
        let check = |what: &str, expected: [i64; 3]| {
            let (scans, minutes) = sample.scans_of(|| sample.minutes());
            assert_eq!((scans, minutes), (1, expected), "{what}");
            assert_eq!(sample.scans_of(|| sample.minutes()).0, 0, "{what}");
        };

        sample.import("Pricing page");
        check("task import", expected);
        assert_eq!(sample.detail(&sample.acme).open[0].text, "Pricing page");

        let question = sample.list(PeriodKey::Today).reviews.remove(0);
        let answer = ReviewAnswer {
            decision: Decision::Confirmed,
            ..Default::default()
        };
        let (scans, _) =
            sample.scans_of(|| review::answer(db, &question.id, &answer, now()).unwrap());
        assert_eq!(scans, 0, "an answer rests on what was shown");
        check("review answer", expected);
        assert!(sample.list(PeriodKey::Week).reviews.is_empty());

        let correction = TimeCorrection {
            event_ids: vec![sample.today],
            project: Some(ProjectTarget {
                id: Some(sample.atlas.clone()),
            }),
            ..Default::default()
        };
        correct_time(db, &correction, now()).unwrap();
        expected = [35, 30, 15];
        check("correction", expected);

        let patch = ProjectPatch {
            name: Some("Orion".into()),
            ..Default::default()
        };
        update_project(db, &sample.atlas, &patch).unwrap();
        check("rename", expected);
        assert_eq!(sample.detail(&sample.atlas).project.name, "Orion");

        db.update_settings(|settings| {
            settings.excluded_apps.push("Notes".into());
            Ok(())
        })
        .unwrap();
        expected[2] = 0;
        check("exclusion", expected);

        let rules = Exclusions::new(&["Preview".into()], &[], &[]);
        assert_eq!(db.purge_excluded_data(&rules).unwrap().activity_events, 1);
        expected[0] = 30;
        check("purge", expected);

        delete_project(db, &sample.acme, true).unwrap();
        check("deletion", [0, 30, 30]);
    }

    #[test]
    fn a_write_by_another_process_is_seen() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("memoprism.sqlite3");
        let sample = seed(Database::open(&path).unwrap());
        let other = Database::open(&path).unwrap();
        assert_eq!(sample.minutes(), [55, 10, 15]);
        assert_eq!(sample.scans_of(|| sample.minutes()).0, 0);
        focus(&other, "Notes", "Recipes", now() - 30 * MINUTE, 5 * MINUTE);
        assert_eq!(sample.scans_of(|| sample.minutes()), (1, [55, 10, 20]));
    }

    #[test]
    fn two_databases_share_nothing() {
        let (one, two) = (sample(), sample());
        focus(&two.db, "Notes", "Recipes", now() - 30 * MINUTE, 5 * MINUTE);
        assert_eq!(one.scans_of(|| one.minutes()), (1, [55, 10, 15]));
        assert_eq!(two.scans_of(|| two.minutes()), (1, [55, 10, 20]));
    }

    #[test]
    fn a_snapshot_is_used_for_a_few_seconds_of_one_day() {
        let sample = sample();
        let at = |now: i64| {
            let (scans, shared) =
                sample.scans_of(|| time::shared(&sample.db, PeriodKey::Today, now).unwrap());
            (scans, now - shared.period.end)
        };
        assert_eq!(at(now()), (1, 0));
        assert_eq!(at(now() + MAX_AGE_SECONDS), (0, MAX_AGE_SECONDS));
        // Measured again, from the same reading: nothing was recorded since.
        assert_eq!(at(now() + MAX_AGE_SECONDS + 1), (0, 0));
        assert_eq!(at(now()), (1, 0), "the clock went back");
        assert_eq!(at(now() - 1), (0, -1), "read a moment earlier");

        let midnight = local(23, 59, 59) + 1;
        assert_eq!(at(midnight - 5), (0, 0));
        assert_eq!(at(midnight - 1), (0, 4));
        assert_eq!(at(midnight), (1, 0));
        let today = time::shared(&sample.db, PeriodKey::Today, midnight + 5).unwrap();
        assert!(today.slices.is_empty() && today.projects.values().all(|time| time.seconds == 0));
    }

    #[test]
    fn a_snapshot_ends_when_an_event_leaves_the_evidence() {
        let db = Database::in_memory().unwrap();
        let end = now() - EVIDENCE_SECONDS + 5;
        focus(&db, "Figma", "Old sketch", end - MINUTE, MINUTE);
        let snapshot = measured(&db, now()).unwrap();
        assert!(snapshot.fits(now() + 4));
        assert!(!snapshot.fits(now() + 5));
    }

    /// Whatever moment is asked about next, the answer is the one a new
    /// reading gives, and it is only read again when time alone changed it.
    #[test]
    fn an_old_reading_is_only_used_again_when_it_would_be_the_same() {
        let sample = sample();
        let same = |later: i64| {
            let at = now() + later;
            let (scans, shared) =
                sample.scans_of(|| overview::load(&sample.db, PeriodKey::Week, at));
            let shared = shared.unwrap();
            assert_eq!(shared.period.end, at);
            let measured = time::shared(&sample.db, PeriodKey::Week, at).unwrap();
            let period = Period::local(PeriodKey::Week, at);
            assert_eq!(*measured, time::measure(&sample.db, &period, at).unwrap());
            sample.db.progress().forget();
            assert_eq!(
                overview::load(&sample.db, PeriodKey::Week, at).unwrap(),
                shared
            );
            scans
        };
        same(0);
        assert_eq!(same(60), 0);
        assert_eq!(same(120), 0);
        // Forgotten is forgotten, however little time passed.
        sample.db.progress().forget();
        assert_eq!(same(180), 1);
        focus(&sample.db, "Figma", "Acme Logo", now() + 300, 2 * MINUTE);
        assert_eq!(same(200), 1, "something was written");
        assert_eq!(same(240), 0);
        assert_eq!(same(330), 1, "the next event began");
        assert_eq!(same(360), 1, "and still goes on");
        assert_eq!(same(500), 1, "it ended meanwhile");
        assert_eq!(same(560), 0);
        // Out of the evidence by then.
        let old = now() - EVIDENCE_SECONDS + 600;
        focus(&sample.db, "Figma", "Acme Logo", old - MINUTE, MINUTE);
        same(580);
        assert_eq!(same(599), 0);
        assert_eq!(same(620), 1);
    }

    #[test]
    fn a_change_of_the_clocks_or_the_time_zone_ends_a_snapshot() {
        let spring = 1_774_746_000; // 2026-03-29 01:00 UTC
        let zone = Shifting {
            spring,
            autumn: spring + 200 * DAY,
        };
        let other = chrono::FixedOffset::east_opt(9 * 3_600).unwrap();
        let ranges =
            |at: i64| RANGES.map(|key| Period::at(key, &zone.timestamp_opt(at, 0).unwrap()));
        assert!(same_days(&ranges(spring - 100), &ranges(spring - 90)));
        assert!(!same_days(&ranges(spring - 5), &ranges(spring + 5)));
        assert!(same_days(&ranges(spring + 5), &ranges(spring + 15)));
        let moved =
            RANGES.map(|key| Period::at(key, &other.timestamp_opt(spring - 90, 0).unwrap()));
        assert!(!same_days(&ranges(spring - 100), &moved));
    }

    /// Hides Notes, which holds the groceries.
    fn exclude_notes(db: &Database) {
        db.update_settings(|settings| {
            settings.excluded_apps.push("Notes".into());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn what_was_computed_during_an_exclusion_is_neither_shown_nor_kept() {
        for hook in [&AFTER_SCAN, &AFTER_VIEW] {
            let sample = sample();
            after(hook, exclude_notes);
            let (scans, minutes) = sample.scans_of(|| sample.minutes());
            assert_eq!((scans, minutes), (2, [55, 10, 0]));
            assert_eq!(sample.scans_of(|| sample.minutes()), (0, [55, 10, 0]));
            let unassigned = overview::unassigned(&sample.db, PeriodKey::Week, now()).unwrap();
            assert!(unassigned.is_empty());
        }
    }

    #[test]
    fn nothing_is_shown_while_it_keeps_changing() {
        fn keep_writing(db: &Database) {
            let changes = db.conn().total_changes() as i64;
            focus(db, "Notes", "Recipes", now() - changes, 1);
            after(&AFTER_SCAN, keep_writing);
        }
        let sample = sample();
        after(&AFTER_SCAN, keep_writing);
        let result = overview::load(&sample.db, PeriodKey::Week, now());
        assert!(matches!(result, Err(AppError::ProgressOutOfDate(_))));
        assert!(sample.kept().is_none());

        // A correction does not depend on a pause.
        let correction = TimeCorrection {
            event_ids: vec![sample.today],
            deliverable: Some(DeliverableTarget {
                id: None,
                name: Some("Front page".into()),
            }),
            ..Default::default()
        };
        correct_time(&sample.db, &correction, now()).unwrap();
        AFTER_SCAN.with(|slot| slot.borrow_mut().take());
        assert_eq!(sample.minutes()[..2], [55, 10]);
        let deliverables = sample.detail(&sample.acme).project.deliverables;
        assert!(deliverables.iter().any(|it| it.time.name == "Front page"));
    }

    /// The collector asks for expired activity every few seconds.
    #[test]
    fn looking_for_expired_activity_keeps_the_snapshot_when_there_is_none() {
        let sample = sample();
        let shown = sample.list(PeriodKey::Week);
        assert_eq!(sample.db.purge_expired(now(), false).unwrap(), 0);
        assert_eq!(sample.scans_of(|| sample.list(PeriodKey::Week)), (0, shown));
    }

    #[test]
    fn requests_that_waited_for_one_that_gave_up_do_not_try_as_long() {
        let sample = sample();
        let cache = sample.db.progress();
        let (scans, result) = sample.scans_of(|| {
            std::thread::scope(|scope| {
                let running = lock(&cache.views);
                let waiting = scope.spawn(|| overview::load(&sample.db, PeriodKey::Week, now()));
                while cache.waiting.load(Ordering::SeqCst) == 0 {
                    std::thread::yield_now();
                }
                lock(&cache.state).given_up += 1;
                drop(running);
                waiting.join().unwrap()
            })
        });
        assert!(matches!(result, Err(AppError::ProgressOutOfDate(_))));
        assert_eq!(scans, 0);
        assert_eq!(sample.minutes(), [55, 10, 15], "asked again");
    }

    #[test]
    fn excluded_words_do_not_stay_in_memory() {
        type Change = fn(&Sample);
        let changes: [(&str, Change); 5] = [
            ("exclusion", |sample| exclude_notes(&sample.db)),
            ("purge", |sample| {
                let rules = Exclusions::new(&["Notes".into()], &[], &[]);
                sample.db.purge_excluded_data(&rules).unwrap();
            }),
            ("expiry", |sample| {
                sample.db.purge_expired(now() + 60 * DAY, true).unwrap();
            }),
            ("project deletion", |sample| {
                delete_project(&sample.db, &sample.acme, true).unwrap();
            }),
            ("delete all", |sample| {
                sample.db.delete_all_local_data().unwrap();
            }),
        ];
        for (what, change) in changes {
            let sample = sample();
            let _ = RANGES.map(|range| sample.list(range));
            let kept = sample.kept().unwrap();
            let recorded = Arc::downgrade(&kept.recorded);
            let view = Arc::downgrade(kept.any_view().unwrap());
            let report = Arc::downgrade(&kept.report(PeriodKey::Month));
            drop(kept);
            assert!(recorded.upgrade().is_some());
            change(&sample);
            assert!(recorded.upgrade().is_none(), "{what}");
            assert!(view.upgrade().is_none(), "{what}");
            assert!(report.upgrade().is_none(), "{what}");
        }
    }

    #[test]
    fn a_request_that_fails_or_panics_does_not_stop_the_next() {
        let sample = sample();
        for hook in [&AFTER_SCAN, &AFTER_VIEW] {
            sample.db.progress().forget();
            let crashed = std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        after(hook, |_| panic!("on purpose"));
                        sample.minutes()
                    })
                    .join()
            });
            assert!(crashed.is_err());
            assert_eq!(sample.minutes(), [55, 10, 15]);
        }
        let rename = |from: &str, to: &str| {
            let sql = format!("ALTER TABLE {from} RENAME TO {to}");
            sample.db.conn().execute_batch(&sql).unwrap();
            sample.db.progress().forget();
        };
        rename("project_deliverables", "hidden");
        let failed = overview::load(&sample.db, PeriodKey::Week, now());
        assert!(matches!(failed, Err(AppError::Database(_))));
        assert!(sample.kept().is_none());
        rename("hidden", "project_deliverables");
        assert_eq!(sample.minutes(), [55, 10, 15]);
    }

    fn handoff(sample: &Sample) -> AppResult<Handoff> {
        let request = HandoffRequest {
            project_id: sample.acme.clone(),
            include_tasks: true,
            include_time: true,
            ..Default::default()
        };
        report::handoff(&sample.db, &request, now())
    }

    type Shown = (
        ProjectsProgress,
        ProjectDetail,
        Vec<TimeBlock>,
        ProgressReport,
        Handoff,
    );

    fn everything(sample: &Sample) -> Shown {
        (
            sample.list(PeriodKey::Week),
            sample.detail(&sample.acme),
            overview::unassigned(&sample.db, PeriodKey::Week, now()).unwrap(),
            report::report(&sample.db, &ReportRequest::default(), now()).unwrap(),
            handoff(sample).unwrap(),
        )
    }

    #[test]
    fn a_failed_match_is_an_error_everywhere_and_a_retry_recovers() {
        type Read = fn(&Sample) -> Option<AppError>;
        let reads: [(&str, Read); 5] = [
            ("list", |sample| {
                overview::load(&sample.db, PeriodKey::Week, now()).err()
            }),
            ("detail", |sample| {
                overview::detail(&sample.db, &sample.acme, PeriodKey::Week, now()).err()
            }),
            ("unassigned", |sample| {
                overview::unassigned(&sample.db, PeriodKey::Week, now()).err()
            }),
            ("report", |sample| {
                report::report(&sample.db, &ReportRequest::default(), now()).err()
            }),
            ("handoff", |sample| handoff(sample).err()),
        ];
        let sample = sample();
        everything(&sample);
        // New work, so that everything above is out of date.
        focus(
            &sample.db,
            "Figma",
            "Acme Logo",
            now() - 20 * MINUTE,
            5 * MINUTE,
        );
        let changes = || sample.db.conn().total_changes();
        let before = changes();
        for (what, read) in reads {
            fail_refresh([AppError::InvalidInput("on purpose".into())]);
            let error = read(&sample);
            assert!(
                matches!(error, Some(AppError::ProgressOutOfDate(_))),
                "{what}"
            );
            assert!(sample.kept().is_none(), "{what}");
        }
        assert_eq!(changes(), before, "nothing was written");

        let shown = everything(&sample);
        assert_eq!(sample.minutes(), [60, 10, 15]);
        // Again from nothing: the same, and nothing counted twice.
        focus(&sample.db, "Notes", "Later", now() + DAY, MINUTE);
        assert_eq!(everything(&sample), shown);
    }

    #[test]
    fn brief_contention_is_waited_out() {
        let sample = sample();
        fail_refresh((0..4).map(|_| AppError::Conflict("busy".into())));
        assert_eq!(sample.minutes(), [55, 10, 15]);
        focus(
            &sample.db,
            "Notes",
            "Recipes",
            now() - 30 * MINUTE,
            5 * MINUTE,
        );
        fail_refresh((0..20).map(|_| AppError::Conflict("busy".into())));
        let result = overview::load(&sample.db, PeriodKey::Week, now());
        assert!(matches!(result, Err(AppError::ProgressOutOfDate(_))));
        fail_refresh([]);
        assert_eq!(sample.minutes(), [55, 10, 20]);
    }

    #[test]
    fn sessions_are_matched_before_a_view_even_if_the_time_was_measured_already() {
        let sample = sample();
        focus(
            &sample.db,
            "Figma",
            "Acme Logo",
            now() - 20 * MINUTE,
            5 * MINUTE,
        );
        // As answering a question does: measured, but nothing matched yet.
        let unmatched = time::shared(&sample.db, PeriodKey::Week, now()).unwrap();
        assert!(unmatched.projects.is_empty());
        assert_eq!(sample.minutes(), [60, 10, 15]);
    }

    #[test]
    fn a_recording_says_whether_it_is_still_current() {
        let sample = sample();
        let (recorded, revision) = time::recording(&sample.db, now()).unwrap();
        assert!(recorded.find_project(&sample.acme).is_some());
        assert!(revision.is_current(&sample.db.conn()).unwrap());
        let correction = TimeCorrection {
            event_ids: vec![sample.today],
            work_type: Some(WorkType::Research),
            ..Default::default()
        };
        correct_time(&sample.db, &correction, now()).unwrap();
        let mut conn = sample.db.conn();
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        assert!(!revision.is_current(&tx).unwrap());
        assert!(Revision::of(&tx).unwrap().is_current(&tx).unwrap());
    }
}
