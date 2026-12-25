//! Opt-in local-only diagnostics. Panic payloads, source locations and raw
//! activity never enter a report. No transport is provided except opening a
//! mail compose window with a report the user has reviewed.
use crate::{
    db::Database,
    error::{AppError, AppResult},
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

static CRASH_ENABLED: AtomicBool = AtomicBool::new(false);
const PERIOD_SECONDS: i64 = 30 * 86_400;
pub const PRODUCT_EVENTS: &[&str] = &[
    "setup_completed",
    "thread_resumed",
    "thread_context_opened",
    "thread_brief_copied",
    "thread_feedback_helpful",
    "thread_feedback_wrong",
    "thread_feedback_not_now",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiagnosticReport {
    pub version: String,
    pub platform: String,
    pub architecture: String,
    pub period_days: u32,
    pub crashes: Option<u32>,
    pub usage: Option<UsageCounts>,
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UsageCounts {
    setup_completed: u64,
    thread_resumed: u64,
    thread_context_opened: u64,
    thread_brief_copied: u64,
    thread_feedback_helpful: u64,
    thread_feedback_wrong: u64,
    thread_feedback_not_now: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CrashRecord {
    at: i64,
}

pub fn set_crash_enabled(enabled: bool) {
    CRASH_ENABLED.store(enabled, Ordering::Release);
}
pub fn install(data_dir: PathBuf, enabled: bool) {
    set_crash_enabled(enabled);
    let directory = data_dir.join("diagnostics");
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if CRASH_ENABLED.load(Ordering::Acquire) {
            let _ = save_crash(&directory, Utc::now().timestamp());
        }
        // Preserve the existing local debugger/console behavior. No panic
        // description, source location or backtrace is stored by this hook.
        previous(info);
    }));
}
fn save_crash(directory: &Path, at: i64) -> AppResult<()> {
    fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(directory.join(format!("crash-{}.json", uuid::Uuid::new_v4())))?;
    serde_json::to_writer(&mut file, &CrashRecord { at })?;
    file.sync_all()?;
    Ok(())
}
fn crash_count(directory: &Path, now: i64) -> AppResult<u32> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error.into()),
    };
    let count = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_name().to_string_lossy().starts_with("crash-")
                && entry.file_type().is_ok_and(|kind| kind.is_file())
        })
        .filter_map(|entry| {
            if entry.metadata().ok()?.len() > 256 {
                return None;
            }
            serde_json::from_slice::<CrashRecord>(&fs::read(entry.path()).ok()?).ok()
        })
        .filter(|crash| crash.at >= now - PERIOD_SECONDS && crash.at <= now)
        .count();
    Ok(count.min(u32::MAX as usize) as u32)
}

pub fn report(db: &Database, directory: &Path, now: i64) -> AppResult<DiagnosticReport> {
    let settings = db.settings()?;
    if !settings.crash_reporting_enabled && !settings.usage_reporting_enabled {
        return Err(AppError::InvalidInput(
            "Enable local diagnostics before reviewing a report.".into(),
        ));
    }
    let crashes = settings
        .crash_reporting_enabled
        .then(|| crash_count(directory, now))
        .transpose()?;
    let usage = if settings.usage_reporting_enabled {
        let from = settings
            .usage_reporting_started_at
            .unwrap_or(now)
            .max(now - PERIOD_SECONDS);
        let conn = db.conn();
        let mut stmt=conn.prepare("SELECT event_type,COUNT(*) FROM product_events WHERE occurred_at>=?1 AND occurred_at<=?2 GROUP BY event_type")?;
        let mut counts = UsageCounts::default();
        for row in stmt.query_map([from, now], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?))
        })? {
            let (kind, count) = row?;
            match kind.as_str() {
                "setup_completed" => counts.setup_completed = count,
                "thread_resumed" => counts.thread_resumed = count,
                "thread_context_opened" => counts.thread_context_opened = count,
                "thread_brief_copied" => counts.thread_brief_copied = count,
                "thread_feedback_helpful" => counts.thread_feedback_helpful = count,
                "thread_feedback_wrong" => counts.thread_feedback_wrong = count,
                "thread_feedback_not_now" => counts.thread_feedback_not_now = count,
                _ => {}
            }
        }
        Some(counts)
    } else {
        None
    };
    Ok(DiagnosticReport {
        version: env!("CARGO_PKG_VERSION").into(),
        platform: std::env::consts::OS.into(),
        architecture: std::env::consts::ARCH.into(),
        period_days: 30,
        crashes,
        usage,
    })
}
pub fn directory(db: &Database) -> PathBuf {
    db.path()
        .parent()
        .unwrap_or(Path::new("."))
        .join("diagnostics")
}

