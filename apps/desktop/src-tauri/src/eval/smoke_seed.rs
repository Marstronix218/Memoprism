//! Synthetic databases for the native smoke test (`docs/testing.md`).
//!
//! `fresh/` holds a current-schema database; `upgrade/` the same data in a
//! user_version 13 database, so opening it runs the v14–v16 migrations and the
//! pre-migration backup. Both contain eval scenario events only (shifted to
//! end shortly before now), a paused capture with collection off, and one
//! approved synthetic MCP agent.

use std::path::Path;

use chrono::Utc;
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};

use crate::{
    db::{Database, MIGRATIONS},
    models::{CorrectionKind, ProfileDocument, UserCorrection},
};

use super::{
    harness,
    scenario::{self, NOW},
};

/// Scenarios without exclusions or pauses, so every event is stored.
const SCENARIOS: [&str; 6] = [
    "dev_bug_investigation",
    "founder_unrelated_projects",
    "decision_reversed",
    "blocker_resolved",
    "researcher_comparing_sources",
    "returning_after_a_week",
];
const LEGACY_VERSION: usize = 13;
pub(super) const AGENT_TOKEN: &str = "memoprism_mcp_smoke-test-token";
pub(super) const AGENT_NAME: &str = "smoke-client";
/// Copied into the legacy database (columns present in both schemas only).
const COPIED_TABLES: [&str; 5] = [
    "settings",
    "activity_events",
    "profile_versions",
    "user_corrections",
    "mcp_clients",
];

