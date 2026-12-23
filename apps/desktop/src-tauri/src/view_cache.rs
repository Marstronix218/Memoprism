//! Short-lived cache for computed views (context overview, dashboard).
//!
//! These views rescan up to two weeks of activity and spawn `git` for editor
//! workspaces, so recomputing them on every page visit is what made "Loading
//! local context…" linger. A cached view is reused only while the database is
//! unchanged — any write through Hushprism's connection (captured activity,
//! settings, exclusions, goal reviews, purges) or a commit from another
//! connection invalidates it — and for at most [`VIEW_TTL`], which bounds
//! staleness from the clock (the "today" range) and from the file system.

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::db::Database;
use crate::error::AppResult;

pub(crate) const VIEW_TTL: Duration = Duration::from_secs(20);

/// Identifies the database contents as this process sees them: writes made on
/// Hushprism's own connection, and commits made by any other connection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct DataFingerprint {
    local_changes: u64,
    external_version: i64,
}

pub(crate) fn fingerprint(db: &Database) -> AppResult<DataFingerprint> {
    let conn = db.conn();
    let external_version = conn.query_row("PRAGMA data_version", [], |row| row.get(0))?;
    Ok(DataFingerprint {
        local_changes: conn.total_changes(),
        external_version,
    })
}

struct Entry {
    fingerprint: DataFingerprint,
    computed_at: Instant,
    value: Box<dyn Any + Send>,
}

#[derive(Default)]
pub(crate) struct ViewCache {
    entries: Mutex<HashMap<String, Entry>>,
}

impl ViewCache {
    /// The cached view for `key` when the data is unchanged and it is younger
    /// than `ttl`; otherwise computes, stores and returns a fresh one.
    pub(crate) fn get_or_compute<T: Clone + Send + 'static>(
        &self,
        db: &Database,
        key: &str,
        ttl: Duration,
        compute: impl FnOnce() -> AppResult<T>,
    ) -> AppResult<T> {
        let key = format!("{}\u{0}{key}", db.path().display());
        let before = fingerprint(db)?;
        if let Some(entry) = self.lock().get(&key) {
            if entry.fingerprint == before && entry.computed_at.elapsed() < ttl {
                if let Some(value) = entry.value.downcast_ref::<T>() {
                    return Ok(value.clone());
                }
            }
        }
        let computed_at = Instant::now();
        let value = compute()?;
        // Keyed by the state seen before computing: if anything was written
        // meanwhile the next request recomputes instead of trusting a view
        // that may predate that write.
        self.lock().insert(
            key,
            Entry {
                fingerprint: before,
                computed_at,
                value: Box::new(value.clone()),
            },
        );
        Ok(value)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The process-wide cache the Tauri commands use.
pub(crate) fn views() -> &'static ViewCache {
    static VIEWS: OnceLock<ViewCache> = OnceLock::new();
    VIEWS.get_or_init(ViewCache::default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ActivityEvent, ActivitySource};
    use std::cell::Cell;

    fn event(at: i64) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at + 60),
            duration_seconds: 60,
            app_name: "Code".into(),
            window_title: Some("hushprism".into()),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        }
    }

    #[test]
    fn reuses_a_view_until_data_changes() {
        let db = Database::in_memory().unwrap();
        let cache = ViewCache::default();
        let runs = Cell::new(0);
        let compute = || {
            runs.set(runs.get() + 1);
            Ok(runs.get())
        };
        assert_eq!(
            cache
                .get_or_compute(&db, "context", VIEW_TTL, compute)
                .unwrap(),
            1
        );
        assert_eq!(
            cache
                .get_or_compute(&db, "context", VIEW_TTL, compute)
                .unwrap(),
            1
        );
        assert_eq!(runs.get(), 1);

        db.insert_events(&[(event(1_000), "a".into())]).unwrap();
        assert_eq!(
            cache
                .get_or_compute(&db, "context", VIEW_TTL, compute)
                .unwrap(),
            2
        );

        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Code".into()];
            Ok(())
        })
        .unwrap();
        assert_eq!(
            cache
                .get_or_compute(&db, "context", VIEW_TTL, compute)
                .unwrap(),
            3
        );
        assert_eq!(
            cache
                .get_or_compute(&db, "context", VIEW_TTL, compute)
                .unwrap(),
            3
        );
    }

    #[test]
    fn keys_and_ttl_separate_views() {
        let db = Database::in_memory().unwrap();
        let cache = ViewCache::default();
        assert_eq!(
            cache
                .get_or_compute(&db, "dashboard:today", VIEW_TTL, || Ok("today"))
                .unwrap(),
            "today"
        );
        assert_eq!(
            cache
                .get_or_compute(&db, "dashboard:7d", VIEW_TTL, || Ok("7d"))
                .unwrap(),
            "7d"
        );
        assert_eq!(
            cache
                .get_or_compute(&db, "dashboard:today", VIEW_TTL, || Ok("again"))
                .unwrap(),
            "today"
        );
        assert_eq!(
            cache
                .get_or_compute(&db, "dashboard:today", Duration::ZERO, || Ok("expired"))
                .unwrap(),
            "expired"
        );
    }

    #[test]
    fn a_view_that_writes_while_computing_is_not_trusted_next_time() {
        let db = Database::in_memory().unwrap();
        let cache = ViewCache::default();
        let value = cache
            .get_or_compute(&db, "context", VIEW_TTL, || {
                db.insert_events(&[(event(2_000), "b".into())])?;
                Ok(1)
            })
            .unwrap();
        assert_eq!(value, 1);
        assert_eq!(
            cache
                .get_or_compute(&db, "context", VIEW_TTL, || Ok(2))
                .unwrap(),
            2
        );
        assert_eq!(
            cache
                .get_or_compute(&db, "context", VIEW_TTL, || Ok(3))
                .unwrap(),
            2
        );
    }
}
