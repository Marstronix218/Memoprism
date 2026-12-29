//! Opt-in timings over synthetic activity. Never part of a routine run:
//!
//! ```sh
//! cargo test --release --manifest-path apps/desktop/src-tauri/Cargo.toml --lib \
//!   progress::bench -- --ignored --nocapture --test-threads=1
//! ```
//!
//! `MEMOPRISM_BENCH_SIZE` (`small`, `medium`, `large`) keeps one data set, so
//! peak memory can be read per size, and `MEMOPRISM_BENCH_NOW` (Unix seconds)
//! fixes the clock, so the digests of two builds can be compared.
//! `MEMOPRISM_BENCH_HARD=titles` makes every title different, which leaves the
//! least to share between events, `archived` archives a project that has work,
//! and `1` does both.

use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Instant,
};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{
    deliverables::{correct_time, tests::before_lock, undo_time, ProjectTarget, TimeCorrection},
    overview,
    report::{self, HandoffRequest, ReportRequest},
    tasks::{self, TaskRow},
    PeriodKey, WorkType,
};
use crate::{
    db::Database,
    models::{ActivityEvent, ActivitySource},
    project_registry::{create_project, set_project_status},
};

const SIZES: [(&str, usize, i64, i64); 3] = [
    ("small", 4, 1_400, 14),
    ("medium", 15, 15_000, 14),
    ("large", 15, 30_000, 30),
];

fn clock() -> i64 {
    std::env::var("MEMOPRISM_BENCH_NOW")
        .ok()
        .and_then(|now| now.parse().ok())
        .unwrap_or_else(|| chrono::Utc::now().timestamp())
}

fn sizes() -> impl Iterator<Item = (&'static str, usize, i64, i64)> {
    let only = std::env::var("MEMOPRISM_BENCH_SIZE").ok();
    SIZES
        .into_iter()
        .filter(move |(name, ..)| only.as_deref().is_none_or(|only| only == *name))
}

/// Whether to make `what` (`titles` or `archived`) hard.
fn hard(what: &str) -> bool {
    std::env::var("MEMOPRISM_BENCH_HARD").is_ok_and(|hard| hard == "1" || hard == what)
}

fn event(start: i64, seconds: i64, app: &str, title: String) -> ActivityEvent {
    ActivityEvent {
        id: None,
        occurred_at: start,
        ended_at: Some(start + seconds),
        duration_seconds: seconds,
        app_name: app.into(),
        window_title: Some(title),
        url: None,
        page_title: None,
        search_query: None,
        browser_profile_id: None,
        source: ActivitySource::AppFocus,
        is_bootstrap: false,
    }
}

/// The audit's data: six hours a day over `days`, one window in `projects + 1`
/// naming no project.
fn seed(db: &Database, projects: usize, events: i64, days: i64, now: i64) -> Vec<String> {
    let ids: Vec<String> = (0..projects)
        .map(|index| {
            create_project(db, &format!("Studio{index}"), None)
                .unwrap()
                .id
        })
        .collect();
    let unique = hard("titles");
    let apps = ["Figma", "Preview", "Notes", "Cursor", "Keynote", "Numbers"];
    let topics = [
        "Pricing", "Homepage", "Gallery", "Settings", "Checkout", "Signup",
    ];
    let daily = events / days;
    let batch = (0..events)
        .map(|index| {
            let start = now - (index / daily) * 86_400 - 1 - (index % daily + 1) * 21_600 / daily;
            let project = (index as usize / 40) % (projects + 1);
            let title = if project == projects {
                format!("New window {}", index % 500)
            } else {
                let topic = topics[(index as usize / 17) % topics.len()];
                format!("Studio{project} {topic} v{}", index % 9)
            };
            let title = if unique {
                format!("{title} part{index}")
            } else {
                title
            };
            let app = apps[(index as usize / 3) % apps.len()];
            (
                event(start, 21_600 / daily, app, title),
                format!("evt-{index}"),
            )
        })
        .collect::<Vec<_>>();
    db.insert_events(&batch).unwrap();
    if hard("archived") {
        set_project_status(db, &ids[projects - 1], "archived").unwrap();
    }
    ids
}

fn import_tasks(db: &Database, ids: &[String], now: i64) {
    let active = ids.len() - usize::from(hard("archived"));
    for id in &ids[..active] {
        let row = TaskRow {
            title: "Pricing draft".into(),
            source_id: Some("A-01".into()),
            status: Some("In progress".into()),
            ..Default::default()
        };
        tasks::import(db, id, "Plan", &[row], now - 86_400 * 4).unwrap();
    }
}

