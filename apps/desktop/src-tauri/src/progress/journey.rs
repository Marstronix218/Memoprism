//! The whole path at once: recorded windows in, every view out. Synthetic.

use super::{
    deliverables::{
        correct_time, undo_time, DeliverableEdit, DeliverableTarget, ProjectTarget, TimeCorrection,
    },
    overview::{self, ProjectRow, ProjectsProgress},
    report::{self, HandoffRequest, ReportRequest, SectionId},
    review::{self, Decision, ReviewAnswer},
    tasks::{self, TaskRow},
    tests::focus,
    PeriodKey, WorkState,
};
use crate::{
    db::Database,
    intelligence::memory_store,
    project_registry::{create_project, get_project, merge_projects},
};

const MINUTE: i64 = 60;

struct Journey {
    folder: tempfile::TempDir,
    now: i64,
    acme: String,
    atlas: String,
    /// The ten minutes of Acme pricing that were really Atlas work.
    mistaken: i64,
}

impl Journey {
    /// Two days ago: the work comes first, the projects are created after it.
    fn start() -> (Self, Database) {
        let folder = tempfile::tempdir().unwrap();
        let db = Database::open(folder.path().join("memoprism.sqlite3")).unwrap();
        let now = chrono::Utc::now().timestamp();
        let start = now - 2 * 86_400;
        let at = |minutes: i64| start + minutes * MINUTE;
        let mistaken = focus(&db, "Figma", "Acme Pricing page v1", at(0), 10 * MINUTE);
        focus(&db, "Figma", "Acme Pricing page v2", at(20), 40 * MINUTE);
        focus(&db, "Figma", "Acme Pricing page v3", at(60), 35 * MINUTE);
        focus(&db, "Preview", "Acme Pricing draft.pdf", at(95), 5 * MINUTE);
        focus(&db, "Figma", "Acme Homepage v1", at(130), 20 * MINUTE);
        focus(&db, "Figma", "Acme Homepage v2", at(160), 10 * MINUTE);
        focus(&db, "Cursor", "login.ts — Atlas", at(200), 45 * MINUTE);
        focus(&db, "Notes", "Groceries", at(300), 15 * MINUTE);
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let journey = Self {
            folder,
            now,
            acme,
            atlas,
            mistaken,
        };
        (journey, db)
    }

    fn reopen(&self) -> Database {
        Database::open(self.folder.path().join("memoprism.sqlite3")).unwrap()
    }

    fn load(&self, db: &Database) -> ProjectsProgress {
        let loaded = overview::load(db, PeriodKey::Week, self.now).unwrap();
        for row in &loaded.projects {
            let types: i64 = row.work_types.iter().map(|time| time.seconds).sum();
            let made: i64 = row.deliverables.iter().map(|row| row.time.seconds).sum();
            assert_eq!((types, made), (row.seconds, row.seconds), "{}", row.name);
        }
        loaded
    }

    /// Minutes of Acme, Atlas, all projects and no project.
    fn minutes(&self, db: &Database) -> [i64; 4] {
        let loaded = self.load(db);
        [
            row(&loaded, &self.acme).seconds,
            row(&loaded, &self.atlas).seconds,
            loaded.totals.assigned_seconds,
            loaded.totals.unassigned_seconds,
        ]
        .map(|seconds| {
            assert_eq!(seconds % MINUTE, 0);
            seconds / MINUTE
        })
    }

    fn made(&self, db: &Database, name: &str) -> Option<i64> {
        row(&self.load(db), &self.acme)
            .deliverables
            .iter()
            .find(|row| row.time.name == name)
            .map(|row| row.time.seconds / MINUTE)
    }

    /// Apps and versions a deliverable of `project` shows.
    fn seen_in(&self, db: &Database, project: &str, name: &str) -> (Vec<String>, usize) {
        let loaded = self.load(db);
        let mut made = row(&loaded, project).deliverables.iter();
        let time = &made.find(|row| row.time.name == name).unwrap().time;
        (time.apps.clone(), time.versions)
    }

    fn weekly(&self, db: &Database) -> String {
        let request = ReportRequest {
            range: PeriodKey::Week,
            ..Default::default()
        };
        report::report(db, &request, self.now).unwrap().text
    }

    fn handoff(&self, db: &Database) -> report::Handoff {
        let request = HandoffRequest {
            project_id: self.acme.clone(),
            range: PeriodKey::Week,
            include_tasks: false,
            include_time: true,
        };
        report::handoff(db, &request, self.now).unwrap()
    }
}

fn row<'a>(loaded: &'a ProjectsProgress, id: &str) -> &'a ProjectRow {
    loaded
        .projects
        .iter()
        .find(|row| row.project_id == id)
        .unwrap()
}

fn plan() -> Vec<TaskRow> {
    [
        ("ACM-1", "Pricing draft", "In progress"),
        ("ACM-2", "Client approval of the pricing", "Waiting"),
    ]
    .map(|(id, title, status)| TaskRow {
        title: title.into(),
        source_id: Some(id.into()),
        status: Some(status.into()),
        ..Default::default()
    })
    .to_vec()
}

#[test]
fn work_done_before_the_project_existed_is_measured_and_a_correction_holds() {
    let (journey, db) = Journey::start();
    assert_eq!(journey.minutes(&db), [120, 45, 165, 15]);
    assert_eq!(journey.made(&db, "Pricing"), Some(90));
    assert_eq!(journey.made(&db, "Homepage"), Some(30));

    let detail = overview::detail(&db, &journey.acme, PeriodKey::Week, journey.now).unwrap();
    let block = detail
        .blocks
        .iter()
        .find(|block| block.event_ids == [journey.mistaken])
        .expect("ten minutes apart from the rest are corrected apart");
    let undo = correct_time(
        &db,
        &TimeCorrection {
            event_ids: block.event_ids.clone(),
            project: Some(ProjectTarget {
                id: Some(journey.atlas.clone()),
            }),
            ..Default::default()
        },
        journey.now,
    )
    .unwrap();
    assert_eq!(journey.minutes(&db), [110, 55, 165, 15]);
    assert_eq!(journey.made(&db, "Pricing"), Some(80));
    assert!(journey.weekly(&db).contains("1h 50m"));
    drop(db);

    let db = journey.reopen();
    assert_eq!(journey.minutes(&db), [110, 55, 165, 15]);
    undo_time(&db, &undo).unwrap();
    assert_eq!(journey.minutes(&db), [120, 45, 165, 15]);
}

/// They follow the time, wherever a correction puts it.
#[test]
fn a_deliverable_names_its_apps_and_counts_its_versions() {
    let (journey, db) = Journey::start();
    let seen = |db: &Database, project: &str, name: &str| {
        let (apps, versions) = journey.seen_in(db, project, name);
        (apps.join(", "), versions)
    };
    let acme = |db: &Database, name: &str| seen(db, &journey.acme, name);
    // Most time first; the export names no version.
    assert_eq!(acme(&db, "Pricing"), ("Figma, Preview".into(), 3));
    assert_eq!(acme(&db, "Homepage"), ("Figma".into(), 2));
    let loaded = journey.load(&db);
    for made in &row(&loaded, &journey.atlas).deliverables {
        assert_eq!(
            (&made.time.apps[..], made.time.versions),
            (&["Cursor".to_string()][..], 0)
        );
    }
    let to = |project: &str, name: &str| TimeCorrection {
        event_ids: vec![journey.mistaken],
        project: Some(ProjectTarget {
            id: Some(project.into()),
        }),
        deliverable: Some(DeliverableTarget {
            id: None,
            name: Some(name.into()),
        }),
        ..Default::default()
    };
    let undo = correct_time(&db, &to(&journey.atlas, "Quote"), journey.now).unwrap();
    assert_eq!(acme(&db, "Pricing"), ("Figma, Preview".into(), 2));
    assert_eq!(seen(&db, &journey.atlas, "Quote"), ("Figma".into(), 1));
    drop(db);
    let db = journey.reopen();
    assert_eq!(acme(&db, "Pricing").1, 2);
    undo_time(&db, &undo).unwrap();
    assert_eq!(acme(&db, "Pricing").1, 3);
    // "Other project work" is no one thing that could have versions.
    let nothing = TimeCorrection {
        event_ids: vec![journey.mistaken],
        deliverable: Some(DeliverableTarget::default()),
        ..Default::default()
    };
    correct_time(&db, &nothing, journey.now).unwrap();
    assert_eq!(acme(&db, "Pricing").1, 2);
    assert_eq!(acme(&db, "Other project work"), ("Figma".into(), 0));
}

/// Looked up once for every range, detail and review of one state.
#[test]
fn the_last_thing_worked_on_is_looked_up_once() {
    let (journey, db) = Journey::start();
    let of = |range| {
        overview::shared(&db, range, journey.now)
            .unwrap()
            .last
            .clone()
    };
    let week = of(PeriodKey::Week);
    for range in [PeriodKey::Today, PeriodKey::Month, PeriodKey::Week] {
        assert!(std::sync::Arc::ptr_eq(&week, &of(range)));
    }
}

#[test]
fn naming_the_work_keeps_every_total() {
    let (journey, db) = Journey::start();
    let id = |name: &str| {
        row(&journey.load(&db), &journey.acme)
            .deliverables
            .iter()
            .find(|row| row.time.name == name)
            .and_then(|row| row.time.id.clone())
            .unwrap()
    };
    let homepage = id("Homepage");
    correct_time(
        &db,
        &TimeCorrection {
            event_ids: vec![journey.mistaken],
            deliverable: Some(DeliverableTarget {
                id: Some(homepage.clone()),
                name: None,
            }),
            ..Default::default()
        },
        journey.now,
    )
    .unwrap();
    assert_eq!(journey.made(&db, "Homepage"), Some(40));
    super::deliverables::edit_deliverable(
        &db,
        &journey.acme,
        &homepage,
        &DeliverableEdit::Rename {
            name: "Landing page".into(),
        },
        journey.now,
    )
    .unwrap();
    drop(db);
    let db = journey.reopen();
    assert_eq!(journey.made(&db, "Landing page"), Some(40));
    assert_eq!(journey.minutes(&db), [120, 45, 165, 15]);
}

#[test]
fn a_confirmed_draft_leaves_approval_open_everywhere_until_it_is_undone() {
    let (journey, db) = Journey::start();
    // A file alone, without a task it could finish, asks nothing.
    assert!(journey.load(&db).reviews.is_empty());
    tasks::import(&db, &journey.acme, "Client plan", &plan(), journey.now).unwrap();

    let before = journey.load(&db);
    let [candidate] = before.reviews.as_slice() else {
        panic!("one question, got {:?}", before.reviews);
    };
    assert_eq!(candidate.project_id, journey.acme);
    let acme = row(&before, &journey.acme);
    // Something to answer does not change where the project stands.
    let state = acme.state.as_ref().unwrap();
    assert_eq!(state.kind, WorkState::Waiting);
    assert_eq!(state.label, "Waiting");
    assert!(journey.handoff(&db).approved.is_empty());
    let unasked = journey.weekly(&db);
    assert!(!unasked.contains("Confirmed by you"), "{unasked}");

    let close = candidate
        .closes
        .iter()
        .filter(|item| item.same_task)
        .map(|item| item.id.clone())
        .collect::<Vec<_>>();
    assert_eq!(close.len(), 1);
    let decision = review::answer(
        &db,
        &candidate.id,
        &ReviewAnswer {
            decision: Decision::Confirmed,
            text: None,
            close,
        },
        journey.now,
    )
    .unwrap();
    drop(db);

    let db = journey.reopen();
    let after = journey.load(&db);
    assert!(after.reviews.is_empty(), "never asked twice");
    let acme = row(&after, &journey.acme);
    assert_eq!(acme.open_count, 1);
    assert_eq!(
        acme.next.as_ref().unwrap().text,
        "Client approval of the pricing"
    );
    assert_eq!(acme.state.as_ref().unwrap().kind, WorkState::Waiting);

    let weekly = journey.weekly(&db);
    assert!(weekly.contains(&candidate.text), "{weekly}");
    assert!(weekly.contains("Confirmed by you"), "{weekly}");
    assert!(
        weekly.contains("Client approval of the pricing"),
        "{weekly}"
    );
    let only_waiting = report::report(
        &db,
        &ReportRequest {
            range: PeriodKey::Week,
            project_ids: Some(vec![journey.acme.clone()]),
            sections: Some(vec![SectionId::Waiting]),
        },
        journey.now,
    )
    .unwrap();
    assert!(only_waiting.text.contains("Client approval"));
    assert!(!only_waiting.text.contains("Atlas"));

    let handoff = journey.handoff(&db);
    assert_eq!(handoff.approved.len(), 1);
    assert_eq!(
        handoff.left_out.len(),
        1,
        "the private list is named as left out"
    );
    let text = &handoff.text;
    assert!(text.contains("2h"), "{text}");
    for private in [
        "Atlas",
        "login",
        "45m",
        "2h 45m",
        "15m",
        "Groceries",
        "ACM-1",
    ] {
        assert!(!text.contains(private), "{private} in {text}");
    }
    // The outcome is project memory, so authorized briefs hold it as well.
    let key = crate::projects::project_key(&get_project(&db, &journey.acme).unwrap().name);
    let remembered = |db: &Database| {
        memory_store::items_for_projects(db, std::slice::from_ref(&key), false)
            .unwrap()
            .iter()
            .any(|item| item.text == candidate.text)
    };
    assert!(remembered(&db));

    review::undo(&db, &decision.id, journey.now).unwrap();
    assert!(!remembered(&db));
    let undone = journey.load(&db);
    assert_eq!(undone.reviews.len(), 1);
    assert_eq!(undone.reviews[0].id, candidate.id);
    assert_eq!(row(&undone, &journey.acme).open_count, 2);
    assert_eq!(journey.weekly(&db), unasked);
    assert!(journey.handoff(&db).approved.is_empty());
    assert_eq!(journey.minutes(&db), [120, 45, 165, 15]);
}

/// The client's own list says otherwise after the confirmation. Nothing is
/// proposed as done, whatever became of the question about it.
#[test]
fn a_task_blocked_after_its_confirmation_is_withheld_however_often_it_was_put_off() {
    let (journey, db) = Journey::start();
    tasks::import(&db, &journey.acme, "Client plan", &plan(), journey.now).unwrap();
    let question = journey.load(&db).reviews.remove(0);
    let same = question.closes.iter().filter(|open| open.same_task);
    let answer = ReviewAnswer {
        decision: Decision::Confirmed,
        text: None,
        close: same.map(|open| open.id.clone()).collect(),
    };
    review::answer(&db, &question.id, &answer, journey.now).unwrap();
    assert_eq!(journey.handoff(&db).approved.len(), 1);
    let mut blocked = plan();
    blocked[0].status = Some("Blocked".into());
    let later = journey.now + 5;
    tasks::import(&db, &journey.acme, "Client plan", &blocked, later).unwrap();

    let withheld = |db: &Database| {
        let loaded = overview::load(db, PeriodKey::Week, later).unwrap();
        let [doubt] = &loaded.reviews[..] else {
            panic!("{:?}", loaded.reviews)
        };
        assert_eq!(doubt.kind, review::CandidateKind::Recheck);
        let state = row(&loaded, &journey.acme).state.as_ref().unwrap();
        assert_eq!(state.kind, WorkState::ReviewNeeded);
        assert_eq!(state.label, "Sources disagree");
        assert_eq!(state.detail, None);
        for tasks in [true, false] {
            let draft = brief(db, &journey.acme, tasks, later);
            assert!(draft.approved.is_empty(), "{}", draft.text);
            assert!(!draft.text.contains("mark as done"), "{}", draft.text);
            let still = "Pricing draft (Task list · Client plan)";
            assert_eq!(draft.text.contains(still), tasks, "{}", draft.text);
        }
        doubt.id.clone()
    };
    let doubt = withheld(&db);
    let offered = |db: &Database| super::prompts::offer(db, later).unwrap().review_id;
    assert_eq!(offered(&db).as_ref(), Some(&doubt));
    super::prompts::hide(&db, &doubt, later).unwrap();
    assert_eq!(offered(&db), None);
    drop(db);
    let db = journey.reopen();
    assert_eq!(offered(&db), None);
    assert_eq!(withheld(&db), doubt);
    assert_eq!(journey.minutes(&db), [120, 45, 165, 15]);
}

