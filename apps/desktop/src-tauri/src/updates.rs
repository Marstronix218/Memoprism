//! In-app updates: looks for a newer version, and installs it when the user
//! presses the button. The official Tauri updater does the work; it refuses an
//! archive that is not signed for the announced version with the key in
//! `tauri.conf.json`.
//!
//! The request carries nothing about the user or this Mac: no version, ID or
//! activity (docs/privacy-model.md). Debug builds, which includes the
//! click-through test's copy, never make it.

use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use chrono::Utc;
use serde::Serialize;
use tauri::{ipc::Channel, AppHandle, Emitter, Manager, Runtime};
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
    /// Inside the app to replace, when that isn't this one. Only tests set it.
    executable: Option<PathBuf>,
}

impl Updates {
    pub(crate) fn installing(&self) -> bool {
        self.installing.load(Ordering::Acquire)
    }

    fn executable(&self) -> io::Result<PathBuf> {
        match &self.executable {
            Some(executable) => Ok(executable.clone()),
            None => tauri::utils::platform::current_exe(),
        }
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

fn updater<R: Runtime>(app: &AppHandle<R>) -> Result<UpdaterBuilder, Error> {
    Ok(app
        .updater_builder()
        .executable_path(app.state::<Updates>().executable()?)
        .timeout(Duration::from_secs(20))
        // Tests serve their archive from this Mac, without TLS. The download
        // has no time limit of its own, so one that stops moving has to fail.
        .configure_client(|client| {
            client
                .https_only(!cfg!(test))
                .read_timeout(Duration::from_secs(30))
        }))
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
    let found = updater(app)?.build()?.check().await?;
    *app.state::<Updates>()
        .found
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = found;
    Ok(status(app))
}

/// Runs a check when one is due, the user allows it and has been told of it, and returns when the
/// next one is due. A failure stays silent and is tried again sooner.
fn check_if_due<R: Runtime>(app: &AppHandle<R>, db: &Database, now: i64, due: i64) -> i64 {
    let allowed = db
        .settings()
        .is_ok_and(|settings| settings.update_checks_enabled && settings.update_checks_disclosed);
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

/// Why an update was not installed.
#[derive(Debug)]
enum Failure {
    NothingFound,
    AlreadyInstalling,
    Recheck,
    Withdrawn(String),
    AlreadyReplaced(String),
    Install(Error),
}

impl<E: Into<Error>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self::Install(error.into())
    }
}

impl Failure {
    fn message(&self) -> String {
        match self {
            Self::NothingFound => "There is no update to install. Check for updates again.".into(),
            Self::AlreadyInstalling => "The update is already being installed.".into(),
            Self::Recheck => "Couldn't make sure this version is still offered, so nothing has changed. Check your connection and try again.".into(),
            Self::Withdrawn(version) => format!("Memoprism {version} is no longer offered, so it wasn't installed. Nothing has changed."),
            Self::AlreadyReplaced(version) => format!("Memoprism {version} is already in place of the copy you're using. Quit Memoprism and open it again."),
            Self::Install(error) => install_error(error),
        }
    }
}

/// Installs the update that was found, then restarts the way Quit does.
#[tauri::command]
pub(crate) async fn install_update(on_progress: Channel<u8>, app: AppHandle) -> Result<(), String> {
    ensure_supported()?;
    install_found(&app, move |percent| {
        let _ = on_progress.send(percent);
    })
    .await
    .map_err(|failure| {
        eprintln!("update was not installed: {failure:?}");
        failure.message()
    })?;
    app.request_restart();
    Ok(())
}

async fn install_found<R: Runtime>(
    app: &AppHandle<R>,
    on_percent: impl FnMut(u8),
) -> Result<(), Failure> {
    let updates = app.state::<Updates>();
    let offered = updates.found().ok_or(Failure::NothingFound)?.version;
    if updates.installing.swap(true, Ordering::AcqRel) {
        return Err(Failure::AlreadyInstalling);
    }
    let installed = install(app, offered, on_percent).await;
    if installed.is_err() {
        updates.installing.store(false, Ordering::Release);
    }
    installed
}

/// Asks the feed once more, so a version withdrawn since it was found is not
/// installed. Until the verified archive replaces it in one step, the
/// installed app is untouched.
async fn install<R: Runtime>(
    app: &AppHandle<R>,
    offered: String,
    mut on_percent: impl FnMut(u8),
) -> Result<(), Failure> {
    let status = check(app).await.map_err(|error| {
        eprintln!("the update could not be checked again: {error}");
        Failure::Recheck
    })?;
    let found = app.state::<Updates>().found();
    let Some(update) = found.filter(|update| update.version == offered) else {
        if status.available.is_some() {
            // A newer one took its place: show that, not the old one.
            let _ = app.emit(UPDATE_STATUS_EVENT, status);
        }
        return Err(Failure::Withdrawn(offered));
    };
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
    let executable = app.state::<Updates>().executable()?;
    let running = app.package_info().version.clone();
    // May wait for an administrator's password, so not on an async thread.
    tauri::async_runtime::spawn_blocking(move || {
        // A newer app may have been dragged in since this one started.
        let in_place = installed_version(&executable)?;
        let [_, offered, installed] = [running, update.version.parse()?, in_place.parse()?];
        if offered <= installed {
            return Err(Failure::AlreadyReplaced(in_place));
        }
        Ok(update.install(archive)?)
    })
    .await?
}

/// What the Info.plist of the app around `executable` says now.
fn installed_version(executable: &Path) -> io::Result<String> {
    let contents = executable.ancestors().nth(2).unwrap_or(executable);
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(contents.join("Info.plist"))
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            "the installed app has no readable version",
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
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
        /// What the feed answers; `None` is a 204, "no update".
        feed: Arc<Mutex<Option<String>>>,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl Site {
        /// Sends only the first `sent` bytes of `archive`, then hangs up.
        fn serve(version: &str, archive: Vec<u8>, sent: usize) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = format!("http://{}", listener.local_addr().unwrap());
            let feed = Arc::new(Mutex::new(Some(Self::announce(&address, version))));
            let answer = feed.clone();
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
                    let feed = answer.lock().unwrap().clone();
                    let (status, body, sent) = if !request.starts_with("GET /feed ") {
                        ("200 OK", archive.as_slice(), sent)
                    } else if let Some(feed) = &feed {
                        ("200 OK", feed.as_bytes(), feed.len())
                    } else {
                        ("204 No Content", [].as_slice(), 0)
                    };
                    seen.lock().unwrap().push(request);
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    stream.write_all(head.as_bytes()).unwrap();
                    stream.write_all(&body[..sent]).unwrap();
                }
            });
            Self {
                address,
                feed,
                requests,
            }
        }

        fn announce(address: &str, version: &str) -> String {
            serde_json::json!({
                "version": version,
                "notes": " Faster search. ",
                "platforms": {"darwin-aarch64": {
                    "url": format!("{address}/Memoprism.app.tar.gz"),
                    "signature": SIGNATURE.trim(),
                }},
            })
            .to_string()
        }

        fn answer(&self, feed: Option<String>) {
            *self.feed.lock().unwrap() = feed;
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    /// The app without a window, running version 1.0.0, with the updater
    /// settings of `tauri.conf.json` except for the address and the key.
    fn app(site: &Site) -> tauri::App<MockRuntime> {
        app_at(site, None)
    }

    fn app_at(site: &Site, executable: Option<PathBuf>) -> tauri::App<MockRuntime> {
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
            .manage(Updates {
                executable,
                ..Default::default()
            })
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
            installed.set_version("1.0.0");
            installed
        }

        fn set_version(&self, version: &str) {
            let plist = self.folder.path().join("Memoprism.app/Contents/Info.plist");
            std::fs::write(
                plist,
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"#
                ),
            )
            .unwrap();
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

    /// The app in `installed`, after a check.
    fn checked(site: &Site, installed: &Installed) -> tauri::App<MockRuntime> {
        let app = app_at(site, Some(installed.binary()));
        tauri::async_runtime::block_on(check(app.handle())).unwrap();
        app
    }

    /// What pressing the button does, short of restarting.
    fn press(app: &tauri::App<MockRuntime>) -> Result<Vec<u8>, Failure> {
        let mut percents = Vec::new();
        tauri::async_runtime::block_on(install_found(app.handle(), |percent| {
            percents.push(percent)
        }))?;
        Ok(percents)
    }

    fn update(site: &Site, installed: &Installed) -> Result<Vec<u8>, Failure> {
        press(&checked(site, installed))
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
        assert!(
            matches!(error, Failure::Install(Error::Minisign(_))),
            "{error:?}"
        );
        assert!(error.message().contains("security check"));
        assert_eq!(installed.content(), "old version");
    }

    #[test]
    fn an_interrupted_download_leaves_the_old_app() {
        let site = Site::serve("9.9.9", ARCHIVE.to_vec(), ARCHIVE.len() / 2);
        let installed = Installed::old_version();
        let error = update(&site, &installed).unwrap_err();
        assert!(error.message().contains("couldn't be downloaded"));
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
            matches!(error, Failure::Install(Error::SignedVersionMismatch { .. })),
            "{error:?}"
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

    /// Whether exiting made room for the new version, as it must after an update only.
    #[test]
    fn only_an_exit_after_an_update_hands_over() {
        struct Quiet;
        impl crate::mcp::hub::ApprovalNotifier for Quiet {
            fn request_created(&self, _: &crate::mcp::consent::RequestView) {}
        }
        assert!(include_str!("lib.rs").contains("RunEvent::Exit => on_exit(app),"));
        for updated in [false, true] {
            let folder = tempfile::tempdir().unwrap();
            let socket = folder.path().join("mcp.sock");
            std::fs::write(&socket, "").unwrap();
            let db = Arc::new(Database::in_memory().unwrap());
            let model = Arc::new(crate::model::llama::LlamaServerModel::new(
                crate::model::manifest::default_manifest(),
                crate::model::llama::ModelPaths {
                    models_dir: folder.path().join("models"),
                    logs_dir: folder.path().join("logs"),
                    server_binary: None,
                },
            ));
            let site = Site::serve("9.9.9", Vec::new(), 0);
            let app = app(&site);
            app.manage(crate::McpSocket(socket.clone()));
            app.manage(crate::commands::AppState {
                db: db.clone(),
                model: model.clone(),
                local_model: model,
                runtime: Default::default(),
                refresh_lock: Default::default(),
                prediction_lock: Default::default(),
                mcp: Arc::new(crate::mcp::hub::ConsentHub::new(db, Arc::new(Quiet))),
                mcp_running: true,
                undo: Default::default(),
            });
            app.state::<Updates>()
                .installing
                .store(updated, Ordering::Release);
            crate::on_exit(app.handle());
            assert_eq!(socket.exists(), !updated);
        }
    }

    fn disclosed() -> Database {
        let db = Database::in_memory().unwrap();
        db.update_settings(|settings| {
            settings.update_checks_disclosed = true;
            Ok(())
        })
        .unwrap();
        db
    }

    #[test]
    fn a_new_installation_says_so_before_the_first_automatic_check() {
        let site = Site::serve("9.9.9", ARCHIVE.to_vec(), ARCHIVE.len());
        let app = app(&site);
        let db = Database::in_memory().unwrap();
        assert_eq!(check_if_due(app.handle(), &db, 1_000, 0), 0);
        assert!(site.requests().is_empty());
    }

    #[test]
    fn a_version_withdrawn_since_the_check_is_not_installed() {
        let site = Site::serve("9.9.9", ARCHIVE.to_vec(), ARCHIVE.len());
        let installed = Installed::old_version();
        for (feed, now_offered) in [
            (None, None),
            (
                Some(Site::announce(&site.address, "9.9.10")),
                Some("9.9.10"),
            ),
        ] {
            site.answer(Some(Site::announce(&site.address, "9.9.9")));
            let app = checked(&site, &installed);
            site.answer(feed);
            let error = press(&app).unwrap_err();
            assert!(matches!(error, Failure::Withdrawn(_)), "{error:?}");
            assert!(error
                .message()
                .starts_with("Memoprism 9.9.9 is no longer offered"));
            let found = app.state::<Updates>().found().map(|update| update.version);
            assert_eq!(found.as_deref(), now_offered);
        }
        assert_eq!(installed.content(), "old version");
        assert!(site.requests().iter().all(|r| r.starts_with("GET /feed ")));
    }

    #[test]
    fn nothing_is_installed_when_the_feed_cannot_be_asked_again() {
        let site = Site::serve("9.9.9", ARCHIVE.to_vec(), ARCHIVE.len());
        let installed = Installed::old_version();
        let app = checked(&site, &installed);
        site.answer(Some("unavailable".into()));
        let error = press(&app).unwrap_err();
        assert!(matches!(error, Failure::Recheck), "{error:?}");
        assert_eq!(installed.content(), "old version");
        assert!(
            app.state::<Updates>().found().is_some(),
            "can be tried again"
        );
    }

    #[test]
    fn an_app_replaced_by_hand_meanwhile_is_left_alone() {
        let site = Site::serve("9.9.9", ARCHIVE.to_vec(), ARCHIVE.len());
        let installed = Installed::old_version();
        for version in ["9.9.9", "9.10.0"] {
            installed.set_version(version);
            let error = update(&site, &installed).unwrap_err();
            assert!(matches!(error, Failure::AlreadyReplaced(_)), "{error:?}");
            assert!(error.message().contains(version));
            assert_eq!(installed.content(), "old version");
        }
        // Without a version to compare there is nothing to be sure about.
        installed.set_version("");
        update(&site, &installed).unwrap_err();
        assert_eq!(installed.content(), "old version");
    }

    #[test]
    fn a_second_press_is_refused_and_a_failed_one_can_be_repeated() {
        let site = Site::serve("9.9.9", ARCHIVE.to_vec(), ARCHIVE.len());
        let installed = Installed::old_version();
        let app = checked(&site, &installed);
        let updates = app.state::<Updates>();

        updates.installing.store(true, Ordering::Release);
        let error = press(&app).unwrap_err();
        assert!(matches!(error, Failure::AlreadyInstalling), "{error:?}");
        assert!(updates.installing(), "the first one goes on");
        assert_eq!(site.requests().len(), 1);
        updates.installing.store(false, Ordering::Release);

        site.answer(Some("unavailable".into()));
        press(&app).unwrap_err();
        assert!(!updates.installing());
        site.answer(Some(Site::announce(&site.address, "9.9.9")));
        press(&app).unwrap();
        assert!(updates.installing(), "until the app restarts");
        assert_eq!(installed.content(), "new version\n");
    }

    #[test]
    fn automatic_checks_run_daily_and_only_while_allowed() {
        let site = Site::serve("9.9.9", ARCHIVE.to_vec(), ARCHIVE.len());
        let app = app(&site);
        let db = disclosed();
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
            feed: Default::default(),
            requests: Default::default(),
        };
        drop(listener);
        let app = app(&site);
        let db = disclosed();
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