fn milliseconds(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1_000.0
}

fn timed<T>(size: &str, label: &str, mut work: impl FnMut(usize) -> T) {
    let mut times = (0..5)
        .map(|run| {
            let then = Instant::now();
            std::hint::black_box(work(run));
            milliseconds(then)
        })
        .collect::<Vec<_>>();
    times.sort_by(f64::total_cmp);
    eprintln!(
        "BENCH {size} {label} median={:.1}ms min={:.1} max={:.1}",
        times[2], times[0], times[4]
    );
}

static SCANS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn count_scan(
    _: std::ffi::c_uint,
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
    sql: *mut std::ffi::c_void,
) -> std::ffi::c_int {
    // SAFETY: for SQLITE_TRACE_STMT, SQLite passes the statement's text.
    let sql = unsafe { std::ffi::CStr::from_ptr(sql.cast()) };
    if sql
        .to_bytes()
        .windows(26)
        .any(|part| part == b"COALESCE(c.deliverable_set")
    {
        SCANS.fetch_add(1, Ordering::Relaxed);
    }
    0
}

/// Full reads of the recorded activity during `work`.
fn scans(db: &Database, work: impl FnOnce()) -> usize {
    use rusqlite::ffi::{sqlite3_trace_v2, SQLITE_TRACE_STMT};
    SCANS.store(0, Ordering::Relaxed);
    let trace = |on: bool| {
        let conn = db.conn();
        // SAFETY: the callback uses no context and the connection is locked.
        unsafe {
            sqlite3_trace_v2(
                conn.handle(),
                if on { SQLITE_TRACE_STMT as _ } else { 0 },
                on.then_some(count_scan as _),
                std::ptr::null_mut(),
            );
        }
    };
    trace(true);
    work();
    trace(false);
    SCANS.load(Ordering::Relaxed)
}

/// How long another reader waited for the database at most while `work` ran:
/// what a held lock costs everything else.
fn longest_wait<T>(db: &Database, work: impl FnOnce() -> T) -> (f64, f64, T) {
    let (ready, done) = (AtomicBool::new(false), AtomicBool::new(false));
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            let mut longest = 0f64;
            while !done.load(Ordering::Acquire) {
                let then = Instant::now();
                drop(db.conn());
                longest = longest.max(milliseconds(then));
                ready.store(true, Ordering::Release);
                std::thread::sleep(std::time::Duration::from_micros(100));
            }
            longest
        });
        while !ready.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        let then = Instant::now();
        let value = work();
        let took = milliseconds(then);
        done.store(true, Ordering::Release);
        (took, waiting.join().unwrap(), value)
    })
}

/// The list and three expanded rows at once, as the page asks for them.
fn dashboard(db: &Database, ids: &[String], now: i64, details_too: bool) {
    std::thread::scope(|scope| {
        for id in ids.iter().take(3) {
            scope.spawn(move || {
                let detail = overview::detail(db, id, PeriodKey::Week, now).unwrap();
                if details_too {
                    std::hint::black_box(serde_json::to_vec(&detail).unwrap());
                }
            });
        }
        let list = overview::load(db, PeriodKey::Week, now).unwrap();
        std::hint::black_box(serde_json::to_vec(&list).unwrap());
    });
}

/// A hash of what is shown, without ids that are random in every database.
fn digest(value: impl serde::Serialize, ids: &[String]) -> String {
    fn strip(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                for (name, value) in fields.iter_mut() {
                    if name == "id" || name.ends_with("Id") {
                        *value = Value::Bool(!value.is_null());
                    }
                    strip(value);
                }
            }
            Value::Array(values) => values.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut value = serde_json::to_value(value).unwrap();
    strip(&mut value);
    let mut text = value.to_string();
    for (index, id) in ids.iter().enumerate() {
        text = text.replace(id, &format!("project-{index}"));
    }
    format!("{:x}", Sha256::digest(text))[..16].to_string()
}