// ------------------------------------------------- answers under later changes

const HOUR: i64 = 60 * MINUTE;

fn listed(title: &str, id: &str) -> TaskRow {
    TaskRow {
        title: title.into(),
        source_id: (!id.is_empty()).then(|| id.into()),
        status: Some("In progress".into()),
        due: None,
        same_as: None,
    }
}

/// Imports `rows`, works on the first one and exports it, and answers yes.
fn finish(db: &Database, project: &str, list: &str, rows: &[TaskRow], now: i64) -> String {
    let name = get_project(db, project).unwrap().name;
    let title = &rows[0].title;
    tasks::import(db, project, list, rows, now - 4 * 86_400).unwrap();
    focus(
        db,
        "Figma",
        &format!("{name} {title} v3"),
        now - 5 * HOUR,
        HOUR,
    );
    focus(
        db,
        "Preview",
        &format!("{name} {title}.pdf"),
        now - 3 * HOUR,
        2 * MINUTE,
    );
    let asked = overview::detail(db, project, PeriodKey::Week, now)
        .unwrap()
        .reviews;
    let question = asked.first().expect("a question about the finished file");
    let answer = ReviewAnswer {
        decision: Decision::Confirmed,
        text: None,
        close: question
            .closes
            .iter()
            .filter(|open| open.same_task)
            .map(|open| open.id.clone())
            .collect(),
    };
    review::answer(db, &question.id, &answer, now).unwrap().id
}

fn open(db: &Database, project: &str, now: i64) -> Vec<String> {
    let detail = overview::detail(db, project, PeriodKey::Week, now).unwrap();
    detail.open.into_iter().map(|item| item.text).collect()
}

/// An "ID" column may only count rows. Sorting the sheet or adding a row on
/// top must not pass the user's "finished" on to another task.
#[test]
fn a_confirmed_task_stays_the_finished_one_when_row_numbers_move() {
    for again in [
        vec![listed("Homepage hero", "1"), listed("Pricing draft", "2")],
        vec![
            listed("Onboarding flow", "1"),
            listed("Pricing draft", "2"),
            listed("Homepage hero", "3"),
        ],
    ] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let first = [listed("Pricing draft", "1"), listed("Homepage hero", "2")];
        finish(&db, &acme, "Plan", &first, now);
        assert_eq!(open(&db, &acme, now), ["Homepage hero"]);

        let count = again.len();
        tasks::import(&db, &acme, "Plan", &again, now + 10).unwrap();
        let still = open(&db, &acme, now + 20);
        assert!(!still.contains(&"Pricing draft".to_string()), "{still:?}");
        assert_eq!(still.len(), count - 1, "{still:?}");
        let request = HandoffRequest {
            project_id: acme.clone(),
            range: PeriodKey::Week,
            include_tasks: true,
            include_time: false,
        };
        let handoff = report::handoff(&db, &request, now + 20).unwrap();
        assert_eq!(handoff.approved.len(), 1);
        assert_eq!(handoff.approved[0].task, "Pricing draft");
    }
}

/// A tracker's own ids keep identifying tasks when one is renamed.
#[test]
fn a_renamed_task_keeps_its_id_and_an_unrelated_name_is_asked_about() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let rows = [listed("Pricing draft", "ACM-1"), listed("Logo", "12")];
    tasks::import(&db, &acme, "Plan", &rows, now - 9).unwrap();
    let rows = [
        listed("Quote for Mara", "ACM-1"),
        listed("Hero video", "12"),
    ];
    let preview = tasks::preview(&db, &acme, "Plan", &rows).unwrap();
    assert_eq!(preview.rows[0].matched, tasks::RowMatch::Updated);
    assert_eq!(preview.rows[1].matched, tasks::RowMatch::Ambiguous);
    assert_eq!(preview.rows[1].candidates.len(), 1);
}

#[test]
fn merging_projects_keeps_both_lists_open_and_both_answers() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let atlas = create_project(&db, "Atlas", None).unwrap().id;
    let own = [listed("Homepage draft", ""), listed("Invoice layout", "")];
    finish(&db, &acme, "Task list", &own, now);
    let own = [listed("Homepage draft", ""), listed("Login fix", "")];
    finish(&db, &atlas, "Task list", &own, now - 6 * HOUR);
    merge_projects(&db, &acme, &atlas).unwrap();

    let detail = overview::detail(&db, &atlas, PeriodKey::Week, now).unwrap();
    let mut names = detail
        .task_lists
        .iter()
        .map(|list| list.source.as_str())
        .collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(names, ["Task list", "Task list · Acme"]);
    let mut still = open(&db, &atlas, now);
    still.sort_unstable();
    assert_eq!(still, ["Invoice layout", "Login fix"]);
    let milestones = detail.project.milestones.unwrap();
    assert_eq!((milestones.done, milestones.total), (2, 4));
}

/// Two answers in the same words are one item in memory; taking the first
/// back must not take the second with it.
#[test]
fn answers_in_the_same_words_are_undone_last_first() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let rows = [listed("Pricing draft", ""), listed("Banner sketch", "")];
    tasks::import(&db, &acme, "Plan", &rows, now - 4 * 86_400).unwrap();
    for (title, back) in [("Pricing draft", 9), ("Banner sketch", 5)] {
        let at = now - back * HOUR;
        focus(&db, "Figma", &format!("Acme {title} v1"), at, HOUR);
        let file = format!("Acme {title}.pdf");
        focus(&db, "Preview", &file, at + 2 * HOUR, 2 * MINUTE);
    }
    let mut answers = Vec::new();
    for question in overview::detail(&db, &acme, PeriodKey::Week, now)
        .unwrap()
        .reviews
    {
        let answer = ReviewAnswer {
            decision: Decision::Confirmed,
            text: Some("Design files finished".into()),
            close: question.closes.iter().map(|open| open.id.clone()).collect(),
        };
        answers.push(review::answer(&db, &question.id, &answer, now).unwrap().id);
    }
    assert_eq!(answers.len(), 2);
    assert!(open(&db, &acme, now).is_empty());
    let refused = review::undo(&db, &answers[0], now).unwrap_err();
    assert!(refused.to_string().contains("Undo that one first"));
    assert!(open(&db, &acme, now).is_empty());
    review::undo(&db, &answers[1], now).unwrap();
    assert_eq!(open(&db, &acme, now).len(), 1);
    review::undo(&db, &answers[0], now).unwrap();
    let detail = overview::detail(&db, &acme, PeriodKey::Week, now).unwrap();
    assert_eq!((detail.open.len(), detail.reviews.len()), (2, 2));
}

#[test]
fn an_answer_forgets_the_words_the_user_changed_in_memory() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let id = finish(&db, &acme, "Plan", &[listed("Pricing draft", "")], now);
    let key = crate::projects::project_key("Acme");
    let item = memory_store::items_for_projects(&db, &[key], false)
        .unwrap()
        .into_iter()
        .find(|item| item.text == "Pricing draft finished")
        .unwrap();
    let edit = memory_store::UserAction::Edit("Quote sent".into());
    memory_store::apply_user_action(&db, &item.id, edit, now).unwrap();
    let shown = review::decisions_since(&db, 0).unwrap();
    assert_eq!(shown[0].text.as_deref(), Some("Quote sent"));
    let kept: String = db
        .conn()
        .query_row(
            "SELECT COALESCE(text,'') || COALESCE(prior_json,'') FROM progress_reviews",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!kept.contains("Pricing"), "{kept}");
    let refused = review::undo(&db, &id, now).unwrap_err();
    assert!(refused.to_string().contains("Change it there"));
}

#[test]
fn undoing_a_new_deliverable_keeps_time_added_to_it_since() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let events = [5, 3].map(|back| focus(&db, "Figma", "Acme", now - back * HOUR, 30 * MINUTE));
    let banner = |event: i64, target: DeliverableTarget| TimeCorrection {
        event_ids: vec![event],
        deliverable: Some(target),
        ..Default::default()
    };
    let made = |db: &Database| {
        let detail = overview::detail(db, &acme, PeriodKey::Week, now).unwrap();
        detail
            .project
            .deliverables
            .into_iter()
            .find(|row| row.time.name == "Banner")
            .map(|row| (row.time.id.unwrap(), row.time.seconds / MINUTE))
    };
    let named = DeliverableTarget {
        id: None,
        name: Some("Banner".into()),
    };
    assert_eq!(made(&db), None);
    let first = correct_time(&db, &banner(events[0], named), now).unwrap();
    let id = made(&db).unwrap().0;
    let same = DeliverableTarget {
        id: Some(id.clone()),
        name: None,
    };
    correct_time(&db, &banner(events[1], same), now).unwrap();
    assert_eq!(made(&db), Some((id.clone(), 60)));
    undo_time(&db, &first).unwrap();
    assert_eq!(made(&db), Some((id, 30)));
}

fn approved(db: &Database, project: &str, now: i64) -> Vec<String> {
    let request = HandoffRequest {
        project_id: project.into(),
        range: PeriodKey::Week,
        include_tasks: true,
        include_time: false,
    };
    let handoff = report::handoff(db, &request, now).unwrap();
    handoff.approved.into_iter().map(|it| it.task).collect()
}

fn matches(db: &Database, project: &str, rows: &[TaskRow]) -> Vec<tasks::RowMatch> {
    let preview = tasks::preview(db, project, "Plan", rows).unwrap();
    preview.rows.into_iter().map(|row| row.matched).collect()
}

/// A reused row number must not hand "finished" to a task that merely shares
/// a word with the old one.
#[test]
fn a_reused_number_is_asked_about_and_both_tasks_can_be_kept() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    finish(&db, &acme, "Plan", &[listed("Pricing draft", "1")], now);
    let mut again = vec![listed("Contact draft", "1")];
    assert_eq!(matches(&db, &acme, &again), [tasks::RowMatch::Ambiguous]);
    again[0].same_as = Some(String::new());
    tasks::import(&db, &acme, "Plan", &again, now + 10).unwrap();
    assert_eq!(open(&db, &acme, now + 20), ["Contact draft"]);
    assert_eq!(approved(&db, &acme, now + 20), ["Pricing draft finished"]);
    // Once told apart, the same list asks nothing again.
    again[0].same_as = None;
    assert_eq!(matches(&db, &acme, &again), [tasks::RowMatch::Unchanged]);
}

/// A tracker's ids stay the tasks' own when a new task takes an old name.
#[test]
fn a_new_task_under_an_old_name_does_not_inherit_its_answer() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    finish(&db, &acme, "Plan", &[listed("Homepage", "ACM-1")], now);
    let again = [listed("Old homepage", "ACM-1"), listed("Homepage", "ACM-9")];
    let preview = tasks::preview(&db, &acme, "Plan", &again).unwrap();
    assert_eq!(preview.rows[0].matched, tasks::RowMatch::Updated);
    assert_eq!(preview.rows[0].previous_title.as_deref(), Some("Homepage"));
    assert_eq!(preview.rows[1].matched, tasks::RowMatch::New);
    let list = tasks::import(&db, &acme, "Plan", &again, now + 10).unwrap();
    let mut ids = list
        .tasks
        .iter()
        .filter_map(|task| task.source_id.as_deref())
        .collect::<Vec<_>>();
    ids.sort_unstable();
    assert_eq!(ids, ["ACM-1", "ACM-9"]);
    assert_eq!(open(&db, &acme, now + 20), ["Homepage"]);
}

#[test]
fn importing_a_renumbered_list_again_changes_nothing_more() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let first = [
        listed("Pricing", "1"),
        listed("Homepage", "2"),
        listed("Invoice", "3"),
    ];
    tasks::import(&db, &acme, "Plan", &first, now).unwrap();
    let again = [
        listed("Onboarding", "1"),
        listed("Pricing", "2"),
        listed("Homepage", "3"),
    ];
    for at in 1..4 {
        assert!(!matches(&db, &acme, &again).contains(&tasks::RowMatch::Ambiguous));
        let list = tasks::import(&db, &acme, "Plan", &again, now + at).unwrap();
        assert_eq!(list.tasks.len(), 4);
        assert_eq!(list.tasks.iter().filter(|task| task.in_latest).count(), 3);
    }
    assert_eq!(matches(&db, &acme, &again), [tasks::RowMatch::Unchanged; 3]);
}

/// Two projects confirmed two tasks in the same words. As one project they are
/// one outcome, with both tasks finished until each answer is taken back.
#[test]
fn a_merge_keeps_tasks_closed_whose_outcomes_become_one() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let atlas = create_project(&db, "Atlas", None).unwrap().id;
    let own = [listed("Write homepage draft", "")];
    let moved = finish(&db, &acme, "Acme list", &own, now);
    let item = review::decisions_since(&db, 0).unwrap()[0].text.clone();
    let own = [listed("Homepage draft", "")];
    let kept = finish(&db, &atlas, "Atlas list", &own, now - 6 * HOUR);
    let texts = review::decisions_since(&db, 0).unwrap();
    assert!(texts.iter().all(|it| it.text == item), "{texts:?}");
    merge_projects(&db, &acme, &atlas).unwrap();
    assert!(open(&db, &atlas, now).is_empty());

    // The outcome belongs to the answer that wrote it, so that one goes last.
    assert!(review::undo(&db, &kept, now + 1).is_err());
    review::undo(&db, &moved, now + 2).unwrap();
    assert_eq!(open(&db, &atlas, now + 3), ["Write homepage draft"]);
    assert_eq!(approved(&db, &atlas, now + 3).len(), 1);
    review::undo(&db, &kept, now + 4).unwrap();
    assert_eq!(open(&db, &atlas, now + 5).len(), 2);
    assert!(approved(&db, &atlas, now + 5).is_empty());
}

/// One project finished its task; the other is still working on one of the
/// same name. Merged, both answers stand, each for its own task.
#[test]
fn a_merge_keeps_different_answers_about_the_same_name() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let atlas = create_project(&db, "Atlas", None).unwrap().id;
    let own = [listed("Homepage draft", "")];
    let done = finish(&db, &acme, "Acme list", &own, now);
    let taken_back = finish(&db, &atlas, "Atlas list", &own, now - 6 * HOUR);
    review::undo(&db, &taken_back, now).unwrap();
    let question = overview::detail(&db, &atlas, PeriodKey::Week, now)
        .unwrap()
        .reviews
        .remove(0);
    let answer = ReviewAnswer {
        decision: Decision::StillWorking,
        ..Default::default()
    };
    review::answer(&db, &question.id, &answer, now).unwrap();
    merge_projects(&db, &acme, &atlas).unwrap();

    assert_eq!(review::decisions_since(&db, 0).unwrap().len(), 2);
    // Open tasks of one name are one line, which knows how many it stands for.
    let standing = |at: i64| {
        let detail = overview::detail(&db, &atlas, PeriodKey::Week, at).unwrap();
        assert_eq!(detail.open.len(), 1);
        1 + detail.open[0].also.len()
    };
    assert_eq!(standing(now + 1), 1);
    review::undo(&db, &done, now + 2).unwrap();
    assert_eq!(standing(now + 3), 2);
}

