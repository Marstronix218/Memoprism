//! Undo for the few actions that take effect on one click: a No on a
//! suggestion, removing a note, clearing the summary, hiding an inference,
//! correcting recorded time, and revoking, removing or giving a new key to a
//! connected AI app.
//!
//! The action itself is complete and immediate: text leaves the database and
//! an app stops reading before the command returns. What it takes to put it
//! back is held here, in memory only, for [`UNDO_SECONDS`], and is gone when
//! that passes or Memoprism quits. Nothing that serves AI apps reads it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use uuid::Uuid;

use crate::{
    db::Database,
    error::{AppError, AppResult},
    intelligence::personal_facts::{self, Rejected},
    mcp::store::{RemovedClient, ReplacedToken, RevokedClient},
    models::{CorrectionKind, UserCorrection},
    progress::deliverables::{self, TimeUndo},
};

/// How long an action can be taken back. The interface offers it for less.
const UNDO_SECONDS: u64 = 60;

/// What an action removed.
#[derive(Debug, Clone)]
pub(crate) enum Change {
    Correction(UserCorrection),
    Summary(String),
    Inference(String),
    Fact(Rejected),
    Revoked(RevokedClient),
    Removed(RemovedClient),
    Token(ReplacedToken),
    /// Corrected time or an edited deliverable, as it was.
    Time(TimeUndo),
}

#[derive(Clone, Default)]
pub struct UndoStore(Arc<Mutex<HashMap<String, Change>>>);

impl UndoStore {
    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, Change>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Keeps `change` for a short time and returns the id that undoes it.
    pub(crate) fn keep(&self, change: Change) -> String {
        let id = Uuid::new_v4().to_string();
        self.entries().insert(id.clone(), change);
        let (store, expired) = (self.clone(), id.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(UNDO_SECONDS));
            store.entries().remove(&expired);
        });
        id
    }

    /// Each change can be taken back once.
    pub(crate) fn take(&self, id: &str) -> AppResult<Change> {
        self.entries()
            .remove(id)
            .ok_or_else(|| AppError::InvalidInput("It's too late to undo that.".into()))
    }

    /// "Delete everything" forgets these too.
    pub(crate) fn clear(&self) {
        self.entries().clear();
    }
}

/// Puts `change` back. The caller holds the sharing policy lock, so an AI app
/// reads either the state before or the state after.
pub(crate) fn restore(db: &Database, change: &Change, now: i64) -> AppResult<()> {
    match change {
        Change::Correction(correction) if correction.kind == CorrectionKind::Note => {
            db.upsert_correction(correction)
        }
        Change::Correction(correction) => db.upsert_project_correction(correction),
        Change::Summary(summary) => {
            let mut profile = db.profile()?;
            profile.summary.clone_from(summary);
            db.update_latest_profile(&profile)
        }
        Change::Inference(id) => {
            db.update_settings(|settings| {
                settings.suppressed_profile_items.retain(|item| item != id);
                Ok(())
            })?;
            db.sync_project_registry()
        }
        Change::Fact(rejected) => personal_facts::restore_rejected(db, rejected, now),
        Change::Revoked(client) => db.mcp_restore_revoked_client(client),
        Change::Removed(client) => db.mcp_restore_removed_client(client),
        Change::Token(token) => db.mcp_restore_token(token),
        // The next project view matches the sessions again.
        Change::Time(undo) => deliverables::undo_time(db, undo),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_undone_once_and_a_late_one_is_refused() {
        let db = Database::in_memory().unwrap();
        let store = UndoStore::default();
        let note = UserCorrection {
            id: "note".into(),
            subject: "Quiet offices".into(),
            value: "No open plan".into(),
            created_at: 5,
            updated_at: 6,
            ..Default::default()
        };
        db.upsert_correction(&note).unwrap();
        let id = store.keep(Change::Correction(note));
        db.remove_correction("note").unwrap();
        assert!(db.corrections().unwrap().is_empty());

        restore(&db, &store.take(&id).unwrap(), 10).unwrap();
        let notes = db.corrections().unwrap();
        assert_eq!(notes[0].value, "No open plan");
        assert_eq!((notes[0].created_at, notes[0].updated_at), (5, 6));
        assert!(store.take(&id).is_err());

        let id = store.keep(Change::Summary("A summary".into()));
        store.clear();
        assert!(store.take(&id).is_err());
    }

    #[test]
    fn a_hidden_inference_comes_back() {
        let db = Database::in_memory().unwrap();
        db.update_settings(|settings| {
            settings.suppressed_profile_items = vec!["one".into(), "two".into()];
            Ok(())
        })
        .unwrap();
        restore(&db, &Change::Inference("two".into()), 10).unwrap();
        assert_eq!(db.settings().unwrap().suppressed_profile_items, ["one"]);
    }
}
