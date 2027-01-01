mod agent;
mod analytics;
mod browser_history;
mod capture;
mod commands;
mod context;
mod data_dir;
mod db;
mod diagnostics;
mod discovery;
#[cfg(feature = "e2e")]
mod e2e;
mod error;
#[cfg(test)]
mod eval;
mod exclusions;
mod games;
mod intelligence;
mod legacy_keys;
mod license;
mod mail_selection;
mod mcp;
mod memory;
pub mod model;
mod models;
mod platform;
mod prediction;
mod private_browsing;
mod progress;
mod project_agents;
mod project_registry;
mod project_resources;
#[cfg(test)]
mod project_scenarios;
mod projects;
mod redaction;
mod screen_context;
mod threading;
mod tray;
mod undo;
mod updates;
mod view_cache;
mod work_threads;

use std::sync::{atomic::AtomicBool, Arc, RwLock};

use commands::AppState;
use db::Database;
#[cfg(feature = "e2e")]
use e2e::model_manifest as default_manifest;
use model::llama::{LlamaServerModel, ModelPaths};
#[cfg(not(feature = "e2e"))]
use model::manifest::default_manifest;
use platform::RuntimeStatus;
use tauri::{Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_autostart::ManagerExt;

/// The bundled llama-server: `Contents/Resources/llama/` in Memoprism.app. Debug
/// builds fall back to the copy `scripts/fetch-llama.sh` put in the source
/// tree, so `tauri dev` works before resources are copied.
#[cfg(not(feature = "e2e"))]
fn llama_server_binary(resource_dir: Option<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    let bundled = resource_dir.map(|dir| dir.join("llama/llama-server"));
    #[cfg(debug_assertions)]
    let bundled = bundled.filter(|path| path.exists()).or_else(|| {
        Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/llama/llama-server"))
    });
    bundled.filter(|path| path.exists())
}

#[cfg(feature = "e2e")]
fn llama_server_binary(_resource_dir: Option<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    e2e::model_server()
}

/// Gives the webviews of a `MEMOPRISM_DATA_DIR` run (debug only) their own WebKit
/// data store, so localStorage (the setup-complete flag) is not shared with
/// normal debug runs. WKWebView has no data directory: the store is picked by
/// an identifier derived from the override path, so each override folder
/// gets one store and reuses it across launches. WebKit keeps it under
/// `~/Library/WebKit/<binary>/WebsiteDataStore/<identifier>`; it needs
/// macOS 14 or later (older systems fall back to the shared store).
#[cfg_attr(not(debug_assertions), allow(dead_code))]
fn isolate_webview_storage(
    windows: &mut [tauri::utils::config::WindowConfig],
    directory: &std::path::Path,
) {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(directory.as_os_str().as_encoded_bytes());
    let mut identifier = [0u8; 16];
    identifier.copy_from_slice(&digest[..16]);
    // A well-formed UUID: version 8 (custom), RFC 9562 variant.
    identifier[6] = (identifier[6] & 0x0f) | 0x80;
    identifier[8] = (identifier[8] & 0x3f) | 0x80;
    for window in windows {
        window.data_store_identifier = Some(identifier);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(feature = "e2e")]
    e2e::require_throwaway_folders();
    let mut context = tauri::generate_context!();
    // Release builds never have an override, so their windows are unchanged.
    if let Some(directory) = data_dir::override_dir() {
        isolate_webview_storage(&mut context.config_mut().app.windows, &directory);
    }
    let builder = tauri::Builder::default();
    #[cfg(feature = "e2e")]
    let builder = builder.plugin(tauri_plugin_wdio_webdriver::init());
    let app = builder
        .menu(app_menu)
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates::Updates::default())
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .macos_launcher(MacosLauncher::LaunchAgent)
                .build(),
        )
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                close_window(window.app_handle());
            }
        })
        .setup(|app| {
            // A debug-only data directory must not change this Mac's login
            // items or Keychain, which belong to the real installation.
            let isolated = data_dir::override_dir();
            let data_dir = match &isolated {
                Some(directory) => {
                    eprintln!("Using {}={}", data_dir::OVERRIDE_ENV, directory.display());
                    directory.clone()
                }
                None => app.path().app_data_dir()?,
            };
            license::init(&data_dir);
            let licensed = license::active();
            let db = Arc::new(Database::open(data_dir.join("memoprism.sqlite3"))?);
            if !licensed {
                if let Err(error) = db.purge_expired(chrono::Utc::now().timestamp(), false) {
                    eprintln!("expired local data could not be purged: {error}");
                }
            }
            diagnostics::install(data_dir.clone(), db.settings()?.crash_reporting_enabled);
            if isolated.is_none() {
                let launch_result = if db.settings()?.launch_at_login {
                    app.autolaunch().enable()
                } else {
                    app.autolaunch().disable()
                };
                if let Err(error) = launch_result {
                    eprintln!("launch-at-login state could not be applied: {error}");
                }
                legacy_keys::purge_once_in_background(db.clone());
            }
            let runtime = Arc::new(RwLock::new(RuntimeStatus::default()));
            let local_model = Arc::new(LlamaServerModel::new(
                default_manifest(),
                ModelPaths {
                    models_dir: data_dir.join("models"),
                    logs_dir: data_dir.join("logs"),
                    server_binary: llama_server_binary(app.path().resource_dir().ok()),
                },
            ));
            let events = app.handle().clone();
            local_model.set_status_listener(move |status| {
                let _ = events.emit("model-status", status);
            });
            if licensed {
                local_model.ensure_installed();
            }
            let mcp = Arc::new(mcp::hub::ConsentHub::new(
                db.clone(),
                Arc::new(McpNotifier(app.handle().clone())),
            ));
            let mcp_running = licensed
                && match mcp::transport_unix::start(&data_dir, mcp.clone()) {
                    Ok(path) => {
                        app.manage(McpSocket(path));
                        true
                    }
                    Err(error) => {
                        eprintln!("MCP socket unavailable: {error}");
                        false
                    }
                };
            let state = AppState {
                db: db.clone(),
                model: local_model.clone(),
                local_model,
                runtime: runtime.clone(),
                refresh_lock: Arc::new(AtomicBool::new(false)),
                prediction_lock: Arc::new(AtomicBool::new(false)),
                mcp: mcp.clone(),
                mcp_running,
                undo: Default::default(),
            };
            if licensed {
                platform::start_collector(db.clone(), runtime);
                platform::start_local_metadata_collectors(db.clone());
            }
            #[cfg(feature = "chrome-extension")]
            if licensed {
                if let Err(error) = platform::start_ingestion_server(db.clone()) {
                    eprintln!("optional extension ingestion endpoint unavailable: {error}");
                }
            }
            if licensed {
                commands::start_scheduler(Arc::new(AppState {
                    db: state.db.clone(),
                    model: state.model.clone(),
                    local_model: state.local_model.clone(),
                    runtime: state.runtime.clone(),
                    refresh_lock: state.refresh_lock.clone(),
                    prediction_lock: state.prediction_lock.clone(),
                    mcp: state.mcp.clone(),
                    mcp_running: state.mcp_running,
                    undo: state.undo.clone(),
                }));
            }
            updates::start_automatic_checks(app.handle().clone(), db.clone());
            let model = state.local_model.clone();
            let events = app.handle().clone();
            std::thread::spawn(move || {
                while license::active() {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                }
                model.shutdown();
                let _ = events.emit("license-expired", ());
                // Retention continues while the account screen is open. This
                // worker never starts capture or any paid work after expiry.
                loop {
                    if let Err(error) = db.purge_expired(chrono::Utc::now().timestamp(), false) {
                        eprintln!("expired local data could not be purged: {error}");
                    }
                    std::thread::sleep(std::time::Duration::from_secs(60));
                }
            });

            app.manage(state);
            tray::setup(app)?;
            #[cfg(unix)]
            install_shutdown_signals(app.handle().clone());
            Ok(())
        })
        .invoke_handler(|invoke| {
            if !license::active() && !command_available_without_license(invoke.message.command()) {
                invoke.resolver.reject("Your beta access has ended. Sign in to activate an available license. Your local data can still be exported or deleted.");
                return true;
            }
            let handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
                license::license_status,
                license::license_request,
                license::license_activate,
                license::license_redeem,
                license::license_restart,
                updates::get_update_status,
                updates::check_for_updates,
                updates::install_update,
                commands::export_local_data,
                commands::delete_discovery_interview,
                commands::get_discovery_sessions,
                commands::start_discovery_interview,
                commands::advance_discovery_interview,
                commands::set_discovery_interview_status,
                commands::get_discovered_workflows,
                commands::save_discovered_workflow,
                commands::get_discovery_graph,
                commands::get_discovery_graph_history,
                commands::get_dashboard,
                commands::get_activity_history,
                commands::get_screen_context,
                commands::search_work,
                commands::get_project_understanding,
                commands::get_project_brief,
                commands::project_memory_action,
                commands::add_project_memory,
                commands::list_project_memory,
                commands::list_agent_reports,
                commands::delete_agent_report,
                commands::summarize_screen_context_now,
                commands::get_activity_icon,
                commands::get_activity_preview,
                commands::open_resource,
                commands::open_application,
                commands::get_profile,
                commands::get_personal_facts,
                commands::personal_fact_action,
                commands::add_personal_decision,
                commands::confirm_profile_item,
                commands::get_settings,
                commands::get_browser_profiles,
                commands::get_bootstrap_status,
                commands::set_collection_enabled,
                commands::get_capture_state,
                commands::set_capture_pause,
                commands::preview_exclusion_purge,
                commands::purge_excluded_data,
                commands::get_recent_apps,
                commands::request_accessibility_permission,
                commands::open_automation_settings,
                commands::set_browser_profiles,
                commands::start_bootstrap,
                commands::reimport_chrome_history,
                commands::refresh_profile,
                commands::save_profile_correction,
                commands::save_project_correction,
                commands::remove_profile_correction,
                commands::dismiss_profile_inference,
                commands::save_profile_summary,
                commands::get_model_status,
                commands::get_model_info,
                commands::download_model,
                commands::save_settings,
                commands::set_update_checks,
                commands::update_checks_disclosed,
                commands::dismiss_recommendation,
                commands::record_product_event,
                commands::get_diagnostic_report,
                commands::get_feedback_address,
                commands::open_feedback,
                commands::clear_crash_reports,
                commands::get_predictions_dashboard,
                commands::get_prediction_history,
                commands::generate_predictions,
                commands::record_prediction_feedback,
                commands::get_context_overview,
                commands::review_goal,
                commands::get_workflows,
                commands::rescan_workflows,
                commands::review_workflow,
                commands::get_mcp_overview,
                commands::create_mcp_client,
                commands::rotate_mcp_client_token,
                commands::connect_claude_desktop,
                commands::revoke_mcp_client,
                commands::remove_mcp_client,
                commands::undo_change,
                commands::preview_shared_profile,
                commands::confirm_window_close,
                commands::quit_app,
                commands::set_mcp_grant,
                commands::set_mcp_project_allowlist,
                commands::list_projects,
                commands::get_project,
                commands::create_project,
                commands::update_project,
                commands::set_project_status,
                commands::accept_project_suggestion,
                commands::ignore_project_suggestion,
                commands::delete_project,
                commands::get_project_user_context,
                commands::save_project_user_context,
                commands::list_project_about_suggestions,
                commands::accept_project_about_suggestion,
                commands::dismiss_project_about_suggestion,
                commands::list_project_associations,
                commands::add_project_association,
                commands::remove_project_association,
                commands::preview_project_merge,
                commands::merge_projects,
                commands::reassign_work_session,
                commands::get_project_history,
                commands::list_project_workflows,
                commands::get_project_agent_access,
                commands::set_project_agent_read,
                commands::preview_agent_project_context,
                commands::preview_agent_profile,
                commands::choose_project_path,
                commands::preview_project_import,
                commands::preview_selected_mail,
                commands::add_project_import,
                commands::list_project_resources,
                commands::get_project_resource,
                commands::add_project_resource,
                commands::update_project_resource,
                commands::refresh_project_resource,
                commands::remove_project_resource,
                commands::get_projects_progress,
                commands::get_project_progress,
                commands::get_unassigned_time,
                commands::correct_project_time,
                commands::edit_project_deliverable,
                commands::answer_progress_review,
                commands::undo_progress_review,
                commands::offer_progress_review,
                commands::hide_progress_review,
                commands::get_progress_report,
                commands::get_progress_handoff,
                commands::preview_task_import,
                commands::import_project_tasks,
                commands::remove_project_tasks,
                commands::revoke_mcp_grant,
                commands::decide_mcp_request,
                commands::get_mcp_audit,
                commands::export_mcp_audit,
                commands::set_agent_sharing_paused,
                commands::chat,
                commands::prepare_chat,
                commands::cancel_chat,
                commands::get_now_activity,
                commands::get_pairing_info,
                commands::install_native_host,
                commands::delete_all_data
            ];
            handler(invoke)
        })
        .build(context)
        .expect("error while building tauri application");
    app.run(|app, event| match event {
        // The model server is a separate process; it must not outlive Memoprism.
        RunEvent::Exit => on_exit(app),
        // The Dock icon was clicked while the window is closed.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } => tray::show_window(app),
        _ => {}
    });
}