/// Every question is there, however many: a view shows as many as it likes.
#[test]
fn a_doubted_outcome_is_never_approved_however_many_questions_are_open() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let rows = [listed("Pricing draft", "ACM-1")];
    finish(&db, &acme, "Plan", &rows, now);
    assert_eq!(approved(&db, &acme, now).len(), 1);
    let status = |status: &str| {
        let mut row = listed("Pricing draft", "ACM-1");
        row.status = Some(status.into());
        [row]
    };
    tasks::import(&db, &acme, "Plan", &status("Done"), now + 10).unwrap();
    tasks::import(&db, &acme, "Plan", &status("Reopened"), now + 20).unwrap();
    assert!(approved(&db, &acme, now + 30).is_empty());
    tasks::import(&db, &acme, "Plan", &status("Blocked"), now + 40).unwrap();

    const CLIENTS: usize = 14;
    for index in 0..CLIENTS {
        let name = format!("Client{index}");
        let other = create_project(&db, &name, None).unwrap().id;
        let own = [listed("Homepage draft", "")];
        let at = now + (1 + 3 * index as i64) * HOUR;
        tasks::import(&db, &other, "Plan", &own, now).unwrap();
        focus(&db, "Figma", &format!("{name} Homepage draft v3"), at, HOUR);
        focus(
            &db,
            "Preview",
            &format!("{name} Homepage draft.pdf"),
            at + 2 * HOUR,
            2 * MINUTE,
        );
    }
    let later = now + 3 * (CLIENTS as i64 + 1) * HOUR;
    let shown = overview::load(&db, PeriodKey::Week, later).unwrap().reviews;
    assert_eq!(shown.len(), CLIENTS + 1);
    assert_eq!(shown[CLIENTS].project_id, acme);
    assert!(approved(&db, &acme, later).is_empty());
}

/// A row left out, or a deleted one, leaves a gap: they still only count rows.
#[test]
fn row_numbers_with_a_gap_are_still_row_numbers() {
    let first = [
        listed("Pricing", "1"),
        listed("Homepage", "2"),
        listed("Logo", "3"),
    ];
    for again in [
        vec![
            listed("Onboarding", "1"),
            listed("Homepage", "2"),
            listed("Logo", "3"),
            listed("Pricing", "5"),
        ],
        vec![
            listed("Onboarding", "1"),
            listed("Pricing", "2"),
            listed("Logo", "4"),
        ],
    ] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        finish(&db, &acme, "Plan", &first, now);
        tasks::import(&db, &acme, "Plan", &again, now + 10).unwrap();
        let still = open(&db, &acme, now + 20);
        assert!(!still.contains(&"Pricing".to_string()), "{still:?}");
        assert_eq!(approved(&db, &acme, now + 20), ["Pricing"]);
    }
}

/// Issue numbers are the tasks' own: a new issue under an old name is asked
/// about, and the renamed ones keep what was said about them.
#[test]
fn issue_numbers_are_not_taken_for_row_numbers() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let first = [
        listed("Pricing", "12"),
        listed("Homepage", "13"),
        listed("Logo", "14"),
    ];
    finish(&db, &acme, "Plan", &first, now);
    let again = [
        listed("Price table", "12"),
        listed("Landing page", "13"),
        listed("Logo", "14"),
        listed("Homepage", "15"),
    ];
    let preview = tasks::preview(&db, &acme, "Plan", &again).unwrap();
    let offered = preview
        .rows
        .iter()
        .map(|row| (row.matched, row.candidates.len()))
        .collect::<Vec<_>>();
    use tasks::RowMatch::{Ambiguous, Unchanged};
    assert_eq!(
        offered,
        [
            (Ambiguous, 1),
            (Ambiguous, 1),
            (Unchanged, 0),
            (Ambiguous, 1)
        ]
    );
    let list = tasks::import(&db, &acme, "Plan", &again, now + 10).unwrap();
    assert!(list.tasks.iter().all(|task| task.source_id.is_some()));
    assert_eq!(approved(&db, &acme, now + 20), ["Pricing (12)"]);
}

/// The target took its own answer back; the source's still holds. What the
/// source's closed besides the task stays closed too, until it is undone.
#[test]
fn a_merge_keeps_a_confirmation_over_one_taken_back_and_what_it_closed() {
    for withdrawn in [true, false] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let own = [listed("Homepage draft", "")];
        finish(&db, &atlas, "Atlas list", &own, now - 6 * HOUR);
        if withdrawn {
            db.conn()
                .execute(
                    "UPDATE project_memory_items SET status='disputed' WHERE kind='completed'",
                    [],
                )
                .unwrap();
        }
        let done = finish(&db, &acme, "Acme list", &own, now);
        let item: String = db
            .conn()
            .query_row(
                "SELECT item_id FROM progress_reviews WHERE id=?1",
                [&done],
                |row| row.get(0),
            )
            .unwrap();
        let question = crate::intelligence::memory_store::add_user_item(
            &db,
            "Acme",
            crate::intelligence::memory_store::MemoryKind::OpenQuestion,
            "Which homepage photo fits?",
            now,
        )
        .unwrap()
        .id;
        db.conn()
            .execute(
                "UPDATE project_memory_items SET status='resolved',resolved_by=?2 WHERE id=?1",
                [&question, &item],
            )
            .unwrap();
        merge_projects(&db, &acme, &atlas).unwrap();
        crate::intelligence::reconcile(&db.conn()).unwrap();
        let state: String = db
            .conn()
            .query_row(
                "SELECT status FROM project_memory_items WHERE id=?1",
                [&question],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(state, "resolved");
        assert_eq!(approved(&db, &atlas, now + 1).len(), 1);
        assert!(open(&db, &atlas, now + 1).is_empty());
    }
}

/// Undo can bring back a confirmation that "Still working" replaced, so the
/// outcome it shares with a merged project's answer has to outlast it.
#[test]
fn a_replaced_confirmation_survives_undo_after_a_merge() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let atlas = create_project(&db, "Atlas", None).unwrap().id;
    let status = |status: &str| {
        let mut row = listed("Homepage draft", "");
        row.status = Some(status.into());
        [row]
    };
    let early = now - 6 * HOUR;
    let own = [listed("Homepage draft", "")];
    let first = finish(&db, &atlas, "Atlas list", &own, early);
    tasks::import(&db, &atlas, "Atlas list", &status("Done"), early + 10).unwrap();
    tasks::import(&db, &atlas, "Atlas list", &status("Reopened"), early + 20).unwrap();
    let doubt = overview::detail(&db, &atlas, PeriodKey::Week, early + 30)
        .unwrap()
        .reviews
        .remove(0);
    assert_eq!(doubt.kind, review::CandidateKind::Recheck);
    let answer = ReviewAnswer {
        decision: Decision::StillWorking,
        ..Default::default()
    };
    let working = review::answer(&db, &doubt.id, &answer, early + 30)
        .unwrap()
        .id;
    let done = finish(&db, &acme, "Acme list", &own, now);
    merge_projects(&db, &acme, &atlas).unwrap();
    assert_eq!(approved(&db, &atlas, now + 1).len(), 1);

    assert!(review::undo(&db, &done, now + 2).is_err());
    review::undo(&db, &working, now + 3).unwrap();
    assert!(review::undo(&db, &done, now + 4).is_err());
    let back = review::decisions_since(&db, 0).unwrap();
    assert!(back.iter().all(|it| it.text.is_some()), "{back:?}");
    review::undo(&db, &first, now + 5).unwrap();
    assert_eq!(approved(&db, &atlas, now + 6).len(), 1);
    review::undo(&db, &done, now + 7).unwrap();
    assert!(approved(&db, &atlas, now + 8).is_empty());
}

/// Finishes another task, in the words of `text`.
fn finish_as(db: &Database, project: &str, title: &str, text: &str, now: i64) -> String {
    let name = get_project(db, project).unwrap().name;
    tasks::import(db, project, "More", &[listed(title, "")], now - 86_400).unwrap();
    for (app, window, start, length) in [
        ("Figma", format!("{name} {title} v3"), now - 50 * MINUTE, 30),
        (
            "Preview",
            format!("{name} {title}.pdf"),
            now - 9 * MINUTE,
            2,
        ),
    ] {
        focus(db, app, &window, start, length * MINUTE);
    }
    let asked = overview::detail(db, project, PeriodKey::Week, now)
        .unwrap()
        .reviews;
    let question = asked
        .iter()
        .find(|asked| {
            asked
                .question
                .to_lowercase()
                .contains(&title.to_lowercase())
        })
        .expect("a question about the other task");
    let answer = ReviewAnswer {
        decision: Decision::Confirmed,
        text: Some(text.into()),
        close: Vec::new(),
    };
    review::answer(db, &question.id, &answer, now).unwrap().id
}

/// Takes back whatever can be, until nothing is left or nothing moves.
fn undo_all(db: &Database, now: i64) -> usize {
    loop {
        let left = review::decisions_since(db, 0).unwrap();
        if !left
            .iter()
            .any(|answer| review::undo(db, &answer.id, now).is_ok())
        {
            return left.len();
        }
    }
}

/// "Still working" on an outcome two projects share, then the same words
/// again: the newest answer goes first, and none waits for another in a ring.
#[test]
fn answers_after_a_merge_never_wait_for_each_other() {
    for doubted in ["Atlas list", "Acme list"] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let own = [listed("Homepage draft", "")];
        finish(&db, &atlas, "Atlas list", &own, now - 9 * HOUR);
        finish(&db, &acme, "Acme list", &own, now - 8 * HOUR);
        merge_projects(&db, &acme, &atlas).unwrap();
        let text = "Homepage draft finished";
        let working = doubt(&db, &atlas, doubted, "Homepage draft", now - 5 * HOUR);
        let again = finish_as(&db, &atlas, "Checkout", text, now - 3 * HOUR);

        assert!(review::undo(&db, &working, now + 1).is_err());
        review::undo(&db, &again, now + 1).unwrap();
        review::undo(&db, &working, now + 2).unwrap();
        assert_eq!(undo_all(&db, now + 4), 0, "{doubted}");
        assert!(approved(&db, &atlas, now + 5).is_empty());
    }
}

/// Answers the open question about a confirmed outcome.
fn recheck(db: &Database, project: &str, decision: Decision, now: i64) -> String {
    let asked = overview::detail(db, project, PeriodKey::Week, now)
        .unwrap()
        .reviews;
    let question = asked
        .iter()
        .find(|asked| asked.kind == review::CandidateKind::Recheck)
        .expect("a question about the reopened task");
    let answer = ReviewAnswer {
        decision,
        ..Default::default()
    };
    review::answer(db, &question.id, &answer, now).unwrap().id
}

/// The list says done, then not: a doubt about what was confirmed.
fn reopen(db: &Database, project: &str, list: &str, title: &str, now: i64) {
    for (step, status) in ["Done", "Reopened"].into_iter().enumerate() {
        let mut row = listed(title, "");
        row.status = Some(status.into());
        tasks::import(db, project, list, &[row], now + step as i64).unwrap();
    }
}

/// Answers the doubt a reopened task raises with "Still working".
fn doubt(db: &Database, project: &str, list: &str, title: &str, now: i64) -> String {
    reopen(db, project, list, title, now - 2);
    recheck(db, project, Decision::StillWorking, now)
}

const DRAFT: &str = "Homepage draft";
const WORDS: &str = "Homepage draft finished";
const SHOUTED: &str = "HOMEPAGE draft finished";

/// An older "Still working" can't be undone from under a newer answer.
#[test]
fn an_older_still_working_waits_for_the_answers_after_it() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let atlas = create_project(&db, "Atlas", None).unwrap().id;
    finish(
        &db,
        &atlas,
        "Atlas list",
        &[listed(DRAFT, "")],
        now - 9 * HOUR,
    );
    let older = doubt(&db, &atlas, "Atlas list", DRAFT, now - 7 * HOUR);
    finish_as(&db, &atlas, "Checkout", WORDS, now - 5 * HOUR);
    let newer = doubt(&db, &atlas, "Atlas list", DRAFT, now - 3 * HOUR);

    let refused = review::undo(&db, &older, now).unwrap_err();
    assert!(refused.to_string().contains("Undo that one first"));
    review::undo(&db, &newer, now).unwrap();
    assert_eq!(undo_all(&db, now), 0);
    assert!(approved(&db, &atlas, now).is_empty());
}

/// "Still finished" that undo brought back is as old as it was, so it goes
/// after a newer answer and can also be taken back by itself.
#[test]
fn an_answer_that_undo_brought_back_keeps_its_place() {
    for again in [false, true] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        finish(
            &db,
            &atlas,
            "Atlas list",
            &[listed(DRAFT, "")],
            now - 9 * HOUR,
        );
        reopen(&db, &atlas, "Atlas list", DRAFT, now - 8 * HOUR);
        let still = recheck(&db, &atlas, Decision::Confirmed, now - 7 * HOUR);
        reopen(&db, &atlas, "Atlas list", DRAFT, now - 6 * HOUR);
        if again {
            let dismissed = recheck(&db, &atlas, Decision::Dismissed, now - 5 * HOUR);
            let newer = finish_as(&db, &atlas, "Checkout", SHOUTED, now - 3 * HOUR);
            review::undo(&db, &dismissed, now).unwrap();
            assert!(review::undo(&db, &still, now).is_err());
            review::undo(&db, &newer, now).unwrap();
        } else {
            let working = recheck(&db, &atlas, Decision::StillWorking, now - 5 * HOUR);
            assert!(review::undo(&db, &still, now).is_err());
            review::undo(&db, &working, now).unwrap();
        }
        review::undo(&db, &still, now).unwrap();
        let left = review::decisions_since(&db, 0).unwrap();
        assert_eq!(left.len(), 1);
        review::undo(&db, &left[0].id, now).unwrap();
        assert!(approved(&db, &atlas, now).is_empty());
    }
}

/// "Still finished" and other words for one outcome, after a merge.
#[test]
fn a_merged_outcome_reworded_since_can_be_taken_back() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let atlas = create_project(&db, "Atlas", None).unwrap().id;
    let own = [listed(DRAFT, "")];
    finish(&db, &atlas, "Atlas list", &own, now - 10 * HOUR);
    finish(&db, &acme, "Acme list", &own, now - 9 * HOUR);
    merge_projects(&db, &acme, &atlas).unwrap();
    reopen(&db, &atlas, "Atlas list", DRAFT, now - 8 * HOUR);
    recheck(&db, &atlas, Decision::Confirmed, now - 7 * HOUR);
    let newest = finish_as(&db, &atlas, "Checkout", SHOUTED, now - 3 * HOUR);

    review::undo(&db, &newest, now).unwrap();
    assert_eq!(approved(&db, &atlas, now).len(), 1);
    assert_eq!(undo_all(&db, now), 0);
    assert!(approved(&db, &atlas, now).is_empty());
}

/// Both projects have an answer about a task of the same name: a merge keeps
/// "Still working" too, or what it changed could never be changed back.
#[test]
fn a_merge_keeps_still_working_so_it_can_be_undone() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let atlas = create_project(&db, "Atlas", None).unwrap().id;
    let own = [listed(DRAFT, "")];
    finish(&db, &acme, "Acme list", &own, now - 9 * HOUR);
    finish_as(&db, &acme, "Checkout", WORDS, now - 7 * HOUR);
    let working = doubt(&db, &acme, "Acme list", DRAFT, now - 5 * HOUR);
    finish_as(&db, &atlas, "Checkout", WORDS, now - 3 * HOUR);
    let before = review::decisions_since(&db, 0).unwrap().len();
    merge_projects(&db, &acme, &atlas).unwrap();

    let kept = review::decisions_since(&db, 0).unwrap();
    assert_eq!(kept.len(), before);
    assert!(kept.iter().any(|answer| answer.id == working));
    assert_eq!(undo_all(&db, now), 0);
    assert!(approved(&db, &atlas, now).is_empty());
}

/// Both projects answered about a file of the same name. Merged, new work on
/// the task that is still going leads to a question again.
#[test]
fn a_merge_still_asks_about_a_task_that_goes_on() {
    for merged in [Decision::StillWorking, Decision::Dismissed] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let work = |project: &str, at: i64| {
            focus(&db, "Figma", &format!("{project} {DRAFT} v3"), at, HOUR);
            let seen = at + HOUR + MINUTE;
            focus(&db, "Preview", &format!("{DRAFT}.pdf"), seen, 2 * MINUTE);
        };
        for (id, name, decision, back) in [
            (&acme, "Acme", merged, 12),
            (&atlas, "Atlas", Decision::StillWorking, 9),
        ] {
            let at = now - back * HOUR;
            let list = format!("{name} list");
            tasks::import(&db, id, &list, &[listed(DRAFT, "")], at - 86_400).unwrap();
            work(name, at);
            let detail = overview::detail(&db, id, PeriodKey::Week, at + 2 * HOUR).unwrap();
            let answer = ReviewAnswer {
                decision,
                ..Default::default()
            };
            review::answer(&db, &detail.reviews[0].id, &answer, at + 2 * HOUR).unwrap();
        }
        merge_projects(&db, &acme, &atlas).unwrap();
        let asked = |at: i64| {
            let detail = overview::detail(&db, &atlas, PeriodKey::Week, at).unwrap();
            detail.reviews.len()
        };
        assert_eq!(asked(now - 6 * HOUR), 0);
        work("Atlas", now - 4 * HOUR);
        assert_eq!(asked(now), 1, "{merged:?}");
    }
}

