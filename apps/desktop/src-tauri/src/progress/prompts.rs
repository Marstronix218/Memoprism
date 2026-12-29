//! Which one question the app may bring up by itself: at most two a day,
//! never one the user put off. Every question stays in the review list, and
//! putting one off answers nothing.

use chrono::{Local, TimeZone};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::{
    overview,
    review::{CandidateKind, ReviewCandidate},
    PeriodKey,
};
use crate::{
    db::Database,
    error::{AppError, AppResult},
};

/// `intelligence_state` key of [`Prompts`].
const STATE_KEY: &str = "progress_prompts";
const DAILY: usize = 2;

/// Ids of questions, which are keyed hashes. No words are stored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Prompts {
    /// The local day `ids` were offered on, as "2026-12-28".
    day: String,
    ids: Vec<String>,
    /// Put off, on whatever day.
    hidden: Vec<String>,
}

impl Prompts {
    fn read(conn: &Connection, now: i64) -> AppResult<Self> {
        let stored: Option<String> = conn
            .query_row(
                "SELECT value FROM intelligence_state WHERE key=?1",
                [STATE_KEY],
                |row| row.get(0),
            )
            .optional()?;
        let mut prompts: Self = stored
            .and_then(|stored| serde_json::from_str(&stored).ok())
            .unwrap_or_default();
        let today = Local
            .timestamp_opt(now, 0)
            .earliest()
            .ok_or_else(|| AppError::InvalidInput("The clock could not be read.".into()))?
            .date_naive()
            .to_string();
        if prompts.day != today {
            prompts.day = today;
            prompts.ids.clear();
        }
        Ok(prompts)
    }

    fn write(&mut self, conn: &Connection, reviews: &[ReviewCandidate]) -> AppResult<()> {
        self.hidden
            .retain(|id| reviews.iter().any(|review| review.id == *id));
        conn.execute(
            "INSERT INTO intelligence_state(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![STATE_KEY, serde_json::to_string(self)?],
        )?;
        Ok(())
    }