#[test]
#[ignore = "a benchmark"]
fn views() {
    let now = clock();
    for (size, projects, events, days) in sizes() {
        let folder = tempfile::tempdir().unwrap();
        let db = Database::open(folder.path().join("bench.sqlite3")).unwrap();
        let ids = seed(&db, projects, events, days, now);
        let list = |range| {
            serde_json::to_vec(&overview::load(&db, range, now).unwrap())
                .unwrap()
                .len()
        };
        let detail = |id: &str| {
            serde_json::to_vec(&overview::detail(&db, id, PeriodKey::Week, now).unwrap())
                .unwrap()
                .len()
        };
        let then = Instant::now();
        overview::load(&db, PeriodKey::Week, now).unwrap();
        eprintln!(
            "BENCH {size} projects={projects} events={events} cold_week={:.1}ms",
            milliseconds(then)
        );
        import_tasks(&db, &ids, now);

        timed(size, "warm_week", |_| list(PeriodKey::Week));
        timed(size, "warm_today", |_| list(PeriodKey::Today));
        timed(size, "warm_month", |_| list(PeriodKey::Month));
        timed(size, "warm_detail", |_| detail(&ids[0]));
        let ranges = [PeriodKey::Week, PeriodKey::Today, PeriodKey::Month];
        timed(size, "alternating_period", |run| list(ranges[run % 3]));
        // The rest is not a hit: one range nobody looked at yet, and a
        // measurement that got too old, both without a change.
        let mut later = now;
        let mut aged = |ranges: &[PeriodKey]| {
            later += 60;
            let mut times = [0.0; 2];
            for (time, range) in times.iter_mut().zip(ranges) {
                let then = Instant::now();
                overview::load(&db, *range, later).unwrap();
                *time = milliseconds(then);
            }
            times
        };
        let mut runs = (0..5)
            .map(|_| aged(&[PeriodKey::Week, PeriodKey::Month]))
            .collect::<Vec<_>>();
        for (label, place) in [("aged_out_week", 0), ("first_switch", 1)] {
            runs.sort_by(|left, right| left[place].total_cmp(&right[place]));
            eprintln!("BENCH {size} {label} median={:.1}ms", runs[2][place]);
        }
        list(PeriodKey::Week);
        db.purge_expired(now, false).unwrap();
        let then = Instant::now();
        list(PeriodKey::Week);
        eprintln!(
            "BENCH {size} after_idle_tick week={:.1}ms",
            milliseconds(then)
        );
        timed(size, "warm_report", |_| {
            report::report(&db, &ReportRequest::default(), now).unwrap()
        });
        timed(size, "warm_list_3_details", |_| {
            dashboard(&db, &ids, now, false)
        });
        timed(size, "warm_list_3_details_serialized", |_| {
            dashboard(&db, &ids, now, true)
        });

        // Each run writes one new event first, outside the measured time.
        let mut written = 0;
        let mut write = || {
            written += 1;
            let title = format!("Studio{} Pricing v2", written % projects as i64);
            let event = event(now - 30_000 - written * 10, 5, "Figma", title);
            db.insert_events(&[(event, format!("late-{written}"))])
                .unwrap();
        };
        let mut after_write = |label: &str, work: &dyn Fn()| {
            let mut times = (0..5)
                .map(|_| {
                    write();
                    let then = Instant::now();
                    work();
                    milliseconds(then)
                })
                .collect::<Vec<_>>();
            times.sort_by(f64::total_cmp);
            eprintln!(
                "BENCH {size} after_write_{label} median={:.1}ms min={:.1} max={:.1}",
                times[2], times[0], times[4]
            );
        };
        after_write("week", &|| {
            list(PeriodKey::Week);
        });
        after_write("detail", &|| {
            detail(&ids[0]);
        });
        after_write("list_3_details", &|| dashboard(&db, &ids, now, false));

        write();
        let (took, waited, ()) = longest_wait(&db, || dashboard(&db, &ids, now, false));
        eprintln!("BENCH {size} contention dashboard={took:.1}ms longest_db_wait={waited:.1}ms");
        write();
        let after = scans(&db, || dashboard(&db, &ids, now, false));
        let warm = scans(&db, || dashboard(&db, &ids, now, false));
        let periods = scans(&db, || {
            for range in ranges {
                list(range);
            }
        });
        eprintln!(
            "BENCH {size} full_scans after_write={after} warm={warm} three_periods={periods}"
        );
        for range in ranges {
            let list = overview::load(&db, range, now).unwrap();
            let one = overview::detail(&db, &ids[0], range, now).unwrap();
            eprintln!(
                "BENCH {size} digest {range:?} list={} detail={}",
                digest(list, &ids),
                digest(one, &ids)
            );
        }
        let handoff = HandoffRequest {
            project_id: ids[0].clone(),
            include_tasks: true,
            include_time: true,
            ..Default::default()
        };
        eprintln!(
            "BENCH {size} digest report={} handoff={}",
            digest(
                report::report(&db, &ReportRequest::default(), now).unwrap(),
                &ids
            ),
            digest(report::handoff(&db, &handoff, now).unwrap(), &ids)
        );
    }
}

