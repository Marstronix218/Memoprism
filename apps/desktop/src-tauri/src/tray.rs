//! Menu-bar icon: capture status and pause controls.

use std::{sync::Mutex, thread, time::Duration};

use chrono::{Local, Utc};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    App, AppHandle, Emitter, Manager, Wry,
};

use crate::{
    capture::{self, CaptureState, PauseDuration},
    commands::AppState,
    db::Database,
    error::{AppError, AppResult},
};

/// Event the UI listens to; the payload is a [`CaptureState`].
pub const CAPTURE_STATE_EVENT: &str = "capture-state";
const WATCH_INTERVAL: Duration = Duration::from_secs(5);

struct CaptureMenu {
    status: MenuItem<Wry>,
    agent_requests: MenuItem<Wry>,
    pause_hour: MenuItem<Wry>,
    pause_tomorrow: MenuItem<Wry>,
    pause_indefinite: MenuItem<Wry>,
    resume: MenuItem<Wry>,
    last: Mutex<Option<CaptureState>>,
}

/// Builds the tray and starts the watcher that resumes expired pauses and
/// keeps the menu current. Requires [`AppState`] to be managed already.
pub fn setup(app: &App) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "capture-status", "Capturing", false, None::<&str>)?;
    let agent_requests =
        MenuItem::with_id(app, "agent-requests", waiting_label(0), true, None::<&str>)?;
    let pause_hour = MenuItem::with_id(app, "pause-1h", "Pause for 1 hour", true, None::<&str>)?;
    let pause_tomorrow = MenuItem::with_id(
        app,
        "pause-tomorrow",
        "Pause until tomorrow",
        true,
        None::<&str>,
    )?;
    let pause_indefinite = MenuItem::with_id(
        app,
        "pause-indefinite",
        "Pause until I resume",
        true,
        None::<&str>,
    )?;
    let resume = MenuItem::with_id(app, "resume", "Resume capture", false, None::<&str>)?;
    let show = MenuItem::with_id(app, "show", "Show Memoprism", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Memoprism", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &status,
            &agent_requests,
            &PredefinedMenuItem::separator(app)?,
            &pause_hour,
            &pause_tomorrow,
            &pause_indefinite,
            &resume,
            &PredefinedMenuItem::separator(app)?,
            &show,
            &quit,
        ],
    )?;
    TrayIconBuilder::with_id("memoprism")
        .icon(tauri::include_image!("icons/tray-template.png"))
        .icon_as_template(true)
        .tooltip("Memoprism")
        .menu(&menu)
        .on_menu_event(|app, event| {
            let request = match event.id.as_ref() {
                "show" | "agent-requests" => return show_window(app),
                "quit" => return app.exit(0),
                "pause-1h" => "1h",
                "pause-tomorrow" => "tomorrow",
                "pause-indefinite" => "indefinite",
                "resume" => "resume",
                _ => return,
            };
            if let Some(state) = app.try_state::<AppState>() {
                if let Err(error) = change_pause(app, &state.db, request) {
                    eprintln!("capture pause could not be changed: {error}");
                }
            }
        })
        .build(app)?;
    app.manage(CaptureMenu {
        status,
        agent_requests,
        pause_hour,
        pause_tomorrow,
        pause_indefinite,
        resume,
        last: Mutex::new(None),
    });
    refresh(app.handle());
    let handle = app.handle().clone();
    thread::spawn(move || loop {
        thread::sleep(WATCH_INTERVAL);
        refresh(&handle);
    });
    Ok(())
}

fn waiting_label(count: usize) -> String {
    match count {
        0 => "No AI app requests waiting".into(),
        1 => "1 AI app request waiting".into(),
        _ => format!("{count} AI app requests waiting"),
    }
}

/// Brings the window back, from the menu bar or the Dock. Only the user asks
/// for this, so it counts as opening the app; starting at login does not.
pub fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    // Off this thread: the window must never wait for the database.
    if let Some(state) = app.try_state::<AppState>() {
        let db = state.db.clone();
        std::thread::spawn(move || {
            let _ = db.record_product_event("app_opened", None, Utc::now().timestamp());
        });
    }
}

/// How long leaving full screen may take before the window hides anyway.
const LEAVE_FULLSCREEN: Duration = Duration::from_secs(2);

/// Closes the window without quitting: collection goes on and the menu bar
/// icon stays. A full-screen window leaves full screen first, because hiding
/// it there leaves an empty black space behind.
pub fn hide_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if !window.is_fullscreen().unwrap_or(false) {
        let _ = window.hide();
        return;
    }
    let _ = window.set_fullscreen(false);
    thread::spawn(move || {
        let started = std::time::Instant::now();
        while started.elapsed() < LEAVE_FULLSCREEN && window.is_fullscreen().unwrap_or(false) {
            thread::sleep(Duration::from_millis(100));
        }
        // The animation ends a moment after the state changes.
        thread::sleep(Duration::from_millis(500));
        let _ = window.hide();
    });
}