    fn may_show(&self, review: &ReviewCandidate) -> bool {
        !self.hidden.contains(&review.id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Offer {
    pub review_id: Option<String>,
}

/// The question to bring up now, if any. Asked again on the same day it is
/// the same one until it is answered or put off.
pub(crate) fn offer(db: &Database, now: i64) -> AppResult<Offer> {
    let loaded = overview::shared(db, PeriodKey::Week, now)?;
    let reviews = &loaded.reviews;
    let mut conn = db.conn();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut prompts = Prompts::read(&tx, now)?;
    let offered = reviews
        .iter()
        .find(|review| prompts.ids.contains(&review.id) && prompts.may_show(review));
    if let Some(review) = offered {
        return Ok(Offer {
            review_id: Some(review.id.clone()),
        });
    }
    let next = reviews
        .iter()
        .filter(|review| prompts.may_show(review))
        .min_by_key(|review| review.kind != CandidateKind::Recheck)
        .filter(|_| prompts.ids.len() < DAILY)
        .map(|review| review.id.clone());
    if let Some(id) = &next {
        prompts.ids.push(id.clone());
        prompts.write(&tx, reviews)?;
        tx.commit()?;
    }
    Ok(Offer { review_id: next })
}

/// "Not now". The question stays in the list and what it is about stays
/// withheld; it is only not brought up again.
pub(crate) fn hide(db: &Database, review_id: &str, now: i64) -> AppResult<()> {
    let loaded = overview::shared(db, PeriodKey::Week, now)?;
    let mut conn = db.conn();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut prompts = Prompts::read(&tx, now)?;
    let asked = loaded.reviews.iter().find(|review| review.id == review_id);
    // One answered elsewhere meanwhile is gone anyway.
    if asked.is_some_and(|review| prompts.may_show(review)) {
        prompts.hidden.push(review_id.to_string());
        prompts.write(&tx, &loaded.reviews)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        exclusions::Exclusions,
        progress::{
            review::{self, Decision, ReviewAnswer},
            tasks::{self, TaskRow},
            tests::focus,
        },
        project_registry::create_project,
    };

    const HOUR: i64 = 3_600;
    const DAY: i64 = 24 * HOUR;

    /// Noon yesterday, so that a few hours later is the same day and nothing
    /// is recorded in the future.
    fn noon() -> i64 {
        let today = Local::now().date_naive();
        super::super::period::midnight(&Local, today.pred_opt().unwrap()) + 12 * HOUR
    }

    fn list(db: &Database, project: &str, status: &str, now: i64) {
        let row = TaskRow {
            title: "Homepage draft".into(),
            source_id: Some("T-1".into()),
            status: Some(status.into()),
            ..Default::default()
        };
        tasks::import(db, project, "Plan", &[row], now).unwrap();
    }

    /// A project with a listed task, work on it and then its exported file.
    fn question(db: &Database, name: &str, now: i64) -> String {
        let earlier: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM projects", [], |row| row.get(0))
            .unwrap();
        // One after the other: nobody works on two at once.
        let from = now - (5 + 2 * earlier) * HOUR;
        let project = create_project(db, name, None).unwrap().id;
        list(db, &project, "In progress", now - DAY);
        let window = |what: &str| format!("{name} Homepage draft{what}");
        focus(db, "Figma", &window(" v3"), from, HOUR);
        focus(db, "Preview", &window(".pdf"), from + HOUR, 120);
        project
    }

    fn reviews(db: &Database, now: i64) -> Vec<ReviewCandidate> {
        let shown = overview::load(db, PeriodKey::Week, now).unwrap();
        shown.reviews
    }

    fn offered(db: &Database, now: i64) -> Option<String> {
        offer(db, now).unwrap().review_id
    }

    fn stored(db: &Database) -> Option<String> {
        db.conn()
            .query_row(
                "SELECT value FROM intelligence_state WHERE key=?1",
                [STATE_KEY],
                |row| row.get(0),
            )
            .optional()
            .unwrap()
    }

    fn answer(db: &Database, id: &str, decision: Decision, now: i64) {
        let answer = ReviewAnswer {
            decision,
            ..Default::default()
        };
        review::answer(db, id, &answer, now).unwrap();
    }

    #[test]
    fn at_most_two_questions_a_day_are_brought_up() {
        let folder = tempfile::tempdir().unwrap();
        let open = || Database::open(folder.path().join("memoprism.sqlite3")).unwrap();
        let db = open();
        let now = noon();
        assert_eq!(offered(&db, now), None);
        assert_eq!(stored(&db), None, "nothing to offer, nothing written");
        for name in ["Acme", "Atlas", "Orbit", "Nimbus"] {
            question(&db, name, now);
        }
        let first = offered(&db, now).unwrap();
        assert_eq!(first, reviews(&db, now)[0].id);
        // Asked again it is the same one, without another write.
        let kept = stored(&db);
        let writes = db.conn().total_changes();
        for later in [0, 1, HOUR] {
            assert_eq!(offered(&db, now + later).as_ref(), Some(&first));
        }
        assert_eq!(stored(&db), kept);
        assert_eq!(db.conn().total_changes(), writes);

        hide(&db, &first, now + HOUR).unwrap();
        let second = offered(&db, now + HOUR).unwrap();
        assert_ne!(second, first);
        drop(db);
        let db = open();
        assert_eq!(offered(&db, now + HOUR).as_ref(), Some(&second));
        answer(&db, &second, Decision::Dismissed, now + HOUR);
        let kept = stored(&db);
        assert_eq!(offered(&db, now + HOUR), None, "two is enough for a day");
        assert_eq!(stored(&db), kept);
        // Every other question is still in the list.
        let listed = reviews(&db, now + HOUR);
        assert_eq!(listed.len(), 3);
        assert!(listed.iter().any(|review| review.id == first));

        let third = offered(&db, now + DAY).unwrap();
        assert!(third != first && third != second);
        hide(&db, &third, now + DAY).unwrap();
        let fourth = offered(&db, now + DAY).unwrap();
        hide(&db, &fourth, now + DAY).unwrap();
        // Put off is put off, on every day.
        for days in 1..4 {
            assert_eq!(offered(&db, now + days * DAY), None, "{days}");
        }
        assert_eq!(reviews(&db, now + DAY).len(), 3);
    }

    #[test]
    fn a_doubted_outcome_is_brought_up_first_and_not_now_settles_nothing() {
        let db = Database::in_memory().unwrap();
        let now = noon();
        let acme = question(&db, "Acme", now);
        let id = reviews(&db, now)[0].id.clone();
        answer(&db, &id, Decision::Confirmed, now);
        list(&db, &acme, "Blocked", now + 10);
        question(&db, "Atlas", now);
        let doubt = offered(&db, now + 20).unwrap();
        let withheld = || {
            let listed = reviews(&db, now + 30);
            let kept = listed.iter().find(|review| review.id == doubt).unwrap();
            assert_eq!(
                (kept.kind, &kept.project_id),
                (CandidateKind::Recheck, &acme)
            );
            for include_tasks in [true, false] {
                let request = crate::progress::report::HandoffRequest {
                    project_id: acme.clone(),
                    range: PeriodKey::Week,
                    include_tasks,
                    include_time: false,
                };
                let draft = crate::progress::report::handoff(&db, &request, now + 30).unwrap();
                assert!(draft.approved.is_empty(), "{}", draft.text);
                assert!(!draft.text.contains("mark as done"), "{}", draft.text);
            }
        };
        withheld();
        hide(&db, &doubt, now + 20).unwrap();
        withheld();
        let other = offered(&db, now + 20).unwrap();
        assert_ne!(other, doubt);
        hide(&db, &other, now + 20).unwrap();
        assert_eq!(offered(&db, now + 20), None);
        withheld();
        // In a later range without the work, the disagreement still shows.
        let later = now + 10 * DAY;
        let detail = overview::detail(&db, &acme, PeriodKey::Week, later).unwrap();
        assert!(detail.outcomes.is_empty(), "{:?}", detail.outcomes);
        assert_eq!(detail.confirmed.len(), 1);
        assert!(detail.confirmed[0]
            .source_label
            .contains("something newer disagrees"));
        let known = crate::intelligence::understanding::project_understanding(
            &db,
            &Exclusions::default(),
            &acme,
            later,
            crate::intelligence::understanding::Purpose::Agent,
        )
        .unwrap()
        .unwrap();
        assert!(!known.progress.iter().any(|item| item.item_id.is_some()));
        let doubts = known.uncertainties.iter();
        let doubts = doubts.filter(|text| text.contains("something newer disagrees"));
        assert_eq!(doubts.count(), 1, "{:?}", known.uncertainties);
    }

    #[test]
    fn only_ids_of_current_questions_are_kept_until_everything_is_deleted() {
        let db = Database::in_memory().unwrap();
        let now = noon();
        question(&db, "Acme", now);
        question(&db, "Atlas", now);
        hide(&db, "Acme Homepage draft", now).unwrap();
        assert_eq!(stored(&db), None, "not a question");
        let first = offered(&db, now).unwrap();
        hide(&db, &first, now).unwrap();
        let kept = stored(&db);
        hide(&db, &first, now).unwrap();
        assert_eq!(stored(&db), kept);
        let second = offered(&db, now).unwrap();
        let text = stored(&db).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["ids"], serde_json::json!([first, second]));
        assert_eq!(parsed["hidden"], serde_json::json!([first]));
        assert_eq!(parsed.as_object().unwrap().len(), 3);
        for word in ["acme", "atlas", "homepage", "draft"] {
            assert!(!text.to_lowercase().contains(word), "{text}");
        }
        // Answered, the first needs no remembering.
        answer(&db, &first, Decision::Dismissed, now + 1);
        hide(&db, &second, now + 1).unwrap();
        let text = stored(&db).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["hidden"], serde_json::json!([second]));

        db.delete_all_local_data().unwrap();
        assert_eq!(stored(&db), None);
        assert_eq!(offered(&db, now + 2), None);
        assert_eq!(stored(&db), None);
    }
}