/// The address set when the app was built, if any.
pub fn recipient() -> Option<&'static str> {
    usable_address(option_env!("MEMOPRISM_FEEDBACK_EMAIL"))
}
fn usable_address(value: Option<&'static str>) -> Option<&'static str> {
    value.filter(|address| {
        address.matches('@').count() == 1
            && address
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"@._+-".contains(&byte))
    })
}
pub fn mailto(report: Option<&DiagnosticReport>) -> AppResult<String> {
    let subject = if report.is_some() {
        "Memoprism Beta diagnostic report"
    } else {
        "Memoprism Beta feedback"
    };
    let body = if let Some(report) = report {
        if report.version != env!("CARGO_PKG_VERSION")
            || report.platform != std::env::consts::OS
            || report.architecture != std::env::consts::ARCH
            || report.period_days != 30
            || (report.crashes.is_none() && report.usage.is_none())
        {
            return Err(AppError::InvalidInput(
                "Review the current diagnostic report before sharing.".into(),
            ));
        }
        serde_json::to_string_pretty(report)?
    } else {
        String::new()
    };
    let encode = |value: &str| {
        percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
    };
    Ok(format!(
        "mailto:{}?subject={}&body={}",
        recipient().unwrap_or(""),
        encode(subject),
        encode(&body)
    ))
}

pub fn clear(directory: &Path) -> AppResult<()> {
    if !directory.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with("crash-") && entry.file_type()?.is_file()
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_missing_or_malformed_feedback_address_counts_as_none() {
        // An unset GitHub variable arrives as an empty string.
        for value in [
            None,
            Some(""),
            Some("nobody"),
            Some("a@b.example?cc=x@y.example"),
        ] {
            assert_eq!(usable_address(value), None);
        }
        assert_eq!(
            usable_address(Some("hi@app.example")),
            Some("hi@app.example")
        );
    }
    #[test]
    fn diagnostics_off_and_only_allowlisted_aggregate_after_opt_in() {
        let db = Database::in_memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now().timestamp();
        assert!(report(&db, dir.path(), now).is_err());
        db.record_product_event("thread_resumed", Some("private project"), now)
            .unwrap();
        assert_eq!(
            db.conn()
                .query_row("SELECT COUNT(*) FROM product_events", [], |r| r
                    .get::<_, u64>(0))
                .unwrap(),
            0
        );
        db.update_settings(|s| {
            s.crash_reporting_enabled = true;
            s.usage_reporting_enabled = true;
            s.usage_reporting_started_at = Some(now - 10);
            Ok(())
        })
        .unwrap();
        db.record_product_event(
            "thread_resumed",
            Some("https://private.example/secret"),
            now,
        )
        .unwrap();
        save_crash(dir.path(), now).unwrap();
        let report = report(&db, dir.path(), now).unwrap();
        assert_eq!(report.crashes, Some(1));
        assert_eq!(report.usage.unwrap().thread_resumed, 1);
        let serialized = serde_json::to_string(&report).unwrap();
        assert!(!serialized.contains("private"));
        assert!(!serialized.contains("http"));
        let mail = mailto(Some(&report)).unwrap();
        assert!(mail.starts_with("mailto:"));
        assert!(!mail.contains("private"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = fs::read_dir(dir.path()).unwrap().next().unwrap().unwrap();
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        clear(dir.path()).unwrap();
        assert_eq!(crash_count(dir.path(), now).unwrap(), 0);
    }
}