/// Applies "1h", "tomorrow", "indefinite" or "resume", then refreshes the
/// menu and notifies the UI.
pub fn change_pause(app: &AppHandle, db: &Database, request: &str) -> AppResult<CaptureState> {
    if !crate::license::active() {
        return Err(AppError::InvalidInput(
            "Sign in to activate beta access before changing capture.".into(),
        ));
    }
    apply_pause_request(db, request)?;
    Ok(refresh(app))
}

pub(crate) fn apply_pause_request(db: &Database, request: &str) -> AppResult<()> {
    let action = match request {
        "resume" => None,
        other => Some(
            other
                .parse::<PauseDuration>()
                .map_err(AppError::InvalidInput)?,
        ),
    };
    db.update_settings(|settings| {
        match action {
            Some(duration) => capture::pause(settings, duration, Local::now()),
            None => capture::resume(settings, Utc::now().timestamp()),
        }
        Ok(())
    })
}

/// Current capture state. Moves an expired pause into history first.
pub fn current_state(db: &Database) -> AppResult<CaptureState> {
    if !crate::license::active() {
        return Ok(CaptureState {
            state: "off",
            paused_until: None,
            in_excluded_window: false,
            label: "Sign in to activate beta access".into(),
        });
    }
    let now = Utc::now().timestamp();
    let expired = db
        .settings()?
        .capture_paused_until
        .is_some_and(|until| until <= now);
    if expired {
        db.update_settings(|settings| {
            capture::settle_expired(settings, now);
            Ok(())
        })?;
    }
    Ok(capture::capture_state(&db.settings()?, Local::now()))
}

/// Updates the menu to the current state and emits [`CAPTURE_STATE_EVENT`]
/// when it changed.
pub fn refresh(app: &AppHandle) -> CaptureState {
    let state = match app
        .try_state::<AppState>()
        .map(|state| current_state(&state.db))
    {
        Some(Ok(state)) => state,
        Some(Err(error)) => {
            eprintln!("capture state unavailable: {error}");
            return capture::capture_state(&Default::default(), Local::now());
        }
        None => return capture::capture_state(&Default::default(), Local::now()),
    };
    if let Some(menu) = app.try_state::<CaptureMenu>() {
        if let Some(app_state) = app.try_state::<AppState>() {
            let now = Utc::now().timestamp();
            if let Ok(requests) = app_state.db.mcp_requests() {
                let count = requests
                    .iter()
                    .filter(|r| r.status == "pending" && r.expires_at > now)
                    .count();
                let _ = menu.agent_requests.set_text(waiting_label(count));
            }
        }
        let mut last = menu.last.lock().unwrap_or_else(|error| error.into_inner());
        if last.as_ref() != Some(&state) {
            let can_pause = state.state != "off";
            let _ = menu.status.set_text(&state.label);
            let _ = menu.pause_hour.set_enabled(can_pause);
            let _ = menu.pause_tomorrow.set_enabled(can_pause);
            let _ = menu.pause_indefinite.set_enabled(can_pause);
            let _ = menu.resume.set_enabled(state.state == "paused");
            let _ = app.emit(CAPTURE_STATE_EVENT, &state);
            *last = Some(state.clone());
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_requests_update_settings_and_expire() {
        let db = Database::in_memory().unwrap();
        db.update_settings(|settings| {
            settings.collection_enabled = true;
            Ok(())
        })
        .unwrap();
        apply_pause_request(&db, "1h").unwrap();
        let state = current_state(&db).unwrap();
        assert_eq!(state.state, "paused");
        assert!(state.paused_until.is_some());
        db.update_settings(|settings| {
            settings.capture_paused_at = Some(Utc::now().timestamp() - 30);
            Ok(())
        })
        .unwrap();

        apply_pause_request(&db, "resume").unwrap();
        assert_eq!(current_state(&db).unwrap().state, "capturing");
        assert_eq!(db.settings().unwrap().capture_pause_history.len(), 1);

        // An expired pause is settled into history by the state check.
        db.update_settings(|settings| {
            settings.capture_paused_at = Some(Utc::now().timestamp() - 120);
            settings.capture_paused_until = Some(Utc::now().timestamp() - 60);
            Ok(())
        })
        .unwrap();
        assert_eq!(current_state(&db).unwrap().state, "capturing");
        let settings = db.settings().unwrap();
        assert_eq!(settings.capture_paused_until, None);
        assert_eq!(settings.capture_pause_history.len(), 2);

        assert!(apply_pause_request(&db, "forever").is_err());
    }
}