// ------------------------------------- confirmations against changed lists

const PRICING: &str = "Pricing draft";
const PRICED: &str = "Pricing draft finished";
const DISAGREES: &str = "newer evidence disagrees";

fn with_status(title: &str, id: &str, status: &str) -> TaskRow {
    TaskRow {
        status: (!status.is_empty()).then(|| status.into()),
        ..listed(title, id)
    }
}

fn brief(db: &Database, project: &str, include_tasks: bool, now: i64) -> report::Handoff {
    let request = HandoffRequest {
        project_id: project.into(),
        range: PeriodKey::Week,
        include_tasks,
        include_time: false,
    };
    report::handoff(db, &request, now).unwrap()
}

/// What every view says about one project at one moment.
#[derive(Debug, PartialEq)]
struct Told {
    /// Tasks and outcomes proposed as done, with the list and without it.
    approved: Vec<String>,
    private: Vec<String>,
    /// Outcomes held back.
    held: Vec<String>,
    open: Vec<String>,
    /// Done and total.
    milestones: Option<(usize, usize)>,
    /// Why a confirmed outcome is asked about again.
    asked: Vec<String>,
    /// What the review and the detail say about each confirmed outcome.
    doubted: bool,
    /// Unfinished listed tasks that no view has as open.
    closed: Vec<String>,
    /// How many tasks count as done only because the user said so.
    counted: usize,
}

/// Reads every view and checks what has to hold whatever happened before.
fn told(db: &Database, project: &str, now: i64) -> Told {
    let detail = overview::detail(db, project, PeriodKey::Week, now).unwrap();
    let [with, without] = [true, false].map(|tasks| brief(db, project, tasks, now));
    for draft in [&with, &without] {
        let (before, still) = draft
            .text
            .split_once("## Pending work")
            .unwrap_or((&draft.text, ""));
        for change in &draft.approved {
            let line = format!("- {}: mark as done.", change.task);
            assert!(before.contains(&line), "{line}\n{}", draft.text);
            let open = format!("{} (Task list", change.task);
            assert!(!still.contains(&open), "{}", draft.text);
        }
        for fact in &draft.unconfirmed {
            let held = before.split_once("## Not confirmed").unwrap().1;
            assert!(held.contains(&fact.text), "{}", draft.text);
        }
        assert_eq!(draft.approved.is_empty(), draft.text.contains("Nothing. "));
    }
    let held = |draft: &report::Handoff| {
        let outcomes = draft
            .unconfirmed
            .iter()
            .filter(|fact| fact.source_label == "Confirmed by you earlier");
        outcomes.map(|fact| fact.text.clone()).collect::<Vec<_>>()
    };
    assert_eq!(with.approved.len(), without.approved.len(), "{with:?}");
    assert_eq!(held(&with).len(), held(&without).len());
    let everything = format!(
        "{}{}",
        without.text,
        serde_json::to_string(&without).unwrap()
    );
    let shared = |word: &str| PRICED.contains(word) || without.project_name.contains(word);
    for list in &detail.task_lists {
        assert!(!everything.contains(&list.source), "{everything}");
        for task in &list.tasks {
            // A bare number is in every date; an id is always in brackets.
            let id = task.source_id.as_ref().map(|id| format!("({id})"));
            for word in [Some(&task.title), task.status.as_ref(), id.as_ref()] {
                let hidden = word.is_none_or(|word| shared(word) || !everything.contains(word));
                assert!(hidden, "{word:?}\n{everything}");
            }
        }
    }
    let request = ReportRequest {
        range: PeriodKey::Week,
        project_ids: Some(vec![project.into()]),
        ..Default::default()
    };
    let weekly = report::report(db, &request, now).unwrap().text;
    let [doubted, unread] = ["something newer disagrees", "is not recognised"].map(|caveat| {
        let shown = |fact: &super::ProgressFact| fact.source_label.contains(caveat);
        let shown = detail.outcomes.iter().any(shown);
        assert_eq!(shown, weekly.contains(caveat), "{weekly}");
        shown
    });
    let open = detail
        .open
        .iter()
        .map(|item| item.text.clone())
        .collect::<Vec<_>>();
    assert_eq!(open.len(), detail.project.open_count);
    // The comparison of all projects counts the same.
    let all = overview::load(db, PeriodKey::Week, now).unwrap();
    let compared = row(&all, project);
    assert_eq!(compared.open_count, detail.project.open_count);
    assert_eq!(compared.milestones, detail.project.milestones);
    let ids = detail
        .open
        .iter()
        .flat_map(|item| item.also.iter().chain([&item.id]))
        .collect::<Vec<_>>();
    let closed = detail
        .task_lists
        .iter()
        .flat_map(|list| &list.tasks)
        .filter(|task| task.in_latest && task.state.is_unfinished())
        .filter(|task| !ids.contains(&&format!("task:{}", task.id)))
        .map(|task| task.title.clone())
        .collect::<Vec<_>>();
    let counted = detail.project.milestones.as_ref().map_or(0, |count| {
        let by_user = count.basis.strip_suffix(" by your confirmation)");
        by_user.map_or(0, |basis| {
            basis.rsplit_once('(').unwrap().1.parse::<usize>().unwrap()
        })
    });
    assert!(counted >= closed.len(), "{detail:?}");
    for text in &open {
        assert!(weekly.contains(text), "{weekly}");
        assert!(with.text.contains(text), "{}", with.text);
    }
    let asked = detail
        .reviews
        .iter()
        .filter(|asked| asked.kind == review::CandidateKind::Recheck)
        .map(|asked| asked.why.clone())
        .collect::<Vec<_>>();
    if !asked.is_empty() {
        let state = detail.project.state.as_ref().unwrap();
        assert_eq!(state.kind, WorkState::ReviewNeeded);
        assert_eq!(
            (state.label.as_str(), &state.detail),
            ("Sources disagree", &None)
        );
        assert!(doubted != unread, "{detail:?}");
    }
    Told {
        approved: with.approved.iter().map(|it| it.task.clone()).collect(),
        private: without.approved.iter().map(|it| it.task.clone()).collect(),
        held: held(&with),
        open,
        milestones: detail
            .project
            .milestones
            .map(|count| (count.done, count.total)),
        asked,
        doubted,
        closed,
        counted,
    }
}

impl Told {
    /// The confirmation counts, for this task and nothing else.
    fn assert_holds(&self, task: &str, milestones: (usize, usize)) {
        assert_eq!(self.approved, [task], "{self:?}");
        assert_eq!(self.private, [PRICED], "{self:?}");
        assert_eq!(self.milestones, Some(milestones), "{self:?}");
        assert!(self.held.is_empty() && self.asked.is_empty(), "{self:?}");
        assert!(!self.doubted, "{self:?}");
    }

    /// Something newer disagrees: proposed nowhere, asked about once.
    fn assert_doubted(&self) {
        self.assert_withheld();
        assert_eq!(self.asked.len(), 1, "{self:?}");
    }

    /// Only a guess disagrees: proposed nowhere either, and nothing is asked.
    fn assert_silent(&self) {
        self.assert_withheld();
        assert!(self.asked.is_empty(), "{self:?}");
    }

    /// [`Self::assert_doubted`] or, for a guess, [`Self::assert_silent`].
    fn assert_against(&self, says: Says) {
        match says {
            Says::Activity => self.assert_silent(),
            Says::Agent | Says::User => self.assert_doubted(),
        }
    }

    fn assert_withheld(&self) {
        assert!(self.approved.is_empty(), "{self:?}");
        assert_eq!(self.held, [format!("{PRICED} — {DISAGREES}")], "{self:?}");
        assert!(self.doubted, "{self:?}");
        assert!(self.closed.is_empty(), "{self:?}");
        assert_eq!(self.counted, 0, "{self:?}");
    }
}

/// Acme with "Pricing draft" (ACM-1) confirmed at the returned time.
fn confirmed(db: &Database, status: &str) -> (String, i64) {
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(db, "Acme", None).unwrap().id;
    finish(
        db,
        &acme,
        "Plan",
        &[with_status(PRICING, "ACM-1", status)],
        now,
    );
    told(db, &acme, now).assert_holds("Pricing draft (ACM-1)", (1, 1));
    (acme, now)
}

/// The list's newest version has only this task.
fn relist(db: &Database, project: &str, title: &str, status: &str, now: i64) {
    let rows = [with_status(title, "ACM-1", status)];
    tasks::import(db, project, "Plan", &rows, now).unwrap();
}

/// Answers the question about the confirmed outcome with "it still holds",
/// with what is preselected ticked or with nothing ticked at all.
fn holds_still(db: &Database, project: &str, ticked: bool, now: i64) -> String {
    let detail = overview::detail(db, project, PeriodKey::Week, now).unwrap();
    let question = detail
        .reviews
        .iter()
        .find(|asked| asked.kind == review::CandidateKind::Recheck)
        .expect("a question about the confirmed outcome");
    let preselected = question.closes.iter().filter(|open| open.same_task);
    let answer = ReviewAnswer {
        decision: Decision::Confirmed,
        text: None,
        close: preselected
            .filter(|_| ticked)
            .map(|open| open.id.clone())
            .collect(),
    };
    review::answer(db, &question.id, &answer, now).unwrap().id
}

#[test]
fn every_later_status_is_weighed_against_the_confirmation() {
    enum Then {
        Holds,
        Doubted,
        /// Nothing left to change in the list; done of total.
        Settled(Option<(usize, usize)>),
        Unclear,
    }
    use Then::*;
    for (before, after, then) in [
        ("In progress", "In progress", Holds),
        ("In progress", "in  PROGRESS", Holds),
        ("To do", "todo", Holds),
        ("In progress", "", Holds),
        ("In progress", "Blocked", Doubted),
        ("In progress", "Waiting", Doubted),
        ("In progress", "Testing", Doubted),
        ("In progress", "In review", Doubted),
        ("In progress", "Reopened", Doubted),
        ("In progress", "Open", Doubted),
        ("To do", "Reopened", Doubted),
        ("To do", "In progress", Doubted),
        ("Waiting", "Blocked", Doubted),
        ("In progress", "Done", Settled(Some((1, 1)))),
        ("In progress", "Cancelled", Settled(None)),
        ("In progress", "Icebox 7", Unclear),
    ] {
        let db = Database::in_memory().unwrap();
        let (acme, now) = confirmed(&db, before);
        relist(&db, &acme, PRICING, after, now + 20);
        let told = told(&db, &acme, now + 30);
        match then {
            Holds => {
                told.assert_holds("Pricing draft (ACM-1)", (1, 1));
                assert!(told.open.is_empty());
            }
            Doubted => {
                told.assert_doubted();
                assert_eq!(told.open, [PRICING]);
                assert_eq!(told.milestones, Some((0, 1)));
                assert!(told.asked[0].contains(&format!("“{after}”")), "{told:?}");
            }
            Settled(milestones) => {
                assert!(told.approved.is_empty() && told.held.is_empty(), "{told:?}");
                assert!(told.asked.is_empty() && told.open.is_empty(), "{told:?}");
                assert_eq!(told.milestones, milestones);
                assert!(!told.doubted);
            }
            Unclear => {
                assert!(told.approved.is_empty() && !told.doubted, "{told:?}");
                assert_eq!((told.held.len(), told.asked.len()), (1, 1), "{told:?}");
                assert!(!told.held[0].contains(DISAGREES), "{told:?}");
                assert!(told.asked[0].contains(&format!("“{after}”")), "{told:?}");
                assert!(told.open.is_empty());
                assert_eq!(told.milestones, Some((0, 1)));
            }
        }
    }
}

/// "It still holds" settles the doubt, ticked or not, until the list says
/// something else. All of it is on disk.
#[test]
fn confirming_again_settles_a_doubt_until_the_next_one() {
    for ticked in [true, false] {
        for renamed in [PRICING, "Quote for Mara"] {
            let folder = tempfile::tempdir().unwrap();
            let open = || Database::open(folder.path().join("memoprism.sqlite3")).unwrap();
            let (acme, now) = confirmed(&open(), "In progress");
            relist(&open(), &acme, renamed, "Blocked", now + 10);
            told(&open(), &acme, now + 11).assert_doubted();
            let again = holds_still(&open(), &acme, ticked, now + 20);
            let name = format!("{renamed} (ACM-1)");
            told(&open(), &acme, now + 21).assert_holds(&name, (1, 1));
            relist(&open(), &acme, renamed, "Blocked", now + 30);
            told(&open(), &acme, now + 31).assert_holds(&name, (1, 1));

            review::undo(&open(), &again, now + 32).unwrap();
            told(&open(), &acme, now + 33).assert_doubted();
            holds_still(&open(), &acme, ticked, now + 34);
            relist(&open(), &acme, renamed, "Waiting", now + 40);
            told(&open(), &acme, now + 41).assert_doubted();
            holds_still(&open(), &acme, ticked, now + 50);
            told(&open(), &acme, now + 51).assert_holds(&name, (1, 1));
        }
    }
}

#[test]
fn dismissing_a_doubt_or_still_working_never_proposes_the_change() {
    for decision in [Decision::Dismissed, Decision::StillWorking] {
        let db = Database::in_memory().unwrap();
        let (acme, now) = confirmed(&db, "In progress");
        relist(&db, &acme, PRICING, "Blocked", now + 10);
        let answer = recheck(&db, &acme, decision, now + 20);
        let after = told(&db, &acme, now + 21);
        assert!(after.approved.is_empty() && after.asked.is_empty());
        assert_eq!(after.open, [PRICING]);
        assert_eq!(after.milestones, Some((0, 1)));
        // Working on it again takes the outcome back; a dismissal does not.
        let dismissed = decision == Decision::Dismissed;
        assert_eq!(
            (after.held.len(), after.doubted),
            (usize::from(dismissed), dismissed)
        );
        relist(&db, &acme, PRICING, "Blocked", now + 30);
        assert!(told(&db, &acme, now + 31).approved.is_empty());
        review::undo(&db, &answer, now + 40).unwrap();
        told(&db, &acme, now + 41).assert_doubted();
    }
}

/// Dismissing a later doubt keeps what an earlier "it still holds" settled.
#[test]
fn a_dismissal_leaves_an_earlier_confirmation_in_place() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    relist(&db, &acme, PRICING, "Blocked", now + 10);
    holds_still(&db, &acme, false, now + 20);
    relist(&db, &acme, PRICING, "Testing", now + 30);
    recheck(&db, &acme, Decision::Dismissed, now + 40);
    assert!(told(&db, &acme, now + 41).approved.is_empty());
    relist(&db, &acme, PRICING, "Done", now + 50);
    let done = told(&db, &acme, now + 51);
    assert!(done.held.is_empty() && !done.doubted, "{done:?}");
}

#[test]
fn a_task_the_user_left_open_is_not_proposed_as_done() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    finish_unticked(&db, &acme, now);
    let left = told(&db, &acme, now + 1);
    assert!(
        left.approved.is_empty() && left.asked.is_empty(),
        "{left:?}"
    );
    assert_eq!(left.open, [PRICING]);
    assert_eq!(left.held.len(), 1);
    assert!(
        !left.held[0].contains(DISAGREES) && !left.doubted,
        "{left:?}"
    );
    relist(&db, &acme, PRICING, "Blocked", now + 10);
    told(&db, &acme, now + 11).assert_doubted();
    let again = holds_still(&db, &acme, false, now + 20);
    told(&db, &acme, now + 21).assert_holds("Pricing draft (ACM-1)", (1, 1));

    // Without its list it is still a task the user left open.
    review::undo(&db, &again, now + 30).unwrap();
    relist(&db, &acme, PRICING, "Done", now + 40);
    tasks::remove(&db, &acme, "Plan").unwrap();
    let gone = told(&db, &acme, now + 41);
    assert!(gone.approved.is_empty() && !gone.doubted, "{gone:?}");
    assert_eq!(gone.held.len(), 1);
}

