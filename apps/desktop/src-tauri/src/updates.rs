//! In-app updates: looks for a newer version, and installs it when the user
//! presses the button. The official Tauri updater does the work; it refuses an
//! archive that is not signed for the announced version with the key in
//! `tauri.conf.json`.
//!
//! The request carries nothing about the user or this Mac: no version, ID or
//! activity (docs/privacy-model.md). Debug builds, which includes the
//! click-through test's copy, never make it.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use chrono::Utc;
use serde::Serialize;
use tauri::{ipc::Channel, AppHandle, Emitter, Manager, Runtime, State};
use tauri_plugin_updater::{Error, Update, UpdaterBuilder, UpdaterExt};

use crate::db::Database;

/// Event the UI listens to; the payload is an [`UpdateStatus`].
const UPDATE_STATUS_EVENT: &str = "update-status";
const FIRST_CHECK: Duration = Duration::from_secs(10);
/// How often to see whether a check is due. Short, because a thread's sleep
/// does not count the time the Mac itself sleeps.
const POLL: Duration = Duration::from_secs(10 * 60);
const DAY: i64 = 86_400;
const RETRY: i64 = 3_600;

#[derive(Default)]
pub(crate) struct Updates {
    /// What the last check found, until it is installed.
    found: Mutex<Option<Update>>,
    /// Stays set once an update is in place, until the app restarts.
    installing: AtomicBool,
}

impl Updates {
    pub(crate) fn installing(&self) -> bool {
        self.installing.load(Ordering::Acquire)
    }