fn on_exit<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    if let Some(state) = app.try_state::<AppState>() {
        state.local_model.shutdown();
        if app.state::<updates::Updates>().installing() {
            hand_over(app, &state);
        }
    }
}

struct McpSocket(std::path::PathBuf);

/// After an update the new version starts moments before this process is gone.
/// Leaves it the MCP socket's place, and a database nothing here writes to
/// while it migrates: recording and agent requests all go through it.
fn hand_over<R: tauri::Runtime>(app: &tauri::AppHandle<R>, state: &AppState) {
    if let Some(socket) = app.try_state::<McpSocket>() {
        let _ = std::fs::remove_file(&socket.0);
    }
    state.db.stop(std::time::Duration::from_secs(5));
}

/// Expiry leaves ownership of saved data and basic app controls available.
fn command_available_without_license(command: &str) -> bool {
    matches!(
        command,
        "license_status"
            | "license_request"
            | "license_activate"
            | "license_redeem"
            | "license_restart"
            | "get_update_status"
            | "check_for_updates"
            | "install_update"
            | "set_update_checks"
            | "update_checks_disclosed"
            | "export_local_data"
            | "delete_all_data"
            | "get_settings"
            | "get_activity_history"
            | "get_screen_context"
            | "get_profile"
            | "get_personal_facts"
            | "list_project_memory"
            | "list_agent_reports"
            | "get_model_status"
            | "get_model_info"
            | "get_diagnostic_report"
            | "get_feedback_address"
            | "open_feedback"
            | "open_resource"
            | "clear_crash_reports"
            | "get_capture_state"
            | "get_mcp_audit"
            | "export_mcp_audit"
            | "confirm_window_close"
            | "quit_app"
            | "cancel_chat"
    )
}

