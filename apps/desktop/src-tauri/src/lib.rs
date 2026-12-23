mod agent;
mod analytics;
mod browser_history;
mod capture;
mod commands;
mod context;
mod db;
mod diagnostics;
mod discovery;
mod error;
#[cfg(test)]
mod eval;
mod exclusions;
mod intelligence;
mod legacy_keys;
mod mcp;
mod memory;
pub mod model;
mod models;
mod platform;
mod prediction;
mod projects;
mod redaction;
mod screen_context;
mod threading;
mod tray;
mod view_cache;
mod work_threads;

use std::sync::{atomic::AtomicBool, Arc, RwLock};

use commands::AppState;
use db::Database;
use model::{
    llama::{LlamaServerModel, ModelPaths},
    manifest::default_manifest,
};
use platform::RuntimeStatus;
use tauri::{Emitter, Manager, RunEvent};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_autostart::ManagerExt;

/// The bundled llama-server: `Contents/Resources/llama/` in Knov.app. Debug
/// builds fall back to the copy `scripts/fetch-llama.sh` put in the source
/// tree, so `tauri dev` works before resources are copied.
fn llama_server_binary(resource_dir: Option<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    let bundled = resource_dir.map(|dir| dir.join("llama/llama-server"));
    #[cfg(debug_assertions)]
    let bundled = bundled.filter(|path| path.exists()).or_else(|| {
        Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/llama/llama-server"))
    });
    bundled.filter(|path| path.exists())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .macos_launcher(MacosLauncher::LaunchAgent)
                .build(),
        )
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let db = Arc::new(Database::open(data_dir.join("knov.sqlite3"))?);
            diagnostics::install(data_dir.clone(), db.settings()?.crash_reporting_enabled);
            let launch_result = if db.settings()?.launch_at_login {
                app.autolaunch().enable()
            } else {
                app.autolaunch().disable()
            };
            if let Err(error) = launch_result {
                eprintln!("launch-at-login state could not be applied: {error}");
            }
            legacy_keys::purge_once_in_background(db.clone());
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
            local_model.start_if_installed();
            let mcp = Arc::new(mcp::hub::ConsentHub::new(
                db.clone(),
                Arc::new(McpNotifier(app.handle().clone())),
            ));
            let mcp_running = match mcp::transport_unix::start(&data_dir, mcp.clone()) {
                Ok(_) => true,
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
            };
            platform::start_collector(db.clone(), runtime);
            platform::start_local_metadata_collectors(db.clone());
            #[cfg(feature = "chrome-extension")]
            if let Err(error) = platform::start_ingestion_server(db) {
                eprintln!("optional extension ingestion endpoint unavailable: {error}");
            }
            commands::start_scheduler(Arc::new(AppState {
                db: state.db.clone(),
                model: state.model.clone(),
                local_model: state.local_model.clone(),
                runtime: state.runtime.clone(),
                refresh_lock: state.refresh_lock.clone(),
                prediction_lock: state.prediction_lock.clone(),
                mcp: state.mcp.clone(),
                mcp_running: state.mcp_running,
            }));

            app.manage(state);
            tray::setup(app)?;
            #[cfg(unix)]
            install_shutdown_signals(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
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
            commands::cancel_model_download,
            commands::delete_model,
            commands::save_settings,
            commands::dismiss_recommendation,
            commands::record_product_event,
            commands::get_diagnostic_report,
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
            commands::revoke_mcp_client,
            commands::remove_mcp_client,
            commands::set_mcp_grant,
            commands::set_mcp_project_allowlist,
            commands::revoke_mcp_grant,
            commands::decide_mcp_request,
            commands::get_mcp_audit,
            commands::export_mcp_audit,
            commands::set_agent_sharing_paused,
            commands::chat,
            commands::get_pairing_info,
            commands::install_native_host,
            commands::delete_all_data
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");
    app.run(|app, event| {
        // The model server is a separate process; it must not outlive Knov.
        if let RunEvent::Exit = event {
            if let Some(state) = app.try_state::<AppState>() {
                state.local_model.shutdown();
            }
        }
    });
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
            .title("Knov agent approval")
            .body("An agent is requesting access to your context. Open Knov to review the request.")
            .show();
    }
}