fn seed_current(db: &Database, now: i64) {
    let shift = now - 15 * 60 - NOW;
    let scenarios = scenario::load_all().expect("scenarios parse");
    let chosen = scenarios
        .iter()
        .filter(|scenario| SCENARIOS.contains(&scenario.id.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(chosen.len(), SCENARIOS.len());
    db.update_settings(|settings| {
        settings.collection_enabled = false;
        settings.launch_at_login = false;
        settings.legacy_keys_purged = true;
        settings.initial_profile_completed = true;
        Ok(())
    })
    .unwrap();
    let mut events = Vec::new();
    let mut profile_projects = Vec::new();
    let mut added = Vec::new();
    for scenario in &chosen {
        for index in 0..scenario.events.len() {
            let (mut event, _) = harness::activity(scenario, index);
            event.occurred_at += shift;
            event.ended_at = event.ended_at.map(|end| end + shift);
            let fingerprint = format!("smoke:{}:{}", scenario.id, scenario.events[index].id);
            events.push((event, fingerprint));
        }
        profile_projects.extend(scenario.projects.profile.iter().cloned());
        added.extend(scenario.projects.added.iter().cloned());
    }
    profile_projects.dedup();
    assert_eq!(db.insert_events(&events).unwrap(), events.len());
    let profile_at = now - 30 * 86_400;
    let profile = ProfileDocument {
        active_projects: profile_projects,
        updated_at: profile_at,
        ..Default::default()
    };
    db.commit_profile_refresh(&profile, &[], "2026-11-22", "smoke", None)
        .unwrap();
    for (index, name) in added.iter().enumerate() {
        let at = profile_at + index as i64;
        db.upsert_project_correction(&UserCorrection {
            id: format!("smoke-add-{index}"),
            kind: CorrectionKind::ProjectAdd,
            subject: name.clone(),
            target: None,
            value: String::new(),
            created_at: at,
            updated_at: at,
        })
        .unwrap();
    }
    let conn = db.conn();
    conn.execute(
        "INSERT INTO mcp_clients(id,label,kind,status,token_hash,token_hint,token_created_at,
           approved_name,created_at,approved_at)
         VALUES('smoke-agent','Smoke Agent','codex','approved',?1,?2,?3,?4,?3,?3)",
        params![
            format!("{:x}", Sha256::digest(AGENT_TOKEN.as_bytes())),
            &AGENT_TOKEN[AGENT_TOKEN.len() - 4..],
            now - 86_400,
            AGENT_NAME
        ],
    )
    .unwrap();
    for (scope, range) in [
        ("profile", None),
        ("projects", None),
        ("recent_activity", Some("7d")),
        ("search", Some("7d")),
        ("project_updates", None),
    ] {
        conn.execute(
            "INSERT INTO mcp_grants(id,client_id,scope,mode,max_range,source,created_at)
             VALUES(?1,'smoke-agent',?2,'allow',?3,'user',?4)",
            params![format!("smoke-{scope}"), scope, range, now - 86_400],
        )
        .unwrap();
    }
    drop(conn);
    // Last: a paused store refuses event writes.
    db.update_settings(|settings| {
        settings.capture_paused_until = Some(crate::capture::PAUSE_UNTIL_RESUMED);
        settings.capture_paused_at = Some(now);
        Ok(())
    })
    .unwrap();
}

fn columns(conn: &Connection, schema: &str, table: &str) -> Vec<String> {
    let mut statement = conn
        .prepare("SELECT name FROM pragma_table_info(?1, ?2)")
        .unwrap();
    statement
        .query_map([table, schema], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The legacy schema exactly as the first 13 migrations left it, with the
/// current database's rows copied in (grants the old CHECK allows only).
fn build_legacy(current: &Path, legacy: &Path) {
    let conn = Connection::open(legacy).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    for sql in &MIGRATIONS[..LEGACY_VERSION] {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", LEGACY_VERSION)
        .unwrap();
    conn.execute("ATTACH DATABASE ?1 AS src", [current.to_string_lossy()])
        .unwrap();
    for table in COPIED_TABLES.iter().chain(&["mcp_grants"]) {
        let target = columns(&conn, "main", table);
        let shared = columns(&conn, "src", table)
            .into_iter()
            .filter(|column| target.contains(column))
            .collect::<Vec<_>>()
            .join(",");
        let filter = if *table == "mcp_grants" {
            " WHERE scope<>'project_updates'"
        } else {
            ""
        };
        conn.execute(
            &format!("INSERT INTO main.{table}({shared}) SELECT {shared} FROM src.{table}{filter}"),
            [],
        )
        .unwrap();
    }
    conn.execute("DETACH DATABASE src", []).unwrap();
}

/// Writes `fresh/memoprism.sqlite3` and `upgrade/memoprism.sqlite3` under
/// `MEMOPRISM_SMOKE_SEED_DIR`, which must not contain either yet.
#[test]
#[ignore = "writes smoke-test databases into MEMOPRISM_SMOKE_SEED_DIR"]
fn smoke_seed_databases() {
    let root = std::path::PathBuf::from(
        std::env::var("MEMOPRISM_SMOKE_SEED_DIR").expect("set MEMOPRISM_SMOKE_SEED_DIR"),
    );
    assert!(
        root.is_absolute(),
        "MEMOPRISM_SMOKE_SEED_DIR must be absolute"
    );
    let fresh = root.join("fresh/memoprism.sqlite3");
    let upgrade = root.join("upgrade/memoprism.sqlite3");
    for path in [&fresh, &upgrade] {
        assert!(!path.exists(), "{} already exists", path.display());
    }
    std::fs::create_dir_all(upgrade.parent().unwrap()).unwrap();
    let now = Utc::now().timestamp();
    let db = Database::open(&fresh).unwrap();
    seed_current(&db, now);
    db.conn()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    drop(db);
    build_legacy(&fresh, &upgrade);
    println!("seeded {} and {}", fresh.display(), upgrade.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_seed_builds_a_paused_current_and_a_v13_database() {
        let directory = tempfile::tempdir().unwrap();
        let fresh = directory.path().join("fresh.sqlite3");
        let legacy = directory.path().join("legacy.sqlite3");
        let now = Utc::now().timestamp();
        let db = Database::open(&fresh).unwrap();
        seed_current(&db, now);
        let settings = db.settings().unwrap();
        assert!(!crate::capture::capture_allowed(&settings, now));
        assert!(settings.legacy_keys_purged && !settings.launch_at_login);
        drop(db);
        build_legacy(&fresh, &legacy);
        let conn = Connection::open(&legacy).unwrap();
        let version: usize = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, LEGACY_VERSION);
        let grants: i64 = conn
            .query_row("SELECT COUNT(*) FROM mcp_grants", [], |row| row.get(0))
            .unwrap();
        assert_eq!(grants, 4);
        drop(conn);
        let upgraded = Database::open(&legacy).unwrap();
        assert!(!crate::capture::capture_allowed(
            &upgraded.settings().unwrap(),
            now
        ));
        let conn = upgraded.conn();
        let events: i64 = conn
            .query_row("SELECT COUNT(*) FROM activity_events", [], |row| row.get(0))
            .unwrap();
        assert!(events > 50);
        assert!(std::fs::read_dir(directory.path().join("backups"))
            .unwrap()
            .any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("memoprism-v13-")));
    }
}