/// Tauri's standard menu, with the app's own icon in the About box. Without
/// one, macOS shows a generic icon whenever the app runs outside its bundle.
fn app_menu(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, PredefinedMenuItem};
    let menu = Menu::default(app)?;
    #[cfg(target_os = "macos")]
    if let Some(first) = menu.items()?.first().and_then(|item| item.as_submenu()) {
        let about = about_metadata(app.package_info());
        first.remove_at(0)?;
        first.insert(&PredefinedMenuItem::about(app, None, Some(about))?, 0)?;
    }
    Ok(menu)
}

fn about_metadata(package: &tauri::PackageInfo) -> tauri::menu::AboutMetadata<'static> {
    tauri::menu::AboutMetadata {
        name: Some(package.name.clone()),
        version: Some(package.version.to_string()),
        icon: Some(tauri::include_image!("icons/128x128@2x.png")),
        ..Default::default()
    }
}

/// Asks the interface to explain what closing the window does.
const CLOSE_NOTICE_EVENT: &str = "close-notice";

/// The red button and Command-W. Memoprism keeps recording in the menu bar, so
/// the first time the interface says so before the window goes
/// (`confirm_window_close`). A second press closes it in any case, so a page
/// that does not answer can never keep the window open.
fn close_window(app: &tauri::AppHandle) {
    static ASKED: AtomicBool = AtomicBool::new(false);
    let seen = app
        .try_state::<AppState>()
        .and_then(|state| state.db.settings().ok())
        .is_some_and(|settings| settings.close_notice_seen);
    if seen
        || ASKED.swap(true, std::sync::atomic::Ordering::AcqRel)
        || app.emit(CLOSE_NOTICE_EVENT, ()).is_err()
    {
        tray::hide_window(app);
    }
}