/// "Pricing draft" (ACM-1) is confirmed, but its box was unticked.
fn finish_unticked(db: &Database, project: &str, now: i64) {
    let undone = finish(db, project, "Plan", &[listed(PRICING, "ACM-1")], now);
    review::undo(db, &undone, now).unwrap();
    let detail = overview::detail(db, project, PeriodKey::Week, now).unwrap();
    let answer = ReviewAnswer {
        decision: Decision::Confirmed,
        ..Default::default()
    };
    review::answer(db, &detail.reviews[0].id, &answer, now).unwrap();
}

#[test]
fn tasks_of_one_name_are_told_apart_by_their_ids() {
    let both = |first: &str, second: &str| {
        [("ACM-1", first), ("ACM-2", second)].map(|(id, status)| with_status(PRICING, id, status))
    };
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    finish(&db, &acme, "Plan", &both("In progress", "In progress"), now);
    told(&db, &acme, now + 1).assert_holds("Pricing draft (ACM-1)", (1, 2));
    // The other one is another task, whatever happens to it.
    for (step, status) in ["Blocked", "Done", "Reopened"].into_iter().enumerate() {
        let at = now + 10 * (step as i64 + 1);
        let rows = both("In progress", status);
        tasks::import(&db, &acme, "Plan", &rows, at).unwrap();
        let done = 1 + usize::from(status == "Done");
        told(&db, &acme, at + 1).assert_holds("Pricing draft (ACM-1)", (done, 2));
    }
    let draft = brief(&db, &acme, true, now + 40).text;
    assert!(
        draft.contains("Pricing draft (ACM-2) (Task list"),
        "{draft}"
    );
    let rows = both("Blocked", "Done");
    tasks::import(&db, &acme, "Plan", &rows, now + 50).unwrap();
    told(&db, &acme, now + 51).assert_doubted();
}

/// In another list of the project the same name may be the same thing; in
/// another project it never is, whatever its id.
#[test]
fn a_task_of_the_same_name_elsewhere_doubts_only_within_the_project() {
    let blocked = [with_status(PRICING, "ACM-1", "Blocked")];
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    let atlas = create_project(&db, "Atlas", None).unwrap().id;
    tasks::import(&db, &atlas, "Plan", &blocked, now + 10).unwrap();
    told(&db, &acme, now + 11).assert_holds("Pricing draft (ACM-1)", (1, 1));
    assert_eq!(told(&db, &atlas, now + 11).open, [PRICING]);

    let other = |status: &str, at: i64| {
        let rows = [with_status(PRICING, "", status)];
        tasks::import(&db, &acme, "Board", &rows, at).unwrap();
    };
    other("Blocked", now + 20);
    told(&db, &acme, now + 21).assert_doubted();
    // Removing that list does not make the doubt go away by itself.
    tasks::remove(&db, &acme, "Board").unwrap();
    told(&db, &acme, now + 22).assert_doubted();
    holds_still(&db, &acme, true, now + 30);
    told(&db, &acme, now + 31).assert_holds("Pricing draft (ACM-1)", (1, 1));
    other("Done", now + 40);
    told(&db, &acme, now + 41).assert_holds("Pricing draft (ACM-1)", (2, 2));
}

/// A row that may be the confirmed task is not imported, but what it says
/// still counts against the confirmation.
#[test]
fn an_ambiguous_row_with_another_status_holds_the_proposal_back() {
    for (status, doubted) in [("Blocked", true), ("In progress", false), ("", false)] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        finish(&db, &acme, "Plan", &[listed(PRICING, "12")], now);
        let rows = [with_status("Cost sheet", "12", status)];
        assert_eq!(matches(&db, &acme, &rows), [tasks::RowMatch::Ambiguous]);
        let mut rows = rows.to_vec();
        rows.push(listed("Logo", "13"));
        tasks::import(&db, &acme, "Plan", &rows, now + 10).unwrap();
        let after = told(&db, &acme, now + 11);
        if !doubted {
            after.assert_holds("Pricing draft (12)", (1, 2));
            continue;
        }
        after.assert_doubted();
        for private in ["Blocked", "Plan", "Cost sheet"] {
            assert!(!after.asked[0].contains(private), "{after:?}");
        }
        assert_eq!(after.milestones, Some((0, 2)));
        holds_still(&db, &acme, false, now + 20);
        told(&db, &acme, now + 21).assert_holds("Pricing draft (12)", (1, 2));
    }
}

#[test]
fn a_task_that_goes_missing_keeps_what_was_last_known() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    let other = [listed("Logo", "ACM-7")];
    let missing = |at: i64| tasks::import(&db, &acme, "Plan", &other, at).unwrap();
    missing(now + 10);
    told(&db, &acme, now + 11).assert_holds(PRICED, (0, 1));
    relist(&db, &acme, PRICING, "In progress", now + 20);
    told(&db, &acme, now + 21).assert_holds("Pricing draft (ACM-1)", (1, 1));
    relist(&db, &acme, PRICING, "Blocked", now + 30);
    missing(now + 40);
    told(&db, &acme, now + 41).assert_doubted();
    relist(&db, &acme, PRICING, "Blocked", now + 50);
    told(&db, &acme, now + 51).assert_doubted();
}

#[test]
fn removing_a_list_never_brings_a_doubted_proposal_back() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    tasks::remove(&db, &acme, "Plan").unwrap();
    let kept = told(&db, &acme, now + 1);
    assert_eq!((kept.approved, kept.held.len()), (vec![PRICED.into()], 0));

    // Imported again it is a new task, still unfinished: asked about once.
    relist(&db, &acme, PRICING, "In progress", now + 10);
    told(&db, &acme, now + 11).assert_doubted();
    let again = holds_still(&db, &acme, false, now + 20);
    told(&db, &acme, now + 21).assert_holds("Pricing draft (ACM-1)", (1, 1));

    relist(&db, &acme, PRICING, "Blocked", now + 30);
    tasks::remove(&db, &acme, "Plan").unwrap();
    let after = told(&db, &acme, now + 31);
    after.assert_doubted();
    for private in ["Blocked", "Plan", "ACM-1"] {
        assert!(!after.asked[0].contains(private), "{after:?}");
    }
    let settled = holds_still(&db, &acme, true, now + 40);
    assert_eq!(told(&db, &acme, now + 41).approved, [PRICED]);
    review::undo(&db, &settled, now + 50).unwrap();
    told(&db, &acme, now + 51).assert_doubted();
    review::undo(&db, &again, now + 60).unwrap();
    told(&db, &acme, now + 61).assert_doubted();
}

/// A doubt that an answer settled is back when that answer is undone, also
/// when its list went in between.
#[test]
fn undo_after_a_removal_brings_the_doubt_back() {
    for decision in [Decision::Confirmed, Decision::StillWorking] {
        let db = Database::in_memory().unwrap();
        let (acme, now) = confirmed(&db, "In progress");
        relist(&db, &acme, PRICING, "Blocked", now + 10);
        let answer = recheck(&db, &acme, decision, now + 20);
        tasks::remove(&db, &acme, "Plan").unwrap();
        review::undo(&db, &answer, now + 30).unwrap();
        told(&db, &acme, now + 31).assert_doubted();
    }
}

/// Excluding what a task names hides it at once and deletes it later. The
/// doubt it raised outlasts both, without its words.
#[test]
fn an_excluded_task_still_holds_the_proposal_back() {
    for (list, title, status, left) in [
        ("Plan", PRICING, "Waiting for moneyhouse.com", PRICED),
        ("Plan", "Moneyhouse pricing", "Blocked", PRICED),
        ("Moneyhouse", PRICING, "Blocked", "Pricing draft (ACM-1)"),
    ] {
        let db = Database::in_memory().unwrap();
        let (acme, now) = confirmed(&db, "In progress");
        let rows = [with_status(title, "ACM-1", status)];
        tasks::import(&db, &acme, list, &rows, now + 10).unwrap();
        told(&db, &acme, now + 11).assert_doubted();
        let mut settings = db.settings().unwrap();
        settings.excluded_domains = vec!["moneyhouse.com".into()];
        db.save_settings(&settings).unwrap();
        let silent = |at: i64| {
            let after = told(&db, &acme, at);
            after.assert_doubted();
            let draft = brief(&db, &acme, true, at);
            let all = format!("{}{after:?}{draft:?}", draft.text).to_lowercase();
            for private in ["moneyhouse", "blocked", "waiting for"] {
                assert!(!all.contains(private), "{private}\n{all}");
            }
        };
        silent(now + 12);
        db.purge_excluded_data(&crate::exclusions::Exclusions::from_settings(&settings))
            .unwrap();
        silent(now + 13);
        let kept: String = db
            .conn()
            .query_row(
                "SELECT GROUP_CONCAT(COALESCE(text,'')||COALESCE(prior_json,'')) FROM progress_reviews",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!kept.to_lowercase().contains("moneyhouse"), "{kept}");
        holds_still(&db, &acme, false, now + 20);
        assert_eq!(told(&db, &acme, now + 21).approved, [left]);
    }
}

/// Clocks count seconds: an import and an answer can share one.
#[test]
fn within_one_second_the_order_of_answers_and_imports_still_counts() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    for status in ["Blocked", "Waiting", "Reopened"] {
        relist(&db, &acme, PRICING, status, now);
        told(&db, &acme, now).assert_doubted();
        holds_still(&db, &acme, false, now);
        told(&db, &acme, now).assert_holds("Pricing draft (ACM-1)", (1, 1));
    }
}

/// An outcome the user wrote down has no task of its own. One task of that
/// name is it; of several, nobody knows which.
#[test]
fn an_outcome_without_a_task_is_matched_by_name_only_when_there_is_one() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let rows = |statuses: &[&str]| {
        let rows = statuses.iter().enumerate();
        rows.map(|(index, status)| with_status(PRICING, &format!("ACM-{}", index + 1), status))
            .collect::<Vec<_>>()
    };
    tasks::import(&db, &acme, "Plan", &rows(&["In progress"]), now - 100).unwrap();
    let kind = memory_store::MemoryKind::Completed;
    memory_store::add_user_item(&db, "Acme", kind, PRICED, now - 50).unwrap();
    told(&db, &acme, now).assert_holds("Pricing draft (ACM-1)", (1, 1));

    let two = rows(&["In progress", "In progress"]);
    tasks::import(&db, &acme, "Plan", &two, now - 40).unwrap();
    assert!(told(&db, &acme, now).approved.is_empty());
    tasks::import(&db, &acme, "Plan", &rows(&["In progress"]), now - 30).unwrap();
    relist(&db, &acme, PRICING, "Blocked", now - 20);
    assert_eq!(told(&db, &acme, now).asked.len(), 1);
    holds_still(&db, &acme, false, now - 10);
    told(&db, &acme, now).assert_holds("Pricing draft (ACM-1)", (1, 1));
}

/// Closing the approval along with the draft was the user's own step. When
/// the list has it open again, "the draft still holds" does not repeat it.
#[test]
fn a_reopened_approval_stays_open_unless_it_is_ticked_again() {
    for ticked in [false, true] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        let approval = "Client approval of the pricing draft";
        let rows = |status: &str| {
            let second = with_status(approval, "ACM-2", status);
            [listed(PRICING, "ACM-1"), second]
        };
        let answer_all = |all: bool, at: i64| {
            let detail = overview::detail(&db, &acme, PeriodKey::Week, at).unwrap();
            let closes = &detail.reviews[0].closes;
            let first = closes.iter().find(|open| open.text == approval).unwrap();
            assert!(!first.same_task, "an approval is never preselected");
            let close = closes
                .iter()
                .filter(|open| all || open.same_task)
                .map(|open| open.id.clone())
                .collect();
            let answer = ReviewAnswer {
                decision: Decision::Confirmed,
                text: None,
                close,
            };
            review::answer(&db, &detail.reviews[0].id, &answer, at).unwrap();
        };
        let first = finish(&db, &acme, "Plan", &rows("Waiting"), now);
        review::undo(&db, &first, now).unwrap();
        answer_all(true, now);
        told(&db, &acme, now).assert_holds("Pricing draft (ACM-1)", (2, 2));
        tasks::import(&db, &acme, "Plan", &rows("Blocked"), now + 10).unwrap();
        let reopened = told(&db, &acme, now + 11);
        reopened.assert_doubted();
        // The draft it was closed with is open as well until the user answers.
        assert_eq!(reopened.open, [approval, PRICING]);
        answer_all(ticked, now + 20);
        let after = told(&db, &acme, now + 21);
        let done = 1 + usize::from(ticked);
        after.assert_holds("Pricing draft (ACM-1)", (done, 2));
        assert_eq!(after.open.len(), 2 - done);
    }
}

/// What an agent reported against it counts until the user says it holds;
/// dismissing the question is not saying so.
#[test]
fn a_dismissed_report_still_holds_the_proposal_back() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    let report = memory_store::AgentReport {
        open_items: vec!["Pricing draft failed the accessibility check".into()],
        ..Default::default()
    };
    review::tests::agent_says(&db, "1", report, now + 10);
    told(&db, &acme, now + 11).assert_doubted();
    let dismissed = recheck(&db, &acme, Decision::Dismissed, now + 20);
    let after = told(&db, &acme, now + 21);
    assert!(after.approved.is_empty() && after.asked.is_empty());
    assert!(after.doubted);
    review::undo(&db, &dismissed, now + 22).unwrap();
    holds_still(&db, &acme, false, now + 30);
    told(&db, &acme, now + 31).assert_holds("Pricing draft (ACM-1)", (1, 1));
}

/// A name two lists share, with one id or none, is told apart by the list.
#[test]
fn a_proposed_task_names_its_list_when_another_has_the_name() {
    for (id, board, plan) in [
        ("", "(in Board)", "(in Plan)"),
        ("ACM-1", "(ACM-1, in Board)", "(ACM-1, in Plan)"),
    ] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        finish(&db, &acme, "Plan", &[listed(PRICING, id)], now);
        let rows = [with_status(PRICING, id, "Blocked")];
        tasks::import(&db, &acme, "Board", &rows, now + 10).unwrap();
        told(&db, &acme, now + 11).assert_doubted();
        // It holds for the one on the plan; the board's is left unticked.
        holds_still(&db, &acme, false, now + 20);
        told(&db, &acme, now + 21).assert_holds(&format!("{PRICING} {plan}"), (1, 2));
        let draft = brief(&db, &acme, true, now + 21).text;
        let open = format!("- Waiting: {PRICING} {board} (Task list");
        assert!(draft.contains(&open), "{draft}");
    }
}

/// A guess the user confirms, leaving its task unticked, is about that task.
#[test]
fn a_confirmed_guess_remembers_the_task_left_open() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let event = focus(&db, "Figma", "Acme Logo", now - HOUR, 5 * MINUTE);
    review::tests::guess(&db, "completed", PRICED, event, now - HOUR);
    relist(&db, &acme, PRICING, "In progress", now - 2 * HOUR);
    confirm_guess(&db, &acme, &[], now);
    let left = told(&db, &acme, now + 1);
    assert!(
        left.approved.is_empty() && left.asked.is_empty(),
        "{left:?}"
    );
    assert_eq!((left.open.len(), left.held.len()), (1, 1));
    relist(&db, &acme, "Quote for Mara", "Blocked", now + 10);
    told(&db, &acme, now + 11).assert_doubted();
}

// ------------------------------------------- doubts whose source goes away

const FAILED: &str = "Pricing draft failed the check on moneyhouse.com";
const REJECTED: &str = "Pricing draft was rejected by the client";

fn agent_report(open: &[&str], resolved: &[&str]) -> memory_store::AgentReport {
    let words = |list: &[&str]| list.iter().map(|text| text.to_string()).collect();
    memory_store::AgentReport {
        open_items: words(open),
        resolved: words(resolved),
        ..Default::default()
    }
}