    fn found(&self) -> Option<Update> {
        self.found.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateStatus {
    current_version: String,
    available: Option<AvailableUpdate>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AvailableUpdate {
    version: String,
    notes: Option<String>,
}

fn supported() -> bool {
    !cfg!(debug_assertions)
}

fn ensure_supported() -> Result<(), String> {
    if supported() {
        Ok(())
    } else {
        Err("Development copies of Memoprism don't check for updates.".into())
    }
}

fn updater<R: Runtime>(app: &AppHandle<R>) -> UpdaterBuilder {
    app.updater_builder()
        .timeout(Duration::from_secs(20))
        // Tests serve their archive from this Mac, without TLS. The download
        // has no time limit of its own, so one that stops moving has to fail.
        .configure_client(|client| {
            client
                .https_only(!cfg!(test))
                .read_timeout(Duration::from_secs(30))
        })
}

fn status<R: Runtime>(app: &AppHandle<R>) -> UpdateStatus {
    UpdateStatus {
        current_version: app.package_info().version.to_string(),
        available: app
            .state::<Updates>()
            .found()
            .map(|update| AvailableUpdate {
                version: update.version,
                notes: update
                    .body
                    .map(|notes| notes.trim().chars().take(500).collect::<String>())
                    .filter(|notes| !notes.is_empty()),
            }),
    }
}

async fn check<R: Runtime>(app: &AppHandle<R>) -> Result<UpdateStatus, Error> {
    let found = updater(app).build()?.check().await?;
    *app.state::<Updates>()
        .found
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = found;
    Ok(status(app))
}

/// Runs a check when one is due and the user allows it, and returns when the
/// next one is due. A failure stays silent and is tried again sooner.
fn check_if_due<R: Runtime>(app: &AppHandle<R>, db: &Database, now: i64, due: i64) -> i64 {
    let allowed = db
        .settings()
        .is_ok_and(|settings| settings.update_checks_enabled);
    if now < due || !allowed || app.state::<Updates>().installing() {
        return due;
    }
    match tauri::async_runtime::block_on(check(app)) {
        Ok(status) => {
            let _ = app.emit(UPDATE_STATUS_EVENT, status);
            now + DAY
        }
        Err(error) => {
            eprintln!("automatic update check did not complete: {error}");
            now + RETRY
        }
    }
}

/// Independent of the license, so an update also reaches a Mac whose beta
/// access has ended.
pub(crate) fn start_automatic_checks(app: AppHandle, db: Arc<Database>) {
    if !supported() {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(FIRST_CHECK);
        let mut due = 0;
        loop {
            due = check_if_due(&app, &db, Utc::now().timestamp(), due);
            std::thread::sleep(POLL);
        }
    });
}

#[tauri::command]
pub(crate) fn get_update_status(app: AppHandle) -> UpdateStatus {
    status(&app)
}

#[tauri::command]
pub(crate) async fn check_for_updates(app: AppHandle) -> Result<UpdateStatus, String> {
    ensure_supported()?;
    check(&app).await.map_err(|error| {
        eprintln!("update check did not complete: {error}");
        "Couldn't check for updates. Check your connection and try again.".into()
    })
}

/// Downloads, verifies and installs the update that was found, then restarts
/// the way Quit does. Until the verified archive replaces it in one step, the
/// installed app is untouched.
#[tauri::command]
pub(crate) async fn install_update(
    on_progress: Channel<u8>,
    app: AppHandle,
    updates: State<'_, Updates>,
) -> Result<(), String> {
    ensure_supported()?;
    let update = updates
        .found()
        .ok_or("There is no update to install. Check for updates again.")?;
    if updates.installing.swap(true, Ordering::AcqRel) {
        return Err("The update is already being installed.".into());
    }
    let installed = install(update, move |percent| {
        let _ = on_progress.send(percent);
    })
    .await;
    if let Err(error) = installed {
        updates.installing.store(false, Ordering::Release);
        eprintln!("update could not be installed: {error}");
        return Err(install_error(&error));
    }
    app.request_restart();
    Ok(())
}

async fn install(update: Update, mut on_percent: impl FnMut(u8)) -> Result<(), Error> {
    let mut received = 0u64;
    let mut shown = None;
    let archive = update
        .download(
            |chunk, total| {
                received += chunk as u64;
                let percent = total
                    .filter(|total| *total > 0)
                    .map(|total| (received * 100 / total).min(100) as u8);
                if percent != shown {
                    shown = percent;
                    percent.into_iter().for_each(&mut on_percent);
                }
            },
            || {},
        )
        .await?;
    // May wait for an administrator's password, so not on an async thread.
    tauri::async_runtime::spawn_blocking(move || update.install(archive)).await?
}

fn install_error(error: &Error) -> String {
    match error {
        Error::Reqwest(_) | Error::Network(_) => "The update couldn't be downloaded, so nothing has changed. Check your connection and try again.".into(),
        Error::Minisign(_)
        | Error::Base64(_)
        | Error::SignatureUtf8(_)
        | Error::SignedVersionMismatch { .. }
        | Error::MissingSignedVersion => "The update didn't pass its security check, so it wasn't installed. Nothing has changed.".into(),
        Error::PreviousAppNotRestored(path) => format!(
            "The update couldn't be installed. Your copy of Memoprism is now at {}. Move it back to Applications.",
            path.display()
        ),
        _ => "The update couldn't be installed, so nothing has changed. Make sure Memoprism is in your Applications folder, then try again.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        path::PathBuf,
    };
    use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};

    /// A Memoprism.app holding two text files, packed and signed as version
    /// 9.9.9 by `scripts/make-update.sh` with a key made for this and thrown
    /// away since.
    const ARCHIVE: &[u8] = include_bytes!("../tests/update/Memoprism.app.tar.gz");
    const SIGNATURE: &str = include_str!("../tests/update/Memoprism.app.tar.gz.sig");
    const PUBLIC_KEY: &str = include_str!("../tests/update/throwaway.key.pub");

    /// Answers every request with the feed or the archive and keeps what was
    /// asked, headers included.
    struct Site {
        address: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl Site {
        /// Sends only the first `sent` bytes of `archive`, then hangs up.
        fn serve(version: &str, archive: Vec<u8>, sent: usize) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = format!("http://{}", listener.local_addr().unwrap());
            let feed = serde_json::json!({
                "version": version,
                "notes": " Faster search. ",
                "platforms": {"darwin-aarch64": {
                    "url": format!("{address}/Memoprism.app.tar.gz"),
                    "signature": SIGNATURE.trim(),
                }},
            })
            .to_string();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let seen = requests.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.unwrap();
                    let mut request = Vec::new();
                    let mut byte = [0];
                    while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() > 0 {
                        request.push(byte[0]);
                    }
                    let request = String::from_utf8(request).unwrap();
                    let (body, sent) = if request.starts_with("GET /feed ") {
                        (feed.as_bytes(), feed.len())
                    } else {
                        (archive.as_slice(), sent)
                    };
                    seen.lock().unwrap().push(request);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    stream.write_all(head.as_bytes()).unwrap();
                    stream.write_all(&body[..sent]).unwrap();
                }
            });
            Self { address, requests }
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    /// The app without a window, running version 1.0.0, with the updater
    /// settings of `tauri.conf.json` except for the address and the key.
    fn app(site: &Site) -> tauri::App<MockRuntime> {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let mut updater = config["plugins"]["updater"].clone();
        updater["endpoints"] = serde_json::json!([format!("{}/feed", site.address)]);
        updater["pubkey"] = PUBLIC_KEY.trim().into();
        let mut context = mock_context(noop_assets());
        context.package_info_mut().version = "1.0.0".parse().unwrap();
        context
            .config_mut()
            .plugins
            .0
            .insert("updater".into(), updater);
        mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .manage(Updates::default())
            .build(context)
            .unwrap()
    }