/// Native terminal/system shutdown signals follow the same exit path as Quit,
/// instead of terminating the app before its supervised model is reaped.
#[cfg(unix)]
fn install_shutdown_signals(app: tauri::AppHandle) {
    use std::{sync::atomic::Ordering, time::Duration};
    static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);
    extern "C" fn request_exit(_: libc::c_int) {
        EXIT_REQUESTED.store(true, Ordering::Release);
    }
    // The signal handler only sets a lock-free flag. Tauri's exit API runs on
    // an ordinary thread, outside the signal handler.
    let handler = request_exit as *const () as libc::sighandler_t;
    unsafe {
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGINT, handler);
    }
    std::thread::spawn(move || {
        while !EXIT_REQUESTED.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(100));
        }
        app.exit(0);
    });
}

struct McpNotifier(tauri::AppHandle);
impl mcp::hub::ApprovalNotifier for McpNotifier {
    fn request_created(&self, request: &mcp::consent::RequestView) {
        use tauri_plugin_notification::NotificationExt;
        let _ = self.0.emit("mcp://request", request);
        let _ = self
            .0
            .notification()
            .builder()
            .title("An AI app is waiting for your answer")
            .body("Open Memoprism to see what it asked for and decide.")
            .show();
    }
    fn about_suggested(&self, project_id: &str) {
        let _ = self.0.emit(
            "mcp://about-suggestion",
            serde_json::json!({ "projectId": project_id }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::utils::config::WindowConfig;

    #[test]
    fn expiry_preserves_data_access_and_blocks_paid_work() {
        for command in [
            "license_activate",
            "license_redeem",
            "open_resource",
            "export_local_data",
            "delete_all_data",
            "get_activity_history",
            "quit_app",
            "get_update_status",
            "check_for_updates",
            "install_update",
            "set_update_checks",
            "update_checks_disclosed",
        ] {
            assert!(command_available_without_license(command));
        }
        for command in [
            "chat",
            "download_model",
            "start_bootstrap",
            "set_collection_enabled",
            "create_mcp_client",
            "save_settings",
            "unknown_command",
        ] {
            assert!(!command_available_without_license(command));
        }
    }

    #[test]
    fn the_about_box_shows_the_product_name_and_icon() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        // Tauri names the package after `productName`.
        assert_eq!(config["productName"], "Memoprism");
        let about = about_metadata(&tauri::PackageInfo {
            name: config["productName"].as_str().unwrap().into(),
            version: config["version"].as_str().unwrap().parse().unwrap(),
            authors: env!("CARGO_PKG_AUTHORS"),
            description: env!("CARGO_PKG_DESCRIPTION"),
            crate_name: env!("CARGO_PKG_NAME"),
        });
        assert_eq!(about.name.as_deref(), Some("Memoprism"));
        assert_eq!(about.icon.map(|icon| icon.width()), Some(256));
    }

    #[test]
    fn an_isolated_data_dir_gets_its_own_webview_data_store() {
        let isolate = |directory: &str| {
            let mut windows = vec![WindowConfig::default(), WindowConfig::default()];
            assert_eq!(windows[0].data_store_identifier, None);
            isolate_webview_storage(&mut windows, std::path::Path::new(directory));
            assert_eq!(
                windows[0].data_store_identifier,
                windows[1].data_store_identifier
            );
            windows[0].data_store_identifier.expect("identifier")
        };
        let smoke = isolate("/private/tmp/memoprism-smoke/upgrade");
        // Stable across launches, different for another folder.
        assert_eq!(smoke, isolate("/private/tmp/memoprism-smoke/upgrade"));
        assert_ne!(smoke, isolate("/private/tmp/memoprism-smoke/fresh"));
        assert_eq!(smoke[6] >> 4, 8);
        assert_eq!(smoke[8] >> 6, 0b10);
    }
}