/// Who says the confirmed draft is not finished.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Says {
    Agent,
    /// Guessed from a mail.
    Activity,
    User,
}

/// Raises a doubt at `at`. Returns the id of the report or memory item.
fn disagree(db: &Database, says: Says, at: i64) -> String {
    match says {
        Says::Agent => review::tests::agent_says(db, "1", agent_report(&[FAILED], &[]), at),
        Says::Activity => {
            let event = focus(db, "Mail", "Acme pricing draft rejected", at - 70, 30);
            review::tests::guess(db, "blocker", REJECTED, event, at)
        }
        Says::User => {
            let kind = memory_store::MemoryKind::Blocker;
            memory_store::add_user_item(db, "Acme", kind, FAILED, at)
                .unwrap()
                .id
        }
    }
}

/// Excludes the mail app and the site the doubts name.
fn exclude(db: &Database, excluded: bool) -> crate::exclusions::Exclusions {
    let mut settings = db.settings().unwrap();
    settings
        .excluded_domains
        .retain(|it| it != "moneyhouse.com");
    settings.excluded_apps.retain(|it| it != "Mail");
    if excluded {
        settings.excluded_domains.push("moneyhouse.com".into());
        settings.excluded_apps.push("Mail".into());
    }
    db.save_settings(&settings).unwrap();
    crate::exclusions::Exclusions::from_settings(&settings)
}

/// Everything recorded so far is past its retention.
fn expire(db: &Database, now: i64) {
    let days = crate::intelligence::dates::ACTIVITY_DAYS + 1;
    db.purge_expired(now + days * 86_400, true).unwrap();
}

fn act(db: &Database, item: &str, action: memory_store::UserAction, now: i64) {
    memory_store::apply_user_action(db, item, action, now).unwrap();
}

/// The memory item of what somebody said is open.
fn noted(db: &Database) -> String {
    db.conn()
        .query_row(
            "SELECT id FROM project_memory_items WHERE kind IN ('blocker','open_question')",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

/// What answers keep, and whether one remembers a doubt.
fn kept(db: &Database) -> (String, bool) {
    let kept: String = db
        .conn()
        .query_row(
            "SELECT GROUP_CONCAT(COALESCE(text,'')||COALESCE(prior_json,'')) FROM progress_reviews",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let doubted = ["withheld", "guessed"]
        .iter()
        .any(|key| kept.contains(key) && !kept.contains(&format!("\"{key}\":null")));
    (kept.to_lowercase(), doubted)
}

/// Whoever disagreed, and however that is hidden or removed: the change stays
/// held back, without a word of why, until the user says it still holds. What
/// was only guessed asks nothing, before and after.
#[test]
fn a_doubt_outlasts_the_report_or_item_that_raised_it() {
    for says in [Says::Agent, Says::Activity, Says::User] {
        for how in ["stale", "excluded", "expired", "forgotten", "deleted"] {
            let db = Database::in_memory().unwrap();
            let (acme, now) = confirmed(&db, "In progress");
            let id = disagree(&db, says, now + 10);
            told(&db, &acme, now + 11).assert_against(says);
            match (how, says) {
                ("stale", _) => {
                    memory_store::mark_stale(&db.conn(), now + 22 * 86_400).unwrap();
                    told(&db, &acme, now + 12).assert_against(says);
                    continue;
                }
                ("excluded", _) => {
                    let rules = exclude(&db, true);
                    told(&db, &acme, now + 12).assert_against(says);
                    exclude(&db, false);
                    told(&db, &acme, now + 13).assert_against(says);
                    exclude(&db, true);
                    db.purge_excluded_data(&rules).unwrap();
                }
                // What the user noted does not expire.
                ("expired", Says::User) => continue,
                ("expired", _) => expire(&db, now),
                ("forgotten", Says::Agent) => {
                    // The report itself still says it.
                    act(&db, &noted(&db), memory_store::UserAction::Forget, now + 12);
                    told(&db, &acme, now + 13).assert_doubted();
                    memory_store::delete_agent_report(&db, &id).unwrap();
                }
                ("forgotten", Says::User) => {
                    act(&db, &id, memory_store::UserAction::Forget, now + 12)
                }
                (_, Says::Agent) => {
                    memory_store::delete_agent_report(&db, &id).unwrap();
                }
                // Nothing would be left to resolve: see
                // `deleting_a_guess_is_an_answer_to_it`.
                _ => continue,
            }
            let after = told(&db, &acme, now + 14);
            after.assert_against(says);
            let (words, _) = kept(&db);
            let draft = brief(&db, &acme, true, now + 14);
            let everything = format!("{after:?}{draft:?}");
            for text in [&words, &everything, &draft.text] {
                for private in ["moneyhouse", "rejected", "failed", "Mail"] {
                    assert!(!text.contains(private), "{says:?} {how} {text}");
                }
            }
            if how == "excluded" {
                exclude(&db, false);
                told(&db, &acme, now + 15).assert_against(says);
            }
            let task = "Pricing draft (ACM-1)";
            if says == Says::Activity {
                state_again(&db, now + 20);
                told(&db, &acme, now + 21).assert_holds(task, (1, 1));
                continue;
            }
            let again = holds_still(&db, &acme, true, now + 20);
            told(&db, &acme, now + 21).assert_holds(task, (1, 1));
            review::undo(&db, &again, now + 30).unwrap();
            told(&db, &acme, now + 31).assert_doubted();
        }
    }
}

/// The user writes the confirmed outcome down once more, in project memory.
fn state_again(db: &Database, now: i64) {
    let kind = memory_store::MemoryKind::Completed;
    memory_store::add_user_item(db, "Acme", kind, PRICED, now).unwrap();
}

/// No question about a guess could settle it, so deleting it does, and so
/// does stating the outcome again. Seen again after that, it counts again.
#[test]
fn deleting_a_guess_is_an_answer_to_it() {
    let task = "Pricing draft (ACM-1)";
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    let id = disagree(&db, Says::Activity, now + 10);
    told(&db, &acme, now + 11).assert_silent();
    act(&db, &id, memory_store::UserAction::Forget, now + 12);
    told(&db, &acme, now + 13).assert_holds(task, (1, 1));
    assert!(!kept(&db).1);

    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    let id = disagree(&db, Says::Activity, now + 10);
    state_again(&db, now + 20);
    told(&db, &acme, now + 21).assert_holds(task, (1, 1));
    db.conn()
        .execute(
            "UPDATE project_memory_items SET last_supported_at=?2 WHERE id=?1",
            rusqlite::params![id, now + 30],
        )
        .unwrap();
    told(&db, &acme, now + 31).assert_silent();
}

/// None of what a guess says is anywhere while it holds the draft back, in
/// words or in the fields behind them, also after a restart. The agent who
/// says so later is asked about, and then only that.
#[test]
fn a_guess_holds_the_draft_back_without_a_word() {
    let folder = tempfile::tempdir().unwrap();
    let open = || Database::open(folder.path().join("memoprism.sqlite3")).unwrap();
    let (acme, now) = confirmed(&open(), "In progress");
    disagree(&open(), Says::Activity, now + 10);
    let silent = |at: i64| {
        let db = open();
        told(&db, &acme, at).assert_silent();
        let detail = overview::detail(&db, &acme, PeriodKey::Week, at).unwrap();
        assert!(detail.reviews.is_empty());
        assert_ne!(
            detail.project.state.as_ref().unwrap().kind,
            WorkState::ReviewNeeded
        );
        let shown = [
            serde_json::to_string(&detail.open).unwrap(),
            serde_json::to_string(&detail.project.state).unwrap(),
            serde_json::to_string(&detail.project.next).unwrap(),
            serde_json::to_string(&detail.outcomes).unwrap(),
            serde_json::to_string(&brief(&db, &acme, true, at)).unwrap(),
            serde_json::to_string(&brief(&db, &acme, false, at)).unwrap(),
        ];
        for text in shown {
            assert!(!text.to_lowercase().contains("rejected"), "{text}");
        }
    };
    silent(now + 11);
    let db = open();
    review::tests::agent_says(&db, "1", agent_report(&[FAILED], &[]), now + 20);
    let asked = told(&db, &acme, now + 21);
    asked.assert_doubted();
    assert!(!asked.asked[0].contains("rejected"), "{asked:?}");
    // Deleted, the report still asks; the guess stays quiet beside it.
    let answer = holds_still(&db, &acme, true, now + 22);
    told(&db, &acme, now + 23).assert_holds("Pricing draft (ACM-1)", (1, 1));
    expire(&db, now);
    told(&db, &acme, now + 24).assert_holds("Pricing draft (ACM-1)", (1, 1));
    review::undo(&db, &answer, now + 25).unwrap();
    told(&db, &acme, now + 26).assert_doubted();
}

/// Resolving it, by hand or by a later report, is an answer to the doubt.
/// What then happens to it is of no interest.
#[test]
fn a_resolved_blocker_settles_the_doubt_it_raised() {
    use memory_store::UserAction::{Dispute, Resolve};
    // "That is not true" settles it as well.
    for (says, settle) in [
        (Says::Agent, Resolve),
        (Says::Activity, Resolve),
        (Says::User, Resolve),
        (Says::Agent, Dispute),
        (Says::Activity, Dispute),
    ] {
        for later in ["excluded", "expired", "deleted", "reopened"] {
            let settle = settle.clone();
            let db = Database::in_memory().unwrap();
            let (acme, now) = confirmed(&db, "In progress");
            let id = disagree(&db, says, now + 10);
            let item = noted(&db);
            told(&db, &acme, now + 11).assert_against(says);
            act(&db, &item, settle, now + 12);
            let holds = |at: i64| {
                told(&db, &acme, at).assert_holds("Pricing draft (ACM-1)", (1, 1));
                assert!(!kept(&db).1, "{says:?} {later}");
            };
            holds(now + 13);
            match (later, says) {
                ("excluded", _) => {
                    let rules = exclude(&db, true);
                    holds(now + 14);
                    db.purge_excluded_data(&rules).unwrap();
                }
                ("expired", _) => expire(&db, now),
                ("reopened", _) => {
                    act(&db, &item, memory_store::UserAction::Reopen, now + 14);
                    told(&db, &acme, now + 15).assert_doubted();
                    continue;
                }
                (_, Says::Agent) => {
                    memory_store::delete_agent_report(&db, &id).unwrap();
                }
                _ => act(&db, &item, memory_store::UserAction::Forget, now + 14),
            }
            holds(now + 15);
        }
    }
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    disagree(&db, Says::Agent, now + 10);
    let resolved = agent_report(&[], &[FAILED]);
    let second = review::tests::agent_says(&db, "2", resolved, now + 20);
    told(&db, &acme, now + 21).assert_holds("Pricing draft (ACM-1)", (1, 1));
    memory_store::delete_agent_report(&db, &second).unwrap();
    told(&db, &acme, now + 22).assert_doubted();
}

/// Retention and deletions of what says nothing against it change nothing.
#[test]
fn what_never_disagreed_goes_without_a_trace() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let before = focus(
        &db,
        "Mail",
        "Acme pricing draft rejected",
        now - 9 * HOUR,
        30,
    );
    review::tests::guess(&db, "blocker", REJECTED, before, now - 9 * HOUR);
    finish(&db, &acme, "Plan", &[listed(PRICING, "ACM-1")], now);
    let event = focus(&db, "Mail", "Acme logo rejected", now + 1, 30);
    review::tests::guess(&db, "blocker", "Logo was rejected", event, now + 10);
    let report = agent_report(&["Icon export failed on moneyhouse.com"], &[]);
    let report = review::tests::agent_says(&db, "1", report, now + 10);
    let holds = |at: i64| {
        told(&db, &acme, at).assert_holds("Pricing draft (ACM-1)", (1, 1));
        assert!(!kept(&db).1);
    };
    holds(now + 11);
    let rules = exclude(&db, true);
    db.purge_excluded_data(&rules).unwrap();
    holds(now + 12);
    memory_store::delete_agent_report(&db, &report).unwrap();
    expire(&db, now);
    holds(now + 13);
}

/// An answer about the doubt that is undone after its source went.
#[test]
fn undo_after_a_deleted_report_brings_the_doubt_back() {
    for says in [Says::Agent, Says::User] {
        for decision in [Decision::Confirmed, Decision::StillWorking] {
            let db = Database::in_memory().unwrap();
            let (acme, now) = confirmed(&db, "In progress");
            let id = disagree(&db, says, now + 10);
            let answer = recheck(&db, &acme, decision, now + 20);
            match says {
                Says::Agent => assert!(memory_store::delete_agent_report(&db, &id).unwrap()),
                _ => act(&db, &id, memory_store::UserAction::Forget, now + 21),
            }
            review::undo(&db, &answer, now + 30).unwrap();
            told(&db, &acme, now + 31).assert_doubted();
        }
    }
}

/// The same for what was only guessed: the answer was about something else,
/// and without it the guess holds the draft back again, still silently.
#[test]
fn undo_after_a_guess_expired_holds_the_draft_back_again() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    disagree(&db, Says::Activity, now + 10);
    let kind = memory_store::MemoryKind::Blocker;
    let blocker = memory_store::add_user_item(&db, "Acme", kind, FAILED, now + 12)
        .unwrap()
        .id;
    let answer = holds_still(&db, &acme, true, now + 20);
    told(&db, &acme, now + 21).assert_holds("Pricing draft (ACM-1)", (1, 1));
    expire(&db, now);
    told(&db, &acme, now + 22).assert_holds("Pricing draft (ACM-1)", (1, 1));
    review::undo(&db, &answer, now + 30).unwrap();
    act(&db, &blocker, memory_store::UserAction::Resolve, now + 31);
    told(&db, &acme, now + 32).assert_silent();
}

/// The user kept a question of the very name open. Without it the outcome
/// is asked about, not taken as settled.
#[test]
fn a_question_left_open_does_not_settle_itself_by_going_away() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let kind = memory_store::MemoryKind::OpenQuestion;
    let id = memory_store::add_user_item(&db, "Acme", kind, "Pricing draft", now - 9 * HOUR)
        .unwrap()
        .id;
    let event = focus(&db, "Figma", "Acme Logo", now - HOUR, 5 * MINUTE);
    review::tests::guess(&db, "completed", PRICED, event, now - HOUR);
    confirm_guess(&db, &acme, &[], now);
    let left = told(&db, &acme, now + 1);
    assert!(left.approved.is_empty() && !left.doubted, "{left:?}");
    act(&db, &id, memory_store::UserAction::Forget, now + 2);
    told(&db, &acme, now + 3).assert_doubted();
}

fn unticked() -> ReviewAnswer {
    ReviewAnswer {
        decision: Decision::Confirmed,
        ..Default::default()
    }
}

/// Merged into a project that says the same but had it earlier, a blocker
/// is dropped. What it said about the confirmation is not.
#[test]
fn a_merge_keeps_the_doubt_of_a_blocker_it_drops() {
    for says in [Says::Activity, Says::User] {
        let db = Database::in_memory().unwrap();
        let (acme, now) = confirmed(&db, "In progress");
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let kind = memory_store::MemoryKind::Blocker;
        disagree(&db, says, now + 10);
        for text in [FAILED, REJECTED] {
            memory_store::add_user_item(&db, "Atlas", kind, text, now - HOUR).unwrap();
        }
        told(&db, &acme, now + 11).assert_against(says);
        merge_projects(&db, &acme, &atlas).unwrap();
        told(&db, &atlas, now + 12).assert_against(says);
    }
}

