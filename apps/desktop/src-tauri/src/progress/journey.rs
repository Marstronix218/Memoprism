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
    assert!(review::candidates(&db, journey.now).unwrap().is_empty());
    tasks::import(&db, &journey.acme, "Client plan", &plan(), journey.now).unwrap();

    let before = journey.load(&db);
    let [candidate] = before.reviews.as_slice() else {
        panic!("one question, got {:?}", before.reviews);
    };
    assert_eq!(candidate.project_id, journey.acme);
    let acme = row(&before, &journey.acme);
    assert_eq!(acme.state.as_ref().unwrap().kind, WorkState::ReviewNeeded);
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

/// Only so many questions are shown, but a doubt past that still counts.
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

    for index in 0..review::MAX_CANDIDATES + 2 {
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
    let later = now + 3 * (review::MAX_CANDIDATES as i64 + 3) * HOUR;
    let shown = overview::load(&db, PeriodKey::Week, later).unwrap().reviews;
    assert_eq!(shown.len(), review::MAX_CANDIDATES);
    assert!(shown.iter().all(|review| review.project_id != acme));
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