    struct Installed {
        folder: tempfile::TempDir,
    }

    impl Installed {
        fn old_version() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let installed = Self { folder };
            std::fs::create_dir_all(installed.binary().parent().unwrap()).unwrap();
            std::fs::write(installed.binary(), "old version").unwrap();
            installed
        }

        fn binary(&self) -> PathBuf {
            self.folder
                .path()
                .join("Memoprism.app/Contents/MacOS/memoprism-desktop")
        }

        fn content(&self) -> String {
            std::fs::read_to_string(self.binary()).unwrap()
        }
    }

    /// What pressing the button does, short of restarting.
    fn update(site: &Site, installed: &Installed) -> Result<Vec<u8>, Error> {
        let app = app(site);
        tauri::async_runtime::block_on(async {
            let found = updater(app.handle())
                .executable_path(installed.binary())
                .build()?
                .check()
                .await?
                .expect("an update");
            let mut percents = Vec::new();
            install(found, |percent| percents.push(percent)).await?;
            Ok(percents)
        })
    }

    #[test]
    fn a_signed_update_replaces_the_app() {
        let site = Site::serve("9.9.9", ARCHIVE.to_vec(), ARCHIVE.len());
        let installed = Installed::old_version();
        let percents = update(&site, &installed).unwrap();
        assert_eq!(percents.last(), Some(&100));
        assert_eq!(installed.content(), "new version\n");
        // Nothing of the old bundle or the unpacking is left beside it.
        let beside = std::fs::read_dir(installed.folder.path()).unwrap().count();
        assert_eq!(beside, 1);
    }

    #[test]
    fn a_changed_archive_is_refused_and_the_old_app_stays() {
        let mut archive = ARCHIVE.to_vec();
        let middle = archive.len() / 2;
        archive[middle] ^= 1;
        let site = Site::serve("9.9.9", archive, ARCHIVE.len());
        let installed = Installed::old_version();
        let error = update(&site, &installed).unwrap_err();
        assert!(matches!(error, Error::Minisign(_)), "{error}");
        assert!(install_error(&error).contains("security check"));
        assert_eq!(installed.content(), "old version");
    }

    #[test]
    fn an_interrupted_download_leaves_the_old_app() {
        let site = Site::serve("9.9.9", ARCHIVE.to_vec(), ARCHIVE.len() / 2);
        let installed = Installed::old_version();
        let error = update(&site, &installed).unwrap_err();
        assert!(install_error(&error).contains("couldn't be downloaded"));
        assert_eq!(installed.content(), "old version");
    }

    #[test]
    fn older_and_equal_versions_are_never_offered() {
        for version in ["0.9.0", "1.0.0", "1.0.0-beta.1"] {
            let site = Site::serve(version, ARCHIVE.to_vec(), ARCHIVE.len());
            let app = app(&site);
            let status = tauri::async_runtime::block_on(check(app.handle())).unwrap();
            assert!(status.available.is_none(), "{version}");
        }
    }

    /// The feed itself is not signed. One that announces a new version but
    /// points at another, validly signed release would be a downgrade.
    #[test]
    fn a_feed_cannot_pass_one_release_off_as_another() {
        let site = Site::serve("10.0.0", ARCHIVE.to_vec(), ARCHIVE.len());
        let installed = Installed::old_version();
        let error = update(&site, &installed).unwrap_err();
        assert!(
            matches!(error, Error::SignedVersionMismatch { .. }),
            "{error}"
        );
        assert_eq!(installed.content(), "old version");
    }

    #[test]
    fn a_check_says_nothing_about_the_user_or_the_mac() {
        let site = Site::serve("9.9.9", ARCHIVE.to_vec(), ARCHIVE.len());
        let app = app(&site);
        let status = tauri::async_runtime::block_on(check(app.handle())).unwrap();
        assert_eq!(status.current_version, "1.0.0");
        let found = status.available.unwrap();
        assert_eq!(found.version, "9.9.9");
        assert_eq!(found.notes.as_deref(), Some("Faster search."));

        let requests = site.requests();
        assert_eq!(requests.len(), 1, "looking does not download");
        let mut lines = requests[0].trim_end().lines();
        assert_eq!(lines.next(), Some("GET /feed HTTP/1.1"));
        for header in lines {
            let (name, value) = header.split_once(": ").unwrap();
            match name {
                "host" => assert!(site.address.ends_with(value)),
                "accept" => assert_eq!(value, "application/json"),
                "user-agent" => assert!(value.starts_with("tauri-plugin-updater/"), "{value}"),
                _ => panic!("unexpected header {header}"),
            }
        }
    }

    #[test]
    fn automatic_checks_run_daily_and_only_while_allowed() {
        let site = Site::serve("9.9.9", ARCHIVE.to_vec(), ARCHIVE.len());
        let app = app(&site);
        let db = Database::in_memory().unwrap();
        let allow = |allowed| {
            db.update_settings(|settings| {
                settings.update_checks_enabled = allowed;
                Ok(())
            })
            .unwrap()
        };
        assert!(
            db.settings().unwrap().update_checks_enabled,
            "on by default"
        );
        allow(false);
        assert_eq!(check_if_due(app.handle(), &db, 1_000, 0), 0);
        assert!(site.requests().is_empty());
        allow(true);
        let due = check_if_due(app.handle(), &db, 1_000, 0);
        assert_eq!(due, 1_000 + DAY);
        assert_eq!(check_if_due(app.handle(), &db, due - 1, due), due);
        assert_eq!(site.requests().len(), 1);
        assert_eq!(check_if_due(app.handle(), &db, due, due), due + DAY);
        assert_eq!(site.requests().len(), 2);
    }

    #[test]
    fn a_failed_automatic_check_is_silent_and_tried_again_sooner() {
        // Nothing listens on a port that was just given back.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let site = Site {
            address: format!("http://{}", listener.local_addr().unwrap()),
            requests: Default::default(),
        };
        drop(listener);
        let app = app(&site);
        let db = Database::in_memory().unwrap();
        assert_eq!(check_if_due(app.handle(), &db, 1_000, 0), 1_000 + RETRY);
    }

    /// Covers `tauri dev` and the click-through test, which are debug builds.
    #[test]
    #[cfg(debug_assertions)]
    fn debug_builds_never_check() {
        assert!(!supported());
        assert!(ensure_supported().is_err());
    }
}