/// The other project's newer answer in the same words was not given with the
/// guess in view either.
#[test]
fn a_merge_does_not_settle_a_guess_with_the_other_projects_confirmation() {
    for (into_acme, expired) in [(true, false), (false, false), (true, true), (false, true)] {
        let db = Database::in_memory().unwrap();
        let (acme, now) = confirmed(&db, "In progress");
        disagree(&db, Says::Activity, now + 10);
        if expired {
            expire(&db, now);
        }
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        finish_as(&db, &atlas, "Checkout", PRICED, now + 20);
        let (from, into) = if into_acme {
            (&atlas, &acme)
        } else {
            (&acme, &atlas)
        };
        merge_projects(&db, from, into).unwrap();
        // Not [`told`]: the second task is named like a recorded window.
        let doubted = |at: i64| {
            let detail = overview::detail(&db, into, PeriodKey::Week, at).unwrap();
            assert_eq!(detail.reviews, [], "{into_acme} {expired}");
            let drafts = [true, false].map(|tasks| brief(&db, into, tasks, at));
            let [with, without] = drafts.map(|draft| draft.text.contains(DISAGREES));
            assert_eq!(with, without, "{into_acme} {expired}");
            with
        };
        assert!(doubted(now + 31), "{into_acme} {expired}");
        let name = get_project(&db, into).unwrap().name;
        let kind = memory_store::MemoryKind::Completed;
        memory_store::add_user_item(&db, &name, kind, PRICED, now + 40).unwrap();
        assert!(!doubted(now + 41), "{into_acme} {expired}");
    }
}

/// "It still holds" answers what was known then. Seen again after that, the
/// blocker is asked about; after a dismissal only when it stays for a week.
#[test]
fn a_blocker_seen_again_is_asked_about_but_not_every_time() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    let id = disagree(&db, Says::User, now + 10);
    let seen = |at: i64| {
        db.conn()
            .execute(
                "UPDATE project_memory_items SET last_supported_at=?2 WHERE id=?1",
                rusqlite::params![id, at],
            )
            .unwrap();
    };
    holds_still(&db, &acme, true, now + 20);
    told(&db, &acme, now + 21).assert_holds("Pricing draft (ACM-1)", (1, 1));
    seen(now + 30);
    told(&db, &acme, now + 31).assert_doubted();
    let dismissed = recheck(&db, &acme, Decision::Dismissed, now + 40);
    let asked = |at: i64| {
        let reviews = overview::detail(&db, &acme, PeriodKey::Week, at).unwrap();
        reviews.reviews.len()
    };
    for (after, times) in [(1, 0), (HOUR, 0), (6 * 86_400, 0), (7 * 86_400, 1)] {
        let at = now + 40 + after;
        seen(at);
        assert_eq!(asked(at + 1), times, "{after}");
        if after == 1 {
            let quiet = told(&db, &acme, at + 1);
            assert!(quiet.approved.is_empty() && quiet.doubted, "{quiet:?}");
        }
    }
    seen(now + 41);
    assert_eq!(asked(now + 42), 0);
    // A guess is not, another blocker is.
    let event = focus(&db, "Mail", "Acme pricing draft", now - 60, 30);
    let other = "Pricing draft is blocked by legal";
    review::tests::guess(&db, "blocker", other, event, now + 50);
    assert_eq!(asked(now + 51), 0);
    let kind = memory_store::MemoryKind::Blocker;
    memory_store::add_user_item(
        &db,
        "Acme",
        kind,
        "Pricing draft is blocked by Ada",
        now + 50,
    )
    .unwrap();
    assert_eq!(asked(now + 51), 1);
    review::undo(&db, &dismissed, now + 60).unwrap();
    assert_eq!(asked(now + 61), 1);
}

/// Agents repeat what is open in every report.
#[test]
fn a_report_that_says_the_same_again_is_not_a_new_question() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    let again = |request: &str, at: i64| {
        review::tests::agent_says(&db, request, agent_report(&[FAILED], &[]), at);
    };
    again("1", now + 10);
    told(&db, &acme, now + 11).assert_doubted();
    recheck(&db, &acme, Decision::Dismissed, now + 20);
    again("2", now + 30);
    let quiet = told(&db, &acme, now + 31);
    assert!(
        quiet.approved.is_empty() && quiet.asked.is_empty(),
        "{quiet:?}"
    );
    again("3", now + 21 + 7 * 86_400);
    let later = now + 22 + 7 * 86_400;
    let detail = overview::detail(&db, &acme, PeriodKey::Week, later).unwrap();
    assert_eq!(detail.reviews.len(), 1);

    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    disagree(&db, Says::Agent, now + 10);
    holds_still(&db, &acme, true, now + 20);
    review::tests::agent_says(&db, "2", agent_report(&[FAILED], &[]), now + 30);
    told(&db, &acme, now + 31).assert_doubted();
}

/// The mail turns out to be about another project: its blocker goes, and so
/// far nobody said the draft is fine.
#[test]
fn moving_the_work_behind_a_doubt_leaves_it_until_it_is_answered() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    let atlas = create_project(&db, "Atlas", None).unwrap().id;
    disagree(&db, Says::Activity, now + 10);
    told(&db, &acme, now + 11).assert_silent();
    let mail: i64 = db
        .conn()
        .query_row(
            "SELECT id FROM activity_events WHERE app_name='Mail'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let correction = TimeCorrection {
        event_ids: vec![mail],
        project: Some(ProjectTarget { id: Some(atlas) }),
        ..Default::default()
    };
    let moved = correct_time(&db, &correction, now + 12).unwrap();
    told(&db, &acme, now + 13).assert_silent();
    undo_time(&db, &moved).unwrap();
    told(&db, &acme, now + 14).assert_silent();
    act(
        &db,
        &noted(&db),
        memory_store::UserAction::Resolve,
        now + 15,
    );
    // What the move remembered is settled in the same words, by hand.
    state_again(&db, now + 16);
    told(&db, &acme, now + 17).assert_holds("Pricing draft (ACM-1)", (1, 1));
}

/// The guessed completion confirmed, with only the boxes of `close` ticked.
/// Answers like it were given while guesses were still asked about.
fn confirm_guess(db: &Database, project: &str, close: &[&str], now: i64) -> String {
    let ticked = |open: &review::Closable| close.iter().any(|id| open.text.contains(id));
    review::tests::confirm_guess(db, project, PRICED, None, ticked, now)
}

fn guessed(db: &Database, now: i64) -> String {
    let acme = create_project(db, "Acme", None).unwrap().id;
    let event = focus(db, "Figma", "Acme Logo", now - HOUR, 5 * MINUTE);
    review::tests::guess(db, "completed", PRICED, event, now - HOUR);
    acme
}

/// Two tasks have the name and the user picked neither. That one of them
/// goes or is renamed says nothing about the other.
#[test]
fn an_ambiguous_confirmation_is_never_passed_on_to_the_task_that_is_left() {
    let row = |id: &str, title: &str| with_status(title, id, "In progress");
    let both = [row("ACM-1", PRICING), row("ACM-2", PRICING)];
    let left = [row("ACM-2", PRICING)];
    let renamed = [row("ACM-2", PRICING), row("ACM-1", "Quote for Mara")];
    for (next, total) in [(&left[..], 1), (&renamed[..], 2)] {
        for first in ["before", "after"] {
            let db = Database::in_memory().unwrap();
            let now = chrono::Utc::now().timestamp();
            let acme = guessed(&db, now);
            let import = |rows: &[TaskRow], at: i64| {
                tasks::import(&db, &acme, "Plan", rows, at).unwrap();
            };
            if first == "before" {
                import(&both, now - 2 * HOUR);
                confirm_guess(&db, &acme, &[], now);
            } else {
                // Imported after the answer, the tasks are news: asked about.
                confirm_guess(&db, &acme, &[], now);
                import(&both, now + 1);
                told(&db, &acme, now + 2).assert_doubted();
                holds_still(&db, &acme, true, now + 3);
            }
            let unsettled = |at: i64, total: usize| {
                let told = told(&db, &acme, at);
                assert!(
                    told.approved.is_empty() && told.asked.is_empty(),
                    "{told:?}"
                );
                assert_eq!((told.held.len(), told.counted), (1, 0), "{told:?}");
                assert_eq!(told.milestones, Some((0, total)));
                assert!(told.closed.is_empty() && !told.doubted, "{told:?}");
            };
            unsettled(now + 4, 2);
            import(next, now + 10);
            unsettled(now + 11, total);
            tasks::remove(&db, &acme, "Plan").unwrap();
            let gone = told(&db, &acme, now + 12);
            assert!(gone.approved.is_empty(), "{gone:?}");
            // Again it is news, and the question names the only one there is.
            import(&left, now + 20);
            told(&db, &acme, now + 21).assert_doubted();
            holds_still(&db, &acme, true, now + 30);
            told(&db, &acme, now + 31).assert_holds("Pricing draft (ACM-2)", (1, 1));
        }
    }
}

#[test]
fn picking_one_of_two_tasks_settles_which_it_was() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = guessed(&db, now);
    let rows = ["ACM-1", "ACM-2"].map(|id| with_status(PRICING, id, "In progress"));
    tasks::import(&db, &acme, "Plan", &rows, now - 2 * HOUR).unwrap();
    let first = confirm_guess(&db, &acme, &[], now);
    review::undo(&db, &first, now + 1).unwrap();
    confirm_guess(&db, &acme, &["ACM-2"], now + 2);
    told(&db, &acme, now + 3).assert_holds("Pricing draft (ACM-2)", (1, 2));
    tasks::import(&db, &acme, "Plan", &rows[1..], now + 10).unwrap();
    told(&db, &acme, now + 11).assert_holds("Pricing draft (ACM-2)", (1, 1));
}

/// A task of another project was never meant, also not after a merge.
#[test]
fn a_merge_does_not_hand_a_confirmation_to_the_other_projects_task() {
    for confirmed_in_target in [true, false] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let acme = guessed(&db, now);
        let atlas = create_project(&db, "Atlas", None).unwrap().id;
        let rows = [with_status(PRICING, "ATL-1", "In progress")];
        tasks::import(&db, &atlas, "Atlas list", &rows, now - 2 * HOUR).unwrap();
        confirm_guess(&db, &acme, &[], now);
        assert_eq!(told(&db, &acme, now + 1).approved, [PRICED]);
        let (from, into) = if confirmed_in_target {
            (&atlas, &acme)
        } else {
            (&acme, &atlas)
        };
        merge_projects(&db, from, into).unwrap();
        let after = told(&db, into, now + 2);
        assert!(after.approved.is_empty(), "{after:?}");
        assert_eq!((after.held.len(), after.counted), (1, 0), "{after:?}");
        assert_eq!(after.open, [PRICING]);
    }
}

/// The list has the task twice, once with another status.
#[test]
fn a_repeated_row_with_another_status_counts_against_the_confirmation() {
    for (id, second, doubted) in [
        ("", "Blocked", true),
        ("ACM-1", "Blocked", true),
        ("", "In progress", false),
        ("", "", false),
        ("", "Done", false),
    ] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let acme = create_project(&db, "Acme", None).unwrap().id;
        finish(&db, &acme, "Plan", &[listed(PRICING, id)], now);
        let rows = ["In progress", second].map(|status| with_status(PRICING, id, status));
        let preview = tasks::preview(&db, &acme, "Plan", &rows).unwrap();
        assert_eq!(preview.rows[1].matched, tasks::RowMatch::Duplicate);
        assert!(preview.rows[1].candidates.is_empty());
        tasks::import(&db, &acme, "Plan", &rows, now + 10).unwrap();
        let name = if id.is_empty() {
            PRICING.to_string()
        } else {
            format!("{PRICING} ({id})")
        };
        let after = told(&db, &acme, now + 11);
        if !doubted {
            after.assert_holds(&name, (1, 1));
            continue;
        }
        after.assert_doubted();
        assert!(!after.asked[0].contains("Blocked"), "{after:?}");
        holds_still(&db, &acme, true, now + 20);
        told(&db, &acme, now + 21).assert_holds(&name, (1, 1));
    }
}

/// Nobody can read "Icebox 7", so nothing disagrees, but it is asked about.
/// The user's word then counts until the list says something else.
#[test]
fn an_unreadable_status_can_be_answered() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    let task = "Pricing draft (ACM-1)";
    relist(&db, &acme, PRICING, "Icebox 7", now + 10);
    let unread = |at: i64| {
        let told = told(&db, &acme, at);
        assert!(told.approved.is_empty() && !told.doubted, "{told:?}");
        assert_eq!((told.asked.len(), told.held.len()), (1, 1), "{told:?}");
        assert_eq!((told.milestones, told.counted), (Some((0, 1)), 0));
        told
    };
    assert!(unread(now + 11).asked[0].contains("“Icebox 7”"));
    let again = holds_still(&db, &acme, false, now + 20);
    told(&db, &acme, now + 21).assert_holds(task, (1, 1));
    relist(&db, &acme, PRICING, "Icebox 7", now + 30);
    told(&db, &acme, now + 31).assert_holds(task, (1, 1));
    review::undo(&db, &again, now + 32).unwrap();
    unread(now + 33);
    let dismissed = recheck(&db, &acme, Decision::Dismissed, now + 40);
    let quiet = told(&db, &acme, now + 41);
    assert!(quiet.approved.is_empty() && quiet.asked.is_empty());
    review::undo(&db, &dismissed, now + 42).unwrap();
    holds_still(&db, &acme, true, now + 50);
    relist(&db, &acme, PRICING, "Icebox 8", now + 60);
    unread(now + 61);
    // Gone from the list or with it, the question remains.
    tasks::import(&db, &acme, "Plan", &[listed("Logo", "ACM-7")], now + 70).unwrap();
    let missing = told(&db, &acme, now + 71);
    assert!(missing.approved.is_empty(), "{missing:?}");
    assert_eq!(missing.asked.len(), 1);
    tasks::remove(&db, &acme, "Plan").unwrap();
    told(&db, &acme, now + 72).assert_doubted();
    holds_still(&db, &acme, true, now + 80);
    assert_eq!(told(&db, &acme, now + 81).approved, [PRICED]);
    // Imported once more it is another task, known only by its name.
    relist(&db, &acme, PRICING, "Icebox 7", now + 90);
    unread(now + 91);
    tasks::remove(&db, &acme, "Plan").unwrap();
    told(&db, &acme, now + 92).assert_doubted();
}

/// One "it still holds" is enough, whatever else was in doubt.
#[test]
fn an_unreadable_status_is_settled_along_with_another_doubt() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    relist(&db, &acme, PRICING, "Icebox 7", now + 10);
    disagree(&db, Says::Agent, now + 20);
    told(&db, &acme, now + 21).assert_doubted();
    holds_still(&db, &acme, false, now + 30);
    told(&db, &acme, now + 31).assert_holds("Pricing draft (ACM-1)", (1, 1));
}

/// An outcome without a task of its own, and one of its name in a state
/// nobody can read.
#[test]
fn an_unreadable_task_found_by_its_name_can_be_answered_too() {
    for imported in [-2 * HOUR, 10] {
        let db = Database::in_memory().unwrap();
        let now = chrono::Utc::now().timestamp();
        let acme = guessed(&db, now);
        let rows = [with_status(PRICING, "ACM-1", "Icebox 7")];
        let import = |at: i64| tasks::import(&db, &acme, "Plan", &rows, at).unwrap();
        if imported < 0 {
            import(now + imported);
        }
        confirm_guess(&db, &acme, &[], now);
        if imported > 0 {
            import(now + imported);
        }
        let asked = told(&db, &acme, now + 11);
        assert!(asked.approved.is_empty(), "{asked:?}");
        assert_eq!((asked.asked.len(), asked.held.len()), (1, 1), "{asked:?}");
        holds_still(&db, &acme, true, now + 20);
        told(&db, &acme, now + 21).assert_holds("Pricing draft (ACM-1)", (1, 1));
    }
}

/// What the user removed is not kept in memory until the next view either.
#[test]
fn removed_words_leave_the_kept_view_at_once() {
    type Remove = fn(&Database, &str, &str);
    let ways: [Remove; 3] = [
        |db, acme, _| tasks::remove(db, acme, "Plan").unwrap(),
        |db, _, report| {
            memory_store::delete_agent_report(db, report).unwrap();
        },
        |db, _, _| {
            let action = memory_store::UserAction::Forget;
            act(db, &noted(db), action, chrono::Utc::now().timestamp());
        },
    ];
    for remove in ways {
        let db = Database::in_memory().unwrap();
        let (acme, now) = confirmed(&db, "In progress");
        let report = disagree(&db, Says::Agent, now + 10);
        let view =
            std::sync::Arc::downgrade(&overview::shared(&db, PeriodKey::Week, now + 11).unwrap());
        assert!(view.upgrade().is_some());
        remove(&db, &acme, &report);
        assert!(view.upgrade().is_none());
    }
}