/// One correction and its undo with more and more unrelated answers and memory behind it.
#[test]
#[ignore = "a benchmark"]
fn corrections() {
    let now = clock();
    for unrelated in [0, 2_000, 10_000, 25_000] {
        let folder = tempfile::tempdir().unwrap();
        let db = Database::open(folder.path().join("bench.sqlite3")).unwrap();
        let ids = seed(&db, 15, 30_000, 30, now);
        overview::load(&db, PeriodKey::Week, now).unwrap();
        db.conn()
            .execute_batch(&format!(
                "BEGIN;
                 INSERT INTO activity_corrections(event_id,work_type,created_at)
                   SELECT id,'design',1 FROM activity_events ORDER BY id DESC LIMIT {unrelated};
                 INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                     status,certainty,created_at,last_supported_at,updated_at)
                   SELECT 'item-'||id,'studio1','completed','Outcome '||id,'outcome '||id,
                     'inferred','recorded','high',1,1,1 FROM activity_events ORDER BY id DESC
                     LIMIT {unrelated};
                 INSERT INTO project_memory_evidence(item_id,ref_kind,ref_id,model_derived)
                   SELECT 'item-'||id,'event',CAST(id AS TEXT),0 FROM activity_events
                     ORDER BY id DESC LIMIT {unrelated};
                 INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                     status,certainty,created_at,last_supported_at,updated_at)
                   VALUES('own','studio0','completed','Own','own','inferred','recorded','high',1,1,1);
                 INSERT INTO project_memory_evidence(item_id,ref_kind,ref_id,model_derived)
                   VALUES('own','event','5',0);
                 -- An answer in the project with all that memory: what goes
                 -- away has to be held against it.
                 INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                     status,certainty,created_at,last_supported_at,updated_at)
                   VALUES('sure','studio1','completed','Pricing draft','pricing draft',
                     'user_confirmed','recorded','high',1,1,1);
                 INSERT INTO progress_reviews(id,project_id,subject_key,evidence_key,decision,
                     text,item_id,prior_json,decided_at)
                   SELECT 'answer',id,'subject','evidence','confirmed','Pricing draft','sure',
                     '{{\"place\":1}}',5 FROM projects WHERE name='Studio1';
                 COMMIT;"
            ))
            .unwrap();
        let edit = |event: i64, project: Option<&str>, name: Option<&str>| {
            let correction = TimeCorrection {
                event_ids: vec![event],
                project: project.map(|id| ProjectTarget {
                    id: Some(id.to_string()),
                }),
                deliverable: name.map(|name| super::deliverables::DeliverableTarget {
                    id: None,
                    name: Some(name.to_string()),
                }),
                work_type: (project.is_none() && name.is_none()).then_some(WorkType::Research),
            };
            let (took, waited, undo) =
                longest_wait(&db, || correct_time(&db, &correction, now).unwrap());
            let (undo_took, undo_waited, ()) = longest_wait(&db, || undo_time(&db, &undo).unwrap());
            [took, waited, undo_took, undo_waited]
        };
        let show = |label: &str, [took, waited, undo_took, undo_waited]: [f64; 4]| {
            eprintln!(
                "BENCH unrelated={unrelated} correct_{label} latency={took:.1}ms \
                 longest_db_wait={waited:.1}ms undo={undo_took:.1}ms undo_db_wait={undo_waited:.1}ms"
            );
        };
        for (label, project, name, events) in [
            ("work_type", None, None, [41, 42, 43]),
            ("project", Some(ids[2].as_str()), None, [44, 45, 46]),
            ("deliverable", None, Some("Field map"), [47, 48, 49]),
        ] {
            let mut runs = events.map(|event| edit(event, project, name));
            runs.sort_by(|left, right| left[0].total_cmp(&right[0]));
            show(label, runs[1]);
        }
        // Memory cites this one, so a move withdraws it.
        show("cited", edit(5, Some(ids[3].as_str()), None));

        // Something new is recorded each time the change was worked out.
        let written = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut runs = [50, 51, 52].map(|id| {
            let written = written.clone();
            before_lock(
                move |db| {
                    written.set(written.get() + 1);
                    let start = now - 40_000 - written.get() * 10;
                    let event = event(start, 5, "Figma", "Studio0 Pricing v2".into());
                    let key = format!("between-{}", written.get());
                    db.insert_events(&[(event, key)]).unwrap();
                },
                || edit(id, None, Some("Ground plan")),
            )
        });
        runs.sort_by(|left, right| left[0].total_cmp(&right[0]));
        show("deliverable_conflicting", runs[1]);
        eprintln!(
            "BENCH unrelated={unrelated} conflicts={}",
            written.get() / runs.len() as i64
        );
    }
}