/// The other project's answer in the same words was not given about this
/// doubt: after a merge the user is still asked, once.
#[test]
fn a_merge_does_not_answer_a_doubt_with_the_other_projects_confirmation() {
    for how in ["reported", "deleted", "dismissed"] {
        for other in ["the same task", "another task"] {
            for into_acme in [true, false] {
                let case = format!("{how}, {other}, into Acme: {into_acme}");
                let db = Database::in_memory().unwrap();
                let (acme, now) = confirmed(&db, "In progress");
                let id = disagree(&db, Says::Agent, now + 10);
                told(&db, &acme, now + 11).assert_doubted();
                match how {
                    "deleted" => {
                        memory_store::delete_agent_report(&db, &id).unwrap();
                    }
                    "dismissed" => {
                        recheck(&db, &acme, Decision::Dismissed, now + 12);
                    }
                    _ => {}
                }
                let atlas = create_project(&db, "Atlas", None).unwrap().id;
                let theirs = if other == "the same task" {
                    let rows = [with_status(PRICING, "ATL-1", "In progress")];
                    finish(&db, &atlas, "Atlas list", &rows, now + 20)
                } else {
                    finish_as(&db, &atlas, "Checkout", PRICED, now + 20)
                };
                let (from, into) = if into_acme {
                    (&atlas, &acme)
                } else {
                    (&acme, &atlas)
                };
                merge_projects(&db, from, into).unwrap();
                let asked = || {
                    let brief = brief(&db, into, true, now + 31);
                    let detail = overview::detail(&db, into, PeriodKey::Week, now + 31).unwrap();
                    let again =
                        |it: &&review::ReviewCandidate| it.kind == review::CandidateKind::Recheck;
                    assert_eq!(detail.reviews.iter().filter(again).count(), 1, "{case}");
                    let done = detail.project.milestones.map(|count| count.done);
                    (brief.approved.len(), done)
                };
                assert_eq!(asked(), (0, Some(0)), "{case}");
                // Without the other answer the doubt is what it was. The
                // project that was merged has the newer answer: it goes first.
                let undone = review::undo(&db, &theirs, now + 32);
                assert!(undone.is_ok() == into_acme, "{case}: {undone:?}");
                assert_eq!(asked().0, 0, "{case}");
            }
        }
    }
    // One answer is enough.
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    disagree(&db, Says::Agent, now + 10);
    let atlas = create_project(&db, "Atlas", None).unwrap().id;
    finish_as(&db, &atlas, "Checkout", PRICED, now + 20);
    merge_projects(&db, &atlas, &acme).unwrap();
    holds_still(&db, &acme, true, now + 40);
    let detail = overview::detail(&db, &acme, PeriodKey::Week, now + 41).unwrap();
    assert!(detail
        .reviews
        .iter()
        .all(|asked| asked.kind != review::CandidateKind::Recheck));
    assert_eq!(brief(&db, &acme, true, now + 41).approved.len(), 1);
}

/// An answer given before the doubt says nothing about it either way: the
/// merge leaves no trace that resolving the blocker would not clear.
#[test]
fn a_merge_with_an_older_answer_leaves_the_doubt_as_it_is() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    let atlas = create_project(&db, "Atlas", None).unwrap().id;
    finish_as(&db, &atlas, "Checkout", PRICED, now + 5);
    disagree(&db, Says::Agent, now + 10);
    merge_projects(&db, &atlas, &acme).unwrap();
    assert!(!kept(&db).1);
    let resolved = memory_store::UserAction::Resolve;
    act(&db, &noted(&db), resolved, now + 20);
    assert_eq!(brief(&db, &acme, true, now + 21).approved.len(), 1);
}

/// A dismissal was about what could be read then. Once that is gone, the
/// user is asked one last time, or nothing could ever settle it.
#[test]
fn a_dismissed_doubt_is_asked_about_once_more_when_its_source_goes() {
    for (says, how) in [
        (Says::Agent, "expired"),
        (Says::Agent, "deleted"),
        (Says::User, "forgotten"),
        (Says::User, "resolved"),
    ] {
        let db = Database::in_memory().unwrap();
        let (acme, now) = confirmed(&db, "In progress");
        let id = disagree(&db, says, now + 10);
        recheck(&db, &acme, Decision::Dismissed, now + 20);
        assert!(told(&db, &acme, now + 21).asked.is_empty());
        match how {
            "expired" => expire(&db, now),
            "deleted" => {
                memory_store::delete_agent_report(&db, &id).unwrap();
            }
            "forgotten" => act(&db, &noted(&db), memory_store::UserAction::Forget, now + 21),
            _ => {
                act(
                    &db,
                    &noted(&db),
                    memory_store::UserAction::Resolve,
                    now + 21,
                );
                told(&db, &acme, now + 22).assert_holds("Pricing draft (ACM-1)", (1, 1));
                continue;
            }
        }
        told(&db, &acme, now + 22).assert_doubted();
        // Dismissed again it stays quiet, and is still not proposed.
        let dismissed = recheck(&db, &acme, Decision::Dismissed, now + 23);
        let quiet = told(&db, &acme, now + 24);
        assert!(quiet.asked.is_empty() && quiet.approved.is_empty());
        review::undo(&db, &dismissed, now + 25).unwrap();
        holds_still(&db, &acme, true, now + 26);
        told(&db, &acme, now + 27).assert_holds("Pricing draft (ACM-1)", (1, 1));
    }
}

/// Said in two reports, it is still said when one of them goes. The user
/// can then resolve it as if there had only been the other.
#[test]
fn resolving_a_blocker_settles_it_after_one_of_its_reports_is_gone() {
    for gone in [0, 1] {
        let db = Database::in_memory().unwrap();
        let (acme, now) = confirmed(&db, "In progress");
        let reports = [10, 20].map(|at| {
            let says = agent_report(&[FAILED], &[]);
            review::tests::agent_says(&db, &at.to_string(), says, now + at)
        });
        memory_store::delete_agent_report(&db, &reports[gone]).unwrap();
        told(&db, &acme, now + 21).assert_doubted();
        let resolved = memory_store::UserAction::Resolve;
        act(&db, &noted(&db), resolved, now + 30);
        told(&db, &acme, now + 31).assert_holds("Pricing draft (ACM-1)", (1, 1));
    }
    // Confirmed again between the two, the older one no longer disagrees.
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    let says = || agent_report(&[FAILED], &[]);
    review::tests::agent_says(&db, "1", says(), now + 10);
    holds_still(&db, &acme, true, now + 15);
    let newer = review::tests::agent_says(&db, "2", says(), now + 20);
    told(&db, &acme, now + 21).assert_doubted();
    memory_store::delete_agent_report(&db, &newer).unwrap();
    told(&db, &acme, now + 22).assert_doubted();
}

/// Ticked in the list but left open as a question of the very name: held
/// back in the hand-off, so not counted as done anywhere else.
#[test]
fn a_ticked_task_does_not_count_while_a_question_of_its_name_is_open() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    let kind = memory_store::MemoryKind::OpenQuestion;
    let question = memory_store::add_user_item(&db, "Acme", kind, PRICING, now - 9 * HOUR)
        .unwrap()
        .id;
    let event = focus(&db, "Figma", "Acme Logo", now - HOUR, 5 * MINUTE);
    review::tests::guess(&db, "completed", PRICED, event, now - HOUR);
    relist(&db, &acme, PRICING, "In progress", now - 2 * HOUR);
    // The task is ticked, the question of the same name is not.
    let task = |open: &review::Closable| open.id.starts_with("task:");
    review::tests::confirm_guess(&db, &acme, PRICED, None, task, now);
    let held = told(&db, &acme, now + 1);
    assert!(held.approved.is_empty() && !held.doubted, "{held:?}");
    assert_eq!(held.held.len(), 1);
    assert_eq!((held.counted, held.milestones), (0, Some((0, 1))));
    assert!(held.closed.is_empty(), "{held:?}");
    act(&db, &question, memory_store::UserAction::Resolve, now + 2);
    told(&db, &acme, now + 3).assert_holds("Pricing draft (ACM-1)", (1, 1));
}

/// A report about the outcome does not turn a task the user left open into
/// a finished one: "it still holds" leaves that choice to them.
#[test]
fn it_still_holds_leaves_a_task_open_that_was_left_open() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    finish_unticked(&db, &acme, now);
    disagree(&db, Says::Agent, now + 10);
    let asked = overview::detail(&db, &acme, PeriodKey::Week, now + 11)
        .unwrap()
        .reviews
        .remove(0);
    let task = asked
        .closes
        .iter()
        .find(|open| open.id.starts_with("task:"))
        .unwrap();
    assert!(!task.same_task, "{asked:?}");
    let again = holds_still(&db, &acme, true, now + 20);
    let left = told(&db, &acme, now + 21);
    assert_eq!((left.approved.len(), left.asked.len()), (0, 0), "{left:?}");
    assert!(left.open.contains(&PRICING.to_string()), "{left:?}");

    // Ticked this time, it is done.
    review::undo(&db, &again, now + 22).unwrap();
    let answer = ReviewAnswer {
        close: vec![task.id.clone()],
        ..unticked()
    };
    review::answer(&db, &asked.id, &answer, now + 23).unwrap();
    told(&db, &acme, now + 24).assert_holds("Pricing draft (ACM-1)", (1, 1));

    // One that was ticked before follows from the answer.
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    disagree(&db, Says::Agent, now + 10);
    let asked = overview::detail(&db, &acme, PeriodKey::Week, now + 11)
        .unwrap()
        .reviews
        .remove(0);
    assert!(asked.closes.iter().any(|open| open.same_task));

    // Also after the list changed, answered twice and sent without a tick.
    for (step, status) in [(20, Some("Reopened")), (30, None)] {
        match status {
            Some(status) => relist(&db, &acme, PRICING, status, now + step),
            None => {
                review::tests::agent_says(&db, "2", agent_report(&[FAILED], &[]), now + step);
            }
        }
        told(&db, &acme, now + step + 1).assert_doubted();
        holds_still(&db, &acme, false, now + step + 2);
        told(&db, &acme, now + step + 3).assert_holds("Pricing draft (ACM-1)", (1, 1));
    }
}

/// However many hidden reports say it, that is one question: which of them
/// it was may not be said, so one dismissal is enough.
#[test]
fn hidden_copies_of_a_report_are_one_question() {
    let db = Database::in_memory().unwrap();
    let (acme, now) = confirmed(&db, "In progress");
    for at in 10..13 {
        let says = agent_report(&[FAILED], &[]);
        review::tests::agent_says(&db, &at.to_string(), says, now + at);
    }
    exclude(&db, true);
    told(&db, &acme, now + 20).assert_doubted();
    recheck(&db, &acme, Decision::Dismissed, now + 21);
    let quiet = |at| {
        let quiet = told(&db, &acme, at);
        assert!(quiet.asked.is_empty() && quiet.approved.is_empty());
    };
    quiet(now + 22);
    // Purged, it is still what the user dismissed.
    let rules = exclude(&db, true);
    db.purge_excluded_data(&rules).unwrap();
    quiet(now + 23);
}

/// Two lists have the task and the user picked neither. A later doubt does
/// not pick for them: both keep their box, and a yes alone closes none.
#[test]
fn it_still_holds_does_not_choose_between_two_lists() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = guessed(&db, now);
    for (list, id) in [("Plan", "ACM-1"), ("Board", "B-1")] {
        let rows = [with_status(PRICING, id, "In progress")];
        tasks::import(&db, &acme, list, &rows, now - 2 * HOUR).unwrap();
    }
    confirm_guess(&db, &acme, &[], now);
    disagree(&db, Says::Agent, now + 10);
    let asked = overview::detail(&db, &acme, PeriodKey::Week, now + 11)
        .unwrap()
        .reviews
        .remove(0);
    assert!(asked.closes.iter().all(|open| !open.same_task), "{asked:?}");
    holds_still(&db, &acme, true, now + 20);
    let after = told(&db, &acme, now + 21);
    assert_eq!((after.approved.len(), after.counted), (0, 0), "{after:?}");
}

/// A page of a game store as browser history has it: an instant.
fn visit(db: &Database, title: &str, url: &str, at: i64) -> i64 {
    let id = focus(db, "Google Chrome", title, at, 0);
    db.conn()
        .execute(
            "UPDATE activity_events SET source='chrome_history',page_title=?2,url=?3,
               browser_profile_id='Default' WHERE id=?1",
            rusqlite::params![id, title, url],
        )
        .unwrap();
    id
}

/// Time on a linked site is the project's once: the window's, not the
/// visit's. Refreshing as it comes in, and matching everything again, agree.
#[test]
fn time_on_a_linked_site_counts_once_and_follows_its_page() {
    let db = Database::in_memory().unwrap();
    let now = chrono::Utc::now().timestamp();
    let acme = create_project(&db, "Acme", None).unwrap().id;
    crate::project_registry::add_association(
        &db,
        &acme,
        "domain",
        "store.steampowered.com",
        "include",
    )
    .unwrap();
    let start = now - 4 * HOUR;
    let window = |title: &str, minute: i64, minutes: i64| {
        let title = format!("{title} - Google Chrome");
        focus(
            &db,
            "Google Chrome",
            &title,
            start + minute * MINUTE,
            minutes * MINUTE,
        )
    };
    let page = "https://store.steampowered.com/spring";
    let shown = visit(&db, "Spring collection", page, start);
    window("Spring collection", 1, 9);
    window("Weather", 10, 5);
    // The page was opened long before this window.
    window("Spring collection", 60, 7);
    let measured = || {
        let loaded = overview::load(&db, PeriodKey::Week, now).unwrap();
        let acme = row(&loaded, &acme).seconds / MINUTE;
        (acme, loaded.totals.unassigned_seconds / MINUTE)
    };
    let stored = || {
        let conn = db.conn();
        let mut statement = conn
            .prepare("SELECT session_id,event_id,attribution FROM work_session_events ORDER BY 1,2")
            .unwrap();
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap();
        rows.collect::<Result<Vec<(String, i64, String)>, _>>()
            .unwrap()
    };
    let rebuilt = || {
        db.conn()
            .execute(
                "DELETE FROM intelligence_state WHERE key='sessions_watermark'",
                [],
            )
            .unwrap();
        crate::intelligence::refresh_sessions(&db, now).unwrap();
        stored()
    };
    assert_eq!(measured(), (9, 12));

    // A window first, and only then the page it shows.
    window("Autumn collection", 100, 11);
    assert_eq!(measured(), (9, 23));
    visit(
        &db,
        "Autumn collection",
        "https://store.steampowered.com/autumn",
        start + 101 * MINUTE,
    );
    assert_eq!(measured(), (20, 12));
    let refreshed = stored();
    assert_eq!(refreshed, rebuilt());

    // What was summarized stays so when the matching rules get a new version.
    db.conn()
        .execute_batch(
            "UPDATE work_sessions SET summary_status='done',summary_json='{}';
             UPDATE intelligence_state SET value=json_set(value,'$.version',4)
             WHERE key='sessions_watermark';",
        )
        .unwrap();
    let again = crate::intelligence::refresh_sessions(&db, now).unwrap();
    assert!(again.full && again.updated == 0 && again.inserted == 0);
    let waiting = "SELECT COUNT(*) FROM work_sessions WHERE summary_status<>'done'";
    let waiting: i64 = db.conn().query_row(waiting, [], |row| row.get(0)).unwrap();
    assert_eq!(waiting, 0);

    // Without its page, nothing says any more what the window was.
    db.conn()
        .execute("DELETE FROM activity_events WHERE id=?1", [shown])
        .unwrap();
    crate::intelligence::reconcile(&db.conn()).unwrap();
    db.progress().forget();
    assert_eq!(measured(), (11, 21));
    let refreshed = stored();
    assert_eq!(refreshed, rebuilt());
}
