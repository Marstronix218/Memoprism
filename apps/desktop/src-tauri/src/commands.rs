//! Typed Tauri IPC boundary.
//!
//! Command names and argument casing intentionally mirror `apps/desktop/src/lib/api.ts`.
//! Model-backed commands go through `AppState::model`, which only ever runs on this Mac.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock, RwLock,
    },
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{Datelike, Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::State;
use tauri_plugin_autostart::ManagerExt;
use uuid::Uuid;

use crate::{
    agent::{self, ContextOverview, Workflow},
    analytics::{estimated_tokens, provider_scaled_measurement, InferenceRun},
    capture::CaptureState,
    context::{
        build_baseline_context, build_scoped_context_package, compose_measured_prompt,
        configured_context_token_budget, configured_request_token_budget, package_opening,
        CHAT_OUTPUT_TOKEN_RESERVE,
    },
    db::{Database, PurgeCounts},
    error::{AppError, AppResult},
    exclusions::{self, Exclusions, TimeWindow},
    intelligence::{
        asked, period,
        personal_facts::{self, SharedFact},
        private_addresses::{self, Addresses, As, Owner},
    },
    legacy_keys,
    memory::safe_local_search,
    model::{
        cancel::{CancelToken, CHATS},
        ensure_ready, is_ready,
        llama::{LlamaServerModel, ModelInfo},
        tasks, ModelProvider, ModelStatus, OnText,
    },
    models::{
        ChatMessage, DashboardRequest, HistoryRequest, Settings, ThreadContext, UserCorrection,
    },
    platform::{
        collection_status, discover_chrome_profiles, ensure_pairing_token,
        import_selected_chrome_history, normalized_application_name, open_external_url,
        open_native_application, recent_editor_workspace, recent_editor_workspace_changes,
        reopenable_web_url, RuntimeStatus,
    },
    prediction::{self, PredictionDashboard, PredictionHistoryItem},
    progress::{self, PeriodKey},
    threading::semantic_topics,
    undo::Change,
};

pub struct AppState {
    pub db: Arc<Database>,
    pub model: Arc<dyn ModelProvider>,
    /// The same model as `model`, for download and lifecycle control.
    pub local_model: Arc<LlamaServerModel>,
    pub runtime: Arc<RwLock<RuntimeStatus>>,
    pub refresh_lock: Arc<AtomicBool>,
    pub prediction_lock: Arc<AtomicBool>,
    pub mcp: Arc<crate::mcp::hub::ConsentHub>,
    pub mcp_running: bool,
    /// What the last few one-click removals took away.
    pub undo: crate::undo::UndoStore,
}

fn acquire_prediction(lock: &Arc<AtomicBool>) -> AppResult<RefreshPermit> {
    lock.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .map(|_| RefreshPermit(lock.clone()))
        .map_err(|_| AppError::InvalidInput("Prediction generation is already running.".into()))
}

#[derive(Debug)]
struct RefreshPermit(Arc<AtomicBool>);

impl Drop for RefreshPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn acquire_refresh(lock: &Arc<AtomicBool>) -> AppResult<RefreshPermit> {
    lock.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .map(|_| RefreshPermit(lock.clone()))
        .map_err(|_| AppError::InvalidInput("A profile refresh is already running.".into()))
}

fn wait_for_refresh(lock: &Arc<AtomicBool>, timeout: Duration) -> AppResult<RefreshPermit> {
    let deadline = Instant::now() + timeout;
    loop {
        match acquire_refresh(lock) {
            Ok(permit) => return Ok(permit),
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(_) => {
                return Err(AppError::InvalidInput(
                    "Another profile refresh is still running. Try again in a moment.".into(),
                ));
            }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UiUsage {
    name: String,
    seconds: i64,
    percentage: f64,
    color: String,
}

const RECENT_ACTIVITY_LIMIT: usize = 200;
const TOPIC_EVIDENCE_LIMIT: usize = 3;
const MAX_CHAT_QUESTION_CHARS: usize = 4_000;
const MAX_CHAT_HISTORY_MESSAGE_CHARS: usize = 4_000;
const MAX_CHAT_HISTORY_TOKENS: i64 = 2_000;

#[tauri::command]
pub async fn get_dashboard(range: String, state: State<'_, AppState>) -> AppResult<Value> {
    let db = state.db.clone();
    blocking(move || {
        crate::view_cache::views().get_or_compute(
            &db,
            &format!("dashboard:{range}"),
            crate::view_cache::VIEW_TTL,
            || dashboard_to_ui(&db, range.clone()),
        )
    })
    .await
}

fn dashboard_to_ui(db: &Database, range: String) -> AppResult<Value> {
    let (start_at, end_at) = range_bounds(&range)?;
    let dashboard = db.dashboard(&DashboardRequest { start_at, end_at })?;
    let history = db.history(&HistoryRequest {
        start_at,
        end_at,
        search: None,
        source: None,
        limit: Some(1000),
        offset: None,
    })?;
    let semantic_topics = semantic_topics(&history);
    let settings = db.settings()?;
    let thread_start = start_at.min(end_at - crate::work_threads::THREAD_LOOKBACK_SECONDS);
    let rules = Exclusions::from_settings(&settings);
    let thread_history = paged_history(db, thread_start, end_at, THREAD_HISTORY_CEILING)?
        .into_iter()
        .filter(|event| {
            !rules.matches_event(event) && !crate::platform::is_memoprism_app(&event.app_name, None)
        })
        .collect::<Vec<_>>();
    // One workspace scan serves both today's activity and the longer thread window.
    let editor_workspace_changes =
        editor_workspace_changes_by_app(db, &thread_history, thread_start);
    let palette = ["#bdaaff", "#79dbd4", "#f5aad9", "#ffc77a", "#9393a0"];
    let usage = |values: Vec<crate::models::UsageItem>| {
        values
            .into_iter()
            .enumerate()
            .map(|(index, value)| UiUsage {
                name: value.key,
                seconds: value.seconds,
                percentage: value.percentage,
                color: palette[index % palette.len()].into(),
            })
            .collect::<Vec<_>>()
    };
    let recommendations = dashboard
        .recommendations
        .into_iter()
        // Break and focus suggestions stored by earlier versions are no longer shown.
        .filter(|item| item.kind != "behavioral")
        .map(|mut item| {
            // Titles and advice may state other numbers ("raise the timeout to
            // 90 seconds"); only the evidence reports what was measured.
            item.evidence = plain_measures(&item.evidence);
            item
        })
        .collect::<Vec<_>>();
    let threads = dashboard_threads(
        db,
        &rules,
        end_at,
        &thread_history,
        &editor_workspace_changes,
        &recommendations,
    )?;
    let recommendations = recommendations
        .into_iter()
        .map(|item| {
            json!({
                "id":item.id,
                "kind":item.kind,
                "title":recommendation_headline(&item.title, &item.text),
                "body":item.text,
                "evidence":item.evidence,
                "createdAt":timestamp(item.created_at)
            })
        })
        .collect::<Vec<_>>();
    let covered = match range.as_str() {
        "today" => "since midnight today",
        "7d" => "in the last 7 days",
        "30d" => "in the last 30 days",
        _ => "on this day",
    };
    let mut insights = Vec::new();
    if let Some(top) = dashboard.applications.first() {
        insights.push(json!({
            "id":"top-application",
            "title":"Most used app",
            "description":format!("{} was in front for {:.1}% of the recorded app time {covered}.",top.key,top.percentage),
            "metric":format!("{} total",format_duration(top.seconds)),
            "evidence":"Adds up every time the app was in front in this range."
        }));
    }
    if let Some((app, seconds)) = &dashboard.longest_session {
        insights.push(json!({
            "id":"longest-focus",
            "title":"Longest time in one window",
            "description":format!("The longest single stretch in one window {covered}, without switching, was in {app}."),
            "metric":format!("{} in a row",format_duration(*seconds)),
            "evidence":"One uninterrupted stretch, not a total. It doesn't say how focused or productive you were."
        }));
    }
    let distinct_pages = dashboard.distinct_pages;
    if distinct_pages > 0 {
        insights.push(json!({
            "id":"active-pages",
            "title":"Web pages opened",
            "description":format!("Different web pages recorded {covered}, including imported browser history."),
            "metric":format!("{distinct_pages} page{}",if distinct_pages == 1 { "" } else { "s" }),
            "evidence":"Counts each address once. Memoprism doesn't know whether a page was read, watched or finished."
        }));
    }
    let topics = ranked_topics(&history, &semantic_topics);
    let recent = select_dashboard_activity(&history, &semantic_topics, &topics);
    // Topics are counted over the newest events only, up to one history page.
    let topic_scope = if history.len() >= HISTORY_PAGE_SIZE {
        format!("among the newest {HISTORY_PAGE_SIZE} items {covered}")
    } else {
        covered.to_string()
    };
    for (topic, count) in topics.iter().take(3) {
        insights.push(json!({
            "id":format!("topic-{}",topic.replace(' ',"-")),
            "title":format!("Likely topic: {topic}"),
            "description":format!("{count} recorded windows or pages looked related to this topic {topic_scope}."),
            "metric":format!("{count} items"),
            "evidence":"A guess from app names, page titles and sites. It doesn't mean anything was read, watched or finished."
        }));
    }
    Ok(json!({
        "range":range,
        "trackedSeconds":dashboard.total_seconds,
        "focusedSeconds":dashboard.focused_seconds,
        "activeTopics":topics.into_iter().map(|(name,count)| json!({
            "name":name,
            "count":count
        })).collect::<Vec<_>>(),
        "appUsage":usage(dashboard.applications),
        "siteUsage":usage(dashboard.websites),
        "recentActivity":recent.into_iter().map(|event| {
            let semantic_topic = event.id.and_then(|id| semantic_topics.get(&id));
            let modified_files = event_modified_files(&event, &editor_workspace_changes, start_at);
            activity_to_ui_with_topic(event, semantic_topic.map(String::as_str), &modified_files)
        }).collect::<Vec<_>>(),
        "insights":insights,
        "recommendations":recommendations,
        "threads":threads,
        "generatedAt":Utc::now().to_rfc3339()
    }))
}

/// Most evidence events serialized per thread; counts cover all of them.
const THREAD_EVENT_LIMIT: usize = 100;
/// Threads read at most this many of the newest events in their window; older
/// events past it are left out of grouping and counts.
const THREAD_HISTORY_CEILING: usize = 10_000;
const HISTORY_PAGE_SIZE: usize = 1_000;

/// Newest-first history for `[start_at, end_at]`, paged past the single-query limit
/// up to `ceiling` events.
pub(crate) fn paged_history(
    db: &Database,
    start_at: i64,
    end_at: i64,
    ceiling: usize,
) -> AppResult<Vec<crate::models::ActivityEvent>> {
    let mut events = Vec::new();
    while events.len() < ceiling {
        let page = db.history(&HistoryRequest {
            start_at,
            end_at,
            search: None,
            source: None,
            limit: Some(HISTORY_PAGE_SIZE.min(ceiling - events.len()) as u32),
            offset: Some(events.len() as u32),
        })?;
        let done = page.len() < HISTORY_PAGE_SIZE;
        events.extend(page);
        if done {
            break;
        }
    }
    Ok(events)
}

/// Work threads over the thread window, anchored on the user-corrected profile
/// projects, or on local topics when there are none. Status always uses the
/// 7-day lookback; a wider range only adds older evidence for review.
pub(crate) fn dashboard_threads(
    db: &Database,
    rules: &Exclusions,
    end_at: i64,
    history: &[crate::models::ActivityEvent],
    editor_changes: &EditorChanges,
    recommendations: &[crate::models::Recommendation],
) -> AppResult<Vec<Value>> {
    let semantic = semantic_topics(history);
    let semantic_topic =
        |event: &crate::models::ActivityEvent| event.id.and_then(|id| semantic.get(&id));
    let topics = thread_event_topics(history, &semantic, rules);
    let projects = crate::projects::resolved(db)?.active;
    let continuity = recommendations
        .iter()
        .filter(|item| item.kind == "continuity")
        .map(|item| crate::work_threads::Continuity {
            title: recommendation_headline(&item.title, &item.text),
            body: item.text.clone(),
        })
        .collect::<Vec<_>>();
    let clock = crate::work_threads::ThreadClock {
        now: end_at,
        today_start: range_bounds("today")?.0,
        recent_since: end_at - crate::work_threads::THREAD_LOOKBACK_SECONDS,
    };
    let threads =
        crate::work_threads::build_threads(history, &topics, &projects, &continuity, clock);
    Ok(threads
        .into_iter()
        .map(|thread| {
            let events = thread
                .events
                .iter()
                .take(THREAD_EVENT_LIMIT)
                .map(|&index| {
                    let event = &history[index];
                    // Thread evidence is shown and briefed: no absolute paths.
                    let mut shown = event.clone();
                    for title in [&mut shown.window_title, &mut shown.page_title]
                        .into_iter()
                        .flatten()
                    {
                        *title = crate::redaction::shorten_local_paths(title);
                    }
                    activity_to_ui_with_topic(
                        shown,
                        semantic_topic(event).map(String::as_str),
                        // The scan already starts at the thread window.
                        &event_modified_files(event, editor_changes, i64::MIN),
                    )
                })
                .collect::<Vec<_>>();
            json!({
                "id":thread.id,
                "title":thread.title,
                "summary":thread.summary,
                "nextMove":thread.next_move,
                "status":thread.status.as_str(),
                "origin":thread.origin.as_str(),
                "signalCount":thread.events.len(),
                "totalSeconds":thread.foreground_seconds,
                "editorSaves":thread.editor_saves,
                "lastActiveAt":thread.last_active_at.map(timestamp),
                "firstActiveAt":thread.first_active_at.map(timestamp),
                "events":events
            })
        })
        .collect())
}

/// Each event's local topics for thread grouping and project matching, given
/// the `semantic` topics of the same events. Topics naming an excluded app or
/// site are dropped.
pub(crate) fn thread_event_topics(
    history: &[crate::models::ActivityEvent],
    semantic: &HashMap<i64, String>,
    rules: &Exclusions,
) -> Vec<crate::work_threads::EventTopics> {
    // Few topics, many events: each is only looked up in the exclusions once.
    let mut known: HashMap<String, bool> = HashMap::new();
    let mut allowed = |topic: Option<String>| {
        topic.filter(|value| match known.get(value) {
            Some(allowed) => *allowed,
            None => {
                let allowed = !rules.mentions_excluded(value);
                known.insert(value.clone(), allowed);
                allowed
            }
        })
    };
    history
        .iter()
        .map(|event| {
            let semantic = event
                .id
                .and_then(|id| semantic.get(&id))
                .map(String::as_str);
            crate::work_threads::EventTopics {
                display: allowed(display_topic(event, semantic)),
                matchable: allowed(matchable_topic(event, semantic)),
            }
        })
        .collect()
}

fn event_topic(
    event: &crate::models::ActivityEvent,
    semantic_topics: &HashMap<i64, String>,
) -> Option<String> {
    event
        .id
        .and_then(|id| semantic_topics.get(&id).cloned())
        .or_else(|| inferred_topic(event).map(str::to_string))
}

fn ranked_topics(
    history: &[crate::models::ActivityEvent],
    semantic_topics: &HashMap<i64, String>,
) -> Vec<(String, usize)> {
    let mut topics = BTreeMap::<String, usize>::new();
    for event in history {
        if let Some(topic) = event_topic(event, semantic_topics) {
            *topics.entry(topic).or_default() += 1;
        }
    }
    let mut topics = topics.into_iter().collect::<Vec<_>>();
    topics.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    topics.truncate(5);
    topics
}

fn select_dashboard_activity(
    history: &[crate::models::ActivityEvent],
    semantic_topics: &HashMap<i64, String>,
    active_topics: &[(String, usize)],
) -> Vec<crate::models::ActivityEvent> {
    let mut selected = history
        .iter()
        .take(RECENT_ACTIVITY_LIMIT)
        .cloned()
        .collect::<Vec<_>>();
    let mut selected_ids = selected
        .iter()
        .filter_map(|event| event.id)
        .collect::<HashSet<_>>();

    for (topic, _) in active_topics {
        let already_selected = selected
            .iter()
            .filter(|event| event_topic(event, semantic_topics).as_deref() == Some(topic.as_str()))
            .count();
        let needed = TOPIC_EVIDENCE_LIMIT.saturating_sub(already_selected);
        if needed == 0 {
            continue;
        }
        let additions = history
            .iter()
            .filter(|event| {
                event_topic(event, semantic_topics).as_deref() == Some(topic.as_str())
                    && event.id.is_none_or(|id| !selected_ids.contains(&id))
            })
            .take(needed)
            .cloned()
            .collect::<Vec<_>>();
        for event in additions {
            if let Some(id) = event.id {
                selected_ids.insert(id);
            }
            selected.push(event);
        }
    }

    selected.sort_by_key(|event| std::cmp::Reverse(event.occurred_at));
    selected
}

fn inferred_topic(event: &crate::models::ActivityEvent) -> Option<&'static str> {
    if matches!(
        event.app_name.as_str(),
        "Code" | "Visual Studio Code" | "Cursor" | "Cortex Code" | "Xcode"
    ) {
        return Some("Software development");
    }
    let text = format!(
        "{} {} {} {}",
        event.app_name,
        event.window_title.as_deref().unwrap_or_default(),
        event.page_title.as_deref().unwrap_or_default(),
        event.url.as_deref().unwrap_or_default()
    )
    .to_ascii_lowercase();
    [
        (
            "Software development",
            [
                "github",
                "visual studio code",
                "xcode",
                "rust",
                "tauri",
                "typescript",
            ]
            .as_slice(),
        ),
        (
            "Video research",
            ["youtube.com", "vimeo.com", "video"].as_slice(),
        ),
        (
            "Planning and notes",
            ["notion", "obsidian", "notes", "document"].as_slice(),
        ),
        (
            "Communication",
            ["slack", "discord", "mail", "messages"].as_slice(),
        ),
        (
            "Web research",
            ["wikipedia", "docs.", "search", "research"].as_slice(),
        ),
    ]
    .into_iter()
    .find(|(_, signals)| signals.iter().any(|signal| text.contains(signal)))
    .map(|(topic, _)| topic)
}

/// Prototype screen context: summarized segments plus status. With a range
/// (today, 7d, 30d), every summary overlapping it; without one, the 100 most
/// recent.
#[tauri::command]
pub async fn get_screen_context(
    range: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let db = state.db.clone();
    let model_ready = crate::model::is_ready(state.model.as_ref());
    blocking(move || {
        let settings = db.settings()?;
        let segments = match range.as_deref() {
            Some(range) => {
                let (start_at, end_at) = range_bounds(range)?;
                crate::screen_context::segments_between(&db, start_at, end_at)?
            }
            None => crate::screen_context::recent_segments(&db, 100)?,
        };
        Ok(json!({
            "enabled": settings.screen_context_enabled,
            "allDisplays": settings.screen_context_all_displays,
            "accessibilityTrusted": crate::screen_context::accessibility_trusted(),
            "modelReady": model_ready,
            "pendingSnapshots": crate::screen_context::pending_count(&db)?,
            "nextSummaryAt": crate::screen_context::next_summary_at(&db)?,
            "segments": segments,
        }))
    })
    .await
}

/// Summarizes everything buffered now, including the still-open window.
#[tauri::command]
pub async fn summarize_screen_context_now(state: State<'_, AppState>) -> AppResult<usize> {
    let db = state.db.clone();
    let model = state.model.clone();
    blocking(move || {
        crate::model::ensure_ready(model.as_ref())?;
        crate::screen_context::summarize_tick(&db, model.as_ref(), Utc::now().timestamp(), true)
    })
    .await
}

#[tauri::command]
pub async fn get_activity_history(
    range: String,
    query: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<Vec<Value>> {
    let db = state.db.clone();
    blocking(move || activity_history_to_ui(&db, range, query)).await
}

fn activity_history_to_ui(
    db: &Database,
    range: String,
    query: Option<String>,
) -> AppResult<Vec<Value>> {
    let (start_at, end_at) = range_bounds(&range)?;
    let history = match query.filter(|query| !query.is_empty()) {
        // A busy day holds more than one page of events; a link into its
        // morning must still find them.
        None => paged_history(db, start_at, end_at, THREAD_HISTORY_CEILING)?,
        search => db.history(&HistoryRequest {
            start_at,
            end_at,
            search,
            source: None,
            limit: Some(1000),
            offset: None,
        })?,
    };
    let semantic_topics = semantic_topics(&history);
    let editor_workspace_changes = editor_workspace_changes_by_app(db, &history, start_at);
    Ok(history
        .into_iter()
        .map(|event| {
            let semantic_topic = event.id.and_then(|id| semantic_topics.get(&id));
            let modified_files = event_modified_files(&event, &editor_workspace_changes, start_at);
            activity_to_ui_with_topic(event, semantic_topic.map(String::as_str), &modified_files)
        })
        .collect())
}

static ACTIVITY_ICON_CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActivityPreview {
    kind: String,
    url: String,
}

#[tauri::command]
pub async fn get_activity_preview(url: String) -> AppResult<ActivityPreview> {
    activity_preview(&url)
}

fn activity_preview(value: &str) -> AppResult<ActivityPreview> {
    let mut parsed = url::Url::parse(value.trim())
        .map_err(|_| AppError::InvalidInput("Activity preview URL is invalid.".into()))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(AppError::InvalidInput(
            "Activity preview URL must be an HTTP or HTTPS URL without credentials.".into(),
        ));
    }
    parsed.set_fragment(None);

    let Some(video_id) = youtube_video_id(parsed.as_str()) else {
        return Ok(ActivityPreview {
            kind: "link".into(),
            url: parsed.into(),
        });
    };

    Ok(ActivityPreview {
        kind: "youtube".into(),
        url: format!("https://www.youtube.com/watch?v={video_id}"),
    })
}

#[tauri::command]
pub fn open_resource(url: String, state: State<'_, AppState>) -> AppResult<()> {
    let url = reopenable_web_url(&url)?;
    let status = open_external_url(url.as_str())?;
    if status.success() {
        // Memoprism's own account pages are not past work.
        if url.host_str() != Some("memoprism.com") {
            let _ = state
                .db
                .record_product_event("item_opened", None, unix_now());
        }
        Ok(())
    } else {
        Err(AppError::InvalidInput(
            "The system could not open the resource.".into(),
        ))
    }
}

#[tauri::command]
pub fn open_application(app_name: String, state: State<'_, AppState>) -> AppResult<()> {
    let app_name = normalized_application_name(&app_name)?;
    let status = open_native_application(&app_name)?;
    if status.success() {
        let _ = state
            .db
            .record_product_event("item_opened", None, unix_now());
        Ok(())
    } else {
        Err(AppError::InvalidInput(
            "The system could not open the application.".into(),
        ))
    }
}

fn youtube_video_id(value: &str) -> Option<String> {
    let parsed = url::Url::parse(value).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed
        .host_str()?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let candidate = if host == "youtu.be" || host == "www.youtu.be" {
        parsed.path_segments()?.next().map(str::to_string)
    } else if host == "youtube.com" || host.ends_with(".youtube.com") {
        let mut segments = parsed.path_segments()?;
        match segments.next() {
            Some("watch") => parsed
                .query_pairs()
                .find_map(|(key, value)| (key == "v").then(|| value.into_owned())),
            Some("shorts" | "embed" | "live") => segments.next().map(str::to_string),
            _ => None,
        }
    } else if host == "youtube-nocookie.com" || host.ends_with(".youtube-nocookie.com") {
        let mut segments = parsed.path_segments()?;
        (segments.next() == Some("embed"))
            .then(|| segments.next())
            .flatten()
            .map(str::to_string)
    } else {
        None
    }?;

    is_valid_youtube_video_id(&candidate).then_some(candidate)
}

fn is_valid_youtube_video_id(value: &str) -> bool {
    value.len() == 11
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[tauri::command]
pub async fn get_activity_icon(
    app_name: String,
    _url: Option<String>,
) -> AppResult<Option<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let key = format!("app:{app_name}");
        let cache = ACTIVITY_ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Some(icon) = cache
            .lock()
            .expect("activity icon cache poisoned")
            .get(&key)
        {
            return icon.clone();
        }

        let icon = native_application_icon(&app_name);
        cache
            .lock()
            .expect("activity icon cache poisoned")
            .insert(key, icon.clone());
        icon
    })
    .await
    .map_err(|error| AppError::InvalidInput(format!("Could not resolve activity icon: {error}")))
}

#[cfg(target_os = "macos")]
fn native_application_icon(app_name: &str) -> Option<String> {
    let searchable_name = match app_name {
        "Code" => "Visual Studio Code",
        name => name,
    };
    let escaped_name = searchable_name.replace('\\', "\\\\").replace('\'', "\\'");
    let query = format!(
        "kMDItemContentType == 'com.apple.application-bundle' && (kMDItemDisplayName == '{escaped_name}'cd || kMDItemFSName == '{escaped_name}.app'cd)"
    );
    let output = Command::new("/usr/bin/mdfind").arg(query).output().ok()?;
    let app_path = String::from_utf8(output.stdout)
        .ok()?
        .lines()
        .next()?
        .trim()
        .to_owned();
    let resources = Path::new(&app_path).join("Contents/Resources");
    let plist = Path::new(&app_path).join("Contents/Info.plist");
    let icon_name = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleIconFile", "raw", "-o", "-"])
        .arg(&plist)
        .output()
        .ok()
        .filter(|result| result.status.success())
        .and_then(|result| String::from_utf8(result.stdout).ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "AppIcon".into());
    let icon_name = if Path::new(&icon_name).extension().is_some() {
        icon_name
    } else {
        format!("{icon_name}.icns")
    };
    let source = resources.join(icon_name);
    if !source.is_file() {
        return None;
    }

    let digest = format!("{:x}", Sha256::digest(app_path.as_bytes()));
    let cache_dir = std::env::temp_dir().join("memoprism-app-icons");
    fs::create_dir_all(&cache_dir).ok()?;
    let png = cache_dir.join(format!("{digest}.png"));
    if !png.is_file() && !convert_icon_to_png(&source, &png) {
        return None;
    }
    let bytes = fs::read(png).ok()?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

#[cfg(target_os = "macos")]
fn convert_icon_to_png(source: &Path, destination: &PathBuf) -> bool {
    Command::new("/usr/bin/sips")
        .args(["-s", "format", "png"])
        .arg(source)
        .arg("--out")
        .arg(destination)
        .output()
        .is_ok_and(|result| result.status.success())
}

#[cfg(not(target_os = "macos"))]
fn native_application_icon(_app_name: &str) -> Option<String> {
    None
}

#[tauri::command]
pub async fn get_profile(state: State<'_, AppState>) -> AppResult<Value> {
    let db = state.db.clone();
    blocking(move || profile_to_ui(&db)).await
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> AppResult<Value> {
    settings_to_ui(&state)
}

/// Turns the automatic update checks on or off. Apart from [`save_settings`]
/// because it also works without beta access.
#[tauri::command]
pub fn set_update_checks(enabled: bool, state: State<'_, AppState>) -> AppResult<Value> {
    state.db.update_settings(|settings| {
        settings.update_checks_enabled = enabled;
        Ok(())
    })?;
    settings_to_ui(&state)
}

/// The text about the automatic update checks has been on screen.
#[tauri::command]
pub fn update_checks_disclosed(state: State<'_, AppState>) -> AppResult<()> {
    state.db.update_settings(|settings| {
        settings.update_checks_disclosed = true;
        Ok(())
    })
}

#[tauri::command]
pub async fn get_browser_profiles(state: State<'_, AppState>) -> AppResult<Vec<Value>> {
    let db = state.db.clone();
    let profiles = blocking(move || discover_chrome_profiles(&db)).await?;
    Ok(profiles
        .into_iter()
        .map(|profile| {
            json!({
                "id":profile.id,
                "browser":profile.browser,
                "browserName":profile.browser_name,
                "name":profile.name,
                "path":profile.path,
                "selected":profile.selected,
                // `unavailable` profiles (Safari without Full Disk Access)
                // are listed with the reason, but cannot be imported yet.
                "support":if profile.support_level == "unavailable" { "unavailable" } else { "required" },
                "note":profile.note,
                "avatarUrl":profile.avatar_url,
                "color":profile.color,
                "account":profile.account
            })
        })
        .collect())
}

#[tauri::command]
pub fn get_bootstrap_status(state: State<'_, AppState>) -> AppResult<Value> {
    let settings = state.db.settings()?;
    Ok(if settings.initial_profile_completed {
        json!({"phase":"complete","importedEvents":0,"progress":100,"message":"Initial profile is ready."})
    } else {
        state.db.get_setting::<Value>("bootstrap_status")?.unwrap_or_else(||
            json!({"phase":"not-started","importedEvents":0,"progress":0,"message":"Ready to import browser history."})
        )
    })
}

#[tauri::command]
pub fn set_collection_enabled(
    enabled: bool,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    state.db.update_settings(|settings| {
        crate::capture::set_collection_enabled(settings, enabled, unix_now());
        Ok(())
    })?;
    crate::tray::refresh(&app);
    settings_to_ui(&state)
}

#[tauri::command]
pub fn get_capture_state(state: State<'_, AppState>) -> AppResult<CaptureState> {
    crate::tray::current_state(&state.db)
}

/// `duration`: "1h", "tomorrow" (06:00), "indefinite" or "resume".
#[tauri::command]
pub fn set_capture_pause(
    duration: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> AppResult<CaptureState> {
    crate::tray::change_pause(&app, &state.db, &duration)
}

/// One exclusion (or several) whose already-stored matches may be purged.
/// Omitted, the user's current exclusions are used.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExclusionSpec {
    apps: Vec<String>,
    domains: Vec<String>,
    time_windows: Vec<TimeWindow>,
}

fn purge_rules(db: &Database, spec: Option<ExclusionSpec>) -> AppResult<Exclusions> {
    Ok(match spec {
        Some(spec) => {
            let (apps, domains, windows) = exclusions::normalize_exclusion_lists(
                &spec.apps,
                &spec.domains,
                &spec.time_windows,
            )?;
            Exclusions::new(&apps, &domains, &windows)
        }
        None => {
            let settings = db.settings()?;
            Exclusions::new(
                &settings.excluded_apps,
                &settings.excluded_domains,
                &settings.excluded_time_windows,
            )
        }
    })
}

#[tauri::command]
pub async fn preview_exclusion_purge(
    exclusion: Option<ExclusionSpec>,
    state: State<'_, AppState>,
) -> AppResult<PurgeCounts> {
    let db = state.db.clone();
    blocking(move || db.exclusion_purge_preview(&purge_rules(&db, exclusion)?)).await
}

#[tauri::command]
pub async fn purge_excluded_data(
    exclusion: Option<ExclusionSpec>,
    state: State<'_, AppState>,
) -> AppResult<PurgeCounts> {
    let db = state.db.clone();
    let mcp = state.mcp.clone();
    blocking(move || {
        mcp.with_policy_write(|| db.purge_excluded_data(&purge_rules(&db, exclusion)?))
    })
    .await
}

/// Apps seen in the last 30 days, for the exclusions picker.
#[tauri::command]
pub async fn get_recent_apps(state: State<'_, AppState>) -> AppResult<Vec<String>> {
    let db = state.db.clone();
    blocking(move || db.recent_app_names(Utc::now().timestamp() - 30 * 86_400, 40)).await
}

#[tauri::command]
pub fn request_accessibility_permission(state: State<'_, AppState>) -> bool {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn();
    }
    collection_status(&state.db, &state.runtime)
        .map(|status| status.accessibility_available)
        .unwrap_or(false)
}

/// Where macOS lists the browsers Memoprism may ask whether a window is private.
#[tauri::command]
pub fn open_automation_settings() -> AppResult<()> {
    #[cfg(target_os = "macos")]
    std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Automation")
        .spawn()?;
    Ok(())
}

#[tauri::command]
pub fn set_browser_profiles(profile_ids: Vec<String>, state: State<'_, AppState>) -> AppResult<()> {
    let available = available_profile_ids(&state.db)?;
    state.db.update_settings(|settings| {
        settings.selected_chrome_profiles = validated_profile_selection(
            &profile_ids,
            &available,
            &settings.selected_chrome_profiles,
        )?;
        Ok(())
    })
}

/// Profiles that may be part of a selection: every importable profile, plus
/// an unavailable one (Safari without Full Disk Access) only if it was
/// already selected, so it can be kept or cleared but never newly chosen.
fn available_profile_ids(db: &Database) -> AppResult<Vec<String>> {
    Ok(discover_chrome_profiles(db)?
        .into_iter()
        .filter(|profile| profile.support_level != "unavailable" || profile.selected)
        .map(|profile| profile.id)
        .collect())
}

/// A profile deleted in Chrome after it was selected is dropped rather than
/// blocking every later change; an ID that was never selected must exist.
fn validated_profile_selection(
    requested: &[String],
    available: &[String],
    previous: &[String],
) -> AppResult<Vec<String>> {
    if requested
        .iter()
        .any(|id| !available.contains(id) && !previous.contains(id))
    {
        return Err(AppError::InvalidInput(
            "A selected browser profile is unavailable.".into(),
        ));
    }
    let mut seen = HashSet::new();
    let selection = requested
        .iter()
        .filter(|id| available.contains(id) && seen.insert(id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    if !requested.is_empty() && selection.is_empty() {
        return Err(AppError::InvalidInput(
            "Select at least one browser profile.".into(),
        ));
    }
    Ok(selection)
}

/// Imports selected Chrome history, then builds the first profile when the
/// local model is ready. Without a model only the 30-day retention window is
/// imported, so no temporary bootstrap history lingers waiting for a profile;
/// the scheduler builds the first profile (with the 90-day import) as soon as
/// the model is ready.
#[tauri::command]
pub async fn start_bootstrap(state: State<'_, AppState>) -> AppResult<Value> {
    let _permit = acquire_refresh(&state.refresh_lock)?;
    let (db, model) = (state.db.clone(), state.model.clone());
    if !is_ready(model.as_ref()) {
        return blocking(move || {
            let imported = import_selected_chrome_history(&db, 30)?;
            let value = json!({
                "phase":"complete",
                "importedEvents":imported,
                "progress":100,
                "message":"Local context is ready. Memoprism builds your first profile automatically once the local model is ready."
            });
            db.set_setting("bootstrap_status", &value)?;
            Ok(value)
        })
        .await;
    }
    blocking(move || build_first_profile(&db, model.as_ref())).await
}

/// Imports up to 90 days of selected history and generates the first
/// profile; days 31–90 are deleted once the profile is committed.
fn build_first_profile(db: &Database, model: &dyn ModelProvider) -> AppResult<Value> {
    db.set_setting(
        "bootstrap_status",
        &json!({"phase":"importing","importedEvents":0,"progress":20,"message":"Importing selected Chrome history…"}),
    )?;
    let imported = import_selected_chrome_history(db, 90)?;
    db.set_setting(
        "bootstrap_status",
        &json!({"phase":"profiling","importedEvents":imported,"progress":70,"message":"Generating the first profile…"}),
    )?;
    match tasks::refresh_profile(model, db, "bootstrap") {
        Ok(_) => {
            let value = json!({"phase":"complete","importedEvents":imported,"progress":100,"message":"Initial profile and recommendations are ready."});
            db.set_setting("bootstrap_status", &value)?;
            Ok(value)
        }
        Err(error) => {
            let value = json!({"phase":"error","importedEvents":imported,"progress":70,"message":error.to_string()});
            db.set_setting("bootstrap_status", &value)?;
            Err(error)
        }
    }
}

#[tauri::command]
pub async fn reimport_chrome_history(state: State<'_, AppState>) -> AppResult<Value> {
    let refresh_lock = state.refresh_lock.clone();
    let _permit = tauri::async_runtime::spawn_blocking(move || {
        wait_for_refresh(&refresh_lock, Duration::from_secs(120))
    })
    .await
    .map_err(|error| {
        AppError::InvalidInput(format!(
            "Could not wait for the active profile refresh: {error}"
        ))
    })??;

    let db = state.db.clone();
    blocking(move || import_selected_chrome_history(&db, 30)).await?;
    // The import is useful on its own; the profile refresh waits for the model.
    if is_ready(state.model.as_ref()) {
        let (db, model) = (state.db.clone(), state.model.clone());
        blocking(move || tasks::refresh_profile(model.as_ref(), &db, "manual")).await?;
    }
    profile_to_ui(&state.db)
}

#[tauri::command]
pub async fn refresh_profile(state: State<'_, AppState>) -> AppResult<Value> {
    ensure_ready(state.model.as_ref())?;
    let _permit = acquire_refresh(&state.refresh_lock)?;
    let (db, model) = (state.db.clone(), state.model.clone());
    blocking(move || tasks::refresh_profile(model.as_ref(), &db, "manual")).await?;
    profile_to_ui(&state.db)
}

#[tauri::command]
pub async fn save_profile_correction(
    id: Option<String>,
    label: String,
    description: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    if label.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "Correction label is required.".into(),
        ));
    }
    let now = Utc::now().timestamp();
    let existing = id.as_deref().and_then(|candidate| {
        state
            .db
            .corrections()
            .ok()?
            .into_iter()
            .find(|item| item.id == candidate)
    });
    let correction = UserCorrection {
        id: id.unwrap_or_else(|| Uuid::new_v4().to_string()),
        subject: label.trim().into(),
        value: description.unwrap_or_default().trim().into(),
        created_at: existing.map(|item| item.created_at).unwrap_or(now),
        updated_at: now,
        ..Default::default()
    };
    state.db.upsert_correction(&correction)?;
    let mut profile = profile_to_ui(&state.db)?;
    profile["memorySync"] = json!({
        "status":"local-only",
        "message":"Saved locally and available to Memoprism's on-device memory retrieval."
    });
    Ok(profile)
}

/// Adds, renames or retires a project. `kind` is `project_add`, `project_rename`
/// (with `target`, the current name) or `project_retire`; `id` edits an existing
/// correction. The response carries `savedCorrectionId` so the UI can undo, or
/// `restoredProject` when adding a retired project restored it instead.
#[tauri::command]
pub async fn save_project_correction(
    kind: String,
    name: String,
    target: Option<String>,
    id: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    // Projects are shared with agents, so a change goes through the policy lock
    // and notifies connected clients, like removing a correction.
    state.mcp.with_policy_write(|| {
        save_project_correction_in(&state.db, &kind, &name, target.as_deref(), id)
    })
}

fn save_project_correction_in(
    db: &Database,
    kind: &str,
    name: &str,
    target: Option<&str>,
    id: Option<String>,
) -> AppResult<Value> {
    let kind = crate::models::CorrectionKind::parse(kind)
        .filter(|kind| *kind != crate::models::CorrectionKind::Note)
        .ok_or_else(|| AppError::InvalidInput("Unknown project correction.".into()))?;
    let (name, target) = crate::projects::validate_project_correction(kind, name, target)
        .map_err(AppError::InvalidInput)?;
    let same = |value: &str| {
        crate::work_threads::normalized_words(value) == crate::work_threads::normalized_words(&name)
    };
    let retirements = db
        .corrections()?
        .into_iter()
        .filter(|item| {
            item.kind == crate::models::CorrectionKind::ProjectRetire && same(&item.subject)
        })
        .collect::<Vec<_>>();
    match kind {
        crate::models::CorrectionKind::ProjectRename if !retirements.is_empty() => {
            return Err(AppError::InvalidInput(format!(
                "{name} is retired — restore it first."
            )));
        }
        crate::models::CorrectionKind::ProjectRename => {
            if let Some(from) = target.as_deref() {
                crate::project_registry::check_rename_correction(db, from, &name)?;
            }
        }
        // Adding a retired project restores it; it is added only if restoring
        // alone does not bring it back.
        crate::models::CorrectionKind::ProjectAdd if !retirements.is_empty() => {
            for retirement in &retirements {
                db.remove_correction(&retirement.id)?;
            }
            let present = crate::projects::resolved(db)?
                .active
                .iter()
                .any(|project| same(&project.name));
            let mut profile = if present {
                profile_to_ui(db)?
            } else {
                save_project_correction_in(db, kind.as_str(), &name, None, id)?
            };
            profile["restoredProject"] = json!(name);
            return Ok(profile);
        }
        _ => {}
    }
    let now = Utc::now().timestamp();
    let existing = id.as_deref().and_then(|candidate| {
        db.corrections()
            .ok()?
            .into_iter()
            .find(|item| item.id == candidate)
    });
    let correction = UserCorrection {
        id: id.unwrap_or_else(|| Uuid::new_v4().to_string()),
        kind,
        subject: name,
        target,
        value: String::new(),
        created_at: existing.map(|item| item.created_at).unwrap_or(now),
        updated_at: now,
    };
    db.upsert_project_correction(&correction)?;
    let mut profile = profile_to_ui(db)?;
    profile["savedCorrectionId"] = json!(correction.id);
    Ok(profile)
}

#[tauri::command]
pub fn remove_profile_correction(id: String, state: State<'_, AppState>) -> AppResult<Value> {
    let removed = state.mcp.with_policy_write(|| {
        let removed = state
            .db
            .corrections()?
            .into_iter()
            .find(|item| item.id == id);
        state.db.remove_correction(&id)?;
        Ok(removed)
    })?;
    let undo = removed.map(|item| state.undo.keep(Change::Correction(item)));
    with_undo(profile_to_ui(&state.db)?, undo)
}

/// `value` with the id that takes the change back.
fn with_undo(mut value: Value, undo: Option<String>) -> AppResult<Value> {
    if let Some(id) = undo {
        value["undoId"] = json!(id);
    }
    Ok(value)
}

/// Takes back one of the last few one-click removals, by the `undoId` its
/// command returned. Under the policy lock, like the removal.
#[tauri::command]
pub async fn undo_change(undo_id: String, state: State<'_, AppState>) -> AppResult<()> {
    let change = state.undo.take(&undo_id)?;
    let (db, hub) = (state.db.clone(), state.mcp.clone());
    blocking(move || hub.with_policy_write(|| crate::undo::restore(&db, &change, unix_now()))).await
}

#[tauri::command]
pub fn dismiss_profile_inference(id: String, state: State<'_, AppState>) -> AppResult<Value> {
    let hidden = state.mcp.with_policy_write(|| {
        let hidden = state.db.update_settings(|settings| {
            let new = !settings.suppressed_profile_items.contains(&id);
            if new {
                settings.suppressed_profile_items.push(id.clone());
            }
            Ok(new)
        })?;
        // A dismissed suggestion is ignored and a dismissed project
        // archived; the registry prunes agents' allowlists.
        state.db.sync_project_registry()?;
        Ok(hidden)
    })?;
    let undo = hidden.then(|| state.undo.keep(Change::Inference(id)));
    with_undo(profile_to_ui(&state.db)?, undo)
}

/// The facts and decisions for the app's own screens, as the user typed them.
fn facts_view(db: &Database, now: i64) -> AppResult<personal_facts::FactsView> {
    let mut view = personal_facts::view(db, now)?;
    let addresses = Addresses::load(db, Owner::Fact)?;
    for facts in [
        &mut view.confirmed,
        &mut view.needs_review,
        &mut view.earlier,
    ] {
        addresses.facts(facts);
    }
    Ok(view)
}

#[tauri::command]
pub async fn get_personal_facts(
    state: State<'_, AppState>,
) -> AppResult<crate::intelligence::personal_facts::FactsView> {
    let db = state.db.clone();
    blocking(move || facts_view(&db, unix_now())).await
}

/// The user's answer to one fact or decision (`approve`, `edit`, `change`,
/// `reject`, `delete`, `still_true`, `no_longer_true`). `reason` and
/// `ruled_out` are the user's words, for `edit` and `change`; `ends_on` is a
/// plan's last day ("YYYY-MM-DD", empty for none), for `edit`. Under the policy
/// lock, so an agent's read never races a removal.
#[tauri::command]
pub async fn personal_fact_action(
    id: String,
    action: String,
    text: Option<String>,
    reason: Option<String>,
    ruled_out: Option<String>,
    ends_on: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<crate::intelligence::personal_facts::FactsView> {
    let (db, mcp, undo) = (state.db.clone(), state.mcp.clone(), state.undo.clone());
    blocking(move || {
        let now = unix_now();
        let words = personal_facts::Words {
            text: text.as_deref(),
            reason: reason.as_deref(),
            ruled_out: ruled_out.as_deref(),
            ends_on: ends_on.as_deref(),
        };
        let rejected = mcp.with_policy_write(|| {
            let rejected = match action.as_str() {
                "reject" => personal_facts::before_rejecting(&db, &id)?,
                _ => None,
            };
            personal_facts::act(&db, &id, &action, words, now)?;
            Ok(rejected)
        })?;
        let mut view = facts_view(&db, now)?;
        view.undo_id = rejected.map(|fact| undo.keep(Change::Fact(fact)));
        Ok(view)
    })
    .await
}

/// Stores a decision the user entered: what they chose and, if they said so,
/// why and what they ruled out.
#[tauri::command]
pub async fn add_personal_decision(
    choice: String,
    reason: Option<String>,
    ruled_out: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<crate::intelligence::personal_facts::FactsView> {
    let (db, mcp) = (state.db.clone(), state.mcp.clone());
    blocking(move || {
        let now = unix_now();
        let words = personal_facts::Words {
            text: Some(&choice),
            reason: reason.as_deref(),
            ruled_out: ruled_out.as_deref(),
            ends_on: None,
        };
        mcp.with_policy_write(|| personal_facts::add_decision(&db, words, now))?;
        facts_view(&db, now)
    })
    .await
}

/// Confirms an inferred interest, skill or pattern as a fact about the user.
#[tauri::command]
pub async fn confirm_profile_item(id: String, state: State<'_, AppState>) -> AppResult<Value> {
    let (db, mcp) = (state.db.clone(), state.mcp.clone());
    blocking(move || {
        mcp.with_policy_write(|| personal_facts::confirm_profile_item(&db, &id, unix_now()))?;
        profile_to_ui(&db)
    })
    .await
}

#[tauri::command]
pub fn save_profile_summary(summary: String, state: State<'_, AppState>) -> AppResult<Value> {
    if summary.chars().count() > 600 {
        return Err(AppError::InvalidInput(
            "Profile summary must be 600 characters or fewer.".into(),
        ));
    }
    let mut profile = state.db.profile()?;
    let before = std::mem::replace(&mut profile.summary, summary.trim().into());
    state
        .mcp
        .with_policy_write(|| state.db.update_latest_profile(&profile))?;
    let cleared = profile.summary.is_empty() && !before.is_empty();
    let undo = cleared.then(|| state.undo.keep(Change::Summary(before)));
    with_undo(profile_to_ui(&state.db)?, undo)
}

#[tauri::command]
pub fn get_model_status(state: State<'_, AppState>) -> ModelStatus {
    state.model.status()
}

#[tauri::command]
pub fn get_model_info(state: State<'_, AppState>) -> ModelInfo {
    state.local_model.info()
}

/// Starts or resumes the model download; once the model is installed this
/// restarts the local runtime instead (the Retry action).
#[tauri::command]
pub fn download_model(state: State<'_, AppState>) -> AppResult<ModelInfo> {
    state.local_model.download()?;
    Ok(state.local_model.info())
}

#[tauri::command]
pub fn save_settings(
    settings: Value,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let requested_profiles = settings
        .get("selectedBrowserProfileIds")
        .and_then(Value::as_array)
        .map(|values| string_array(values));
    let available_profiles = match requested_profiles {
        Some(_) => Some(available_profile_ids(&state.db)?),
        None => None,
    };
    state.mcp.with_policy_write(|| {
        state.db.update_settings(|current| {
            if let Some(enabled) = settings
                .get("behavioralGuidanceEnabled")
                .and_then(Value::as_bool)
            {
                current.behavioral_guidance_enabled = enabled;
            }
            if let Some(enabled) = settings
                .get("predictionExperimentEnabled")
                .and_then(Value::as_bool)
            {
                current.prediction_experiment_enabled = enabled;
            }
            if let Some(threshold) = settings
                .get("predictionDisplayThreshold")
                .and_then(Value::as_f64)
            {
                current.prediction_display_threshold = threshold.clamp(0.0, 1.0);
            }
            if let Some(enabled) = settings
                .get("crashReportingEnabled")
                .and_then(Value::as_bool)
            {
                current.crash_reporting_enabled = enabled;
            }
            if let Some(enabled) = settings
                .get("usageReportingEnabled")
                .and_then(Value::as_bool)
            {
                if enabled && !current.usage_reporting_enabled {
                    current.usage_reporting_started_at = Some(unix_now());
                }
                if !enabled {
                    current.usage_reporting_started_at = None;
                }
                current.usage_reporting_enabled = enabled;
            }
            if let Some(enabled) = settings.get("labsEnabled").and_then(Value::as_bool) {
                current.labs_enabled = enabled;
            }
            if let Some(enabled) = settings
                .get("screenContextEnabled")
                .and_then(Value::as_bool)
            {
                current.screen_context_enabled = enabled;
            }
            if let Some(enabled) = settings
                .get("screenContextAllDisplays")
                .and_then(Value::as_bool)
            {
                current.screen_context_all_displays = enabled;
            }
            if let Some(enabled) = settings.get("gitContextEnabled").and_then(Value::as_bool) {
                current.git_context_enabled = enabled;
            }
            if let Some(enabled) = settings.get("launchAtLogin").and_then(Value::as_bool) {
                current.launch_at_login = enabled;
                if enabled {
                    app.autolaunch().enable().map_err(|error| {
                        AppError::InvalidInput(format!("Could not enable launch at login: {error}"))
                    })?;
                } else {
                    app.autolaunch().disable().map_err(|error| {
                        AppError::InvalidInput(format!(
                            "Could not disable launch at login: {error}"
                        ))
                    })?;
                }
            }
            let apps = settings
                .get("excludedApps")
                .and_then(Value::as_array)
                .map(|values| raw_string_array(values));
            let domains = settings
                .get("excludedDomains")
                .and_then(Value::as_array)
                .map(|values| raw_string_array(values));
            let windows = settings
                .get("excludedTimeWindows")
                .map(|value| serde_json::from_value::<Vec<TimeWindow>>(value.clone()))
                .transpose()
                .map_err(|_| AppError::InvalidInput("The time windows are invalid.".into()))?;
            if apps.is_some() || domains.is_some() || windows.is_some() {
                let (apps, domains, windows) = exclusions::normalize_exclusion_lists(
                    apps.as_deref().unwrap_or(&current.excluded_apps),
                    domains.as_deref().unwrap_or(&current.excluded_domains),
                    windows.as_deref().unwrap_or(&current.excluded_time_windows),
                )?;
                current.excluded_apps = apps;
                current.excluded_domains = domains;
                current.excluded_time_windows = windows;
            }
            if let (Some(requested), Some(available)) = (&requested_profiles, &available_profiles) {
                current.selected_chrome_profiles = validated_profile_selection(
                    requested,
                    available,
                    &current.selected_chrome_profiles,
                )?;
            }
            Ok(())
        })?;
        let saved = state.db.settings()?;
        crate::diagnostics::set_crash_enabled(saved.crash_reporting_enabled);
        // Turning screen context off deletes its raw buffer now, not on the
        // next scheduler tick.
        if !saved.screen_context_enabled {
            crate::screen_context::clear_buffer(&state.db)?;
        } else if !saved.screen_context_all_displays {
            crate::screen_context::clear_visible(&state.db)?;
        }
        Ok(())
    })?;
    // Time windows change whether capture is recording right now.
    crate::tray::refresh(&app);
    settings_to_ui(&state)
}

#[tauri::command]
pub fn dismiss_recommendation(
    id: String,
    feedback: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<()> {
    state.db.dismiss_recommendation(&id, feedback.as_deref())
}

#[tauri::command]
pub fn record_product_event(
    event_type: String,
    thread_id: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<()> {
    state
        .db
        .record_product_event(&event_type, thread_id.as_deref(), Utc::now().timestamp())
}

#[tauri::command]
pub fn get_diagnostic_report(
    state: State<'_, AppState>,
) -> AppResult<crate::diagnostics::DiagnosticReport> {
    crate::diagnostics::report(
        &state.db,
        &crate::diagnostics::directory(&state.db),
        unix_now(),
    )
}
#[tauri::command]
pub fn clear_crash_reports(state: State<'_, AppState>) -> AppResult<()> {
    crate::diagnostics::clear(&crate::diagnostics::directory(&state.db))
}
/// Where feedback goes, or `None` when this build has no address.
#[tauri::command]
pub fn get_feedback_address() -> Option<&'static str> {
    crate::diagnostics::recipient()
}
#[tauri::command]
pub fn open_feedback(
    report: Option<crate::diagnostics::DiagnosticReport>,
    state: State<'_, AppState>,
) -> AppResult<()> {
    if let Some(report) = &report {
        let settings = state.db.settings()?;
        if (report.crashes.is_some() && !settings.crash_reporting_enabled)
            || (report.usage.is_some() && !settings.usage_reporting_enabled)
        {
            return Err(AppError::InvalidInput(
                "Diagnostics reporting was disabled. Review the current settings.".into(),
            ));
        }
    }
    if !open_external_url(&crate::diagnostics::mailto(report.as_ref())?)?.success() {
        return Err(AppError::InvalidInput(
            "Could not open the mail app.".into(),
        ));
    }
    Ok(())
}

#[tauri::command]
pub async fn get_predictions_dashboard(
    state: State<'_, AppState>,
) -> AppResult<PredictionDashboard> {
    let db = state.db.clone();
    blocking(move || {
        let settings = db.settings()?;
        prediction::dashboard(&db, &settings, Utc::now().timestamp())
    })
    .await
}

#[tauri::command]
pub async fn get_prediction_history(
    state: State<'_, AppState>,
) -> AppResult<Vec<PredictionHistoryItem>> {
    let db = state.db.clone();
    blocking(move || db.prediction_history(250)).await
}

#[tauri::command]
pub async fn generate_predictions(state: State<'_, AppState>) -> AppResult<PredictionDashboard> {
    let _permit = acquire_prediction(&state.prediction_lock)?;
    let (db, model) = (state.db.clone(), state.model.clone());
    blocking(move || {
        let settings = db.settings()?;
        prediction::evaluate_due_predictions(&db, &settings, Utc::now().timestamp())?;
        prediction::generate_prediction_set(&db, model.as_ref(), &settings)?;
        prediction::dashboard(&db, &settings, Utc::now().timestamp())
    })
    .await
}

#[tauri::command]
pub fn record_prediction_feedback(
    prediction_id: String,
    feedback: String,
    state: State<'_, AppState>,
) -> AppResult<()> {
    if !matches!(feedback.as_str(), "correct" | "incorrect" | "dismissed") {
        return Err(AppError::InvalidInput(
            "Unsupported prediction feedback.".into(),
        ));
    }
    if !state
        .db
        .record_prediction_feedback(&prediction_id, &feedback, None)?
    {
        return Err(AppError::InvalidInput("Prediction was not found.".into()));
    }
    Ok(())
}

fn unix_now() -> i64 {
    Utc::now().timestamp()
}

#[tauri::command]
pub async fn get_context_overview(state: State<'_, AppState>) -> AppResult<ContextOverview> {
    let db = state.db.clone();
    blocking(move || {
        crate::view_cache::views().get_or_compute(
            &db,
            "context",
            crate::view_cache::VIEW_TTL,
            || agent::overview(&db, &db.settings()?, unix_now()),
        )
    })
    .await
}

#[tauri::command]
pub async fn review_goal(
    goal_id: String,
    status: String,
    title: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<ContextOverview> {
    let db = state.db.clone();
    blocking(move || {
        let settings = db.settings()?;
        agent::review_goal(
            &db,
            &settings,
            &goal_id,
            &status,
            title.as_deref(),
            unix_now(),
        )
    })
    .await
}

#[tauri::command]
pub async fn get_workflows(state: State<'_, AppState>) -> AppResult<Vec<Workflow>> {
    let db = state.db.clone();
    blocking(move || agent::workflows(&db)).await
}

#[tauri::command]
pub async fn rescan_workflows(state: State<'_, AppState>) -> AppResult<Vec<Workflow>> {
    let db = state.db.clone();
    blocking(move || {
        let settings = db.settings()?;
        agent::refresh_workflows(&db, &settings, unix_now())
    })
    .await
}

#[tauri::command]
pub fn review_workflow(
    workflow_id: String,
    status: String,
    title: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<Workflow> {
    agent::review_workflow(
        &state.db,
        &workflow_id,
        &status,
        title.as_deref(),
        unix_now(),
    )
}

fn mcp_overview(state: &AppState) -> AppResult<Value> {
    let now = unix_now();
    state.db.mcp_sweep_requests(now)?;
    // A selected project that no longer exists is dropped from each agent's
    // list (after a save too, which returns this overview), so it is never
    // shared again under a reused name.
    state.db.mcp_prune_project_allowlists()?;
    let clients = state.db.mcp_clients()?;
    let pending = state
        .db
        .mcp_requests()?
        .into_iter()
        .filter(|request| request.status == "pending")
        .collect::<Vec<_>>();
    let global_grants = state
        .db
        .mcp_grants()?
        .into_iter()
        .filter(|grant| {
            grant.client_id.is_none()
                && grant.revoked_at.is_none()
                && grant.expires_at.is_none_or(|at| at > now)
        })
        .collect::<Vec<_>>();
    // Current projects for the per-agent project control. `id` is what an
    // allowlist stores (it survives renames); `key`/`keys` are kept for
    // older views.
    let projects = crate::projects::resolved(&state.db)?
        .active
        .iter()
        .map(|project| {
            let keys = std::iter::once(&project.name)
                .chain(&project.aliases)
                .map(|name| crate::projects::project_key(name))
                .filter(|key| !key.is_empty())
                .collect::<Vec<_>>();
            json!({"id":project.id,"name":project.name,"key":crate::projects::project_key(&project.name),"keys":keys})
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"clients":clients,"pending":pending,"globalGrants":global_grants,"projects":projects,"sharingPaused":state.db.settings()?.agent_sharing_paused,"binaryPath":crate::mcp::config::mcp_binary_path().ok(),"serverRunning":state.mcp_running}),
    )
}
#[tauri::command]
pub fn get_mcp_overview(state: State<'_, AppState>) -> AppResult<Value> {
    mcp_overview(&state)
}

#[tauri::command]
pub fn create_mcp_client(
    kind: String,
    label: String,
    grants: Vec<crate::mcp::store::GrantInput>,
    client_id: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let path = crate::mcp::config::mcp_binary_path()?;
    let (client, token) = state
        .mcp
        .create_client(&kind, &label, client_id.as_deref(), &grants)?;
    Ok(json!({"client":client,"token":token,"snippets":crate::mcp::config::snippets(&path,&token)}))
}
#[tauri::command]
pub fn rotate_mcp_client_token(client_id: String, state: State<'_, AppState>) -> AppResult<Value> {
    let path = crate::mcp::config::mcp_binary_path()?;
    let (token, replaced) = state.mcp.rotate_client_token(&client_id)?;
    let client = state
        .db
        .mcp_client(&client_id)?
        .ok_or_else(|| AppError::InvalidInput("That AI app is no longer connected.".into()))?;
    let undo = replaced.map(|token| state.undo.keep(Change::Token(token)));
    with_undo(
        json!({"client":client,"token":token,"snippets":crate::mcp::config::snippets(&path,&token)}),
        undo,
    )
}
/// Adds this connection to Claude Desktop's own settings, on the user's press.
/// `token` is the one just shown to them; only the app that owns it is set up.
#[tauri::command]
pub async fn connect_claude_desktop(
    client_id: String,
    token: String,
    state: State<'_, AppState>,
) -> AppResult<()> {
    let db = state.db.clone();
    blocking(move || {
        let client = db.mcp_client(&client_id)?;
        if !client.is_some_and(|client| client.kind == "claude_desktop")
            || !db.mcp_token_matches(&client_id, &token)?
        {
            return Err(AppError::InvalidInput(
                "This connection has changed since. Make a new one and try again.".into(),
            ));
        }
        let binary = crate::mcp::config::mcp_binary_path()?;
        crate::mcp::claude_desktop::connect(&binary, &token)
    })
    .await
}
#[tauri::command]
pub fn revoke_mcp_client(client_id: String, state: State<'_, AppState>) -> AppResult<Value> {
    let revoked = state.mcp.revoke_client(&client_id)?;
    let undo = revoked.map(|client| state.undo.keep(Change::Revoked(client)));
    with_undo(mcp_overview(&state)?, undo)
}
#[tauri::command]
pub fn remove_mcp_client(client_id: String, state: State<'_, AppState>) -> AppResult<Value> {
    let removed = state.mcp.remove_client(&client_id)?;
    let undo = removed.map(|client| state.undo.keep(Change::Removed(client)));
    with_undo(mcp_overview(&state)?, undo)
}
/// Every fact, decision and note an AI app could get from the profile: this
/// one, with its project limits, or any without. Local and read-only: nothing
/// is sent, no request is recorded.
#[tauri::command]
pub async fn preview_shared_profile(
    client_id: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<crate::mcp::serve::SharedProfile> {
    let db = state.db.clone();
    blocking(move || {
        let client = client_id
            .map(|id| {
                db.mcp_client(&id)?
                    .ok_or_else(|| AppError::InvalidInput("This AI app is no longer here.".into()))
            })
            .transpose()?;
        crate::mcp::serve::shared_profile(&db, client.as_ref(), unix_now())
    })
    .await
}
/// The user read that closing the window keeps Memoprism running: closes it
/// now, and without asking from here on.
#[tauri::command]
pub fn confirm_window_close(app: tauri::AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    state.db.update_settings(|settings| {
        settings.close_notice_seen = true;
        Ok(())
    })?;
    crate::tray::hide_window(&app);
    Ok(())
}
#[tauri::command]
pub fn quit_app(app: tauri::AppHandle) {
    app.exit(0);
}
#[tauri::command]
pub fn set_mcp_grant(
    client_id: Option<String>,
    input: crate::mcp::store::GrantInput,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    state.mcp.set_grant(client_id.as_deref(), &input)?;
    mcp_overview(&state)
}
/// Limits which projects an agent may see: `null` = every project, `[]` =
/// none, otherwise registry ids (or, for compatibility, names) of active or
/// archived projects. Stored as ids.
#[tauri::command]
pub fn set_mcp_project_allowlist(
    client_id: String,
    projects: Option<Vec<String>>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    state
        .mcp
        .set_project_allowlist(&client_id, projects.as_deref())?;
    mcp_overview(&state)
}
#[tauri::command]
pub fn revoke_mcp_grant(grant_id: String, state: State<'_, AppState>) -> AppResult<Value> {
    state.mcp.revoke_grant(&grant_id)?;
    mcp_overview(&state)
}
#[tauri::command]
pub fn decide_mcp_request(
    request_id: String,
    decision: String,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    state.mcp.decide_request(
        &request_id,
        if decision == "allow_hour" {
            "allow_1h"
        } else {
            &decision
        },
    )?;
    mcp_overview(&state)
}
#[tauri::command]
pub fn set_agent_sharing_paused(paused: bool, state: State<'_, AppState>) -> AppResult<Value> {
    state.mcp.set_sharing_paused(paused)?;
    mcp_overview(&state)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpAuditFilter {
    client_id: Option<String>,
    decision: Option<String>,
    tool: Option<String>,
    range: Option<String>,
    before_id: Option<i64>,
    limit: Option<usize>,
}
#[tauri::command]
pub fn get_mcp_audit(
    filter: McpAuditFilter,
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::mcp::store::AuditRow>> {
    let days = match filter.range.as_deref() {
        Some("24h") => 1,
        Some("7d") => 7,
        Some("30d") => 30,
        Some("90d") | None => 90,
        _ => return Err(AppError::InvalidInput("Invalid audit date range".into())),
    };
    state.db.mcp_audit(&crate::mcp::store::AuditFilter {
        client_id: filter.client_id,
        decision: filter.decision,
        tool: filter.tool,
        since: Some(unix_now() - days * 86400),
        before_id: filter.before_id,
        limit: filter.limit,
    })
}
#[tauri::command]
pub async fn export_mcp_audit(format: String, state: State<'_, AppState>) -> AppResult<String> {
    if !matches!(format.as_str(), "csv" | "json") {
        return Err(AppError::InvalidInput("Choose CSV or JSON".into()));
    }
    let db = state.db.clone();
    blocking(move || {
        let mut filter = crate::mcp::store::AuditFilter {
            since: Some(unix_now() - 90 * 86400),
            limit: Some(200),
            ..Default::default()
        };
        let mut rows = Vec::new();
        loop {
            let page = db.mcp_audit(&filter)?;
            if page.is_empty() {
                break;
            }
            filter.before_id = page.last().map(|row| row.id);
            rows.extend(page);
        }
        let directory = dirs::download_dir()
            .ok_or_else(|| AppError::InvalidInput("Downloads folder unavailable".into()))?;
        let stem = format!("memoprism-agent-audit-{}", Local::now().format("%Y%m%d"));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut path = directory.join(format!("{stem}.{format}"));
        let mut suffix = 1;
        let mut file = loop {
            match options.open(&path) {
                Ok(file) => break file,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    path = directory.join(format!("{stem}-{suffix}.{format}"));
                    suffix += 1;
                }
                Err(e) => return Err(e.into()),
            }
        };
        use std::io::Write;
        if format == "json" {
            serde_json::to_writer_pretty(&mut file, &rows)?;
        } else {
            let columns = [
                "id",
                "at",
                "clientId",
                "clientLabel",
                "reportedName",
                "tool",
                "scope",
                "range",
                "queryPreview",
                "decision",
                "reason",
                "grantId",
                "requestId",
                "itemCount",
                "bytes",
                "durationMs",
                "details",
                "projectNames",
            ];
            writeln!(file, "{}", columns.join(","))?;
            for row in rows {
                let value = serde_json::to_value(row)?;
                let cells = columns
                    .into_iter()
                    .map(|c| {
                        let v = &value[c];
                        let mut s = if v.is_null() {
                            String::new()
                        } else if let Some(s) = v.as_str() {
                            s.to_owned()
                        } else {
                            v.to_string()
                        };
                        if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
                            s.insert(0, '\'');
                        }
                        format!("\"{}\"", s.replace('"', "\"\""))
                    })
                    .collect::<Vec<_>>();
                writeln!(file, "{}", cells.join(","))?;
            }
        }
        file.sync_all()?;
        Ok(path.to_string_lossy().into_owned())
    })
    .await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| AppError::InvalidInput(format!("Background work failed: {error}")))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiChatMessage {
    pub role: String,
    pub content: String,
}

/// Answers the last message. `on_text` gets the answer piece by piece while it
/// is written; what is returned is the whole of it.
#[tauri::command]
pub async fn chat(
    messages: Vec<UiChatMessage>,
    mode: Option<String>,
    thread_context: Option<ThreadContext>,
    project: Option<String>,
    request_id: Option<String>,
    on_text: tauri::ipc::Channel<String>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let running = CHATS.start(request_id);
    let last = messages
        .last()
        .ok_or_else(|| AppError::InvalidInput("A chat message is required.".into()))?;
    if last.role != "user" || last.content.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "The final chat message must be a non-empty user question.".into(),
        ));
    }
    if last.content.chars().count() > MAX_CHAT_QUESTION_CHARS {
        return Err(AppError::InvalidInput(format!(
            "The question may contain at most {MAX_CHAT_QUESTION_CHARS} characters."
        )));
    }
    let mode = mode.unwrap_or_else(|| "optimized".into());
    if mode != "optimized" {
        return Err(AppError::InvalidInput(
            "Memoprism answers with compact, query-complete context; Full Context is comparison-only."
                .into(),
        ));
    }
    ensure_ready(state.model.as_ref())?;
    let mut thread_context = validated_thread_context(thread_context)?;
    if let Some(context) = thread_context.as_mut() {
        context.modified_files = allowed_thread_modified_files(&state.db.settings()?, context);
    }
    // Never plan for more than the local model's context window.
    let request_budget =
        configured_request_token_budget().min(i64::from(state.model.context_window()));
    let question_tokens = estimated_tokens(&last.content);
    let history_token_budget = MAX_CHAT_HISTORY_TOKENS.min(
        request_budget
            .saturating_sub(CHAT_OUTPUT_TOKEN_RESERVE)
            .saturating_sub(question_tokens)
            .saturating_sub(900),
    );
    let history =
        bounded_chat_history(&messages[..messages.len() - 1], history_token_budget.max(0));
    let conversation_text = history
        .iter()
        .map(|message| format!("{}: {}", message.role, message.content))
        .collect::<Vec<_>>()
        .join("\n");
    let non_context_tokens = estimated_tokens(&compose_measured_prompt(
        "",
        &conversation_text,
        &last.content,
    ));
    let safe_input_limit = request_budget
        .saturating_sub(CHAT_OUTPUT_TOKEN_RESERVE)
        .saturating_mul(85)
        / 100;
    let available_context_tokens = safe_input_limit.saturating_sub(non_context_tokens);
    if available_context_tokens < 800 {
        return Err(AppError::InvalidInput(
            "The question and recent conversation leave no safe context budget; shorten the question or start a new chat."
                .into(),
        ));
    }
    let now = Utc::now().timestamp();
    let (today_start, _) = range_bounds("today")?;
    let activity_summary = json!({
        "today":state.db.chat_activity_summary(today_start, now)?,
        "7d":state.db.chat_activity_summary(now - 7 * 86_400, now)?,
        "30d":state.db.chat_activity_summary(now - 30 * 86_400, now)?
    });
    // A question about one project is answered from that project only: its
    // understanding leads the context and activity facts come from its sessions.
    let rules = Exclusions::from_settings(&state.db.settings()?);
    let mut scoped = chat_project_scope(&state.db, &rules, project.as_deref(), now)?;
    if let Some(understanding) = &mut scoped {
        let addresses = Addresses::load(&state.db, Owner::Item)?;
        addresses.understood(&mut understanding.decisions, As::StandIn);
        addresses.understood(&mut understanding.history, As::StandIn);
    }
    if scoped.is_some() {
        // The server-side project unit replaces the client's thread context:
        // its events carry no ids to check against the project's sessions and
        // may come from another thread, as may its files and apps.
        thread_context = None;
    }
    let (profile, corrections) = crate::projects::ask_profile(&state.db)?;
    let memory_query = memory_query_text(&last.content, thread_context.as_ref());
    let mut approved = {
        let (db, model) = (state.db.clone(), state.model.clone());
        let (rules, query) = (rules.clone(), memory_query.clone());
        let cancel = running.token.clone();
        blocking(move || {
            personal_facts::for_question_by_meaning(
                &db,
                &rules,
                &query,
                MAX_CHAT_FACTS,
                now,
                model.as_ref(),
                &cancel,
            )
        })
        .await?
    };
    // It is done by now, unless this question needed no choice of facts.
    stop_preparing();
    if running.token.is_cancelled() {
        return Err(AppError::ModelUnavailable("The answer was stopped.".into()));
    }
    let activity_query = activity_query_text(&last.content, &history, thread_context.as_ref());
    let addresses = Addresses::load(&state.db, Owner::Fact)?;
    addresses.shared(&mut approved, As::StandIn);
    let retrieved_memories = chat_memories(
        &state.db,
        &profile,
        &corrections,
        &approved,
        &memory_query,
        scoped.as_ref(),
    )?;
    let memory_provider = "local-profile";
    let span = asked::span(&last.content, today_start, now);
    let (activity_start, activity_end) = (span.start, span.end);
    let scope_events = match &scoped {
        Some(understanding) => {
            chat_fact_scope(&state.db, understanding, activity_start, activity_end)?
        }
        None => None,
    };
    let mut activity_facts = state.db.query_activity_facts_in(
        &activity_query,
        activity_start,
        activity_end,
        &rules,
        scope_events.as_ref(),
    )?;
    let mut asked_evidence = asked::load(
        &state.db,
        &rules,
        &last.content,
        &crate::db::meaningful_query_terms(&activity_query),
        &span,
        now,
        scope_events.as_ref(),
    )?;
    addresses.shared(&mut asked_evidence.decided, As::StandIn);
    if asked_evidence.app_switches.is_some() {
        // The order of apps answers it; word matches only distract.
        activity_facts.clear();
    }
    if let Some(understanding) = &scoped {
        // The project's own understanding carries its decisions.
        asked_evidence.decided.clear();
        asked_evidence.screens = project_screens(
            &state.db,
            &rules,
            &understanding.project,
            &last.content,
            &span,
            now,
        )?;
    }
    // "What was I working on yesterday?" has no word to look up: the answer is
    // what that time held. A selected thread or earlier subject keeps its topic.
    let asked_period = if span.whole_period
        && asked_evidence.app_switches.is_none()
        && period::has_no_topic(&activity_query)
    {
        let scope = scoped
            .as_ref()
            .zip(scope_events.as_ref())
            .map(|(understanding, event_ids)| period::Scope {
                event_ids,
                project_keys: &understanding.project.keys,
            });
        Some(period::load(
            &state.db,
            &rules,
            activity_start,
            activity_end,
            scope.as_ref(),
        )?)
    } else {
        None
    };
    if asked_period.is_some() && scoped.is_none() {
        // The period brings its own.
        asked_evidence.screens.clear();
    }
    // Scoped answers name files from the project's own sessions (its
    // understanding); the editor's working tree may belong to another project.
    if scoped.is_none() && crate::db::recent_file_activity_intent(&last.content) {
        let modified_files = chat_modified_files(
            &state.db,
            thread_context.as_ref(),
            activity_start,
            activity_end,
        );
        for facts in &mut activity_facts {
            facts.modified_files.clone_from(&modified_files);
        }
    }
    let baseline_context = build_baseline_context(
        &profile,
        &corrections,
        &activity_summary,
        &retrieved_memories,
        &activity_facts,
        thread_context.as_ref(),
    );
    // The packer counts with the analytics estimate; three quarters keeps
    // the package inside the budget under the stricter estimate the model
    // gate applies, which allows up to a third more tokens.
    let context_budget = configured_context_token_budget().min(available_context_tokens * 3 / 4);
    let project_text = scoped.as_ref().map(|understanding| {
        crate::intelligence::understanding::chat_context_text(
            understanding,
            (context_budget.max(0) as usize) / 3,
        )
    });
    let optimized_package = build_scoped_context_package(
        &asked_evidence,
        &retrieved_memories,
        &activity_facts,
        thread_context.as_ref(),
        scoped
            .as_ref()
            .zip(project_text.as_deref())
            .map(|(understanding, text)| (understanding.project.name.as_str(), text)),
        asked_period
            .as_ref()
            .map(|period| (span.label.as_str(), period)),
        context_budget,
    );
    let optimized_context = &optimized_package.text;
    let baseline_prompt =
        compose_measured_prompt(&baseline_context, &conversation_text, &last.content);
    let optimized_prompt =
        compose_measured_prompt(optimized_context, &conversation_text, &last.content);
    let (system, question) = (optimized_context.clone(), last.content.clone());
    let model = state.model.clone();
    let started = Instant::now();
    let cancel = running.token.clone();
    let on_text: OnText = Arc::new(move |piece: &str| {
        // A window that is gone has nobody left to show the answer to.
        let _ = on_text.send(piece.to_string());
    });
    let completion = blocking(move || {
        tasks::chat_cancellable(
            model.as_ref(),
            &system,
            &history,
            &question,
            &cancel,
            Some(on_text),
        )
    })
    .await?;
    let latency_ms = started.elapsed().as_millis() as i64;
    let actual_input_tokens = completion.input_tokens.map(i64::from);
    let measurement = provider_scaled_measurement(
        &baseline_prompt,
        &optimized_prompt,
        actual_input_tokens,
        &mode,
    );
    let output_tokens = completion
        .output_tokens
        .map(i64::from)
        .or_else(|| Some(estimated_tokens(&completion.text)));
    let run = InferenceRun {
        id: Uuid::new_v4().to_string(),
        timestamp: Utc::now().to_rfc3339(),
        model: completion.model.clone(),
        baseline_input_tokens: measurement.baseline_input_tokens,
        optimized_input_tokens: measurement.optimized_input_tokens,
        tokens_saved: measurement.tokens_saved(),
        reduction_percent: measurement.reduction_percent(),
        actual_input_tokens,
        output_tokens,
        latency_ms,
        memory_count: retrieved_memories.len() as i64,
        context_budget_tokens: optimized_package.manifest.budget_tokens,
        context_estimated_tokens: optimized_package.manifest.estimated_tokens,
        context_units_considered: optimized_package.manifest.units_considered as i64,
        context_units_sent: optimized_package.manifest.units_sent as i64,
        context_units_omitted: optimized_package.manifest.units_omitted as i64,
        context_detail_level: optimized_package.manifest.detail_level.clone(),
        mode,
        memory_provider: memory_provider.into(),
        measurement_method: measurement.measurement_method,
    };
    if running.token.is_cancelled() {
        return Err(AppError::ModelUnavailable("The answer was stopped.".into()));
    }
    state.db.record_inference_run(&run)?;
    // Beside the text, not in it: a follow-up sends the text to the model again.
    let addresses = private_addresses::behind(&state.db, &completion.text)?;
    Ok(json!({
        "message":{
            "id":Uuid::new_v4().to_string(),
            "role":"assistant",
            "content":completion.text,
            "addresses":addresses,
            "createdAt":Utc::now().to_rfc3339()
        },
        "retrievedMemories":retrieved_memories
    }))
}

/// The preparation that is running, if any.
static PREPARING: Mutex<Option<CancelToken>> = Mutex::new(None);

fn stop_preparing() {
    let preparing = PREPARING
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    if let Some(cancel) = preparing {
        cancel.cancel();
    }
}

/// Called when the user starts typing a question: the model reads what every
/// question shares, so that only the question is left to read once it is asked.
/// Nothing is written or kept, and a failure only means a slower answer.
#[tauri::command]
pub async fn prepare_chat(state: State<'_, AppState>) -> AppResult<()> {
    if !is_ready(state.model.as_ref()) {
        return Ok(());
    }
    let cancel = CancelToken::default();
    stop_preparing();
    *PREPARING.lock().unwrap_or_else(|error| error.into_inner()) = Some(cancel.clone());
    let (db, model) = (state.db.clone(), state.model.clone());
    blocking(move || {
        let opening = package_opening(configured_context_token_budget());
        tasks::prepare_chat(model.as_ref(), &opening, &cancel)?;
        let rules = Exclusions::from_settings(&db.settings()?);
        personal_facts::prepare_for_question(&db, &rules, unix_now(), model.as_ref(), &cancel)
    })
    .await
}

/// Stops the chat request the app started as `request_id`: the model stops
/// working on it and nothing is recorded for it.
#[tauri::command]
pub fn cancel_chat(request_id: String) {
    CHATS.cancel(&request_id);
}

/// The status line and recent work share one bounded history read.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NowActivity {
    last_recorded_at: Option<i64>,
    recent: Vec<RecentWork>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecentWork {
    title: String,
    app_name: String,
    started_at: String,
    source: crate::models::ActivitySource,
    #[serde(skip_serializing_if = "Option::is_none")]
    domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

#[tauri::command]
pub async fn get_now_activity(
    include_recent: bool,
    state: State<'_, AppState>,
) -> AppResult<NowActivity> {
    let db = state.db.clone();
    blocking(move || now_activity(&db, unix_now(), include_recent)).await
}

fn now_activity(db: &Database, now: i64, include_recent: bool) -> AppResult<NowActivity> {
    let rules = Exclusions::from_settings(&db.settings()?);
    let mut newest = db.history(&HistoryRequest {
        start_at: 0,
        end_at: now,
        search: None,
        source: None,
        limit: Some(1000),
        offset: None,
    })?;
    newest.retain(|event| !rules.matches_event(event));
    let last_recorded_at = newest
        .iter()
        .map(|event| exclusions::event_interval(event).1.min(now))
        .max();

    if !include_recent {
        return Ok(NowActivity {
            last_recorded_at,
            recent: vec![],
        });
    }
    // History is newest first. Keep the original event time for Activity links.
    // A browser title alone could be a message subject. Only show pages
    // when we can check their domain, even when the title looks ordinary.
    newest.retain(|event| {
        event.occurred_at >= now - 7 * 86_400
            && (event.url.is_some() || !exclusions::is_browser_event(event))
    });
    let titles = crate::work_threads::clean_titles(&newest);
    let mut seen_titles = HashSet::new();
    let mut seen_urls = HashSet::new();
    let recent = newest
        .iter()
        .zip(titles)
        .filter_map(|(event, title)| recent_work(event, title?, &rules))
        .filter(|item| {
            seen_titles.insert(item.title.to_lowercase())
                && item
                    .url
                    .as_ref()
                    .is_none_or(|url| seen_urls.insert(url.clone()))
        })
        .take(3)
        .collect();
    Ok(NowActivity {
        last_recorded_at,
        recent,
    })
}

/// More conservative than a deliberate search: these titles appear on launch.
fn recent_work(
    event: &crate::models::ActivityEvent,
    title: String,
    rules: &Exclusions,
) -> Option<RecentWork> {
    use crate::{agent::normalize, intelligence::evidence};
    let private = |category: &str| {
        matches!(
            category,
            "email" | "communication" | "calendar" | "sensitive"
        )
    };
    let app_name = evidence::clean_text(&event.app_name, 128)?;
    let title = evidence::clean_text(&title, 180)?;
    if normalize::is_noise_app(&app_name)
        || private(normalize::app_category(&app_name))
        || title.eq_ignore_ascii_case(&app_name)
        || matches!(
            title.to_ascii_lowercase().as_str(),
            "new tab" | "start page" | "untitled" | "about:blank"
        )
        || evidence::is_search_event(event)
        || period::is_sign_in(Some(&title), event.url.as_deref())
        || rules.mentions_excluded(&title)
        || personal_facts::sensitive(&title)
    {
        return None;
    }
    let (domain, url) = if let Some(raw) = event.url.as_deref() {
        let safe = safe_web_url(raw)?;
        let parsed = url::Url::parse(&safe).ok()?;
        let host = parsed
            .host_str()?
            .trim_end_matches('.')
            .trim_start_matches("www.");
        // The workflow classifier knows individual providers. Also protect
        // self-hosted mail and shared services such as icloud.com/mail.
        let mail = |part: &str| matches!(part, "mail" | "webmail" | "inbox" | "owa");
        if private(normalize::domain_category(host, parsed.path()))
            || host.split('.').any(mail)
            || parsed.path().to_ascii_lowercase().split('/').any(mail)
            || raw.to_ascii_lowercase().contains("#mail")
            || personal_facts::sensitive(&safe)
        {
            return None;
        }
        // Dropping a query or fragment can change the destination. Keep those
        // visits accessible through the timeline without sending the raw URL.
        (
            Some(host.to_owned()),
            (!raw.contains(['?', '#'])).then_some(safe),
        )
    } else {
        (None, None)
    };
    Some(RecentWork {
        title,
        app_name,
        domain,
        url,
        source: event.source,
        started_at: timestamp(event.occurred_at),
    })
}

const MAX_WORK_SEARCH_QUERY_CHARS: usize = 500;
const MAX_WORK_SEARCH_ACTIVITY_HITS: usize = 12;
const MAX_WORK_SEARCH_MEMORY_HITS: usize = 4;
const MAX_WORK_SEARCH_FACT_HITS: usize = 6;
/// Approved facts and decisions one Ask answer can draw on.
const MAX_CHAT_FACTS: usize = 6;
const MAX_CHAT_PROJECT_SCREENS: usize = 4;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkSearchHit {
    pub kind: &'static str,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occurrences: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_confirmed: Option<bool>,
    /// The Activity row (`get_activity_history` id) this was last seen in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkSearchResult {
    pub query: String,
    pub range_label: String,
    pub terms: Vec<String>,
    pub hits: Vec<WorkSearchHit>,
    /// The question named a time and no topic: the hits are what that time held.
    pub whole_period: bool,
    /// The question named a time whose activity is past the 30 days kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted: Option<crate::intelligence::dates::Deleted>,
    /// The project the search was limited to, when one was given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// Local, model-free search of past work: activity titles, screen summaries
/// and Memory that share a meaningful word with the question. With
/// `project` (thread id, name or alias) only that project's memory, sessions
/// and session evidence are searched.
#[tauri::command]
pub async fn search_work(
    query: String,
    project: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<WorkSearchResult> {
    let db = state.db.clone();
    blocking(move || {
        let now = Utc::now().timestamp();
        match project
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(project) => search_work_project(&db, &query, project, now),
            None => {
                let (today_start, _) = range_bounds("today")?;
                search_work_local(&db, &query, today_start, now)
            }
        }
    })
    .await
}

fn checked_search_query(query: &str) -> AppResult<&str> {
    let query = query.trim();
    let length = query.chars().count();
    if length < 2 {
        return Err(AppError::InvalidInput(
            "Type at least two characters to search.".into(),
        ));
    }
    if length > MAX_WORK_SEARCH_QUERY_CHARS {
        return Err(AppError::InvalidInput(format!(
            "The search may contain at most {MAX_WORK_SEARCH_QUERY_CHARS} characters."
        )));
    }
    Ok(query)
}

/// [`search_work`] limited to one project, in the same result shape.
pub(crate) fn search_work_project(
    db: &Database,
    query: &str,
    project: &str,
    now: i64,
) -> AppResult<WorkSearchResult> {
    use crate::intelligence::{
        memory_store::{self, Provenance},
        understanding,
    };
    let query = checked_search_query(query)?;
    let rules = Exclusions::from_settings(&db.settings()?);
    let search =
        understanding::search_project(db, &rules, project, query, now)?.ok_or_else(|| {
            AppError::InvalidInput(format!(
                "Memoprism does not know a project named \"{project}\"."
            ))
        })?;
    let (today_start, _) = range_bounds("today")?;
    let span = asked::span(query, today_start, now);
    if span.clock {
        // A clock time asks what was in front then, not for its words.
        let ids = understanding::project_event_ids(db, &search.project, span.start, span.end)?;
        let seen = asked::load(db, &rules, query, &[], &span, now, Some(&ids))?;
        return Ok(WorkSearchResult {
            query: query.into(),
            range_label: format!("{}, {}", search.project.name, span.label),
            terms: search.terms,
            hits: moment_hits(seen.clock.iter().flat_map(|(_, moments)| moments)),
            whole_period: false,
            deleted: seen.deleted,
            project: Some(search.project.name),
        });
    }
    let addresses = Addresses::load(db, Owner::Item)?;
    let mut hits = search
        .hits
        .into_iter()
        .map(|mut hit| {
            if let (Some(id), Some(_)) = (&hit.item_id, hit.item_kind) {
                addresses.text(id, &mut hit.title);
                if let Some(detail) = hit
                    .detail
                    .as_mut()
                    .filter(|text| text.contains("[redacted]"))
                {
                    if let Ok(Some(stored)) = memory_store::item_by_id(db, id) {
                        let mut typed = stored.clone();
                        addresses.item(&mut typed);
                        for (name, stored, typed) in [
                            ("reason", stored.reason, typed.reason),
                            ("ruled out", stored.ruled_out, typed.ruled_out),
                        ] {
                            if let (Some(stored), Some(typed)) = (stored, typed) {
                                *detail = detail.replacen(
                                    &format!("{name}: {stored}"),
                                    &format!("{name}: {typed}"),
                                    1,
                                );
                            }
                        }
                    }
                }
            }
            let (kind, source) = match hit.kind {
                "memory" => ("memory", "memory"),
                // Attached resources are the user's own material: shown
                // with Memory, marked by their source.
                "resource" => ("memory", "resource"),
                "screen" => ("screen", "screen"),
                "session" => ("activity", "session"),
                _ => ("activity", "project"),
            };
            WorkSearchHit {
                kind,
                title: hit.title,
                detail: hit.detail,
                url: hit.url,
                app_name: hit.app_name,
                source: Some(source.into()),
                last_seen_at: Some(timestamp(hit.at)),
                occurrences: Some(hit.occurrences as i64),
                user_confirmed: (kind == "memory")
                    .then_some(hit.provenance == Provenance::UserConfirmed),
                event_id: None,
            }
        })
        .collect::<Vec<_>>();
    if asked::wants_oldest_first(query) {
        oldest_hits_first(&mut hits);
    }
    let time = |at: i64| {
        Local
            .timestamp_opt(at, 0)
            .single()
            .map(|time| time.format("%b %-d, %H:%M").to_string())
            .unwrap_or_default()
    };
    let range = match (search.since, search.until) {
        (Some(since), Some(until)) => format!("{} to {}", time(since), time(until)),
        (Some(since), None) => format!("since {}", time(since)),
        (None, _) => "the last 60 days".into(),
    };
    Ok(WorkSearchResult {
        query: query.into(),
        range_label: format!("{}, {range}", search.project.name),
        terms: search.terms,
        hits,
        whole_period: false,
        deleted: asked::deleted(db, &span, now)?,
        project: Some(search.project.name),
    })
}

pub(crate) fn search_work_local(
    db: &Database,
    query: &str,
    today_start: i64,
    now: i64,
) -> AppResult<WorkSearchResult> {
    let query = checked_search_query(query)?;
    let terms = crate::db::meaningful_query_terms(query);
    let span = asked::span(query, today_start, now);
    let (start_at, end_at) = (span.start, span.end);
    // A stated time ("yesterday", "since last week") is a filter: only what
    // was seen inside it, and no undated Memory.
    let states_time = span.stated;
    let exclusions = Exclusions::from_settings(&db.settings()?);
    let mut found = asked::load(db, &exclusions, query, &terms, &span, now, None)?;
    Addresses::load(db, Owner::Fact)?.shared(&mut found.decided, As::Typed);
    if let Some(switches) = &found.app_switches {
        return Ok(WorkSearchResult {
            query: query.into(),
            range_label: "the last 24 hours".into(),
            terms,
            hits: moment_hits(switches),
            whole_period: false,
            deleted: None,
            project: None,
        });
    }
    if span.whole_period {
        let period = period::load(db, &exclusions, start_at, end_at, None)?;
        let mut hits = period_hits(&period);
        hits.extend(found.decided.iter().map(fact_hit));
        if found.oldest_first {
            oldest_hits_first(&mut hits);
        }
        return Ok(WorkSearchResult {
            query: query.into(),
            range_label: span.label,
            terms: Vec::new(),
            hits,
            whole_period: true,
            deleted: found.deleted,
            project: None,
        });
    }

    let mut facts = db.query_activity_facts(query, start_at, end_at, &exclusions)?;
    if states_time {
        for facts in &mut facts {
            facts
                .recent_items
                .retain(|item| item.last_seen_at >= start_at && item.last_seen_at <= end_at);
        }
    }
    let mut hits = seen_hits(&facts, &found.screens, &terms);
    if let Some((_, moments)) = &found.clock {
        // What was in front then, app-only rows included, after word matches.
        let mut moments = moment_hits(moments);
        moments.retain(|moment| !hits.iter().any(|hit| hit.event_id == moment.event_id));
        hits.extend(moments);
    }
    hits.extend(found.decided.iter().map(fact_hit));
    if found.oldest_first {
        oldest_hits_first(&mut hits);
    }

    let settings = db.settings()?;
    let (mut profile, corrections) = crate::projects::ask_profile(db)?;
    // Memory shown in the UI follows the same rules as memory shared with agents:
    // dismissed inferences and anything naming an excluded app or site stay hidden.
    let visible = |section: &str, values: Vec<String>| {
        values
            .into_iter()
            .filter(|value| {
                !settings
                    .suppressed_profile_items
                    .contains(&stable_profile_id(section, value))
                    && !exclusions.mentions_excluded(value)
            })
            .collect::<Vec<_>>()
    };
    profile.interests = visible("interests", std::mem::take(&mut profile.interests));
    profile.skills = visible("skills", std::mem::take(&mut profile.skills));
    profile.patterns = visible("patterns", std::mem::take(&mut profile.patterns));
    profile.active_projects = visible("projects", std::mem::take(&mut profile.active_projects));
    if exclusions.mentions_excluded(&profile.summary) {
        profile.summary.clear();
    }
    if !states_time {
        let facts =
            personal_facts::for_question(db, &exclusions, query, MAX_WORK_SEARCH_FACT_HITS, now)?;
        let mut typed = facts.clone();
        Addresses::load(db, Owner::Fact)?.shared(&mut typed, As::Typed);
        hits.extend(typed.iter().map(fact_hit));
        let mut memories = safe_local_search(&profile, &corrections, query, 8);
        memories.retain(|memory| !facts.iter().any(|fact| same_text(&fact.text, &memory.text)));
        hits.extend(memory_hits(&memories, &terms, &exclusions));
        // Resources attached to projects (undated, like Memory).
        hits.extend(
            crate::intelligence::understanding::search_resources(db, &exclusions, query)?
                .into_iter()
                .map(|hit| WorkSearchHit {
                    kind: "memory",
                    title: hit.title,
                    detail: hit.detail,
                    url: hit.url,
                    app_name: None,
                    source: Some("resource".into()),
                    last_seen_at: Some(timestamp(hit.at)),
                    occurrences: None,
                    user_confirmed: Some(true),
                    event_id: None,
                }),
        );
    }

    Ok(WorkSearchResult {
        query: query.into(),
        range_label: span.label,
        terms,
        hits,
        whole_period: false,
        deleted: found.deleted,
        project: None,
    })
}

pub(crate) const DEFAULT_QUERY_RANGE_LABEL: &str = "the last 30 days";

// ------------------------------------------------------------ project understanding

const DEFAULT_BRIEF_BUDGET_TOKENS: usize = 1_500;
const MIN_BRIEF_BUDGET_TOKENS: usize = 150;
const MAX_BRIEF_BUDGET_TOKENS: usize = 8_000;

/// What Memoprism understands about one project (thread id, name or alias);
/// `None` when it names no current project.
#[tauri::command]
pub async fn get_project_understanding(
    project: String,
    state: State<'_, AppState>,
) -> AppResult<Option<crate::intelligence::understanding::ProjectUnderstanding>> {
    let db = state.db.clone();
    blocking(move || project_understanding_for_ui(&db, &project, Utc::now().timestamp())).await
}

fn project_understanding_for_ui(
    db: &Database,
    project: &str,
    now: i64,
) -> AppResult<Option<crate::intelligence::understanding::ProjectUnderstanding>> {
    use crate::intelligence::understanding::{project_understanding, Purpose};
    // Refresh before checking the view cache: a newly created project or a
    // newly captured event must be reflected on the first view/poll.
    crate::intelligence::refresh_sessions(db, now)?;
    crate::view_cache::views().get_or_compute(
        db,
        &format!("understanding:{project}"),
        crate::view_cache::VIEW_TTL,
        || {
            let rules = Exclusions::from_settings(&db.settings()?);
            let mut found = project_understanding(db, &rules, project, now, Purpose::Ui)?;
            if let Some(understanding) = &mut found {
                let addresses = Addresses::load(db, Owner::Item)?;
                addresses.understood(&mut understanding.decisions, As::Typed);
                addresses.understood(&mut understanding.history, As::Typed);
            }
            Ok(found)
        },
    )
}

/// A Markdown brief of one project for a fresh AI session: the `sections`
/// asked for (ids, all by default), within about `budget_tokens`.
#[tauri::command]
pub async fn get_project_brief(
    project: String,
    sections: Option<Vec<String>>,
    budget_tokens: Option<usize>,
    resource_ids: Option<Vec<String>>,
    state: State<'_, AppState>,
) -> AppResult<Option<crate::intelligence::understanding::ProjectBrief>> {
    use crate::intelligence::understanding::{
        project_understanding, render_brief, selected_knowledge, Purpose, BRIEF_SECTION_IDS,
    };
    if let Some(unknown) = sections
        .iter()
        .flatten()
        .find(|id| !BRIEF_SECTION_IDS.contains(&id.as_str()))
    {
        return Err(AppError::InvalidInput(format!(
            "Unknown brief section \"{unknown}\"."
        )));
    }
    let budget = budget_tokens
        .unwrap_or(DEFAULT_BRIEF_BUDGET_TOKENS)
        .clamp(MIN_BRIEF_BUDGET_TOKENS, MAX_BRIEF_BUDGET_TOKENS);
    let db = state.db.clone();
    blocking(move || {
        crate::intelligence::refresh_sessions(&db, Utc::now().timestamp())?;
        let rules = Exclusions::from_settings(&db.settings()?);
        let Some(mut understanding) = project_understanding(
            &db,
            &rules,
            &project,
            Utc::now().timestamp(),
            Purpose::Brief,
        )?
        else {
            return Ok(None);
        };
        // The resources the user picked replace the pinned ones.
        if let Some(ids) = &resource_ids {
            understanding.knowledge =
                selected_knowledge(&db, &rules, &understanding.project.project_id, ids)?;
        }
        Ok(Some(render_brief(
            &understanding,
            sections.as_deref(),
            budget,
        )))
    })
    .await
}

/// The user's action on a project memory item: `confirm`, `edit` (with
/// `text`), `dispute`, `forget`, `resolve` or `reopen`. Returns the item
/// afterwards (`None` once forgotten).
#[tauri::command]
pub async fn project_memory_action(
    item_id: String,
    action: String,
    text: Option<String>,
    reason: Option<String>,
    ruled_out: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<Option<crate::intelligence::memory_store::MemoryItem>> {
    use crate::intelligence::memory_store::{
        apply_user_action, change_decision, explain_decision, DecisionWords, UserAction,
    };
    let words = DecisionWords { reason, ruled_out };
    if matches!(action.as_str(), "change" | "explain") {
        let (db, mcp) = (state.db.clone(), state.mcp.clone());
        return blocking(move || {
            let now = Utc::now().timestamp();
            mcp.with_policy_write(|| match action.as_str() {
                "change" => {
                    change_decision(&db, &item_id, text.as_deref().unwrap_or(""), &words, now)
                        .map(Some)
                }
                _ => explain_decision(&db, &item_id, &words, now),
            })
        })
        .await;
    }
    let action = match action.as_str() {
        "confirm" => UserAction::Confirm,
        "edit" => UserAction::Edit(
            text.filter(|text| !text.trim().is_empty())
                .ok_or_else(|| AppError::InvalidInput("Editing needs the new text.".into()))?,
        ),
        "dispute" => UserAction::Dispute,
        "forget" => UserAction::Forget,
        "resolve" => UserAction::Resolve,
        "reopen" => UserAction::Reopen,
        _ => return Err(AppError::InvalidInput("Unsupported memory action.".into())),
    };
    let db = state.db.clone();
    blocking(move || apply_user_action(&db, &item_id, action, Utc::now().timestamp())).await
}

/// Adds something the user states about a project (user-confirmed).
#[tauri::command]
pub async fn add_project_memory(
    project: String,
    kind: String,
    text: String,
    reason: Option<String>,
    ruled_out: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<crate::intelligence::memory_store::MemoryItem> {
    use crate::intelligence::{memory_store, understanding};
    let kind = memory_store::MemoryKind::parse(kind.trim())
        .ok_or_else(|| AppError::InvalidInput("Unsupported memory kind.".into()))?;
    let db = state.db.clone();
    blocking(move || {
        let rules = Exclusions::from_settings(&db.settings()?);
        let resolved = understanding::resolve_project(&db, &rules, &project)?.ok_or_else(|| {
            AppError::InvalidInput(format!(
                "Memoprism does not know a project named \"{project}\"."
            ))
        })?;
        memory_store::add_user_item_with(
            &db,
            &resolved.name,
            kind,
            &text,
            &memory_store::DecisionWords { reason, ruled_out },
            Utc::now().timestamp(),
        )
    })
    .await
}

/// Project memory with history, for one project or all of them.
#[tauri::command]
pub async fn list_project_memory(
    project: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::intelligence::understanding::ProjectMemory>> {
    let db = state.db.clone();
    blocking(move || {
        let rules = Exclusions::from_settings(&db.settings()?);
        let addresses = Addresses::load(&db, Owner::Item)?;
        let mut memory =
            crate::intelligence::understanding::project_memory(&db, &rules, project.as_deref())?;
        for row in memory.iter_mut().flat_map(|project| &mut project.items) {
            addresses.item(&mut row.item);
        }
        Ok(memory)
    })
    .await
}

/// Active reports agents sent about projects, newest first.
#[tauri::command]
pub async fn list_agent_reports(
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::intelligence::understanding::AgentReportView>> {
    let db = state.db.clone();
    blocking(move || {
        let rules = Exclusions::from_settings(&db.settings()?);
        crate::intelligence::understanding::agent_reports(&db, &rules)
    })
    .await
}

/// Deletes an agent report and what only it supported.
#[tauri::command]
pub async fn delete_agent_report(id: String, state: State<'_, AppState>) -> AppResult<bool> {
    let db = state.db.clone();
    blocking(move || crate::intelligence::memory_store::delete_agent_report(&db, &id)).await
}

/// "7 days" as whole words, so "17 days" is not read as a week.
pub(crate) fn names_seven_days(query: &str) -> bool {
    let words = query
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    words.windows(2).any(|pair| pair == ["7", "days"])
}

/// Whether the question states a time: one `query_activity_range` understands,
/// or a date.
pub(crate) fn states_time(query: &str) -> bool {
    query_range_label(query) != DEFAULT_QUERY_RANGE_LABEL
        || crate::intelligence::dates::names_time(query)
}

/// Plain-language name of the range `query_activity_range` picks.
pub(crate) fn query_range_label(query: &str) -> &'static str {
    query_range(query, 0, 0).2
}

/// A web URL safe to show: http(s), no userinfo, no query or fragment.
pub(crate) fn safe_web_url(value: &str) -> Option<String> {
    let mut url = url::Url::parse(value.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
    {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    let url = url.to_string();
    crate::context::safe_detail(&url, 2_000).filter(|safe| *safe == url)
}

fn url_label(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let host = url.host_str()?.trim_start_matches("www.");
    crate::context::safe_detail(&format!("{host}{}", url.path().trim_end_matches('/')), 300)
}

fn activity_hit(item: &crate::models::RecentActivityItem) -> Option<WorkSearchHit> {
    let url = item.url.as_deref().and_then(safe_web_url);
    let app_name = crate::context::safe_detail(&item.app_name, 100);
    let title = item
        .title
        .as_deref()
        .and_then(|title| crate::context::safe_detail(title, 300))
        .or_else(|| url.as_deref().and_then(url_label))
        // Only a row that never had a title is named by its app.
        .or_else(|| {
            (item.title.is_none() && item.url.is_none())
                .then(|| app_name.clone())
                .flatten()
        })?;
    Some(WorkSearchHit {
        kind: "activity",
        title,
        detail: None,
        url,
        app_name,
        source: Some(crate::context::recent_item_source(&item.source).into()),
        last_seen_at: Some(timestamp(item.last_seen_at)),
        occurrences: Some(item.occurrences),
        user_confirmed: None,
        event_id: item.event_id.map(|id| id.to_string()),
    })
}

/// Matching items across subjects, one per page or title, best match to the
/// query first, then newest.
fn activity_hits(facts: &[crate::models::QueryActivityFacts], terms: &[String]) -> Vec<RankedHit> {
    let mut hits = Vec::<(String, RankedHit)>::new();
    for item in facts.iter().flat_map(|facts| &facts.recent_items) {
        let Some(hit) = activity_hit(item) else {
            continue;
        };
        let key = match &hit.url {
            Some(url) => format!("url:{url}"),
            None => format!("title:{}", hit.title.to_lowercase()),
        };
        if let Some((_, existing)) = hits.iter_mut().find(|(k, _)| *k == key) {
            if item.last_seen_at > existing.at {
                existing.at = item.last_seen_at;
                existing.hit.last_seen_at = Some(timestamp(item.last_seen_at));
                existing.hit.event_id = item.event_id.map(|id| id.to_string());
            }
            existing.hit.occurrences = existing.hit.occurrences.max(Some(item.occurrences));
            continue;
        }
        hits.push((
            key,
            RankedHit {
                at: item.last_seen_at,
                text: crate::db::recent_item_text(item),
                hit,
            },
        ));
    }
    let mut hits = hits.into_iter().map(|(_, hit)| hit).collect::<Vec<_>>();
    rank_hits(&mut hits, terms);
    hits.truncate(MAX_WORK_SEARCH_ACTIVITY_HITS);
    hits
}

/// A hit with the text it matched by, which may say more than it shows.
struct RankedHit {
    at: i64,
    text: String,
    hit: WorkSearchHit,
}

fn rank_hits(hits: &mut Vec<RankedHit>, terms: &[String]) {
    let texts = hits.iter().map(|hit| hit.text.clone()).collect::<Vec<_>>();
    let mut ranked = crate::db::query_relevance(&texts, terms)
        .into_iter()
        .zip(std::mem::take(hits))
        .collect::<Vec<_>>();
    ranked.sort_by(|(left_score, left), (right_score, right)| {
        right_score
            .total_cmp(left_score)
            .then_with(|| right.at.cmp(&left.at))
    });
    hits.extend(ranked.into_iter().map(|(_, hit)| hit));
}

/// Activity and screen summaries in one order, so an exact match on screen
/// comes before a generic window title.
fn seen_hits(
    facts: &[crate::models::QueryActivityFacts],
    screens: &[crate::screen_context::Segment],
    terms: &[String],
) -> Vec<WorkSearchHit> {
    let mut hits = activity_hits(facts, terms);
    hits.extend(screens.iter().filter_map(|segment| {
        Some(RankedHit {
            at: segment.ended_at,
            text: asked::segment_text(segment),
            hit: screen_hit(segment)?,
        })
    }));
    rank_hits(&mut hits, terms);
    hits.into_iter().map(|hit| hit.hit).collect()
}

fn screen_hit(segment: &crate::screen_context::Segment) -> Option<WorkSearchHit> {
    Some(WorkSearchHit {
        kind: "screen",
        title: crate::context::safe_detail(&segment.title, 300)?,
        // The whole summary: the UI shortens it and can show the rest.
        detail: crate::context::safe_detail(&segment.summary, tasks::SCREEN_SUMMARY_MAX_CHARS),
        url: None,
        app_name: segment
            .apps
            .first()
            .and_then(|app| crate::context::safe_detail(app, 100)),
        source: None,
        last_seen_at: Some(timestamp(segment.ended_at)),
        occurrences: None,
        user_confirmed: None,
        event_id: None,
    })
}

/// Stretches in front as hits; one without a window title is named by its app.
fn moment_hits<'a>(moments: impl IntoIterator<Item = &'a asked::Moment>) -> Vec<WorkSearchHit> {
    moments
        .into_iter()
        .filter_map(|moment| {
            let app_name = crate::context::safe_detail(&moment.app_name, 100)?;
            Some(WorkSearchHit {
                kind: "activity",
                title: moment
                    .title
                    .as_deref()
                    .and_then(|title| crate::context::safe_detail(title, 300))
                    .unwrap_or_else(|| app_name.clone()),
                detail: None,
                url: moment.url.as_deref().and_then(safe_web_url),
                app_name: Some(app_name),
                source: Some(crate::context::recent_item_source(moment.source.as_str()).into()),
                last_seen_at: Some(timestamp(moment.ended_at)),
                occurrences: None,
                user_confirmed: None,
                event_id: moment.event_id.map(|id| id.to_string()),
            })
        })
        .collect()
}

/// Sessions listed ahead of the screen summaries, which describe the work best
/// but exist only with screen context on: both belong in the first few rows.
const LEADING_PERIOD_SESSIONS: usize = 2;

/// What a period held: its work sessions, screen summaries, app time and pages.
fn period_hits(period: &period::Period) -> Vec<WorkSearchHit> {
    let mut hits = period
        .sessions
        .iter()
        .filter_map(|session| {
            Some(WorkSearchHit {
                kind: "activity",
                title: crate::context::safe_detail(&session.title, 300)?,
                detail: crate::context::safe_detail(&session.label(), 200),
                url: None,
                app_name: None,
                source: Some("session".into()),
                last_seen_at: Some(timestamp(session.ended_at)),
                occurrences: None,
                user_confirmed: None,
                event_id: None,
            })
        })
        .collect::<Vec<_>>();
    if let Some(apps) = period
        .apps_label()
        .and_then(|apps| crate::context::safe_detail(&apps, 300))
    {
        hits.push(WorkSearchHit {
            kind: "activity",
            title: "Apps you used most".into(),
            detail: Some(apps),
            url: None,
            app_name: None,
            source: Some("apps".into()),
            last_seen_at: None,
            occurrences: None,
            user_confirmed: None,
            event_id: None,
        });
    }
    let lead = LEADING_PERIOD_SESSIONS.min(hits.len());
    hits.splice(lead..lead, period.screens.iter().filter_map(screen_hit));
    hits.extend(period.pages.iter().filter_map(activity_hit));
    hits
}

/// Dated hits oldest first; undated ones keep their place at the end.
fn oldest_hits_first(hits: &mut [WorkSearchHit]) {
    // `timestamp` writes UTC in one format, so the text sorts by time.
    hits.sort_by(|left, right| {
        (left.last_seen_at.is_none(), &left.last_seen_at)
            .cmp(&(right.last_seen_at.is_none(), &right.last_seen_at))
    });
}

/// The project's own screen summaries that fit the question, for its chat.
/// With a clock time, only those of the project's sessions at that time.
fn project_screens(
    db: &Database,
    rules: &Exclusions,
    project: &crate::intelligence::understanding::ProjectIdentity,
    question: &str,
    span: &asked::Span,
    now: i64,
) -> AppResult<Vec<crate::screen_context::Segment>> {
    if span.clock {
        let own = crate::intelligence::sessions::sessions_between(db, span.start, span.end)?
            .into_iter()
            .filter(|session| {
                session
                    .project_key
                    .as_ref()
                    .is_some_and(|key| project.keys.contains(key))
            })
            .flat_map(|session| session.facts.segment_ids)
            .collect::<HashSet<_>>();
        let mut screens = crate::screen_context::segments_between(db, span.start, span.end)?;
        screens.retain(|segment| {
            own.contains(&segment.id)
                && crate::intelligence::evidence::segment_allowed(segment, rules)
        });
        // The ones on the asked topic, or whatever that time held.
        let terms = crate::db::meaningful_query_terms(question);
        let matching = asked::matching_screens(&screens, &terms, rules);
        if !matching.is_empty() {
            screens = matching;
        }
        screens.truncate(MAX_CHAT_PROJECT_SCREENS);
        return Ok(screens);
    }
    let search = crate::intelligence::understanding::search_project(
        db,
        rules,
        &project.name,
        question,
        now,
    )?;
    Ok(search
        .into_iter()
        .flat_map(|search| search.hits)
        .filter(|hit| hit.kind == "screen")
        // The search bounds stated times itself; a recap's week it does not know.
        .filter(|hit| !span.whole_period || (span.start..=span.end).contains(&hit.at))
        .take(MAX_CHAT_PROJECT_SCREENS)
        .map(|hit| crate::screen_context::Segment {
            id: 0,
            started_at: hit.at,
            ended_at: hit.at,
            apps: hit.app_name.into_iter().collect(),
            title: hit.title,
            summary: hit.detail.unwrap_or_default(),
            artifacts: Vec::new(),
            actions: Vec::new(),
        })
        .collect())
}

/// A fact or decision the user approved, in their words, with why and what
/// they ruled out.
fn fact_hit(fact: &SharedFact) -> WorkSearchHit {
    WorkSearchHit {
        kind: "memory",
        title: fact.text.clone(),
        detail: fact.details().map(|details| {
            let mut characters = details.chars();
            characters
                .next()
                .map(|first| first.to_uppercase().chain(characters).collect())
                .unwrap_or_default()
        }),
        url: None,
        app_name: None,
        source: Some(
            if fact.is_decision() {
                "decision"
            } else {
                "fact"
            }
            .into(),
        ),
        last_seen_at: Some(timestamp(fact.confirmed_at)),
        occurrences: None,
        user_confirmed: Some(true),
        event_id: None,
    }
}

/// Memory records that share a query term, in `safe_local_search` order.
fn memory_hits(
    memories: &[crate::memory::MemoryRecord],
    terms: &[String],
    exclusions: &Exclusions,
) -> Vec<WorkSearchHit> {
    memories
        .iter()
        .filter(|memory| {
            let lowered = memory.text.to_lowercase();
            memory.score.is_some_and(|score| score > 0.0)
                && !exclusions.mentions_excluded(&memory.text)
                && terms
                    .iter()
                    .any(|term| crate::db::metadata_contains_query_term(&lowered, term))
        })
        .filter_map(|memory| {
            Some(WorkSearchHit {
                kind: "memory",
                title: crate::context::safe_detail(&memory.text, 300)?,
                detail: None,
                url: None,
                app_name: None,
                source: None,
                // The profile's guesses carry no time of their own.
                last_seen_at: (memory.source == "explicit_user")
                    .then(|| timestamp(memory.created_at)),
                occurrences: None,
                user_confirmed: Some(memory.source == "explicit_user"),
                event_id: None,
            })
        })
        .take(MAX_WORK_SEARCH_MEMORY_HITS)
        .collect()
}

#[tauri::command]
pub fn get_pairing_info(state: State<'_, AppState>) -> AppResult<Value> {
    Ok(json!({
        "nativeHost":"com.memoprism.companion",
        "pairingToken":ensure_pairing_token(&state.db)?,
        "localhostEndpoint":"http://127.0.0.1:48321",
        "protocolVersion":1
    }))
}

#[tauri::command]
pub fn install_native_host(extension_id: String) -> AppResult<String> {
    if extension_id.len() != 32
        || !extension_id
            .chars()
            .all(|character| ('a'..='p').contains(&character))
    {
        return Err(AppError::InvalidInput(
            "The extension ID is invalid.".into(),
        ));
    }
    let app_executable = std::env::current_exe()?;
    let directory = app_executable
        .parent()
        .ok_or_else(|| AppError::InvalidInput("Application bundle path is unavailable.".into()))?;
    let candidates = [
        directory.join("memoprism-native-host"),
        directory.join("../Resources/memoprism-native-host"),
    ];
    let host = candidates
        .into_iter()
        .find(|path| path.exists())
        .ok_or_else(|| {
            AppError::InvalidInput(
                "The Native Messaging helper is missing from this build; use localhost transport for development."
                    .into(),
            )
        })?;
    let host_path = host.canonicalize()?.to_string_lossy().into_owned();
    // Chromium browsers name allowed extensions by origin, Firefox by ID.
    let manifest_for = |browser: &crate::platform::Browser| -> AppResult<Vec<u8>> {
        let mut manifest = json!({
            "name":"com.memoprism.companion",
            "description":"Memoprism local activity bridge",
            "path":host_path,
            "type":"stdio",
        });
        if browser.format == crate::platform::HistoryFormat::Firefox {
            manifest["allowed_extensions"] = json!([crate::platform::FIREFOX_EXTENSION_ID]);
        } else {
            manifest["allowed_origins"] = json!([format!("chrome-extension://{extension_id}/")]);
        }
        Ok(serde_json::to_vec_pretty(&manifest)?)
    };
    let directories = crate::platform::native_messaging_host_dirs();
    if directories.is_empty() {
        return Err(AppError::InvalidInput(
            "Home directory is unavailable.".into(),
        ));
    }
    let write =
        |browser: &crate::platform::Browser, manifest_dir: &std::path::Path| -> AppResult<String> {
            std::fs::create_dir_all(manifest_dir)?;
            let manifest_path = manifest_dir.join("com.memoprism.companion.json");
            std::fs::write(&manifest_path, manifest_for(browser)?)?;
            Ok(manifest_path.to_string_lossy().into_owned())
        };
    // Chrome's registration must succeed; the other browsers' are
    // best-effort and reported line by line, so one unwritable folder does
    // not undo it.
    let (chrome, chrome_dir) = &directories[0];
    let mut lines = vec![write(chrome, chrome_dir)?];
    for (browser, manifest_dir) in &directories[1..] {
        lines.push(match write(browser, manifest_dir) {
            Ok(path) => path,
            Err(error) => format!("Not registered in {}: {error}", browser.app_name),
        });
    }
    Ok(lines.join("\n"))
}

/// A consistent SQLite snapshot, kept private and revealed locally for the user.
#[tauri::command]
pub async fn export_local_data(state: State<'_, AppState>) -> AppResult<String> {
    let db = state.db.clone();
    blocking(move || {
        let directory = dirs::download_dir()
            .ok_or_else(|| {
                AppError::InvalidInput("Your Downloads folder could not be found.".into())
            })?
            .join("Memoprism exports");
        let target = export_database_snapshot(&db, &directory)?;
        #[cfg(target_os = "macos")]
        Command::new("/usr/bin/open")
            .arg("-R")
            .arg(&target)
            .spawn()?;
        Ok(target.to_string_lossy().into_owned())
    })
    .await
}

fn export_database_snapshot(db: &Database, directory: &Path) -> AppResult<PathBuf> {
    fs::create_dir_all(directory)?;
    if fs::symlink_metadata(directory)?.file_type().is_symlink() {
        return Err(AppError::InvalidInput(
            "Choose a real folder for Memoprism exports.".into(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }
    let target = directory.join(format!("memoprism-{}.sqlite3", Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&target)?;
    if let Err(error) = db
        .conn()
        .execute("VACUUM INTO ?1", [target.to_string_lossy()])
    {
        let _ = fs::remove_file(&target);
        return Err(error.into());
    }
    Ok(target)
}

#[tauri::command]
pub async fn delete_all_data(state: State<'_, AppState>) -> AppResult<()> {
    // API keys stored by earlier versions live outside SQLite. Removing them
    // runs `/usr/bin/security`, so it stays off the main thread.
    let keys_removed = blocking(|| Ok(legacy_keys::purge())).await?;
    let db = state.db.clone();
    let mcp = state.mcp.clone();
    state.undo.clear();
    let drafts = db
        .path()
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join("drafts");
    blocking(move || {
        mcp.delete_all_local_data()?;
        crate::diagnostics::set_crash_enabled(false);
        crate::diagnostics::clear(&crate::diagnostics::directory(&db))?;
        if drafts.exists() {
            std::fs::remove_dir_all(drafts)?;
        }
        ensure_pairing_token(&db)?;
        if keys_removed {
            db.update_settings(|settings| {
                settings.legacy_keys_purged = true;
                Ok(())
            })?;
        }
        for (_, manifest_dir) in crate::platform::native_messaging_host_dirs() {
            let manifest = manifest_dir.join("com.memoprism.companion.json");
            if manifest.exists() {
                std::fs::remove_file(manifest)?;
            }
        }
        Ok(())
    })
    .await?;
    if keys_removed {
        Ok(())
    } else {
        Err(AppError::InvalidInput(
            "Local data was deleted, but API keys saved by an earlier Memoprism version could not be removed from the Keychain. Delete the “com.knov.desktop.llm” items in Keychain Access."
                .into(),
        ))
    }
}

/// Consecutive failed scheduled profile builds, used to back off retries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshFailures {
    count: u32,
    last_failed_at: i64,
}

const REFRESH_FAILURES_KEY: &str = "profile_refresh_failures";
/// Wait after the first failure, then after every further failure.
const REFRESH_RETRY_AFTER_FIRST_FAILURE: i64 = 3_600;
const REFRESH_RETRY_AFTER_REPEATED_FAILURES: i64 = 6 * 3_600;

fn refresh_backoff_elapsed(failures: RefreshFailures, now: i64) -> bool {
    let wait = match failures.count {
        0 => return true,
        1 => REFRESH_RETRY_AFTER_FIRST_FAILURE,
        _ => REFRESH_RETRY_AFTER_REPEATED_FAILURES,
    };
    now.saturating_sub(failures.last_failed_at) >= wait
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProfileWork {
    /// The user finished setup but no profile exists yet.
    FirstBuild,
    Nightly,
}

fn due_profile_work(
    settings: &Settings,
    setup_finished: bool,
    model_ready: bool,
    failures: RefreshFailures,
    today: &str,
    now: i64,
) -> Option<ProfileWork> {
    if !model_ready || !refresh_backoff_elapsed(failures, now) {
        return None;
    }
    if !settings.initial_profile_completed {
        return setup_finished.then_some(ProfileWork::FirstBuild);
    }
    scheduled_refresh_due(settings, today).then_some(ProfileWork::Nightly)
}

/// One scheduler pass over profile generation: builds the first profile once
/// the model is ready, then refreshes nightly, backing off after failures.
fn run_scheduled_profile_work(
    db: &Database,
    model: &dyn ModelProvider,
    refresh_lock: &Arc<AtomicBool>,
    today: &str,
    now: i64,
) -> AppResult<Option<ProfileWork>> {
    let settings = db.settings()?;
    let failures = db
        .get_setting::<RefreshFailures>(REFRESH_FAILURES_KEY)?
        .unwrap_or_default();
    let setup_finished = db.get_setting::<Value>("bootstrap_status")?.is_some();
    let Some(work) = due_profile_work(
        &settings,
        setup_finished,
        is_ready(model),
        failures,
        today,
        now,
    ) else {
        return Ok(None);
    };
    let Ok(_permit) = acquire_refresh(refresh_lock) else {
        return Ok(None);
    };
    let result = match work {
        ProfileWork::FirstBuild => build_first_profile(db, model).map(|_| ()),
        ProfileWork::Nightly => tasks::refresh_profile(model, db, "nightly").map(|_| ()),
    };
    match result {
        Ok(()) => db.set_setting(REFRESH_FAILURES_KEY, &RefreshFailures::default())?,
        Err(error) => {
            eprintln!("scheduled profile refresh did not complete: {error}");
            db.set_setting(
                REFRESH_FAILURES_KEY,
                &RefreshFailures {
                    count: failures.count.saturating_add(1),
                    last_failed_at: now,
                },
            )?;
        }
    }
    Ok(Some(work))
}

pub fn start_scheduler(state: Arc<AppState>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(60));
        if !crate::license::active() {
            return;
        }
        let settings = match state.db.settings() {
            Ok(value) => value,
            Err(_) => continue,
        };
        if let Err(error) =
            prediction::evaluate_due_predictions(&state.db, &settings, Utc::now().timestamp())
        {
            eprintln!("scheduled prediction evaluation did not complete: {error}");
        }
        // The baseline and workflow sources are local, so the model is
        // optional; model candidates are added only when it is ready.
        if prediction_generation_due(&state.db, &settings) {
            if let Ok(_permit) = acquire_prediction(&state.prediction_lock) {
                if let Err(error) =
                    prediction::generate_prediction_set(&state.db, state.model.as_ref(), &settings)
                {
                    eprintln!("scheduled prediction generation did not complete: {error}");
                }
            }
        }
        // Screen context: retention always; summaries only with a ready model.
        // Reads settings itself, before every window, so a change made while
        // the work above ran is respected.
        if let Err(error) = crate::screen_context::summarize_tick(
            &state.db,
            state.model.as_ref(),
            Utc::now().timestamp(),
            false,
        ) {
            eprintln!("screen context summarizing did not complete: {error}");
        }
        // Work sessions are rebuilt from stored evidence without the model; a
        // tick with no new evidence is a cheap no-op.
        if let Err(error) = crate::intelligence::refresh_sessions(&state.db, Utc::now().timestamp())
        {
            eprintln!("work session refresh did not complete: {error}");
        }
        // Evidence-checked session summaries into project memory; only the
        // deterministic upkeep (stale items) runs while the model is not ready.
        if let Err(error) = crate::intelligence::summarize_tick(
            &state.db,
            state.model.as_ref(),
            Utc::now().timestamp(),
            crate::intelligence::SESSION_SUMMARIES_PER_TICK,
        ) {
            eprintln!("work session summarizing did not complete: {error}");
        }
        // Facts about the user: newer support and quiet plans, model-free.
        if let Err(error) =
            crate::intelligence::personal_facts::upkeep(&state.db, Utc::now().timestamp())
        {
            eprintln!("personal fact upkeep did not complete: {error}");
        }
        if let Err(error) = agent::mining_tick(&state.db, Utc::now().timestamp()) {
            eprintln!("workflow mining tick did not complete: {error}");
        }
        // Readable names for mined workflows; skipped while the model is not
        // ready, and the rule-based titles stay meanwhile.
        if let Err(error) = agent::name_workflows_tick(
            &state.db,
            state.model.as_ref(),
            agent::WORKFLOW_NAMES_PER_TICK,
        ) {
            eprintln!("workflow naming did not complete: {error}");
        }
        // Without a ready model the work is skipped silently and retried on
        // a later tick, so an uninstalled model never produces an error loop.
        let today = Local::now().format("%Y-%m-%d").to_string();
        if let Err(error) = run_scheduled_profile_work(
            &state.db,
            state.model.as_ref(),
            &state.refresh_lock,
            &today,
            Utc::now().timestamp(),
        ) {
            eprintln!("scheduled profile work could not be checked: {error}");
        }
    });
}

fn prediction_generation_due(db: &Database, settings: &Settings) -> bool {
    if !settings.prediction_experiment_enabled || !settings.collection_enabled {
        return false;
    }
    let last_prediction = db.last_prediction_at().ok().flatten();
    let latest_activity = db.latest_activity_at().ok().flatten();
    let cooldown = settings.prediction_cooldown_minutes.clamp(10, 120) * 60;
    let now = Utc::now().timestamp();
    last_prediction.is_none_or(|last| now.saturating_sub(last) >= cooldown)
        && latest_activity
            .is_some_and(|activity| last_prediction.is_none_or(|last| activity > last))
}

fn scheduled_refresh_due(settings: &Settings, today: &str) -> bool {
    settings.initial_profile_completed
        && settings.last_profile_refresh_day.as_deref() != Some(today)
}

fn settings_to_ui(state: &AppState) -> AppResult<Value> {
    let settings = state.db.settings()?;
    let status = collection_status(&state.db, &state.runtime)?;
    Ok(json!({
        "behavioralGuidanceEnabled":settings.behavioral_guidance_enabled,
        "predictionExperimentEnabled":settings.prediction_experiment_enabled,
        "predictionDisplayThreshold":settings.prediction_display_threshold,
        "agentSharingPaused":settings.agent_sharing_paused,
        "labsEnabled":settings.labs_enabled,
        "screenContextEnabled":settings.screen_context_enabled,
        "screenContextAllDisplays":settings.screen_context_all_displays,
        "gitContextEnabled":settings.git_context_enabled,
        "crashReportingEnabled":settings.crash_reporting_enabled,
        "usageReportingEnabled":settings.usage_reporting_enabled,
        "updateChecksEnabled":settings.update_checks_enabled,
        "launchAtLogin":settings.launch_at_login,
        "selectedBrowserProfileIds":settings.selected_chrome_profiles,
        "excludedApps":settings.excluded_apps,
        "excludedDomains":settings.excluded_domains,
        "excludedTimeWindows":settings.excluded_time_windows,
        "captureState":crate::capture::capture_state(&settings, Local::now()),
        "collectionStatus":{
            "enabled":status.enabled,
            "accessibilityGranted":status.accessibility_available,
            "dataPath":status.data_path,
            "degradedReasons":status.accessibility_message.into_iter().collect::<Vec<String>>()
        }
    }))
}

fn profile_to_ui(db: &Database) -> AppResult<Value> {
    let profile = db.profile()?;
    let settings = db.settings()?;
    let suppressed = &settings.suppressed_profile_items;
    let inferred = |section: &str, values: Vec<String>| {
        values
            .into_iter()
            .map(|value| (stable_profile_id(section, &value), value))
            .filter(|(id, _)| !suppressed.contains(id))
            .map(|(id, value)| {
                json!({"id":id,"label":value,"confidence":0.7,"provenance":"inferred"})
            })
            .collect::<Vec<_>>()
    };
    let corrections = db.corrections()?;
    let resolved = crate::projects::resolved(db)?;
    let projects = resolved
        .active
        .iter()
        .map(|project| {
            // The user's add or rename is what the row edits and removes.
            let (correction_id, correction_kind) = match (&project.renamed, &project.added_by) {
                (Some((id, _)), _) => (Some(id.as_str()), Some("project_rename")),
                (None, Some(id)) => (Some(id.as_str()), Some("project_add")),
                (None, None) => (None, None),
            };
            let id = correction_id.map(str::to_string).unwrap_or_else(|| {
                stable_profile_id(
                    "projects",
                    project.model_name.as_deref().unwrap_or(&project.name),
                )
            });
            json!({
                "id":id,
                "projectId":project.id,
                "label":project.name,
                "description":project.renamed.as_ref().map(|(_, from)| format!("Renamed from {from}")),
                "confidence":correction_id.is_none().then_some(0.7),
                "provenance":if correction_id.is_some() { "user" } else { "inferred" },
                "correctionId":correction_id,
                "correctionKind":correction_kind,
                "renamedFrom":project.renamed.as_ref().map(|(_, from)| from),
                "aliases":project.aliases,
            })
        })
        .collect::<Vec<_>>();
    let retired = resolved
        .retired
        .iter()
        .map(|item| {
            json!({"id":item.correction_id,"label":item.name,"provenance":"user","correctionId":item.correction_id,"correctionKind":"project_retire"})
        })
        .collect::<Vec<_>>();
    let notes = corrections
        .into_iter()
        .filter(|item| item.kind == crate::models::CorrectionKind::Note)
        .map(|item| {
            json!({"id":item.id,"label":item.subject,"description":item.value,"provenance":"user"})
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "summary":profile.summary,
        "sections":[
            {"id":"interests","title":"Interests","items":inferred("interests",profile.interests)},
            {"id":"skills","title":"Skills","items":inferred("skills",profile.skills)},
            {"id":"projects","title":"Active projects","items":projects,"retired":retired},
            {"id":"patterns","title":"Patterns","items":inferred("patterns",profile.patterns)},
            {"id":"corrections","title":"Your authoritative corrections","items":notes}
        ],
        "updatedAt":(profile.updated_at>0).then(|| timestamp(profile.updated_at))
    }))
}

pub(crate) fn stable_profile_id(section: &str, value: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(section.as_bytes());
    digest.update([0]);
    digest.update(value.as_bytes());
    format!("inferred-{:x}", digest.finalize())
}

/// Per editor app: its most recent workspace and that workspace's changes since `since`.
fn editor_workspace_changes_by_app(
    db: &Database,
    history: &[crate::models::ActivityEvent],
    since: i64,
) -> EditorChanges {
    let mut changes = HashMap::new();
    let Ok(settings) = db.settings() else {
        return changes;
    };
    let rules = Exclusions::from_settings(&settings);
    for event in history {
        if rules.matches_event(event) {
            continue;
        }
        let key = event.app_name.to_ascii_lowercase();
        if changes.contains_key(&key)
            || !matches!(
                key.as_str(),
                "code" | "visual studio code" | "cursor" | "cortex code" | "xcode"
            )
        {
            continue;
        }
        if let Some(workspace) = recent_editor_workspace(&settings, &event.app_name, since, 8) {
            changes.insert(key, workspace);
        }
    }
    changes
}

/// Per editor app (lowercase): its workspace folder name and changed files with
/// modification times, newest first.
type EditorChanges = HashMap<String, (String, Vec<(i64, String)>)>;

/// The workspace's files changed since `since`, only for an event of that editor
/// whose window title names the workspace, so one project's files never appear on
/// another's. One scan can serve consumers with different windows.
fn event_modified_files(
    event: &crate::models::ActivityEvent,
    changes: &EditorChanges,
    since: i64,
) -> Vec<String> {
    changes
        .get(&event.app_name.to_ascii_lowercase())
        .filter(|(workspace, _)| {
            event
                .window_title
                .as_deref()
                .is_some_and(|title| crate::work_threads::mentions_phrase(title, workspace))
        })
        .map(|(_, files)| {
            files
                .iter()
                .filter(|(modified, _)| *modified >= since)
                .map(|(_, path)| path.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The event's semantic topic, else its editor workspace: evidence about the work.
fn matchable_topic(
    event: &crate::models::ActivityEvent,
    semantic_topic: Option<&str>,
) -> Option<String> {
    semantic_topic.map(str::to_string).or_else(|| {
        matches!(
            event.source,
            crate::models::ActivitySource::EditorHistory | crate::models::ActivitySource::GitCommit
        )
        .then_some(event.window_title.as_deref())
        .flatten()
        .and_then(|title| title.split_once(" — "))
        .map(|(workspace, _)| workspace.to_string())
    })
}

/// [`matchable_topic`], else a heuristic topic label.
fn display_topic(
    event: &crate::models::ActivityEvent,
    semantic_topic: Option<&str>,
) -> Option<String> {
    matchable_topic(event, semantic_topic).or_else(|| {
        let workspace_event = matches!(
            event.source,
            crate::models::ActivitySource::EditorHistory | crate::models::ActivitySource::GitCommit
        );
        (!workspace_event)
            .then(|| inferred_topic(event).map(str::to_string))
            .flatten()
    })
}

fn activity_to_ui_with_topic(
    event: crate::models::ActivityEvent,
    semantic_topic: Option<&str>,
    modified_files: &[String],
) -> Value {
    let topic = display_topic(&event, semantic_topic);
    json!({
        "id":event.id.unwrap_or_default().to_string(),
        "appName":event.app_name,
        "windowTitle":event.window_title,
        "url":event.url,
        "pageTitle":event.page_title,
        "searchQuery":event.search_query,
        "browserProfile":event.browser_profile_id,
        "startedAt":timestamp(event.occurred_at),
        "durationSeconds":event.duration_seconds,
        "modifiedFiles":modified_files,
        "topic":topic,
        "source":match event.source {
            crate::models::ActivitySource::AppFocus=>"collector",
            crate::models::ActivitySource::ChromeHistory=>"history",
            crate::models::ActivitySource::ChromeExtension=>"chrome",
            crate::models::ActivitySource::EditorHistory=>"editor",
            crate::models::ActivitySource::GitCommit=>"commit",
        }
    })
}

fn range_bounds(range: &str) -> AppResult<(i64, i64)> {
    let now = Utc::now();
    let start = match range {
        "today" => Local::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .and_then(|value| Local.from_local_datetime(&value).earliest())
            .map(|value| value.timestamp())
            .unwrap_or(now.timestamp() - 86_400),
        "7d" => now.timestamp() - 7 * 86_400,
        "30d" => now.timestamp() - 30 * 86_400,
        other => return day_bounds(other),
    };
    Ok((start, now.timestamp()))
}

/// `day:YYYY-MM-DD`: that local calendar day, midnight to midnight (capped at now).
fn day_bounds(range: &str) -> AppResult<(i64, i64)> {
    let invalid = || AppError::InvalidInput("Unsupported date range.".into());
    let day = range
        .strip_prefix("day:")
        .and_then(|value| chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        .ok_or_else(invalid)?;
    let local_midnight = |date: chrono::NaiveDate| {
        date.and_hms_opt(0, 0, 0)
            .and_then(|value| Local.from_local_datetime(&value).earliest())
            .map(|value| value.timestamp())
    };
    let start = local_midnight(day).ok_or_else(invalid)?;
    let end = day
        .succ_opt()
        .and_then(local_midnight)
        .map(|value| value - 1)
        .ok_or_else(invalid)?;
    let now = Utc::now().timestamp();
    if start > now {
        return Err(AppError::InvalidInput(
            "That day hasn't happened yet.".into(),
        ));
    }
    Ok((start, end.min(now)))
}

pub(crate) fn query_activity_range(query: &str, today_start: i64, now: i64) -> (i64, i64) {
    let (start, end, _) = query_range(query, today_start, now);
    (start, end)
}

/// The range a question states and its name, kept together so they agree.
/// "This week" and "last week" are calendar weeks, "past week" and "7 days"
/// the 7 days up to now. "Since" runs any of them up to now.
fn query_range(query: &str, today_start: i64, now: i64) -> (i64, i64, &'static str) {
    let query = query.to_ascii_lowercase();
    let since = query
        .split(|character: char| !character.is_alphanumeric())
        .any(|word| word == "since");
    if query.contains("yesterday") {
        let start = midnight_before(today_start, 1);
        if since {
            (start, now, "the time since yesterday")
        } else {
            (start, today_start.saturating_sub(1), "yesterday")
        }
    } else if query.contains("today") {
        (today_start, now, "today")
    } else if query.contains("last week") {
        let start = week_start(today_start, 1);
        if query.contains("this week") {
            (start, now, "last week and this week")
        } else if since {
            (start, now, "the time since last week")
        } else {
            (start, week_start(today_start, 0) - 1, "last week")
        }
    } else if query.contains("this week") {
        (week_start(today_start, 0), now, "this week")
    } else if query.contains("past week") || names_seven_days(&query) {
        (now - 7 * 86_400, now, "the last 7 days")
    } else {
        (now - 30 * 86_400, now, DEFAULT_QUERY_RANGE_LABEL)
    }
}

/// Local midnight of the Sunday that starts today's week, or one `weeks_back`:
/// the week the day picker in Activity shows.
fn week_start(today_start: i64, weeks_back: i64) -> i64 {
    let weekday = Local
        .timestamp_opt(today_start, 0)
        .single()
        .map_or(0, |today| today.weekday().num_days_from_sunday());
    midnight_before(today_start, i64::from(weekday) + weeks_back * 7)
}

/// Local midnight `days` before today's: not always 24 hours a day, since
/// clocks change.
fn midnight_before(today_start: i64, days: i64) -> i64 {
    Local
        .timestamp_opt(today_start, 0)
        .single()
        .and_then(|today| (today.date_naive() - chrono::Duration::days(days)).and_hms_opt(0, 0, 0))
        .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
        .map_or(today_start - days * 86_400, |start| start.timestamp())
}

fn activity_query_text(
    question: &str,
    history: &[ChatMessage],
    thread_context: Option<&ThreadContext>,
) -> String {
    // "This month" names a time too.
    let lower = crate::intelligence::dates::without(question).to_ascii_lowercase();
    let words = |text: &str| {
        text.split(|character: char| !character.is_alphanumeric())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    // In "what was I doing this week?" the phrase names a time. A fragment
    // ("and how much this week?") still leans on what was said earlier.
    let stands_alone = words(&lower).iter().any(|word| word == "i");
    let subject = if stands_alone {
        lower.replace("this week", " ")
    } else {
        lower
    };
    let references_prior_subject = words(&subject)
        .iter()
        .any(|word| matches!(word.as_str(), "it" | "that" | "this" | "them" | "those"));
    let mut parts = vec![memory_query_text(question, thread_context)];
    if references_prior_subject && !crate::db::has_meaningful_activity_subject(question) {
        if let Some(previous_question) = history
            .iter()
            .rev()
            .find(|message| message.role == "user" && !message.content.trim().is_empty())
        {
            parts.push(previous_question.content.trim().into());
        }
    }
    parts.join(" ")
}

fn allowed_thread_modified_files(
    settings: &crate::models::Settings,
    context: &ThreadContext,
) -> Vec<String> {
    let rules = Exclusions::from_settings(settings);
    if !crate::capture::capture_allowed(settings, Utc::now().timestamp())
        || context.apps.iter().any(|app| rules.excludes_app(app))
    {
        return Vec::new();
    }
    let start = context
        .observed_from
        .as_deref()
        .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.timestamp());
    let end = context
        .observed_through
        .as_deref()
        .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.timestamp());
    // Stored file names have no individual timestamps. Keep them only when
    // their entire observed interval is covered by the current policy.
    let Some((start, end)) = start.zip(end) else {
        return Vec::new();
    };
    let event = crate::models::ActivityEvent {
        id: None,
        occurred_at: start,
        ended_at: Some(end),
        duration_seconds: end.saturating_sub(start),
        app_name: String::new(),
        window_title: None,
        url: None,
        page_title: None,
        search_query: None,
        browser_profile_id: None,
        source: crate::models::ActivitySource::EditorHistory,
        is_bootstrap: false,
    };
    if end < start || rules.matches_event(&event) {
        return Vec::new();
    }
    context
        .modified_files
        .iter()
        .filter(|file| !rules.mentions_excluded(file))
        .cloned()
        .collect()
}

fn chat_modified_files(
    db: &Database,
    thread_context: Option<&ThreadContext>,
    start_at: i64,
    end_at: i64,
) -> Vec<String> {
    let Ok(settings) = db.settings() else {
        return Vec::new();
    };
    if !crate::capture::capture_allowed(&settings, Utc::now().timestamp()) {
        return Vec::new();
    }
    let rules = Exclusions::from_settings(&settings);
    if let Some(files) = thread_context
        .map(|context| allowed_thread_modified_files(&settings, context))
        .filter(|files| !files.is_empty())
    {
        return files;
    }

    let mut apps = thread_context
        .into_iter()
        .flat_map(|context| context.apps.iter().cloned())
        .collect::<Vec<_>>();
    let recent_activity = db
        .history(&HistoryRequest {
            start_at,
            end_at,
            search: None,
            source: None,
            limit: Some(1_000),
            offset: None,
        })
        .unwrap_or_default();
    apps.extend(
        recent_activity
            .into_iter()
            .filter(|event| !rules.matches_event(event))
            .map(|event| event.app_name),
    );
    apps.extend(
        ["Code", "Cursor", "Cortex Code", "Xcode"]
            .into_iter()
            .map(str::to_string),
    );

    let mut seen = HashSet::new();
    apps.into_iter()
        .filter(|app| {
            matches!(
                app.trim().to_ascii_lowercase().as_str(),
                "code" | "visual studio code" | "cursor" | "cortex code" | "xcode"
            )
        })
        .filter(|app| seen.insert(app.trim().to_ascii_lowercase()))
        .find_map(|app| {
            let files = recent_editor_workspace_changes(&settings, &app, start_at, 16);
            (!files.is_empty()).then_some(files)
        })
        .unwrap_or_default()
}

fn memory_query_text(question: &str, thread_context: Option<&ThreadContext>) -> String {
    let has_explicit_known_subject = contains_known_activity_subject(question);
    let mut parts = vec![question.trim().to_string()];
    if let Some(subject) = thread_context
        .and_then(|context| safe_memory_subject(&context.subject))
        .filter(|subject| {
            !question
                .to_ascii_lowercase()
                .contains(&subject.to_ascii_lowercase())
        })
        .filter(|_| !has_explicit_known_subject)
    {
        parts.push(subject);
    }
    parts.join(" ")
}

fn safe_memory_subject(subject: &str) -> Option<String> {
    let subject = subject.split_whitespace().collect::<Vec<_>>().join(" ");
    let lowered = subject.to_ascii_lowercase();
    let looks_sensitive = subject.is_empty()
        || [
            "authorization:",
            "bearer ",
            "api_key",
            "apikey",
            "password=",
            "secret=",
            "token=",
            "file://",
            "/users/",
            "/home/",
        ]
        .iter()
        .any(|marker| lowered.contains(marker));
    (!looks_sensitive).then_some(subject)
}

fn contains_known_activity_subject(question: &str) -> bool {
    let question = question.to_ascii_lowercase();
    [
        "bigquery",
        "databricks",
        "openai",
        "postgresql",
        "snowflake",
    ]
    .iter()
    .any(|subject| question.contains(subject))
}

/// The project a chat question is scoped to: the `project` argument (thread
/// id, name or alias; unknown is an error), else the selected thread when its
/// subject names a project. Its understanding for agents, or `None`.
/// The project a chat question is scoped to: only one the caller names
/// explicitly. A thread context alone (a topic thread, or a stale selection)
/// never narrows the answer to a project.
fn chat_project_scope(
    db: &Database,
    rules: &Exclusions,
    project: Option<&str>,
    now: i64,
) -> AppResult<Option<crate::intelligence::understanding::ProjectUnderstanding>> {
    use crate::intelligence::understanding::{project_understanding, Purpose};
    let Some(project) = project.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    project_understanding(db, rules, project, now, Purpose::Agent)?
        .map(Some)
        .ok_or_else(|| {
            AppError::InvalidInput(format!(
                "Memoprism does not know a project named \"{project}\"."
            ))
        })
}

fn same_text(left: &str, right: &str) -> bool {
    crate::work_threads::normalized_words(left) == crate::work_threads::normalized_words(right)
}

/// Approved memories for a chat answer: the facts and decisions the user
/// approved that fit the question, then the user's notes and the inferred
/// profile. Scoped to a project, the profile's
/// project list is left out, and so is every memory (profile summary,
/// interest, pattern, fact or user note) that names another project, current or
/// retired, by name or earlier name; memories naming no other project stay.
fn chat_memories(
    db: &Database,
    profile: &crate::models::ProfileDocument,
    corrections: &[UserCorrection],
    approved: &[SharedFact],
    query: &str,
    scoped: Option<&crate::intelligence::understanding::ProjectUnderstanding>,
) -> AppResult<Vec<crate::memory::MemoryRecord>> {
    const LIMIT: usize = 8;
    // What the user approved leads. The inferred profile can still hold the
    // item a fact was confirmed from; it is not said twice.
    let mut memories = approved
        .iter()
        .map(crate::memory::approved_fact)
        .collect::<Vec<_>>();
    memories.extend(
        safe_local_search(profile, corrections, query, usize::MAX)
            .into_iter()
            .filter(|memory| {
                !approved
                    .iter()
                    .any(|fact| same_text(&fact.text, &memory.text))
            }),
    );
    let Some(understanding) = scoped else {
        memories.truncate(LIMIT);
        return Ok(memories);
    };
    let own = std::iter::once(&understanding.project.name)
        .chain(&understanding.project.aliases)
        .map(|name| crate::projects::project_key(name))
        .collect::<HashSet<_>>();
    let resolved = crate::projects::resolved(db)?;
    let others = resolved
        .active
        .iter()
        .flat_map(|project| std::iter::once(&project.name).chain(&project.aliases))
        .chain(resolved.retired.iter().map(|project| &project.name))
        .filter(|name| !own.contains(&crate::projects::project_key(name)))
        .cloned()
        .collect::<Vec<_>>();
    memories.retain(|memory| {
        memory.memory_type != "project"
            && !others
                .iter()
                .any(|name| crate::work_threads::mentions_phrase(&memory.text, name))
    });
    memories.truncate(LIMIT);
    Ok(memories)
}

/// The events a scoped chat's activity facts are limited to: the project's
/// session events in `[start, end]`. When no stored session covers the
/// asked time, the events the project matcher attributes to it in that
/// range. Never unscoped: a project-scoped answer must not draw on other
/// projects' activity, so an empty set means "no facts for this project".
fn chat_fact_scope(
    db: &Database,
    understanding: &crate::intelligence::understanding::ProjectUnderstanding,
    start: i64,
    end: i64,
) -> AppResult<Option<HashSet<i64>>> {
    let identity = &understanding.project;
    let ids = crate::intelligence::understanding::project_event_ids(db, identity, start, end)?;
    if !ids.is_empty() {
        return Ok(Some(ids));
    }
    let evidence = crate::intelligence::evidence::load(db, start, end)?;
    let project = crate::projects::Project {
        name: identity.name.clone(),
        aliases: identity.aliases.clone(),
        ..Default::default()
    };
    let attributed = crate::work_threads::attribute_events(
        &evidence.events,
        &evidence.topics,
        std::slice::from_ref(&project),
    );
    Ok(Some(
        evidence
            .events
            .iter()
            .zip(attributed)
            .filter(|(_, matched)| matched.is_some())
            .filter_map(|(event, _)| event.id)
            .collect(),
    ))
}

fn validated_thread_context(context: Option<ThreadContext>) -> AppResult<Option<ThreadContext>> {
    let Some(context) = context else {
        return Ok(None);
    };
    if context.version != 1 {
        return Err(AppError::InvalidInput(
            "Unsupported thread-context version.".into(),
        ));
    }
    if context.subject.trim().is_empty() || context.subject.chars().count() > 160 {
        return Err(AppError::InvalidInput(
            "Thread context requires a bounded subject.".into(),
        ));
    }
    if context.events.len() > 100 {
        return Err(AppError::InvalidInput(
            "Thread context may include at most 100 event candidates.".into(),
        ));
    }
    Ok(Some(context))
}

fn is_synthetic_welcome(message: &UiChatMessage) -> bool {
    message.role == "assistant"
        && (message
            .content
            .starts_with("Your selected thread is ready.")
            || message.content.starts_with("Ask anything. I’ll retrieve"))
}

fn bounded_chat_history(messages: &[UiChatMessage], token_budget: i64) -> Vec<ChatMessage> {
    if token_budget <= 0 {
        return Vec::new();
    }
    let mut remaining = token_budget;
    let mut selected = Vec::new();
    for message in messages
        .iter()
        .rev()
        .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
        .filter(|message| !is_synthetic_welcome(message))
        .take(8)
    {
        let content = message
            .content
            .chars()
            .take(MAX_CHAT_HISTORY_MESSAGE_CHARS)
            .collect::<String>();
        let tokens = estimated_tokens(&content);
        if tokens > remaining {
            continue;
        }
        remaining -= tokens;
        selected.push(ChatMessage {
            role: message.role.clone(),
            content,
        });
    }
    selected.reverse();
    while selected
        .first()
        .is_some_and(|message| message.role == "assistant")
    {
        selected.remove(0);
    }
    selected
}

/// Recommendations stored before titles existed fall back to the opening clause of their text,
/// so every card still leads with what it is about rather than a generic label.
fn recommendation_headline(title: &str, text: &str) -> String {
    if !title.trim().is_empty() {
        return title.trim().to_string();
    }
    let clause = text
        .split(['.', ';', ':', '\n'])
        .map(str::trim)
        .find(|part| !part.is_empty())
        .unwrap_or_default();
    let words = clause.split_whitespace().collect::<Vec<_>>();
    if words.len() <= 10 {
        words.join(" ")
    } else {
        format!("{}…", words[..10].join(" "))
    }
}

fn timestamp(value: i64) -> String {
    Utc.timestamp_opt(value, 0)
        .single()
        .unwrap_or_else(Utc::now)
        .to_rfc3339()
}

fn string_array(values: &[Value]) -> Vec<String> {
    values
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// String values as entered; validation happens in the exclusion matcher so
/// empty entries are rejected rather than silently dropped.
fn raw_string_array(values: &[Value]) -> Vec<String> {
    values
        .iter()
        .filter_map(Value::as_str)
        .map(ToOwned::to_owned)
        .collect()
}

/// Same wording as the UI's `formatDuration`.
pub(crate) fn format_duration(seconds: i64) -> String {
    let (hours, minutes) = (seconds / 3600, seconds % 3600 / 60);
    match (hours, minutes) {
        (0, 0) if seconds > 0 => "<1m".into(),
        (0, _) => format!("{minutes}m"),
        _ => format!("{hours}h {minutes:02}m"),
    }
}

/// "1h 27m 10s", "10m": every second kept, empty units left out.
fn exact_duration(seconds: i64) -> String {
    [
        (seconds / 3_600, "h"),
        (seconds % 3_600 / 60, "m"),
        (seconds % 60, "s"),
    ]
    .iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, unit)| format!("{count}{unit}"))
    .collect::<Vec<_>>()
    .join(" ")
}

/// Rewrites raw measures a model copied from its input, such as "5,230 seconds"
/// or "12 spent occurrences", as "1h 27m 10s" and "12 visits", losing nothing.
fn plain_measures(text: &str) -> String {
    let mut words = Vec::<String>::new();
    for word in text.split(' ') {
        let unit = word.trim_matches(|c: char| !c.is_alphanumeric());
        let unit_lower = unit.to_lowercase();
        let visits = match unit_lower.as_str() {
            "occurrence" => Some("visit"),
            "occurrences" => Some("visits"),
            _ => None,
        };
        let is_seconds = matches!(unit_lower.as_str(), "seconds" | "secs");
        // The number before the unit, past a stray "spent".
        let spent = usize::from(words.last().is_some_and(|last| last == "spent"));
        let number = words.len().checked_sub(1 + spent).and_then(|at| {
            let digits = words[at].trim_start_matches(|c: char| !c.is_alphanumeric());
            let value = digits.replace(',', "").parse::<i64>().ok()?;
            let prefix = words[at].len() - digits.len();
            Some((at, words[at][..prefix].to_string(), value))
        });
        if let Some(visits) = visits {
            words.truncate(words.len() - spent);
            words.push(word.replace(unit, visits));
        } else if let Some((at, prefix, value)) =
            number.filter(|(_, _, value)| is_seconds && *value >= 60)
        {
            words.truncate(at);
            words.push(prefix + &word.replace(unit, &exact_duration(value)));
        } else {
            words.push(word.to_string());
        }
    }
    words.join(" ")
}

// ------------------------------------------------------------ project registry

/// Runs a registry change under the MCP policy lock (agents see projects),
/// off the main thread, and notifies connected agents afterwards.
async fn project_write<T: Send + 'static>(
    state: &State<'_, AppState>,
    work: impl FnOnce(&Database) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let db = state.db.clone();
    let hub = state.mcp.clone();
    blocking(move || hub.with_policy_write(|| write_project_and_refresh(&db, work))).await
}

fn write_project_and_refresh<T>(
    db: &Database,
    work: impl FnOnce(&Database) -> AppResult<T>,
) -> AppResult<T> {
    let value = work(db)?;
    // The project edit is already committed. A refresh failure must not
    // report a failed save; the first project read retries it and the normal
    // scheduler remains a fallback.
    if let Err(error) = crate::intelligence::refresh_sessions(db, Utc::now().timestamp()) {
        eprintln!("project activity refresh did not complete: {error}");
    }
    Ok(value)
}

/// Active and suggested projects, and archived ones when asked.
#[tauri::command]
pub async fn list_projects(
    include_archived: Option<bool>,
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::project_registry::ProjectRecord>> {
    let db = state.db.clone();
    blocking(move || crate::project_registry::list_projects(&db, include_archived.unwrap_or(false)))
        .await
}

#[tauri::command]
pub async fn get_project(
    project_id: String,
    state: State<'_, AppState>,
) -> AppResult<crate::project_registry::ProjectRecord> {
    let db = state.db.clone();
    blocking(move || crate::project_registry::get_project(&db, &project_id)).await
}

#[tauri::command]
pub async fn create_project(
    name: String,
    description: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<crate::project_registry::ProjectRecord> {
    project_write(&state, move |db| {
        crate::project_registry::create_project(db, &name, description.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn update_project(
    project_id: String,
    patch: crate::project_registry::ProjectPatch,
    state: State<'_, AppState>,
) -> AppResult<crate::project_registry::ProjectRecord> {
    project_write(&state, move |db| {
        crate::project_registry::update_project(db, &project_id, &patch)
    })
    .await
}

#[tauri::command]
pub async fn set_project_status(
    project_id: String,
    status: String,
    state: State<'_, AppState>,
) -> AppResult<crate::project_registry::ProjectRecord> {
    project_write(&state, move |db| {
        crate::project_registry::set_project_status(db, &project_id, &status)
    })
    .await
}

#[tauri::command]
pub async fn accept_project_suggestion(
    project_id: String,
    state: State<'_, AppState>,
) -> AppResult<crate::project_registry::ProjectRecord> {
    project_write(&state, move |db| {
        crate::project_registry::accept_suggestion(db, &project_id)
    })
    .await
}

#[tauri::command]
pub async fn ignore_project_suggestion(
    project_id: String,
    state: State<'_, AppState>,
) -> AppResult<()> {
    project_write(&state, move |db| {
        crate::project_registry::ignore_suggestion(db, &project_id)
    })
    .await
}

/// Deletes a project; see [`crate::project_registry::delete_project`] for
/// what `forget_learned` removes. Raw activity is never deleted.
#[tauri::command]
pub async fn delete_project(
    project_id: String,
    forget_learned: bool,
    state: State<'_, AppState>,
) -> AppResult<()> {
    project_write(&state, move |db| {
        crate::project_registry::delete_project(db, &project_id, forget_learned)
    })
    .await
}

#[tauri::command]
pub async fn get_project_user_context(
    project_id: String,
    state: State<'_, AppState>,
) -> AppResult<crate::project_registry::ProjectContext> {
    let db = state.db.clone();
    blocking(move || crate::project_registry::get_user_context(&db, &project_id)).await
}

/// Saves about / objective / instructions. A stale `expected_updated_at`
/// fails with an error whose message starts with `conflict:`.
#[tauri::command]
pub async fn save_project_user_context(
    project_id: String,
    patch: crate::project_registry::ContextPatch,
    expected_updated_at: i64,
    state: State<'_, AppState>,
) -> AppResult<crate::project_registry::ProjectContext> {
    project_write(&state, move |db| {
        crate::project_registry::save_user_context(db, &project_id, &patch, expected_updated_at)
    })
    .await
}

/// Descriptions AI apps suggested for the project, waiting for the user.
#[tauri::command]
pub async fn list_project_about_suggestions(
    project_id: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::project_registry::about_suggestions::AboutSuggestion>> {
    let db = state.db.clone();
    blocking(move || crate::project_registry::about_suggestions::list(&db, &project_id)).await
}

/// Saves the text the user approved as `about`. Conflicts fail like
/// [`save_project_user_context`].
#[tauri::command]
pub async fn accept_project_about_suggestion(
    project_id: String,
    suggestion_id: String,
    text: String,
    expected_updated_at: i64,
    state: State<'_, AppState>,
) -> AppResult<crate::project_registry::ProjectContext> {
    project_write(&state, move |db| {
        crate::project_registry::about_suggestions::accept(
            db,
            &project_id,
            &suggestion_id,
            &text,
            expected_updated_at,
        )
    })
    .await
}

#[tauri::command]
pub async fn dismiss_project_about_suggestion(
    project_id: String,
    suggestion_id: String,
    state: State<'_, AppState>,
) -> AppResult<()> {
    let db = state.db.clone();
    blocking(move || {
        crate::project_registry::about_suggestions::dismiss(&db, &project_id, &suggestion_id)
    })
    .await
}

#[tauri::command]
pub async fn list_project_associations(
    project_id: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::project_registry::ProjectAssociation>> {
    let db = state.db.clone();
    blocking(move || crate::project_registry::list_associations(&db, &project_id)).await
}

#[tauri::command]
pub async fn add_project_association(
    project_id: String,
    kind: String,
    value: String,
    mode: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<crate::project_registry::ProjectAssociation> {
    project_write(&state, move |db| {
        crate::project_registry::add_association(
            db,
            &project_id,
            &kind,
            &value,
            mode.as_deref().unwrap_or("include"),
        )
    })
    .await
}

#[tauri::command]
pub async fn remove_project_association(
    project_id: String,
    association_id: String,
    state: State<'_, AppState>,
) -> AppResult<()> {
    project_write(&state, move |db| {
        crate::project_registry::remove_association(db, &project_id, &association_id)
    })
    .await
}

#[tauri::command]
pub async fn preview_project_merge(
    source_id: String,
    target_id: String,
    state: State<'_, AppState>,
) -> AppResult<crate::project_registry::MergePreview> {
    let db = state.db.clone();
    blocking(move || crate::project_registry::preview_merge(&db, &source_id, &target_id)).await
}

#[tauri::command]
pub async fn merge_projects(
    source_id: String,
    target_id: String,
    state: State<'_, AppState>,
) -> AppResult<crate::project_registry::ProjectRecord> {
    project_write(&state, move |db| {
        crate::project_registry::merge_projects(db, &source_id, &target_id)
    })
    .await
}

/// Moves a work session to an active project, or to none (`projectId: null`).
#[tauri::command]
pub async fn reassign_work_session(
    session_id: String,
    project_id: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<()> {
    project_write(&state, move |db| {
        crate::project_registry::reassign_work_session(db, &session_id, project_id.as_deref())
    })
    .await
}

/// The project's history, newest first, before `before` (all when absent).
#[tauri::command]
pub async fn get_project_history(
    project_id: String,
    before: Option<i64>,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::project_registry::ProjectHistoryEntry>> {
    let db = state.db.clone();
    blocking(move || {
        let mut entries = crate::project_registry::project_history(
            &db,
            &project_id,
            before,
            limit.unwrap_or(50),
        )?;
        let addresses = Addresses::load(&db, Owner::Item)?;
        for entry in &mut entries {
            if let Some(id) = &entry.item_id {
                addresses.text(id, &mut entry.title);
            }
        }
        Ok(entries)
    })
    .await
}

/// The workflows seen during the project's work sessions (read only).
#[tauri::command]
pub async fn list_project_workflows(
    project_id: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::project_registry::ProjectWorkflow>> {
    let db = state.db.clone();
    blocking(move || crate::project_registry::project_workflows(&db, &project_id)).await
}

/// Every connected agent and what it may do with the project.
#[tauri::command]
pub async fn get_project_agent_access(
    project_id: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::project_agents::ProjectAgentAccess>> {
    let db = state.db.clone();
    blocking(move || crate::project_agents::agent_access(&db, &project_id)).await
}

/// Lets one agent read the project or not, through its allowlist.
#[tauri::command]
pub async fn set_project_agent_read(
    project_id: String,
    client_id: String,
    allowed: bool,
    state: State<'_, AppState>,
) -> AppResult<crate::project_agents::ProjectAgentAccess> {
    project_write(&state, move |db| {
        crate::project_agents::set_agent_read(db, &project_id, &client_id, allowed)
    })
    .await
}

/// What the agent would receive from `get_project_context`; nothing is sent.
#[tauri::command]
pub async fn preview_agent_project_context(
    project_id: String,
    client_id: String,
    task: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<crate::project_agents::AgentContextPreview> {
    let db = state.db.clone();
    blocking(move || {
        crate::project_agents::preview_context(&db, &project_id, &client_id, task.as_deref())
    })
    .await
}

/// What the agent would receive from `get_profile` for a topic; nothing is sent.
#[tauri::command]
pub async fn preview_agent_profile(
    client_id: String,
    topic: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<crate::project_agents::AgentProfilePreview> {
    let db = state.db.clone();
    blocking(move || crate::project_agents::preview_profile(&db, &client_id, topic.as_deref()))
        .await
}

/// Opens the Mac's own window for choosing a file or folder and returns its
/// path, or `None` when the user cancels. Nothing is read or attached here.
#[tauri::command]
pub async fn choose_project_path(folder: bool) -> AppResult<Option<String>> {
    blocking(move || crate::platform::choose_path(folder)).await
}

/// Reads one selected export for the local import preview, without storing it.
#[tauri::command]
pub async fn preview_project_import(path: String) -> AppResult<String> {
    blocking(move || crate::project_resources::preview_import(&path)).await
}

/// Reads only the one message currently selected in Mail, on explicit request.
#[tauri::command]
pub async fn preview_selected_mail() -> AppResult<crate::mail_selection::MailPreview> {
    blocking(crate::mail_selection::preview_selected).await
}

/// Saves user-reviewed export text as a private project resource.
#[tauri::command]
pub async fn add_project_import(
    project_id: String,
    label: String,
    content: String,
    state: State<'_, AppState>,
) -> AppResult<crate::project_resources::ProjectResource> {
    project_write(&state, move |db| {
        let prepared = crate::project_resources::prepare_import(db, &project_id, label, content)?;
        crate::project_resources::insert_prepared(db, prepared)
    })
    .await
}

/// The project's attached resources, without their stored text.
#[tauri::command]
pub async fn list_project_resources(
    project_id: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::project_resources::ProjectResource>> {
    let db = state.db.clone();
    blocking(move || crate::project_resources::list_resources(&db, &project_id)).await
}

/// One resource with its stored text.
#[tauri::command]
pub async fn get_project_resource(
    id: String,
    state: State<'_, AppState>,
) -> AppResult<crate::project_resources::ProjectResource> {
    let db = state.db.clone();
    blocking(move || crate::project_resources::get_resource(&db, &id)).await
}

/// Attaches a note, pasted text, file (imported as text), folder or link.
#[tauri::command]
pub async fn add_project_resource(
    project_id: String,
    input: crate::project_resources::ResourceInput,
    state: State<'_, AppState>,
) -> AppResult<crate::project_resources::ProjectResource> {
    // Read the file first; the policy lock is held only for the write.
    let db = state.db.clone();
    let prepared =
        blocking(move || crate::project_resources::prepare_resource(&db, &project_id, input))
            .await?;
    project_write(&state, move |db| {
        crate::project_resources::insert_prepared(db, prepared)
    })
    .await
}

#[tauri::command]
pub async fn update_project_resource(
    id: String,
    patch: crate::project_resources::ResourcePatch,
    state: State<'_, AppState>,
) -> AppResult<crate::project_resources::ProjectResource> {
    project_write(&state, move |db| {
        crate::project_resources::update_resource(db, &id, &patch)
    })
    .await
}

/// Re-imports a file (or checks a folder still exists).
#[tauri::command]
pub async fn refresh_project_resource(
    id: String,
    state: State<'_, AppState>,
) -> AppResult<crate::project_resources::ProjectResource> {
    // Read the file first; the policy lock is held only for the write.
    let db = state.db.clone();
    let prepared = blocking(move || crate::project_resources::prepare_refresh(&db, &id)).await?;
    project_write(&state, move |db| {
        crate::project_resources::apply_refresh(db, prepared)
    })
    .await
}

/// Deletes Memoprism's stored copy; never the original file.
#[tauri::command]
pub async fn remove_project_resource(id: String, state: State<'_, AppState>) -> AppResult<()> {
    project_write(&state, move |db| {
        crate::project_resources::remove_resource(db, &id)
    })
    .await
}

// ------------------------------------------------------------ project progress

/// Runs a progress read off the main thread, at the present time.
async fn progress_read<T: Send + 'static>(
    state: &State<'_, AppState>,
    work: impl FnOnce(&Database, i64) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let db = state.db.clone();
    blocking(move || work(&db, Utc::now().timestamp())).await
}

/// Every project's time, changes and open questions over one range. For the
/// app only: no agent tool returns totals across projects.
#[tauri::command]
pub async fn get_projects_progress(
    range: Option<PeriodKey>,
    state: State<'_, AppState>,
) -> AppResult<progress::overview::ProjectsProgress> {
    progress_read(&state, move |db, now| {
        progress::overview::load(db, range.unwrap_or_default(), now)
    })
    .await
}

#[tauri::command]
pub async fn get_project_progress(
    project_id: String,
    range: Option<PeriodKey>,
    state: State<'_, AppState>,
) -> AppResult<progress::overview::ProjectDetail> {
    progress_read(&state, move |db, now| {
        progress::overview::detail(db, &project_id, range.unwrap_or_default(), now)
    })
    .await
}

/// Recorded work without a project, to be assigned.
#[tauri::command]
pub async fn get_unassigned_time(
    range: Option<PeriodKey>,
    state: State<'_, AppState>,
) -> AppResult<Vec<progress::time::TimeBlock>> {
    progress_read(&state, move |db, now| {
        progress::overview::unassigned(db, range.unwrap_or_default(), now)
    })
    .await
}

/// Moves recorded time to another project, deliverable or work type.
/// Returns the id that undoes it.
#[tauri::command]
pub async fn correct_project_time(
    correction: progress::deliverables::TimeCorrection,
    state: State<'_, AppState>,
) -> AppResult<String> {
    let undo = project_write(&state, move |db| {
        progress::deliverables::correct_time(db, &correction, Utc::now().timestamp())
    })
    .await?;
    Ok(state.undo.keep(Change::Time(undo)))
}

/// Renames, merges or dismisses a deliverable. Returns the id that undoes it.
#[tauri::command]
pub async fn edit_project_deliverable(
    project_id: String,
    deliverable_id: String,
    edit: progress::deliverables::DeliverableEdit,
    state: State<'_, AppState>,
) -> AppResult<String> {
    let undo = project_write(&state, move |db| {
        progress::deliverables::edit_deliverable(
            db,
            &project_id,
            &deliverable_id,
            &edit,
            Utc::now().timestamp(),
        )
    })
    .await?;
    Ok(state.undo.keep(Change::Time(undo)))
}

/// Stores the user's answer to a suggested outcome. Under the policy lock: a
/// confirmed outcome becomes project memory, which agents may read.
#[tauri::command]
pub async fn answer_progress_review(
    candidate_id: String,
    answer: progress::review::ReviewAnswer,
    state: State<'_, AppState>,
) -> AppResult<progress::review::ReviewDecision> {
    project_write(&state, move |db| {
        progress::review::answer(db, &candidate_id, &answer, Utc::now().timestamp())
    })
    .await
}

/// Takes an answer back, also one given before a restart.
#[tauri::command]
pub async fn undo_progress_review(
    decision_id: String,
    state: State<'_, AppState>,
) -> AppResult<()> {
    project_write(&state, move |db| {
        progress::review::undo(db, &decision_id, Utc::now().timestamp())
    })
    .await
}

/// The one question the app may bring up by itself now, at most two a day.
#[tauri::command]
pub async fn offer_progress_review(
    state: State<'_, AppState>,
) -> AppResult<progress::prompts::Offer> {
    progress_read(&state, progress::prompts::offer).await
}

/// "Not now": the question stays in the list and is not brought up again.
#[tauri::command]
pub async fn hide_progress_review(review_id: String, state: State<'_, AppState>) -> AppResult<()> {
    progress_read(&state, move |db, now| {
        progress::prompts::hide(db, &review_id, now)
    })
    .await
}

/// The daily or weekly review of the selected projects and sections. Nothing
/// leaves the Mac unless the user copies it.
#[tauri::command]
pub async fn get_progress_report(
    request: progress::report::ReportRequest,
    state: State<'_, AppState>,
) -> AppResult<progress::report::ProgressReport> {
    progress_read(&state, move |db, now| {
        progress::report::report(db, &request, now)
    })
    .await
}

/// One project's update for an assistant or the clipboard. Stores and sends nothing.
#[tauri::command]
pub async fn get_progress_handoff(
    request: progress::report::HandoffRequest,
    state: State<'_, AppState>,
) -> AppResult<progress::report::Handoff> {
    progress_read(&state, move |db, now| {
        progress::report::handoff(db, &request, now)
    })
    .await
}

/// What importing a task list would add or change. Stores nothing.
#[tauri::command]
pub async fn preview_task_import(
    project_id: String,
    source: String,
    rows: Vec<progress::tasks::TaskRow>,
    state: State<'_, AppState>,
) -> AppResult<progress::tasks::TaskImportPreview> {
    progress_read(&state, move |db, _| {
        progress::tasks::preview(db, &project_id, &source, &rows)
    })
    .await
}

#[tauri::command]
pub async fn import_project_tasks(
    project_id: String,
    source: String,
    rows: Vec<progress::tasks::TaskRow>,
    state: State<'_, AppState>,
) -> AppResult<progress::tasks::TaskList> {
    project_write(&state, move |db| {
        progress::tasks::import(db, &project_id, &source, &rows, Utc::now().timestamp())
    })
    .await
}

#[tauri::command]
pub async fn remove_project_tasks(
    project_id: String,
    source: String,
    state: State<'_, AppState>,
) -> AppResult<()> {
    project_write(&state, move |db| {
        progress::tasks::remove(db, &project_id, &source)
    })
    .await
}

#[cfg(test)]
mod tests {
    #[test]
    fn local_export_is_a_consistent_private_database_copy() {
        use super::*;
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(directory.path().join("memoprism.sqlite3")).unwrap();
        db.set_setting("export_test", &"saved locally").unwrap();
        let exports = directory.path().join("exports");
        let target = export_database_snapshot(&db, &exports).unwrap();
        let exported = rusqlite::Connection::open(&target).unwrap();
        assert_eq!(
            exported
                .query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
        let copy = Database::open(&target).unwrap();
        assert_eq!(
            copy.get_setting::<String>("export_test")
                .unwrap()
                .as_deref(),
            Some("saved locally")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&target).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(target.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
        assert_ne!(target, export_database_snapshot(&db, &exports).unwrap());
    }
    use super::*;
    use crate::models::{ActivityEvent, ActivitySource};

    fn project_page(at: i64, title: &str, url: &str) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: None,
            duration_seconds: 0,
            app_name: "Google Chrome".into(),
            window_title: Some(title.into()),
            url: Some(url.into()),
            page_title: Some(title.into()),
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::ChromeHistory,
            is_bootstrap: false,
        }
    }

    #[test]
    fn creating_a_project_populates_retained_activity_without_the_scheduler() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.insert_event(
            &project_page(
                now - 86_400,
                "Zephyr build notes",
                "https://docs.example.test/zephyr/notes",
            ),
            "zephyr-notes",
        )
        .unwrap();
        crate::intelligence::refresh_sessions(&db, now).unwrap();
        let project = write_project_and_refresh(&db, |db| {
            crate::project_registry::create_project(db, "Zephyr", None)
        })
        .unwrap();

        let understanding = project_understanding_for_ui(&db, &project.id, now)
            .unwrap()
            .unwrap();
        assert_eq!(
            understanding.based_on.events,
            1,
            "{:?}",
            crate::intelligence::sessions::sessions_between(&db, 0, now).unwrap()
        );
        assert!(understanding.resources.iter().any(|resource| {
            resource.url.as_deref() == Some("https://docs.example.test/zephyr/notes")
        }));
        assert_eq!(
            crate::project_registry::get_project(&db, &project.id)
                .unwrap()
                .last_active_at,
            Some(now - 86_400)
        );

        // A later poll must see a newly collected page even if the cached
        // understanding is younger than its TTL and the scheduler is idle.
        db.insert_event(
            &project_page(
                now - 180,
                "Zephyr deployment",
                "https://docs.example.test/zephyr/deploy",
            ),
            "zephyr-deploy",
        )
        .unwrap();
        let refreshed = project_understanding_for_ui(&db, &project.id, now)
            .unwrap()
            .unwrap();
        assert_eq!(refreshed.based_on.events, 2);
        assert!(refreshed.resources.iter().any(|resource| {
            resource.url.as_deref() == Some("https://docs.example.test/zephyr/deploy")
        }));
    }

    #[test]
    fn association_changes_rematch_past_activity_before_returning() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.insert_event(
            &project_page(now - 3_600, "Retry policy", "https://vendor.test/retries"),
            "vendor-retries",
        )
        .unwrap();
        let project = write_project_and_refresh(&db, |db| {
            crate::project_registry::create_project(db, "Helios", None)
        })
        .unwrap();
        assert_eq!(
            project_understanding_for_ui(&db, &project.id, now)
                .unwrap()
                .unwrap()
                .based_on
                .events,
            0
        );

        let association = write_project_and_refresh(&db, |db| {
            crate::project_registry::add_association(
                db,
                &project.id,
                "domain",
                "vendor.test",
                "include",
            )
        })
        .unwrap();
        assert_eq!(
            project_understanding_for_ui(&db, &project.id, now)
                .unwrap()
                .unwrap()
                .based_on
                .events,
            1
        );

        write_project_and_refresh(&db, |db| {
            crate::project_registry::remove_association(db, &project.id, &association.id)
        })
        .unwrap();
        assert_eq!(
            project_understanding_for_ui(&db, &project.id, now)
                .unwrap()
                .unwrap()
                .based_on
                .events,
            0
        );
    }

    #[test]
    fn a_refresh_failure_does_not_report_a_committed_project_as_unsaved() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.insert_event(
            &project_page(
                now - 600,
                "Vela setup",
                "https://docs.example.test/vela/setup",
            ),
            "vela-setup",
        )
        .unwrap();
        db.conn()
            .execute_batch(
                "CREATE TRIGGER fail_session_refresh BEFORE INSERT ON work_sessions
                 BEGIN SELECT RAISE(FAIL, 'test refresh failure'); END;",
            )
            .unwrap();

        let project = write_project_and_refresh(&db, |db| {
            crate::project_registry::create_project(db, "Vela", None)
        })
        .unwrap();
        assert_eq!(
            crate::project_registry::get_project(&db, &project.id)
                .unwrap()
                .name,
            "Vela"
        );

        db.conn()
            .execute_batch("DROP TRIGGER fail_session_refresh;")
            .unwrap();
        assert_eq!(
            project_understanding_for_ui(&db, &project.id, now)
                .unwrap()
                .unwrap()
                .based_on
                .events,
            1
        );
    }

    #[test]
    fn day_range_covers_one_local_day() {
        let yesterday = Local::now().date_naive().pred_opt().unwrap();
        let (start, end) = range_bounds(&format!("day:{}", yesterday.format("%Y-%m-%d"))).unwrap();
        assert_eq!(start, range_bounds("today").unwrap().0 - (end - start + 1));
        assert!((82_799..=90_000).contains(&(end - start)));

        let today = Local::now().date_naive();
        let (start, end) = range_bounds(&format!("day:{}", today.format("%Y-%m-%d"))).unwrap();
        assert_eq!(start, range_bounds("today").unwrap().0);
        assert!(end <= Utc::now().timestamp());

        let tomorrow = today.succ_opt().unwrap();
        assert!(range_bounds(&format!("day:{}", tomorrow.format("%Y-%m-%d"))).is_err());
        assert!(range_bounds("day:not-a-date").is_err());
        assert!(range_bounds("90d").is_err());
    }

    fn work_item(
        title: Option<&str>,
        url: Option<&str>,
        at: i64,
    ) -> crate::models::RecentActivityItem {
        crate::models::RecentActivityItem {
            title: title.map(str::to_owned),
            url: url.map(str::to_owned),
            app_name: "Google Chrome".into(),
            source: "chrome_history".into(),
            last_seen_at: at,
            occurrences: 1,
            event_id: None,
        }
    }

    fn work_facts(
        items: Vec<crate::models::RecentActivityItem>,
    ) -> crate::models::QueryActivityFacts {
        crate::models::QueryActivityFacts {
            subject: "Snowflake".into(),
            match_basis: String::new(),
            matched_events: items.len() as i64,
            first_seen_at: 0,
            last_seen_at: 0,
            observed_span_seconds: 0,
            observed_active_seconds: 0,
            app_focus_seconds: 0,
            live_browser_seconds: 0,
            historical_visits: 0,
            historical_reported_seconds: 0,
            editor_changes: 0,
            modified_files: Vec::new(),
            recent_items: items,
            coverage_start_at: 0,
            coverage_end_at: 0,
        }
    }

    fn work_segment(
        id: i64,
        ended_at: i64,
        app: &str,
        title: &str,
        summary: &str,
    ) -> crate::screen_context::Segment {
        crate::screen_context::Segment {
            id,
            started_at: ended_at - 600,
            ended_at,
            apps: vec![app.into()],
            title: title.into(),
            summary: summary.into(),
            artifacts: vec![],
            actions: vec![],
        }
    }

    #[test]
    fn work_search_range_label_matches_the_searched_range() {
        let (today_start, now) = (1_000_000, 1_050_000);
        for (query, label) in [
            ("what did I read yesterday about snowflake", "yesterday"),
            ("pricing work today", "today"),
            ("invoices this week", "this week"),
            ("invoices last week", "last week"),
            ("invoices since last week", "the time since last week"),
            ("invoices in the past week", "the last 7 days"),
            ("invoices in the past 7 days", "the last 7 days"),
            ("snowflake pricing", "the last 30 days"),
        ] {
            assert_eq!(query_range_label(query), label);
            let (start, _) = query_activity_range(query, today_start, now);
            let expected = match label {
                "this week" => week_start(today_start, 0),
                "last week" | "the time since last week" => week_start(today_start, 1),
                "yesterday" => midnight_before(today_start, 1),
                "today" => today_start,
                "the last 7 days" => now - 7 * 86_400,
                _ => now - 30 * 86_400,
            };
            assert_eq!(start, expected, "{query}");
        }
    }

    /// Runs itself in a time zone that changes its clocks, whatever this
    /// machine uses.
    #[test]
    fn yesterday_starts_at_midnight_after_a_clock_change() {
        const ZONE: &str = "America/New_York";
        if std::env::var("TZ").as_deref() != Ok(ZONE) {
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "commands::tests::yesterday_starts_at_midnight_after_a_clock_change",
                    "--exact",
                ])
                .env("TZ", ZONE)
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let midnight = |month: u32, day: u32| {
            Local
                .with_ymd_and_hms(2026, month, day, 0, 0, 0)
                .unwrap()
                .timestamp()
        };
        // Clocks went forward on March 8 and back on November 1.
        for (month, day, hours) in [(3, 9, 23), (11, 2, 25)] {
            let today_start = midnight(month, day);
            let (start, end) =
                query_activity_range("What did I do yesterday?", today_start, today_start + 60);
            assert_eq!(start, midnight(month, day - 1));
            assert_eq!(end + 1 - start, hours * 3_600);
        }
    }

    #[test]
    fn project_chat_with_a_clock_time_gets_only_the_screens_of_that_time() {
        let db = Database::in_memory().unwrap();
        save_projects(&db, &["Ledger API"]);
        let at = |day: u32, hour: u32, minute: u32| {
            Local
                .with_ymd_and_hms(2026, 12, day, hour, minute, 0)
                .unwrap()
                .timestamp()
        };
        let now = at(23, 20, 0);
        // Later screens of the same session must not push out the asked topic.
        for minute in 5..10 {
            db.conn()
                .execute(
                    "INSERT INTO screen_segments
                     (started_at,ended_at,apps,title,summary,artifacts,actions,model,created_at)
                     VALUES (?1,?2,'[\"Code\"]','Release notes','Edited notes.','[]','[]','m',?2)",
                    rusqlite::params![at(23, 15, minute), at(23, 15, minute) + 30],
                )
                .unwrap();
        }
        for (index, (day, title)) in [(22, "Invoice export old"), (23, "Invoice export new")]
            .into_iter()
            .enumerate()
        {
            let start = at(day, 15, 0);
            let (event, _) = focus_event("", start - 60, "Code", "export.rs — Ledger API");
            let event = ActivityEvent {
                id: None,
                ended_at: Some(start + 600),
                duration_seconds: 660,
                ..event
            };
            db.insert_event(&event, &format!("ledger-{index}")).unwrap();
            db.conn()
                .execute(
                    "INSERT INTO screen_segments
                     (started_at,ended_at,apps,title,summary,artifacts,actions,model,created_at)
                     VALUES (?1,?2,'[\"Code\"]',?3,'Edited the invoice export.','[]','[]','m',?2)",
                    rusqlite::params![start, start + 300, title],
                )
                .unwrap();
        }
        crate::intelligence::refresh_sessions(&db, now).unwrap();
        let rules = Exclusions::default();
        let scoped = chat_project_scope(&db, &rules, Some("Ledger API"), now)
            .unwrap()
            .unwrap();
        let titles = |question: &str| {
            let span = asked::span(question, at(23, 0, 0), now);
            project_screens(&db, &rules, &scoped.project, question, &span, now)
                .unwrap()
                .into_iter()
                .map(|segment| segment.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(titles("invoice export").len(), 2);
        assert_eq!(
            titles("What did I do on the invoice export at 3pm?"),
            ["Invoice export new"]
        );
        assert!(titles("What did I do on the invoice export at 6pm?").is_empty());
    }

    #[test]
    fn this_week_and_last_week_are_calendar_weeks_and_the_past_week_rolls() {
        let at = |day: u32, hour: u32| {
            Local
                .with_ymd_and_hms(2026, 12, day, hour, 0, 0)
                .unwrap()
                .timestamp()
        };
        // Wednesday, in the week of Sunday, December 20.
        let (today_start, now) = (at(23, 0), at(23, 15));
        for (query, expected) in [
            ("invoices this week", (at(20, 0), now)),
            ("invoices last week", (at(13, 0), at(20, 0) - 1)),
            ("this week against last week", (at(13, 0), now)),
            ("what changed since last week", (at(13, 0), now)),
            ("what changed since yesterday", (at(22, 0), now)),
            ("invoices past week", (now - 7 * 86_400, now)),
            ("invoices in the last 7 days", (now - 7 * 86_400, now)),
        ] {
            assert_eq!(
                query_activity_range(query, today_start, now),
                expected,
                "{query}"
            );
        }
        // On a Sunday the week has just begun.
        assert_eq!(week_start(at(20, 0), 0), at(20, 0));
    }

    #[test]
    fn asked_evidence_reaches_search_and_the_model() {
        let db = Database::in_memory().unwrap();
        let at = |hour: u32, minute: u32| {
            Local
                .with_ymd_and_hms(2026, 12, 23, hour, minute, 0)
                .unwrap()
                .timestamp()
        };
        let (today_start, now) = (at(0, 0), at(20, 0));
        let focus = |at: i64, app: &str, title: Option<&str>| ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at + 60),
            duration_seconds: 60,
            app_name: app.into(),
            window_title: title.map(str::to_owned),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        };
        db.insert_event(&focus(at(9, 38), "Finder", None), "finder")
            .unwrap();
        db.insert_event(
            &focus(at(10, 0), "Code", Some("Focus styling notes")),
            "exact",
        )
        .unwrap();
        // Newer rows that share only one word, more than one subject lists.
        for index in 0..20 {
            let title = format!("Focus timer {index}");
            db.insert_event(
                &focus(at(12, index), "Clock", Some(&title)),
                &format!("generic-{index}"),
            )
            .unwrap();
        }
        let screen = |title: &str, summary: &str, end: i64, app: &str| {
            let conn = db.conn();
            conn.execute(
                "INSERT INTO screen_segments
                 (started_at,ended_at,apps,title,summary,artifacts,actions,model,created_at)
                 VALUES (?1,?2,?3,?4,?5,'[]','[]','m',?2)",
                rusqlite::params![end - 600, end, format!("[\"{app}\"]"), title, summary],
            )
            .unwrap();
        };
        let summary = format!(
            "Changed the focus styling of buttons. {}finished.",
            "Compared several outlines and ".repeat(11)
        );
        assert!(summary.chars().count() > 280 && summary.chars().count() <= 400);
        screen("Reviewed button outlines", &summary, at(9, 0), "Code");
        screen(
            "Focus styling in private",
            "Hidden focus styling.",
            at(9, 10),
            "Signal",
        );
        let mut settings = db.settings().unwrap();
        settings.excluded_apps = vec!["Signal".into()];
        db.save_settings(&settings).unwrap();
        let rules = Exclusions::from_settings(&settings);
        let context = |question: &str| {
            let span = asked::span(question, today_start, now);
            let terms = crate::db::meaningful_query_terms(question);
            let found = asked::load(&db, &rules, question, &terms, &span, now, None).unwrap();
            let facts = db
                .query_activity_facts(question, span.start, span.end, &rules)
                .unwrap();
            build_scoped_context_package(&found, &[], &facts, None, None, None, 2_500).text
        };

        // Exact matches, on screen or in a title, come before newer generic ones.
        let question = "What did I change about focus styling?";
        let result = search_work_local(&db, question, today_start, now).unwrap();
        let titles = result
            .hits
            .iter()
            .map(|hit| hit.title.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            titles[..2],
            ["Focus styling notes", "Reviewed button outlines"]
        );
        assert_eq!(result.hits[1].detail.as_deref(), Some(summary.as_str()));
        assert!(!titles.contains(&"Focus styling in private"));
        assert!(result.hits[0].event_id.is_some());
        for hit in result.hits.iter().filter(|hit| hit.kind != "memory") {
            let seen = hit.last_seen_at.as_deref().unwrap();
            assert!(chrono::DateTime::parse_from_rfc3339(seen).is_ok());
        }
        let text = context(question);
        assert!(text.contains("[screen-summary]") && text.contains("Reviewed button outlines"));
        assert!(text.contains("Never answer that there is no record"));
        assert!(!text.contains("in private"));
        assert!(text.contains("Wed, Dec 23, 2026, 09:00"), "{text}");
        assert!(!text.contains("00Z") && !text.contains("+00:00"));

        // Asked for order, the same evidence runs oldest first.
        let question = "List focus styling in chronological order";
        let result = search_work_local(&db, question, today_start, now).unwrap();
        assert_eq!(result.hits[0].title, "Reviewed button outlines");
        assert!(result
            .hits
            .windows(2)
            .all(|pair| pair[0].last_seen_at <= pair[1].last_seen_at));
        let text = context(question);
        assert!(text.contains("answer oldest first"));
        let place = |needle: &str| text.find(needle).expect(needle);
        assert!(place("Reviewed button outlines") < place("Focus styling notes"));
        assert!(place("Focus styling notes") < place("Focus timer"));

        // A clock time finds the app-only row; so does the app's name.
        let result =
            search_work_local(&db, "What was I doing at 9:38 AM?", today_start, now).unwrap();
        assert_eq!(result.range_label, "today, 09:23–09:53");
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].title, "Finder");
        assert!(context("What was I doing at 9:38 AM?").contains("app=\"Finder\""));
        let result = search_work_local(&db, "finder", today_start, now).unwrap();
        assert_eq!(result.hits[0].title, "Finder");

        // The previous app is stated, not guessed.
        db.insert_event(&focus(at(19, 50), "Finder", None), "last")
            .unwrap();
        let question = "Which app was I in before this?";
        let result = search_work_local(&db, question, today_start, now).unwrap();
        assert_eq!(result.hits[0].title, "Finder");
        assert!(context(question).contains("[previous-app] app=\"Finder\""));

        // A whole period holds the specific screen work, in order when asked.
        for (question, label) in [
            ("Recap my recent work", "the last 7 days"),
            ("What did I do this week?", "this week"),
            ("Recap today in chronological order", "today"),
        ] {
            let result = search_work_local(&db, question, today_start, now).unwrap();
            assert!(result.whole_period, "{question}");
            assert_eq!(result.range_label, label);
            let screen = result.hits.iter().find(|hit| hit.kind == "screen").unwrap();
            assert_eq!(screen.detail.as_deref(), Some(summary.as_str()));
            assert!(result
                .hits
                .iter()
                .all(|hit| hit.title != "Focus styling in private"));

            let span = asked::span(question, today_start, now);
            let held = period::load(&db, &rules, span.start, span.end, None).unwrap();
            let found = asked::load(&db, &rules, question, &[], &span, now, None).unwrap();
            let period = Some((span.label.as_str(), &held));
            let text =
                build_scoped_context_package(&found, &[], &[], None, None, period, 2_500).text;
            assert!(text.contains(&format!("period=\"{label}\"")), "{text}");
            assert!(text.contains("Reviewed button outlines"));
            if found.oldest_first {
                let dated = result
                    .hits
                    .iter()
                    .filter_map(|hit| hit.last_seen_at.as_ref())
                    .collect::<Vec<_>>();
                assert!(dated.windows(2).all(|pair| pair[0] <= pair[1]));
                let screen = text.find("[screen-summary]").unwrap();
                assert!(screen < text.find("- [page-seen]").unwrap());
            }
        }
        let empty = search_work_local(&db, "What did I do last week?", today_start, now).unwrap();
        assert!(empty.whole_period && empty.hits.is_empty());
        assert_eq!(empty.range_label, "last week");
    }

    #[test]
    fn work_search_urls_are_web_only_without_queries_or_userinfo() {
        assert_eq!(
            safe_web_url("https://docs.snowflake.com/guide?token=abc#part").as_deref(),
            Some("https://docs.snowflake.com/guide")
        );
        assert!(safe_web_url("https://user:pw@example.com/a").is_none());
        assert!(safe_web_url("file:///Users/me/notes.txt").is_none());
        assert!(safe_web_url("/Users/me/notes.txt").is_none());
        assert!(safe_web_url("chrome://settings").is_none());
    }

    #[test]
    fn work_search_activity_hits_dedupe_across_terms_and_drop_secrets() {
        let facts = vec![
            work_facts(vec![
                work_item(
                    Some("Snowflake pricing"),
                    Some("https://snowflake.com/pricing?ref=x"),
                    100,
                ),
                work_item(Some("Authorization: Bearer abc"), None, 400),
                work_item(None, Some("https://docs.snowflake.com/warehouses"), 200),
            ]),
            work_facts(vec![
                work_item(
                    Some("Snowflake pricing"),
                    Some("https://snowflake.com/pricing"),
                    300,
                ),
                work_item(Some("Pricing page in /Users/me/secret.txt"), None, 50),
            ]),
        ];

        let terms = ["snowflake".to_string(), "pricing".to_string()];
        let hits = seen_hits(&facts, &[], &terms);

        let titles = hits
            .iter()
            .map(|hit| hit.title.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            titles,
            [
                "Snowflake pricing",
                "docs.snowflake.com/warehouses",
                "Pricing page in [local-path-redacted]",
            ]
        );
        assert_eq!(
            hits[0].url.as_deref(),
            Some("https://snowflake.com/pricing")
        );
        assert_eq!(hits[0].last_seen_at, Some(timestamp(300)));
        assert_eq!(hits[0].source.as_deref(), Some("history"));
        assert!(hits.iter().all(|hit| hit.kind == "activity"));

        let json = serde_json::to_value(&hits[2]).unwrap();
        assert!(json.get("url").is_none());
        assert!(json.get("userConfirmed").is_none());
        assert_eq!(json["appName"], "Google Chrome");
    }

    #[test]
    fn work_search_screen_hits_match_whole_terms_and_respect_exclusions() {
        let segments = vec![
            work_segment(
                1,
                500,
                "Slack",
                "Snowflake rollout",
                "Discussed the warehouse plan.",
            ),
            work_segment(
                2,
                900,
                "Excel",
                "Budget",
                "Compared snowflakes pricing tiers.",
            ),
            work_segment(3, 800, "Zoom", "Call", "Reviewed Snowflake costs."),
            work_segment(4, 700, "Notes", "Shopping", "Bought milk."),
        ];
        let terms = vec!["snowflake".to_string()];
        let exclusions = Exclusions::from_settings(&crate::models::Settings {
            excluded_apps: vec!["Zoom".into()],
            ..Default::default()
        });

        let matching = asked::matching_screens(&segments, &terms, &exclusions);
        let hits = seen_hits(&[], &matching, &terms);

        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, "screen");
        assert_eq!(hits[0].title, "Snowflake rollout");
        assert_eq!(hits[0].app_name.as_deref(), Some("Slack"));
        assert_eq!(hits[0].last_seen_at, Some(timestamp(500)));
        assert!(asked::matching_screens(&segments, &[], &Exclusions::default()).is_empty());
    }

    fn decide(db: &Database, choice: &str, reason: &str, ruled_out: &str) {
        let words = personal_facts::Words {
            text: Some(choice),
            reason: Some(reason),
            ruled_out: Some(ruled_out),
            ends_on: None,
        };
        personal_facts::add_decision(db, words, unix_now()).unwrap();
    }

    /// Every way out but the app's own screens gets no address.
    #[test]
    fn an_address_in_a_decision_shows_in_the_app_and_nowhere_else() {
        use crate::intelligence::{
            memory_store::{
                add_user_item_with, apply_user_action, DecisionWords, MemoryKind, UserAction,
            },
            understanding::{agent_context, chat_context_text, project_understanding, Purpose},
        };
        const ADDRESS: &str = "team@memoprism.example";
        let db = Database::in_memory().unwrap();
        let now = unix_now();
        crate::project_registry::create_project(&db, "Memoprism", None).unwrap();
        let rules = Exclusions::default();
        let item = add_user_item_with(
            &db,
            "Memoprism",
            MemoryKind::Decision,
            &format!("Connect memoprism email to {ADDRESS}."),
            &DecisionWords {
                reason: Some("ops@old.example is closing".into()),
                ruled_out: None,
            },
            now,
        )
        .unwrap();
        assert_eq!(item.text, "Connect memoprism email to [redacted]");

        let shown = || {
            project_understanding_for_ui(&db, "Memoprism", now)
                .unwrap()
                .unwrap()
                .decisions
                .remove(0)
        };
        assert_eq!(
            shown().text,
            format!("Connect memoprism email to {ADDRESS}.")
        );
        assert_eq!(shown().reason.unwrap(), "ops@old.example is closing");
        let hits = search_work_project(&db, "memoprism email", "Memoprism", now)
            .unwrap()
            .hits;
        assert!(hits.iter().any(|hit| hit.title.contains(ADDRESS)
            && hit.detail.as_ref().unwrap().contains("ops@old.example")));

        let agents = agent_context(&db, &rules, Some("Memoprism"), None, 0, true, now, 60_000)
            .unwrap()
            .to_string();
        assert!(
            agents.contains("[redacted]") && !agents.contains("@"),
            "{agents}"
        );
        let brief = project_understanding(&db, &rules, "Memoprism", now, Purpose::Brief)
            .unwrap()
            .unwrap();
        assert!(!chat_context_text(&brief, 4_000).contains('@'));

        // The model gets a stand-in, and the app knows whose it is.
        let mut scoped = chat_project_scope(&db, &rules, Some("Memoprism"), now)
            .unwrap()
            .unwrap();
        Addresses::load(&db, Owner::Item)
            .unwrap()
            .understood(&mut scoped.decisions, As::StandIn);
        let context = build_scoped_context_package(
            &Default::default(),
            &[],
            &[],
            None,
            Some(("Memoprism", &chat_context_text(&scoped, 4_000))),
            None,
            2_500,
        )
        .text;
        assert!(!context.contains('@'), "{context}");
        assert!(context.contains("email to email-address-1."), "{context}");
        let behind = |answer: &str| private_addresses::behind(&db, answer).unwrap();
        assert_eq!(behind("It is Email-Address-1.")["email-address-1"], ADDRESS);
        assert!(behind("email-address-10 and email").is_empty());

        // An edit that changes only the address changes it.
        apply_user_action(
            &db,
            &item.id,
            UserAction::Edit("Connect memoprism email to new@memoprism.example".into()),
            now + 1,
        )
        .unwrap();
        assert!(shown().text.ends_with("new@memoprism.example"));
        // Its number is not given to the new one.
        assert!(behind("email-address-1").is_empty());

        // A site excluded since stays out, and nothing outlives the decision.
        let kept = || -> i64 {
            db.conn()
                .query_row("SELECT COUNT(*) FROM private_addresses", [], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        assert_eq!(kept(), 2);
        apply_user_action(&db, &item.id, UserAction::Forget, now + 2).unwrap();
        assert_eq!(kept(), 0);
    }

    #[test]
    fn an_address_in_a_personal_decision_is_kept_for_the_app_only() {
        let db = Database::in_memory().unwrap();
        decide(
            &db,
            "Use me@home.example for invoices",
            "work@corp.example is full",
            "",
        );
        let now = unix_now();
        let fact = facts_view(&db, now).unwrap().confirmed.remove(0);
        assert_eq!(fact.text, "Use me@home.example for invoices");
        assert_eq!(fact.reason.unwrap(), "work@corp.example is full");
        assert!(searched(&db, "invoices")
            .iter()
            .any(|hit| hit.title.contains("me@home.example")));

        let rules = Exclusions::default();
        let shared = personal_facts::shared(&db, &rules, now).unwrap();
        assert!(!shared[0].line().contains('@'));
        let mut asked = shared.clone();
        Addresses::load(&db, Owner::Fact)
            .unwrap()
            .shared(&mut asked, As::StandIn);
        assert_eq!(asked[0].text, "Use email-address-1 for invoices");

        db.conn().execute("DELETE FROM personal_facts", []).unwrap();
        assert!(private_addresses::behind(&db, "email-address-1")
            .unwrap()
            .is_empty());
    }

    fn searched(db: &Database, query: &str) -> Vec<WorkSearchHit> {
        search_work_local(db, query, 0, unix_now()).unwrap().hits
    }

    #[test]
    fn search_finds_approved_facts_and_decisions_with_their_reasons_only() {
        let db = Database::in_memory().unwrap();
        let now = unix_now();
        let add = |text: &str, category: &str, status: &str| {
            personal_facts::insert_for_test(&db, text, category, status, now)
        };
        add("Planning a trip to Tokyo", "plan", "confirmed");
        add("Researching Kyoto temples", "interest", "suggested");
        decide(&db, "Host on Hetzner", "One predictable bill", "Vercel");

        let trip = searched(&db, "tokyo trip");
        assert_eq!(trip.len(), 1);
        assert_eq!(trip[0].title, "Planning a trip to Tokyo");
        assert_eq!(trip[0].source.as_deref(), Some("fact"));
        assert_eq!(trip[0].user_confirmed, Some(true));

        // By what was ruled out, and by the reason.
        for query in ["why not vercel", "predictable bill"] {
            let hits = searched(&db, query);
            assert_eq!(hits[0].title, "Host on Hetzner", "{query}");
            assert_eq!(hits[0].source.as_deref(), Some("decision"));
            assert_eq!(
                hits[0].detail.as_deref(),
                Some("Reason: One predictable bill; ruled out: Vercel")
            );
        }
        // A suggestion is not yet something the user said.
        assert!(searched(&db, "kyoto temples").is_empty());
        assert_eq!(searched(&db, "what do you know about me").len(), 2);

        // An excluded app or site named in it hides it, as elsewhere.
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Hetzner".into()];
            Ok(())
        })
        .unwrap();
        assert!(searched(&db, "why not vercel").is_empty());
    }

    #[test]
    fn confirming_an_inferred_item_keeps_it_findable_and_says_it_once() {
        let db = Database::in_memory().unwrap();
        db.commit_profile_refresh(
            &crate::models::ProfileDocument {
                interests: vec!["Fermentation at home".into()],
                updated_at: 1,
                ..Default::default()
            },
            &[],
            "2026-12-24",
            "manual",
            None,
        )
        .unwrap();
        assert_eq!(searched(&db, "fermentation").len(), 1);
        let id = stable_profile_id("interests", "Fermentation at home");
        personal_facts::confirm_profile_item(&db, &id, unix_now()).unwrap();
        let hits = searched(&db, "fermentation");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].user_confirmed, Some(true));

        // Ask reads the same fact, ahead of the inferred profile.
        let (profile, corrections) = crate::projects::ask_profile(&db).unwrap();
        let rules = Exclusions::from_settings(&db.settings().unwrap());
        let approved =
            personal_facts::for_question(&db, &rules, "fermentation", 6, unix_now()).unwrap();
        let memories =
            chat_memories(&db, &profile, &corrections, &approved, "fermentation", None).unwrap();
        assert_eq!(memories[0].source, "approved_by_user");
        assert_eq!(
            memories
                .iter()
                .filter(|memory| memory.text.contains("Fermentation"))
                .count(),
            1
        );
    }

    #[test]
    fn ask_gets_the_decision_with_why_and_what_was_ruled_out() {
        let db = Database::in_memory().unwrap();
        decide(&db, "Host on Hetzner", "One predictable bill", "Vercel");
        let rules = Exclusions::from_settings(&db.settings().unwrap());
        let question = "Where did I decide to host the site, and why not Vercel?";
        let approved = personal_facts::for_question(&db, &rules, question, 6, unix_now()).unwrap();
        let memories =
            chat_memories(&db, &Default::default(), &[], &approved, question, None).unwrap();
        let package = build_scoped_context_package(
            &Default::default(),
            &memories,
            &[],
            None,
            None,
            None,
            2_000,
        );
        assert!(package
            .text
            .contains("Host on Hetzner (reason: One predictable bill; ruled out: Vercel)"));
        // A question about something else does not bring it up.
        assert!(
            personal_facts::for_question(&db, &rules, "fix the printer", 6, unix_now())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn work_search_memory_hits_require_a_shared_term() {
        let record = |text: &str, source: &str, score: f64| crate::memory::MemoryRecord {
            id: text.into(),
            text: text.into(),
            memory_type: "project".into(),
            source: source.into(),
            created_at: 0,
            importance: None,
            score: Some(score),
        };
        let memories = vec![
            record("Prefers dark mode", "explicit_user", 0.3),
            record(
                "Snowflake migration — owns the rollout",
                "explicit_user",
                0.5,
            ),
            record("Snowflake cost review", "local_profile", 0.2),
        ];

        let hits = memory_hits(
            &memories,
            &["snowflake".to_string()],
            &Exclusions::default(),
        );

        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].user_confirmed, Some(true));
        assert_eq!(hits[1].user_confirmed, Some(false));
        assert!(hits.iter().all(|hit| hit.kind == "memory"));

        let excluding = Exclusions::from_settings(&crate::models::Settings {
            excluded_apps: vec!["Snowflake".into()],
            ..Default::default()
        });
        assert!(memory_hits(&memories, &["snowflake".to_string()], &excluding).is_empty());
    }

    #[test]
    fn work_search_finds_local_activity_without_a_model_and_rejects_bad_queries() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        let visit = ActivityEvent {
            id: None,
            occurred_at: now - 3_600,
            ended_at: None,
            duration_seconds: 0,
            app_name: "Google Chrome".into(),
            window_title: None,
            url: Some("https://docs.snowflake.com/en/guide?secret=1".into()),
            page_title: Some("Snowflake warehouses".into()),
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::ChromeHistory,
            is_bootstrap: false,
        };
        db.insert_event(&visit, "work-search-1").unwrap();

        let result = search_work_local(&db, "  snowflake warehouses  ", now - 7_200, now).unwrap();

        assert_eq!(result.query, "snowflake warehouses");
        assert_eq!(result.range_label, "the last 30 days");
        assert_eq!(result.terms, ["snowflake", "warehouses"]);
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].title, "Snowflake warehouses");
        assert_eq!(
            result.hits[0].url.as_deref(),
            Some("https://docs.snowflake.com/en/guide")
        );
        assert!(matches!(
            search_work_local(&db, " a ", 0, now),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            search_work_local(&db, &"x".repeat(501), 0, now),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn work_search_finds_short_subjects_without_matching_substrings_or_excluded_activity() {
        let db = Database::in_memory().unwrap();
        let now = unix_now();
        for (index, title) in [
            "SQL queries",
            "Git guide",
            "PDF handbook",
            "API design",
            "AWS setup",
            "AI research",
            "UX review",
            "東京",
            "PostgreSQL migrations",
            "GitHub documentation",
            "Mail inbox",
        ]
        .iter()
        .enumerate()
        {
            let visit = ActivityEvent {
                id: None,
                occurred_at: now - 300,
                ended_at: None,
                duration_seconds: 0,
                app_name: "Google Chrome".into(),
                window_title: None,
                url: None,
                page_title: Some((*title).into()),
                search_query: None,
                browser_profile_id: None,
                source: ActivitySource::ChromeHistory,
                is_bootstrap: false,
            };
            db.insert_event(&visit, &format!("short-search-{index}"))
                .unwrap();
        }
        for (query, title) in [
            ("SQL", "SQL queries"),
            ("Git", "Git guide"),
            ("PDF", "PDF handbook"),
            ("API", "API design"),
            ("AWS", "AWS setup"),
            ("AI", "AI research"),
            ("UX", "UX review"),
            ("東京", "東京"),
            ("What did I do with SQL?", "SQL queries"),
        ] {
            let result = search_work_local(&db, query, now - 7_200, now).unwrap();
            assert_eq!(result.hits.len(), 1, "{query}: {:?}", result.hits);
            assert_eq!(result.hits[0].title, title, "{query}");
        }
        let mut settings = db.settings().unwrap();
        settings.excluded_apps = vec!["Google Chrome".into()];
        db.save_settings(&settings).unwrap();
        assert!(searched(&db, "SQL").is_empty());
    }

    #[test]
    fn work_search_short_subjects_match_screen_evidence_and_preserve_boundaries() {
        let segments = vec![
            work_segment(1, 500, "Notes", "Queries", "Reviewed SQL and AI design."),
            work_segment(2, 600, "Notes", "Other", "Reviewed PostgreSQL and mail."),
            work_segment(3, 700, "Signal", "Private", "Reviewed SQL and AI design."),
        ];
        let rules = Exclusions::new(&["Signal".into()], &[], &[]);
        for query in ["SQL", "AI"] {
            let terms = crate::db::meaningful_query_terms(query);
            let matching = asked::matching_screens(&segments, &terms, &rules);
            let hits = seen_hits(&[], &matching, &terms);
            assert_eq!(hits.len(), 1, "{query}");
            assert_eq!(hits[0].title, "Queries");
        }
    }

    #[test]
    fn asking_about_yesterday_without_a_topic_returns_what_yesterday_held() {
        let db = Database::in_memory().unwrap();
        let today_start = 1_700_000_000;
        let now = today_start + 36_000;
        let yesterday = today_start - 40_000;
        let save = |at: i64, app: &str, title: &str| ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at + 900),
            duration_seconds: 900,
            app_name: app.into(),
            window_title: Some(title.into()),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        };
        for (index, event) in [
            save(yesterday, "Figma", "Onboarding flow"),
            save(yesterday + 1_000, "Signal", "Secret plans"),
            save(today_start + 100, "Figma", "Pricing page"),
        ]
        .iter()
        .enumerate()
        {
            db.insert_event(event, &format!("period-{index}")).unwrap();
        }
        let mut settings = db.settings().unwrap();
        settings.excluded_apps = vec!["Signal".into()];
        db.save_settings(&settings).unwrap();
        crate::intelligence::refresh_sessions(&db, now).unwrap();
        let question = "What was I working on yesterday?";

        let result = search_work_local(&db, question, today_start, now).unwrap();

        assert!(result.whole_period);
        assert_eq!(result.range_label, "yesterday");
        let shown = serde_json::to_string(&result.hits).unwrap();
        assert!(shown.contains("Onboarding flow"), "{shown}");
        assert!(shown.contains("Figma 15 min"), "{shown}");
        for hidden in ["Pricing page", "Signal", "Secret plans"] {
            assert!(!shown.contains(hidden), "{hidden} in {shown}");
        }

        // The model gets the same evidence, ahead of the profile.
        let rules = Exclusions::from_settings(&settings);
        let (start, end) = query_activity_range(question, today_start, now);
        let held = period::load(&db, &rules, start, end, None).unwrap();
        let facts = db
            .query_activity_facts(question, start, end, &rules)
            .unwrap();
        assert_eq!(facts[0].matched_events, 1);
        let context = build_scoped_context_package(
            &Default::default(),
            &[],
            &facts,
            None,
            None,
            Some(("yesterday", &held)),
            2_500,
        )
        .text;
        assert!(context.contains("Onboarding flow"), "{context}");
        assert!(!context.contains("Pricing page") && !context.contains("Secret plans"));

        // A day with nothing in it says so.
        let empty = search_work_local(&db, question, today_start - 864_000, now).unwrap();
        assert!(empty.whole_period && empty.hits.is_empty());
        let held = period::load(&db, &rules, 0, 10, None).unwrap();
        let context = build_scoped_context_package(
            &Default::default(),
            &[],
            &[],
            None,
            None,
            Some(("yesterday", &held)),
            2_500,
        )
        .text;
        assert!(context.contains("nothing recorded"));
    }

    #[test]
    fn stored_thread_files_follow_current_exclusions_and_pause_history() {
        let context = ThreadContext {
            version: 1,
            subject: "Project".into(),
            signal_count: 1,
            apps: vec!["Code".into()],
            modified_files: vec!["src/main.rs".into()],
            observed_from: Some("2026-01-09T10:00:00Z".into()),
            observed_through: Some("2026-01-09T10:01:00Z".into()),
            events: vec![],
        };
        let mut settings = crate::models::Settings {
            collection_enabled: true,
            ..Default::default()
        };
        assert_eq!(
            allowed_thread_modified_files(&settings, &context),
            ["src/main.rs"]
        );
        settings.excluded_apps = vec!["Visual Studio Code".into()];
        assert!(allowed_thread_modified_files(&settings, &context).is_empty());
        settings.excluded_apps.clear();
        let at = chrono::DateTime::parse_from_rfc3339("2026-01-09T10:00:30Z")
            .unwrap()
            .timestamp();
        settings.capture_pause_history = vec![crate::exclusions::PauseSpan {
            start: at,
            end: at + 10,
        }];
        assert!(allowed_thread_modified_files(&settings, &context).is_empty());
        settings.capture_pause_history.clear();
        settings.capture_paused_at = Some(Utc::now().timestamp() - 60);
        settings.capture_paused_until = Some(crate::capture::PAUSE_UNTIL_RESUMED);
        assert!(allowed_thread_modified_files(&settings, &context).is_empty());
    }

    #[test]
    fn recommendation_headline_prefers_title_and_falls_back_to_opening_clause() {
        assert_eq!(
            recommendation_headline(" Validate the permission bridge ", "Ignored."),
            "Validate the permission bridge"
        );
        assert_eq!(
            recommendation_headline(
                "",
                "Review the Tauri capability file. It changed yesterday."
            ),
            "Review the Tauri capability file"
        );
        assert_eq!(
            recommendation_headline(
                "",
                "one two three four five six seven eight nine ten eleven twelve"
            ),
            "one two three four five six seven eight nine ten…"
        );
    }

    #[test]
    fn profile_selection_drops_profiles_deleted_in_chrome_but_rejects_unknown_ones() {
        let ids = |values: &[&str]| {
            values
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
        };
        let available = ids(&["Default", "Profile 13", "Profile 22"]);
        let previous = ids(&["Profile 7", "Default"]);

        // Adding a profile works even though a previously selected one is gone.
        assert_eq!(
            validated_profile_selection(
                &ids(&["Profile 7", "Default", "Profile 22"]),
                &available,
                &previous
            )
            .unwrap(),
            ids(&["Default", "Profile 22"])
        );
        // Removing works, and duplicates collapse.
        assert_eq!(
            validated_profile_selection(&ids(&["Profile 13", "Profile 13"]), &available, &previous)
                .unwrap(),
            ids(&["Profile 13"])
        );
        // Never-seen IDs and selections that would end up empty are rejected.
        assert!(validated_profile_selection(&ids(&["Profile 99"]), &available, &previous).is_err());
        assert!(validated_profile_selection(&ids(&["Profile 7"]), &available, &previous).is_err());
        assert!(validated_profile_selection(&[], &available, &previous)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn scheduled_refresh_waits_for_bootstrap_and_runs_once_per_day() {
        let mut settings = Settings::default();
        assert!(!scheduled_refresh_due(&settings, "2026-07-27"));

        settings.initial_profile_completed = true;
        assert!(scheduled_refresh_due(&settings, "2026-07-27"));

        settings.last_profile_refresh_day = Some("2026-07-27".into());
        assert!(!scheduled_refresh_due(&settings, "2026-07-27"));
    }

    /// Answers every request with `reply`, or fails when `reply` is `None`.
    struct FakeModel {
        reply: Option<String>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl FakeModel {
        fn new(reply: Option<&str>) -> Self {
            Self {
                reply: reply.map(String::from),
                calls: Default::default(),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl ModelProvider for FakeModel {
        fn id(&self) -> &str {
            "fake"
        }
        fn status(&self) -> ModelStatus {
            ModelStatus::Ready
        }
        fn locality(&self) -> crate::model::Locality {
            crate::model::Locality::OnDevice
        }
        fn context_window(&self) -> u32 {
            8_192
        }
        fn complete(
            &self,
            _req: crate::model::CompletionRequest,
            _access: crate::model::ModelAccess,
        ) -> AppResult<crate::model::Completion> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let text = self
                .reply
                .clone()
                .ok_or_else(|| AppError::Model("scripted failure".into()))?;
            Ok(crate::model::Completion {
                text,
                input_tokens: None,
                output_tokens: None,
                model: "fake".into(),
            })
        }
    }

    const PROFILE_REPLY: &str = r#"{"profile":{"summary":"Builds Memoprism","interests":[],"skills":[],"activeProjects":["Memoprism"],"patterns":[]},"recommendations":[]}"#;

    #[test]
    fn profile_work_waits_for_setup_and_the_model_then_backs_off() {
        let fresh = Settings::default();
        let none = RefreshFailures::default();
        let day = "2026-12-20";
        assert_eq!(due_profile_work(&fresh, true, false, none, day, 0), None);
        assert_eq!(due_profile_work(&fresh, false, true, none, day, 0), None);
        assert_eq!(
            due_profile_work(&fresh, true, true, none, day, 0),
            Some(ProfileWork::FirstBuild)
        );
        let mut built = Settings {
            initial_profile_completed: true,
            ..Settings::default()
        };
        assert_eq!(
            due_profile_work(&built, true, true, none, day, 0),
            Some(ProfileWork::Nightly)
        );
        built.last_profile_refresh_day = Some(day.into());
        assert_eq!(due_profile_work(&built, true, true, none, day, 0), None);

        let once = RefreshFailures {
            count: 1,
            last_failed_at: 1_000,
        };
        assert!(!refresh_backoff_elapsed(once, 1_000 + 3_599));
        assert!(refresh_backoff_elapsed(once, 1_000 + 3_600));
        let twice = RefreshFailures {
            count: 2,
            last_failed_at: 1_000,
        };
        assert!(!refresh_backoff_elapsed(twice, 1_000 + 3_600));
        assert!(!refresh_backoff_elapsed(twice, 1_000 + 6 * 3_600 - 1));
        assert!(refresh_backoff_elapsed(twice, 1_000 + 6 * 3_600));
        assert_eq!(
            due_profile_work(&fresh, true, true, twice, day, 1_000 + 3_600),
            None
        );
    }

    fn focus_event(id: &str, at: i64, app: &str, title: &str) -> (ActivityEvent, String) {
        (
            ActivityEvent {
                id: None,
                occurred_at: at,
                ended_at: Some(at + 600),
                duration_seconds: 600,
                app_name: app.into(),
                window_title: Some(title.into()),
                url: None,
                page_title: None,
                search_query: None,
                browser_profile_id: None,
                source: ActivitySource::AppFocus,
                is_bootstrap: false,
            },
            id.to_string(),
        )
    }

    #[test]
    fn last_recorded_is_the_newest_event_in_any_project_and_skips_excluded_ones() {
        let db = Database::in_memory().unwrap();
        let now = 1_800_000_000;
        assert_eq!(now_activity(&db, now, true).unwrap().last_recorded_at, None);
        for (id, at, app) in [
            ("old", now - 9_000, "Code"),
            ("newest", now - 1_800, "Preview"),
            ("hidden", now - 900, "Secret App"),
        ] {
            let (event, fingerprint) = focus_event(id, at, app, "Untitled");
            db.insert_event(&event, &fingerprint).unwrap();
        }
        assert_eq!(
            now_activity(&db, now, true).unwrap().last_recorded_at,
            Some(now - 300)
        );

        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Secret App".into()];
            Ok(())
        })
        .unwrap();
        // No project claims either event; the newest allowed one ended at +600.
        assert_eq!(
            now_activity(&db, now, true).unwrap().last_recorded_at,
            Some(now - 1_200)
        );
    }

    #[test]
    fn now_shows_distinct_recent_work_without_surfacing_private_or_unsafe_items() {
        let db = Database::in_memory().unwrap();
        let now = 1_800_000_000;
        let chrome = "Google Chrome";
        for (index, (app, title, url)) in [
            ("Memoprism", "Now", None),
            ("Messages", "Private conversation", None),
            ("Journal", "A journal entry", None),
            (chrome, "A secret", Some("https://private.example/doc")),
            (chrome, "Sign in", Some("https://accounts.example/login")),
            (chrome, "Test", Some("https://user:pass@example.org/")),
            (
                chrome,
                "Doctor appointment",
                Some("https://example.org/clinic"),
            ),
            (
                chrome,
                "Breakfast - Google Search",
                Some("https://google.com/search?q=Breakfast"),
            ),
            ("Notes", "token=not-for-display", None),
            (chrome, "Launch dates - person@company.com - Gmail", None),
            ("Safari", "Workspace messages - Slack", None),
            ("Pages", "Draft proposal", None),
            (chrome, "Documentation", Some("https://docs.example/guide")),
            (
                chrome,
                "Older page title",
                Some("https://docs.example/guide"),
            ),
            ("Pages", "Draft proposal", None),
            (
                chrome,
                "Design review",
                Some("https://board.example/review?token=not-for-display#private"),
            ),
            ("Finder", "Extra row", None),
        ]
        .into_iter()
        .enumerate()
        {
            let (mut event, key) = focus_event(
                &index.to_string(),
                now - 900 * (index as i64 + 1),
                app,
                title,
            );
            event.url = url.map(str::to_owned);
            if url.is_some() {
                event.source = ActivitySource::ChromeHistory;
            }
            db.insert_event(&event, &key).unwrap();
        }
        // These exclusions were added after recording. No purge is needed.
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Journal".into()];
            settings.excluded_domains = vec!["private.example".into()];
            Ok(())
        })
        .unwrap();
        let result = now_activity(&db, now, true).unwrap();
        let hidden = now_activity(&db, now, false).unwrap();
        assert!(hidden.recent.is_empty());
        assert_eq!(hidden.last_recorded_at, result.last_recorded_at);
        let rows = &result.recent;
        assert_eq!(
            rows.iter()
                .map(|item| item.title.as_str())
                .collect::<Vec<_>>(),
            ["Draft proposal", "Documentation", "Design review"]
        );
        assert_eq!(rows[0].started_at, timestamp(now - 10_800));
        assert_eq!(rows[1].url.as_deref(), Some("https://docs.example/guide"));
        // A stripped link could take the user to a different page.
        assert!(rows[2].url.is_none());
        assert!(!serde_json::to_string(&result)
            .unwrap()
            .contains("not-for-display"));
    }

    #[test]
    fn now_omits_webmail_subjects_even_when_the_provider_is_unknown() {
        let db = Database::in_memory().unwrap();
        let now = 1_800_000_000;
        for (index, url) in [
            "https://mail.proton.me/u/0/inbox/message",
            "https://webmail.example/read",
            "https://www.icloud.com/mail/message",
            "https://www.icloud.com/#mail",
            "https://work.example/OWA/message",
        ]
        .into_iter()
        .enumerate()
        {
            let (mut event, key) = focus_event(
                &index.to_string(),
                now - 900 * (index as i64 + 1),
                "Google Chrome",
                "Launch dates",
            );
            event.url = Some(url.into());
            event.source = ActivitySource::ChromeHistory;
            db.insert_event(&event, &key).unwrap();
        }
        assert!(now_activity(&db, now, true).unwrap().recent.is_empty());
    }

    #[test]
    fn now_keeps_freshness_when_no_recent_titles_can_be_shown() {
        let db = Database::in_memory().unwrap();
        let now = 1_800_000_000;
        let (mut event, key) = focus_event("app", now - 900, "Pages", "");
        event.window_title = None;
        db.insert_event(&event, &key).unwrap();
        let (past, key) = focus_event("old", now - 8 * 86_400, "Code", "Old document");
        db.insert_event(&past, &key).unwrap();
        let result = now_activity(&db, now, true).unwrap();
        assert_eq!(result.last_recorded_at, Some(now - 300));
        assert!(result.recent.is_empty());
    }

    fn save_projects(db: &Database, projects: &[&str]) {
        let profile = crate::models::ProfileDocument {
            active_projects: projects.iter().map(|value| value.to_string()).collect(),
            ..Default::default()
        };
        db.commit_profile_refresh(&profile, &[], "2026-12-20", "manual", None)
            .unwrap();
    }

    fn thread_summary(ui: &Value) -> Vec<(String, String, u64)> {
        ui["threads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|thread| {
                (
                    thread["id"].as_str().unwrap().to_string(),
                    thread["status"].as_str().unwrap().to_string(),
                    thread["signalCount"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    fn owned(rows: &[(&str, &str, u64)]) -> Vec<(String, String, u64)> {
        rows.iter()
            .map(|(id, status, count)| (id.to_string(), status.to_string(), *count))
            .collect()
    }

    // Non-editor app names keep these tests from reading the host's editor
    // workspaces or running git.
    #[test]
    fn dashboard_threads_use_a_week_of_project_evidence_even_for_today() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        let today_start = range_bounds("today").unwrap().0;
        // Inside today however close to midnight the test runs, and ending by
        // now so the window does not clip it.
        let finder_start = today_start.max(now - 600);
        let mut finder = focus_event("c", finder_start, "Finder", "Downloads");
        finder.0.duration_seconds = now - finder_start;
        finder.0.ended_at = Some(now);
        db.insert_events(&[
            focus_event("a", now - 3 * 86_400, "Terminal", "Memoprism — cargo test"),
            focus_event("b", now - 10 * 86_400, "Notion", "Atlas roadmap"),
            finder,
            focus_event("d", now - 2 * 86_400, "Memoprism", "Memoprism — Now"),
        ])
        .unwrap();
        save_projects(&db, &["Memoprism", "Atlas", "Hidden"]);
        db.update_settings(|settings| {
            settings.suppressed_profile_items = vec![stable_profile_id("projects", "Hidden")];
            Ok(())
        })
        .unwrap();

        let ui = dashboard_to_ui(&db, "today".into()).unwrap();
        // Memoprism was worked on three days ago (Memoprism's own window does not count);
        // Atlas only before the 7-day lookback; the hidden project and the Finder
        // event never become threads.
        assert_eq!(
            thread_summary(&ui),
            owned(&[("memoprism", "cooling", 1), ("atlas", "discovered", 0)])
        );
        assert_eq!(ui["threads"][0]["events"][0]["appName"], "Terminal");
        // Today's attention stats are unaffected by the thread lookback.
        assert_eq!(ui["trackedSeconds"], now - finder_start);

        // A 30-day range shows Atlas's older evidence, still as needs review.
        let ui = dashboard_to_ui(&db, "30d".into()).unwrap();
        assert_eq!(
            thread_summary(&ui),
            owned(&[("memoprism", "cooling", 1), ("atlas", "discovered", 1)])
        );
    }

    #[test]
    fn suggestions_keep_numbers_that_are_not_measured() {
        let db = Database::in_memory().unwrap();
        db.commit_profile_refresh(
            &crate::models::ProfileDocument::default(),
            &[crate::models::Recommendation {
                id: "r1".into(),
                kind: "workflow".into(),
                title: "Raise the timeout to 90 seconds".into(),
                text: "Raise the timeout to 90 seconds in the client.".into(),
                evidence: "Xcode was in front for 90 seconds.".into(),
                created_at: unix_now(),
                dismissed: false,
                feedback: None,
            }],
            "2026-12-21",
            "manual",
            None,
        )
        .unwrap();
        let ui = dashboard_to_ui(&db, "today".into()).unwrap();
        let shown = &ui["recommendations"][0];
        assert_eq!(shown["title"], "Raise the timeout to 90 seconds");
        assert_eq!(
            shown["body"],
            "Raise the timeout to 90 seconds in the client."
        );
        assert_eq!(shown["evidence"], "Xcode was in front for 1m 30s.");
    }

    #[test]
    fn suggestions_use_plain_words_for_measures() {
        assert_eq!(
            plain_measures("Spent 5,230 seconds in Xcode (12 spent occurrences)."),
            "Spent 1h 27m 10s in Xcode (12 visits)."
        );
        assert_eq!(
            plain_measures("Terminal had (600 spent seconds), 1 occurrence."),
            "Terminal had (10m), 1 visit."
        );
        // Ordinary text is left alone.
        for text in ["Fix the 30 seconds timeout", "1980s  design", ""] {
            assert_eq!(plain_measures(text), text);
        }
        assert_eq!(
            [0, 20, 600, 3_900].map(format_duration),
            ["0m", "<1m", "10m", "1h 05m"]
        );
    }

    #[test]
    fn attention_numbers_cover_the_whole_range_and_say_so() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        let mut events = (0..1_100)
            .map(|index| {
                let mut row = focus_event(
                    &format!("f{index}"),
                    now - 60 - index * 10,
                    "Finder",
                    "Downloads",
                );
                row.0.duration_seconds = 5;
                row.0.ended_at = Some(row.0.occurred_at + 5);
                row
            })
            .collect::<Vec<_>>();
        // Older than the newest 1,000 events, and still the longest stretch.
        let mut longest = focus_event("long", now - 2 * 86_400, "Notes", "Draft");
        longest.0.duration_seconds = 1_500;
        longest.0.ended_at = Some(longest.0.occurred_at + 1_500);
        // A background tab's visit time is not time in front.
        let mut visit = focus_event("tab", now - 3 * 86_400, "Google Chrome", "Left open");
        visit.0.source = crate::models::ActivitySource::ChromeHistory;
        visit.0.url = Some("https://example.com/".into());
        visit.0.duration_seconds = 30_000;
        visit.0.ended_at = Some(visit.0.occurred_at + 30_000);
        events.extend([longest, visit]);
        db.insert_events(&events).unwrap();

        let ui = dashboard_to_ui(&db, "7d".into()).unwrap();
        let insight = |id: &str| {
            ui["insights"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == id)
                .unwrap()
                .clone()
        };
        let session = insight("longest-focus");
        assert_eq!(session["metric"], "25m in a row");
        let text = session["description"].as_str().unwrap();
        assert!(text.contains("Notes") && text.contains("in the last 7 days"));
        assert!(insight("top-application")["metric"]
            .as_str()
            .unwrap()
            .ends_with(" total"));
        assert_eq!(insight("active-pages")["metric"], "1 page");
        // The timeline reads past one page of events too.
        let rows = activity_history_to_ui(&db, "7d".into(), Some(String::new())).unwrap();
        assert_eq!(rows.len(), 1_102);
    }

    #[test]
    fn dashboard_threads_read_past_the_single_query_limit() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        let mut events = (0..1_100)
            .map(|index| {
                focus_event(
                    &format!("f{index}"),
                    now - 60 - index,
                    "Finder",
                    "Downloads",
                )
            })
            .collect::<Vec<_>>();
        // The oldest event in the week is the only Memoprism evidence.
        events.push(focus_event(
            "k",
            now - 5 * 86_400,
            "Terminal",
            "Memoprism — cargo test",
        ));
        db.insert_events(&events).unwrap();
        save_projects(&db, &["Memoprism"]);

        let ui = dashboard_to_ui(&db, "today".into()).unwrap();
        assert_eq!(thread_summary(&ui), owned(&[("memoprism", "cooling", 1)]));
    }

    #[test]
    fn dashboard_topics_naming_an_excluded_app_are_not_threads() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.insert_events(&[
            focus_event("a", now - 120, "Terminal", "Slack"),
            focus_event("b", now - 60, "Terminal", "Slack"),
        ])
        .unwrap();
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Slack".into()];
            Ok(())
        })
        .unwrap();

        let ui = dashboard_to_ui(&db, "today".into()).unwrap();
        assert_eq!(ui["recentActivity"].as_array().unwrap().len(), 2);
        assert!(thread_summary(&ui).is_empty(), "{:?}", ui["threads"]);
    }

    #[test]
    fn workspace_changes_attach_only_to_events_naming_the_workspace() {
        let changes = HashMap::from([(
            "code".to_string(),
            (
                "memoprism".to_string(),
                vec![(100, "src/main.rs".to_string())],
            ),
        )]);
        let editor = |title: &str| ActivityEvent {
            app_name: "Code".into(),
            window_title: Some(title.into()),
            ..focus_event("x", 0, "Code", "").0
        };
        assert_eq!(
            event_modified_files(&editor("App.tsx — memoprism"), &changes, 0),
            ["src/main.rs"]
        );
        assert!(event_modified_files(&editor("payroll — export.py"), &changes, 0).is_empty());
        assert!(event_modified_files(
            &ActivityEvent {
                app_name: "Terminal".into(),
                ..editor("memoprism")
            },
            &changes,
            0
        )
        .is_empty());
    }

    #[test]
    fn one_workspace_scan_serves_today_and_the_thread_window() {
        let today = 1_000_000;
        let changes = HashMap::from([(
            "code".to_string(),
            (
                "memoprism".to_string(),
                vec![
                    (today + 60, "src/today.rs".to_string()),
                    (today - 3 * 86_400, "src/monday.rs".to_string()),
                ],
            ),
        )]);
        let event = ActivityEvent {
            app_name: "Code".into(),
            window_title: Some("today.rs — memoprism".into()),
            ..focus_event("x", today + 120, "Code", "").0
        };
        // Today's activity (Now and Activity) sees only today's files…
        assert_eq!(
            event_modified_files(&event, &changes, today),
            ["src/today.rs"]
        );
        // …while threads see the whole window.
        assert_eq!(
            event_modified_files(&event, &changes, i64::MIN),
            ["src/today.rs", "src/monday.rs"]
        );
    }

    #[test]
    fn dashboard_topic_threads_ignore_memoprism_windows() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        let today_start = range_bounds("today").unwrap().0;
        db.insert_events(&[
            focus_event(
                "a",
                today_start.max(now - 120),
                "Memoprism",
                "Memoprism — Threads",
            ),
            focus_event(
                "b",
                today_start.max(now - 60),
                "Memoprism",
                "Memoprism — Now",
            ),
        ])
        .unwrap();

        let ui = dashboard_to_ui(&db, "today".into()).unwrap();
        assert_eq!(ui["recentActivity"].as_array().unwrap().len(), 2);
        assert!(thread_summary(&ui).is_empty(), "{:?}", ui["threads"]);
    }

    fn project_section(ui: &Value) -> Value {
        ui["sections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|section| section["id"] == "projects")
            .unwrap()
            .clone()
    }

    #[test]
    fn typed_project_corrections_drive_memory_and_threads() {
        let db = Database::in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.insert_events(&[
            focus_event("a", now - 3_600, "Terminal", "Memoprism alpha — cargo test"),
            focus_event("b", now - 7_200, "Terminal", "Memoprism site — deploy"),
            focus_event("c", now - 1_800, "Terminal", "Orion — plan"),
            focus_event("d", now - 900, "Terminal", "Payroll — export"),
        ])
        .unwrap();
        save_projects(&db, &["Memoprism alpha", "Memoprism site", "Payroll"]);
        db.upsert_correction(&UserCorrection {
            id: "note".into(),
            subject: "Memoprism ships on Friday".into(),
            ..Default::default()
        })
        .unwrap();

        let saved = |kind: &str, name: &str, target: Option<&str>| {
            save_project_correction_in(&db, kind, name, target, None).unwrap()
        };
        saved("project_rename", "Memoprism", Some("Memoprism alpha"));
        // Renaming onto another project's name used to merge them without a
        // preview; it is refused now, pointing at Merge.
        let refused = save_project_correction_in(
            &db,
            "project_rename",
            "Memoprism",
            Some("Memoprism site"),
            None,
        )
        .unwrap_err()
        .to_string();
        assert!(refused.contains("Merge"), "{refused}");
        saved("project_add", "Orion", None);
        let retired = saved("project_retire", "Payroll", None);
        let retire_id = retired["savedCorrectionId"].as_str().unwrap().to_string();

        let section = project_section(&profile_to_ui(&db).unwrap());
        let items = section["items"].as_array().unwrap();
        let labels = items
            .iter()
            .map(|item| item["label"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(labels, ["Memoprism", "Memoprism site", "Orion"]);
        assert_eq!(items[0]["provenance"], "user");
        assert_eq!(items[0]["correctionKind"], "project_rename");
        assert_eq!(items[0]["renamedFrom"], "Memoprism alpha");
        assert_eq!(items[0]["description"], "Renamed from Memoprism alpha");
        assert_eq!(items[0]["aliases"], json!(["Memoprism alpha"]));
        assert_eq!(items[2]["correctionKind"], "project_add");
        assert_eq!(section["retired"][0]["label"], "Payroll");
        assert_eq!(section["retired"][0]["correctionId"], retire_id.as_str());
        // Typed corrections live in the project section, notes in their own.
        let ui = profile_to_ui(&db).unwrap();
        let notes = ui["sections"][4]["items"].as_array().unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0]["label"], "Memoprism ships on Friday");

        // Merged and renamed projects keep their evidence as one thread; the added
        // project collects evidence; the retired one disappears.
        let threads = thread_summary(&dashboard_to_ui(&db, "today".into()).unwrap());
        assert_eq!(
            threads,
            owned(&[
                ("orion", "active", 1),
                ("memoprism", "active", 2),
                ("memoprism-site", "discovered", 0)
            ])
        );

        // Removing the retirement restores the project.
        db.remove_correction(&retire_id).unwrap();
        let threads = thread_summary(&dashboard_to_ui(&db, "today".into()).unwrap());
        assert_eq!(threads[0], ("payroll".into(), "active".into(), 1));
    }

    #[test]
    fn adding_a_retired_project_restores_it() {
        let db = Database::in_memory().unwrap();
        save_projects(&db, &["Payroll"]);
        let kinds = |db: &Database| {
            db.corrections()
                .unwrap()
                .into_iter()
                .map(|c| (c.kind.as_str(), c.subject))
                .collect::<Vec<_>>()
        };
        let labels = |ui: &Value| {
            project_section(ui)["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["label"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };

        // A model project: the retirement is removed and nothing else is stored.
        save_project_correction_in(&db, "project_retire", "Payroll", None, None).unwrap();
        let ui = save_project_correction_in(&db, "project_add", "payroll", None, None).unwrap();
        assert_eq!(ui["restoredProject"], "payroll");
        assert_eq!(labels(&ui), ["Payroll"]);
        assert!(kinds(&db).is_empty());

        // A project the model no longer lists is added back too.
        save_project_correction_in(&db, "project_retire", "Orion", None, None).unwrap();
        let ui = save_project_correction_in(&db, "project_add", "Orion", None, None).unwrap();
        assert_eq!(ui["restoredProject"], "Orion");
        assert_eq!(labels(&ui), ["Payroll", "Orion"]);
        assert_eq!(kinds(&db), [("project_add", "Orion".to_string())]);
    }

    #[test]
    fn renaming_onto_a_retired_name_is_rejected() {
        let db = Database::in_memory().unwrap();
        save_projects(&db, &["Atlas"]);
        save_project_correction_in(&db, "project_retire", "Orion", None, None).unwrap();
        let error = save_project_correction_in(&db, "project_rename", "orion", Some("Atlas"), None)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("orion is retired — restore it first."),
            "{error}"
        );
        assert_eq!(db.corrections().unwrap().len(), 1);
    }

    #[test]
    fn project_corrections_are_validated() {
        let db = Database::in_memory().unwrap();
        for (kind, name, target) in [
            ("project_add", "  ", None),
            ("project_rename", "Memoprism", None),
            ("project_rename", "Memoprism", Some("memoprism")),
            ("project_retire", "Memoprism", Some("Atlas")),
            ("note", "Memoprism", None),
            ("project_merge", "Memoprism", None),
        ] {
            assert!(
                save_project_correction_in(&db, kind, name, target, None).is_err(),
                "{kind} {name} {target:?}"
            );
        }
        assert!(db.corrections().unwrap().is_empty());

        // Editing by id keeps one correction and its creation time.
        let first = save_project_correction_in(&db, "project_add", " Orion ", None, None).unwrap();
        let id = first["savedCorrectionId"].as_str().unwrap().to_string();
        save_project_correction_in(&db, "project_add", "Orion 2", None, Some(id.clone())).unwrap();
        let corrections = db.corrections().unwrap();
        assert_eq!(corrections.len(), 1);
        assert_eq!(
            (corrections[0].id.as_str(), corrections[0].subject.as_str()),
            (id.as_str(), "Orion 2")
        );
    }

    #[test]
    fn memory_keeps_projects_that_corrections_only_mention() {
        let db = Database::in_memory().unwrap();
        save_projects(&db, &["Memoprism", "Payroll"]);
        for subject in [
            "My main project is Memoprism",
            "I stopped working on Payroll",
        ] {
            db.upsert_correction(&UserCorrection {
                id: subject.into(),
                subject: subject.into(),
                value: String::new(),
                created_at: 0,
                updated_at: 0,
                ..Default::default()
            })
            .unwrap();
        }
        let ui = profile_to_ui(&db).unwrap();
        let projects = ui["sections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|section| section["id"] == "projects")
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["label"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(projects, ["Memoprism"]);
    }

    #[test]
    fn profile_refresh_keeps_projects_that_corrections_only_mention() {
        let db = Database::in_memory().unwrap();
        db.upsert_correction(&UserCorrection {
            id: "main".into(),
            subject: "My main project is Memoprism".into(),
            value: String::new(),
            created_at: 0,
            updated_at: 0,
            ..Default::default()
        })
        .unwrap();
        let model = FakeModel::new(Some(PROFILE_REPLY));
        tasks::refresh_profile(&model, &db, "manual").unwrap();
        assert_eq!(db.profile().unwrap().active_projects, ["Memoprism"]);
    }

    #[test]
    fn scheduler_builds_the_first_profile_once_setup_is_done_and_the_model_is_ready() {
        let db = Database::in_memory().unwrap();
        let lock = Arc::new(AtomicBool::new(false));
        let model = FakeModel::new(Some(PROFILE_REPLY));
        // The scheduler passes the local day; the refresh records it from the same clock.
        let local_day = || Local::now().format("%Y-%m-%d").to_string();
        let day = local_day();
        let day = day.as_str();

        // Setup not finished: nothing runs.
        assert_eq!(
            run_scheduled_profile_work(&db, &model, &lock, day, 1_000).unwrap(),
            None
        );
        assert_eq!(model.calls(), 0);

        db.set_setting("bootstrap_status", &json!({"phase":"complete"}))
            .unwrap();
        assert_eq!(
            run_scheduled_profile_work(&db, &model, &lock, day, 1_000).unwrap(),
            Some(ProfileWork::FirstBuild)
        );
        let settings = db.settings().unwrap();
        assert!(settings.initial_profile_completed);
        let recorded = settings.last_profile_refresh_day.unwrap();
        // Either side of a local midnight passing mid-test.
        assert!(recorded == day || recorded == local_day(), "{recorded}");
        assert_eq!(db.profile().unwrap().active_projects, ["Memoprism"]);
        assert_eq!(
            db.get_setting::<Value>("bootstrap_status")
                .unwrap()
                .unwrap()["phase"],
            "complete"
        );
        // Already refreshed today.
        assert_eq!(
            run_scheduled_profile_work(&db, &model, &lock, &recorded, 1_060).unwrap(),
            None
        );
        assert_eq!(model.calls(), 1);
        assert!(!lock.load(Ordering::SeqCst));
    }

    #[test]
    fn failed_scheduled_refreshes_wait_an_hour_then_six_hours() {
        let db = Database::in_memory().unwrap();
        db.set_setting("bootstrap_status", &json!({"phase":"complete"}))
            .unwrap();
        let lock = Arc::new(AtomicBool::new(false));
        let failing = FakeModel::new(None);
        let day = "2026-12-20";
        let start = 10_000;

        assert!(run_scheduled_profile_work(&db, &failing, &lock, day, start)
            .unwrap()
            .is_some());
        assert_eq!(
            db.get_setting::<RefreshFailures>(REFRESH_FAILURES_KEY)
                .unwrap(),
            Some(RefreshFailures {
                count: 1,
                last_failed_at: start
            })
        );
        // Every scheduler tick within the hour is skipped.
        for minute in 1..60 {
            assert_eq!(
                run_scheduled_profile_work(&db, &failing, &lock, day, start + minute * 60).unwrap(),
                None
            );
        }
        assert_eq!(failing.calls(), 1);
        let second = start + 3_600;
        assert!(
            run_scheduled_profile_work(&db, &failing, &lock, day, second)
                .unwrap()
                .is_some()
        );
        assert_eq!(failing.calls(), 2);
        assert_eq!(
            run_scheduled_profile_work(&db, &failing, &lock, day, second + 5 * 3_600).unwrap(),
            None
        );
        let working = FakeModel::new(Some(PROFILE_REPLY));
        assert!(
            run_scheduled_profile_work(&db, &working, &lock, day, second + 6 * 3_600)
                .unwrap()
                .is_some()
        );
        assert!(db.settings().unwrap().initial_profile_completed);
        assert_eq!(
            db.get_setting::<RefreshFailures>(REFRESH_FAILURES_KEY)
                .unwrap(),
            Some(RefreshFailures::default())
        );
    }

    #[test]
    fn query_activity_range_honors_explicit_recent_scopes() {
        let midnight = |day: u32| {
            Local
                .with_ymd_and_hms(2026, 1, day, 0, 0, 0)
                .unwrap()
                .timestamp()
        };
        let (today_start, now) = (midnight(9), midnight(10));
        assert_eq!(
            query_activity_range("How long did I work today?", today_start, now),
            (today_start, now)
        );
        assert_eq!(
            query_activity_range("What did I do yesterday?", today_start, now),
            (midnight(8), today_start - 1)
        );
        assert_eq!(
            query_activity_range(
                "How much Snowflake time in the past week?",
                today_start,
                now
            ),
            (now - 7 * 86_400, now)
        );
        assert_eq!(
            query_activity_range("Since when have I used Snowflake?", today_start, now),
            (now - 30 * 86_400, now)
        );
    }

    #[test]
    fn activity_query_text_resolves_follow_up_subjects_from_recent_context() {
        let thread_context = |subject: &str| ThreadContext {
            version: 1,
            subject: subject.into(),
            signal_count: 38,
            apps: vec!["Google Chrome".into()],
            modified_files: vec![],
            observed_from: None,
            observed_through: None,
            events: vec![],
        };
        let history = vec![ChatMessage {
            role: "user".into(),
            content: "Tell me about Snowflake.".into(),
        }];
        assert_eq!(
            activity_query_text("What was I working on this week?", &history, None),
            "What was I working on this week?"
        );
        assert!(
            activity_query_text("And how much this week?", &history, None).contains("Snowflake")
        );
        assert_eq!(
            activity_query_text("How long have I worked on it?", &history, None),
            "How long have I worked on it? Tell me about Snowflake."
        );
        assert_eq!(
            memory_query_text("How long have I worked on it?", None),
            "How long have I worked on it?"
        );
        assert_eq!(
            memory_query_text(
                "What next?",
                Some(&thread_context("Authorization: Bearer local-secret")),
            ),
            "What next?"
        );
        assert_eq!(
            activity_query_text("How long on this?", &[], Some(&thread_context("Snowflake")),),
            "How long on this? Snowflake"
        );
        assert_eq!(
            activity_query_text("What next?", &[], Some(&thread_context("Snowflake"))),
            "What next? Snowflake"
        );
        assert_eq!(
            activity_query_text(
                "How long on this Snowflake project?",
                &history,
                Some(&thread_context("BigQuery")),
            ),
            "How long on this Snowflake project?"
        );
    }

    #[test]
    fn bounded_chat_history_limits_messages_characters_and_tokens() {
        let messages = vec![
            UiChatMessage {
                role: "assistant".into(),
                content: "Ask anything. I’ll retrieve only approved memories.".into(),
            },
            UiChatMessage {
                role: "user".into(),
                content: "old ".repeat(2_000),
            },
            UiChatMessage {
                role: "assistant".into(),
                content: "old answer ".repeat(1_000),
            },
            UiChatMessage {
                role: "user".into(),
                content: "recent question".into(),
            },
            UiChatMessage {
                role: "assistant".into(),
                content: "recent answer".into(),
            },
        ];

        let history = bounded_chat_history(&messages, 100);
        let total_tokens = history
            .iter()
            .map(|message| estimated_tokens(&message.content))
            .sum::<i64>();

        assert!(history.len() <= 8);
        assert!(history
            .iter()
            .all(|message| message.content.chars().count() <= MAX_CHAT_HISTORY_MESSAGE_CHARS));
        assert!(total_tokens <= 100);
        assert_ne!(
            history.first().map(|message| message.role.as_str()),
            Some("assistant")
        );
        assert!(history
            .iter()
            .all(|message| !is_synthetic_welcome(&UiChatMessage {
                role: message.role.clone(),
                content: message.content.clone(),
            })));
    }

    #[test]
    fn refresh_permit_releases_lock_after_failure_scope() {
        let lock = Arc::new(AtomicBool::new(false));
        let permit = acquire_refresh(&lock).expect("first refresh should acquire the lock");
        assert!(acquire_refresh(&lock).is_err());

        drop(permit);
        assert!(acquire_refresh(&lock).is_ok());
    }

    #[test]
    fn user_refresh_waits_for_an_active_refresh_to_finish() {
        let lock = Arc::new(AtomicBool::new(false));
        let permit = acquire_refresh(&lock).expect("background refresh should acquire the lock");
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            drop(permit);
        });

        let next = wait_for_refresh(&lock, Duration::from_secs(1))
            .expect("user refresh should acquire the released lock");
        release.join().expect("release thread should finish");
        drop(next);

        assert!(acquire_refresh(&lock).is_ok());
    }

    #[test]
    fn user_refresh_times_out_before_import_when_refresh_stays_busy() {
        let lock = Arc::new(AtomicBool::new(false));
        let _permit = acquire_refresh(&lock).expect("background refresh should acquire the lock");

        let error = wait_for_refresh(&lock, Duration::from_millis(1))
            .expect_err("the wait should time out while the lock remains held");

        assert_eq!(
            error.to_string(),
            "invalid input: Another profile refresh is still running. Try again in a moment."
        );
    }

    #[test]
    fn activity_preview_normalizes_supported_youtube_video_urls() {
        for value in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=20",
            "https://youtu.be/dQw4w9WgXcQ?si=example",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/shorts/dQw4w9WgXcQ",
            "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ",
        ] {
            let preview = activity_preview(value).expect("YouTube URL should be accepted");
            assert_eq!(preview.kind, "youtube");
            assert_eq!(preview.url, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        }
    }

    #[test]
    fn activity_preview_keeps_non_video_and_lookalike_hosts_link_only() {
        for value in [
            "https://www.youtube.com/playlist?list=PL123",
            "https://youtube.com.evil.example/watch?v=dQw4w9WgXcQ",
            "https://example.com/article#section",
        ] {
            let preview = activity_preview(value).expect("ordinary web URL should be accepted");
            assert_eq!(preview.kind, "link");
            assert!(!preview.url.contains('#'));
        }
    }

    #[test]
    fn activity_preview_rejects_unsafe_urls_and_invalid_video_ids() {
        for value in [
            "javascript:alert(1)",
            "file:///tmp/private",
            "https://user:secret@example.com/",
        ] {
            assert!(activity_preview(value).is_err());
        }

        let preview = activity_preview("https://youtube.com/watch?v=../../secret")
            .expect("invalid video id should safely fall back to a link");
        assert_eq!(preview.kind, "link");
        assert!(youtube_video_id(&preview.url).is_none());
    }

    #[test]
    fn reopenable_resources_allow_only_hosted_web_urls() {
        assert!(reopenable_web_url("https://example.com/work").is_ok());
        assert!(reopenable_web_url("http://localhost:1420/dashboard").is_ok());
        assert!(reopenable_web_url("file:///tmp/private.txt").is_err());
        assert!(reopenable_web_url("javascript:alert(1)").is_err());
        assert!(reopenable_web_url("https://user:secret@example.com/").is_err());
        assert!(reopenable_web_url("not a url").is_err());
    }

    #[test]
    fn application_names_are_trimmed_for_native_launching() {
        assert_eq!(
            normalized_application_name("  Visual Studio Code  ")
                .expect("ordinary recorded app names should be accepted"),
            "Visual Studio Code"
        );
        assert_eq!(
            normalized_application_name("Safari")
                .expect("single-word application names should be accepted"),
            "Safari"
        );
        assert_eq!(
            normalized_application_name("Code")
                .expect("recorded application aliases should resolve to installed app names"),
            "Visual Studio Code"
        );
    }

    #[test]
    fn application_names_reject_empty_control_and_path_like_values() {
        for value in [
            "",
            "   ",
            "\nSafari",
            "Finder\nCalculator",
            "../../Calculator",
            r"Applications\Calculator",
            "-W",
            ".",
            "..",
        ] {
            assert!(
                normalized_application_name(value).is_err(),
                "{value:?} should be rejected"
            );
        }
        assert!(normalized_application_name(&"a".repeat(129)).is_err());
    }

    #[test]
    fn activity_ui_prefers_semantic_subject_and_includes_search_evidence() {
        let event = ActivityEvent {
            id: Some(42),
            occurred_at: 1,
            ended_at: None,
            duration_seconds: 0,
            app_name: "Google Chrome".into(),
            window_title: Some("snowflake - Google Search".into()),
            url: Some("https://google.com/search?q=snowflake".into()),
            page_title: Some("snowflake - Google Search".into()),
            search_query: Some("snowflake architecture".into()),
            browser_profile_id: Some("Default".into()),
            source: ActivitySource::ChromeHistory,
            is_bootstrap: false,
        };

        let modified_files = vec!["src/main.rs".to_string()];
        let value = activity_to_ui_with_topic(event, Some("Snowflake"), &modified_files);

        assert_eq!(value["topic"], "Snowflake");
        assert_eq!(value["searchQuery"], "snowflake architecture");
        assert_eq!(value["modifiedFiles"], json!(["src/main.rs"]));
    }

    #[test]
    fn dashboard_activity_preserves_video_evidence_beyond_global_recent_limit() {
        let mut history = (0..250)
            .map(|index| ActivityEvent {
                id: Some(1_000 + index),
                occurred_at: 10_000 - index,
                ended_at: None,
                duration_seconds: 5,
                app_name: "Finder".into(),
                window_title: Some(format!("Folder {index}")),
                url: None,
                page_title: None,
                search_query: None,
                browser_profile_id: None,
                source: ActivitySource::AppFocus,
                is_bootstrap: false,
            })
            .collect::<Vec<_>>();
        history.extend((0..3).map(|index| ActivityEvent {
            id: Some(10 + index),
            occurred_at: 1_000 - index,
            ended_at: None,
            duration_seconds: 0,
            app_name: "Google Chrome".into(),
            window_title: None,
            url: Some(format!("https://youtube.com/watch?v=research-{index}")),
            page_title: Some(format!("Research video {index}")),
            search_query: None,
            browser_profile_id: Some("Default".into()),
            source: ActivitySource::ChromeHistory,
            is_bootstrap: false,
        }));
        let semantic_topics = HashMap::new();
        let topics = ranked_topics(&history, &semantic_topics);

        let selected = select_dashboard_activity(&history, &semantic_topics, &topics);

        assert_eq!(
            selected
                .iter()
                .filter(|event| inferred_topic(event) == Some("Video research"))
                .count(),
            3
        );
        assert!(selected.len() > RECENT_ACTIVITY_LIMIT);
    }

    #[test]
    fn chat_scopes_to_a_project_only_when_named_and_never_to_other_projects() {
        let db = Database::in_memory().unwrap();
        db.commit_profile_refresh(
            &crate::models::ProfileDocument {
                active_projects: vec!["Memoprism".into()],
                ..Default::default()
            },
            &[],
            "2026-12-21",
            "manual",
            None,
        )
        .unwrap();
        let now = 1_798_538_400;
        let old = now - 3 * 86_400;
        let save = |at: i64| ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at),
            duration_seconds: 0,
            app_name: "Code".into(),
            window_title: Some("memoprism — src/collector.rs".into()),
            url: None,
            page_title: Some("src/collector.rs".into()),
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::EditorHistory,
            is_bootstrap: false,
        };
        for (index, at) in [old, old + 60].into_iter().enumerate() {
            db.insert_event(&save(at), &format!("save-{index}"))
                .unwrap();
        }
        crate::intelligence::refresh_sessions(&db, now).unwrap();
        let rules = Exclusions::default();
        // A thread context alone never scopes.
        assert!(chat_project_scope(&db, &rules, None, now)
            .unwrap()
            .is_none());
        let scoped = chat_project_scope(&db, &rules, Some("Memoprism"), now)
            .unwrap()
            .expect("named project");
        // Its sessions cover three days ago…
        let covered = chat_fact_scope(&db, &scoped, old - 60, old + 3_600).unwrap();
        assert_eq!(covered.map(|ids| ids.len()), Some(2));
        // …but not today: no session covers it, and no event today names the
        // project, so the answer gets no activity facts rather than other
        // projects' activity.
        let other = crate::models::ActivityEvent {
            window_title: Some("Payroll export — Numbers".into()),
            source: ActivitySource::AppFocus,
            app_name: "Numbers".into(),
            duration_seconds: 300,
            ended_at: Some(now - 1_500),
            ..save(now - 1_800)
        };
        db.insert_event(&other, "other-today").unwrap();
        assert_eq!(
            chat_fact_scope(&db, &scoped, now - 3_600, now).unwrap(),
            Some(HashSet::new())
        );
        // An unsessioned event that names the project is still in scope.
        let named = crate::models::ActivityEvent {
            window_title: Some("Memoprism roadmap — Notes".into()),
            source: ActivitySource::AppFocus,
            app_name: "Notes".into(),
            duration_seconds: 120,
            ended_at: Some(now - 480),
            ..save(now - 600)
        };
        db.insert_event(&named, "named-today").unwrap();
        assert_eq!(
            chat_fact_scope(&db, &scoped, now - 3_600, now)
                .unwrap()
                .map(|ids| ids.len()),
            Some(1)
        );
    }

    #[test]
    fn project_scoped_chat_context_names_no_other_project() {
        let db = Database::in_memory().unwrap();
        db.commit_profile_refresh(
            &crate::models::ProfileDocument {
                summary: "Builds Alpha Ledger and Beta Payments.".into(),
                interests: vec!["Rust tooling".into()],
                active_projects: vec!["Alpha Ledger".into(), "Beta Payments".into()],
                ..Default::default()
            },
            &[],
            "2026-12-21",
            "manual",
            None,
        )
        .unwrap();
        let now = 1_798_538_400;
        let note = |id: &str, subject: &str, value: &str| {
            db.upsert_correction(&UserCorrection {
                id: id.into(),
                kind: crate::models::CorrectionKind::Note,
                subject: subject.into(),
                value: value.into(),
                created_at: now - 600,
                updated_at: now - 600,
                ..Default::default()
            })
            .unwrap();
        };
        note("n-alpha", "Alpha Ledger", "Keep the ledger export in CSV");
        note("n-beta", "Beta Payments", "Retry Stripe webhooks twice");
        note("n-generic", "Answers", "Prefer short answers");
        let save = |at: i64, workspace: &str, file: &str| ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at),
            duration_seconds: 0,
            app_name: "Code".into(),
            window_title: Some(format!("{workspace} — {file}")),
            url: None,
            page_title: Some(file.into()),
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::EditorHistory,
            is_bootstrap: false,
        };
        let events = [
            save(now - 7_200, "alpha-ledger", "src/export.rs"),
            save(now - 7_100, "alpha-ledger", "src/export.rs"),
            save(now - 3_600, "beta-payments", "src/charges.rs"),
            save(now - 3_500, "beta-payments", "src/charges.rs"),
        ];
        for (index, event) in events.iter().enumerate() {
            db.insert_event(event, &format!("save-{index}")).unwrap();
        }
        crate::intelligence::refresh_sessions(&db, now).unwrap();
        let rules = Exclusions::default();
        let (profile, corrections) = crate::projects::ask_profile(&db).unwrap();
        let question = "What did I do on Alpha Ledger and payments, answers in short?";

        // Unscoped, the profile, its project list and every note qualify.
        let unscoped = chat_memories(&db, &profile, &corrections, &[], question, None).unwrap();
        assert!(unscoped.iter().any(|memory| memory.text.contains("Beta")));

        let scoped = chat_project_scope(&db, &rules, Some("Alpha Ledger"), now)
            .unwrap()
            .expect("named project");
        let memories =
            chat_memories(&db, &profile, &corrections, &[], question, Some(&scoped)).unwrap();
        let texts = memories
            .iter()
            .map(|memory| memory.text.as_str())
            .collect::<Vec<_>>();
        assert!(texts
            .iter()
            .any(|text| text.contains("ledger export in CSV")));
        assert!(texts
            .iter()
            .any(|text| text.contains("Prefer short answers")));
        assert!(texts.iter().any(|text| text.contains("Rust tooling")));
        assert!(memories
            .iter()
            .all(|memory| memory.memory_type != "project"));

        let ids = chat_fact_scope(&db, &scoped, now - 86_400, now)
            .unwrap()
            .unwrap();
        let facts = db
            .query_activity_facts_in(question, now - 86_400, now, &rules, Some(&ids))
            .unwrap();
        let text = crate::intelligence::understanding::chat_context_text(&scoped, 800);
        // chat() sends no client thread context with a scoped project.
        let package = build_scoped_context_package(
            &Default::default(),
            &memories,
            &facts,
            None,
            Some((scoped.project.name.as_str(), text.as_str())),
            None,
            2_500,
        );
        assert!(package.text.contains("Alpha Ledger"));
        for leaked in ["Beta", "beta-payments", "charges.rs", "Stripe"] {
            assert!(
                !package.text.contains(leaked),
                "{leaked} leaked into: {}",
                package.text
            );
        }
    }
}

#[tauri::command]
pub fn get_discovery_sessions(
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::discovery::InterviewSession>> {
    crate::discovery::sessions(&state.db)
}
#[tauri::command]
pub fn start_discovery_interview(
    description: String,
    thread_context: Option<ThreadContext>,
    state: State<'_, AppState>,
) -> AppResult<crate::discovery::InterviewSession> {
    crate::discovery::start(
        &state.db,
        description,
        validated_thread_context(thread_context)?,
    )
}
#[tauri::command]
pub async fn advance_discovery_interview(
    session_id: String,
    action: String,
    answer: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<crate::discovery::InterviewSession> {
    let (db, model) = (state.db.clone(), state.model.clone());
    blocking(move || crate::discovery::advance(&db, model.as_ref(), &session_id, &action, answer))
        .await
}
#[tauri::command]
pub fn set_discovery_interview_status(
    session_id: String,
    status: String,
    state: State<'_, AppState>,
) -> AppResult<crate::discovery::InterviewSession> {
    crate::discovery::set_status(&state.db, &session_id, &status)
}
#[tauri::command]
pub fn get_discovered_workflows(
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::discovery::WorkflowDocument>> {
    crate::discovery::workflows(&state.db)
}
#[tauri::command]
pub fn save_discovered_workflow(
    workflow: crate::discovery::WorkflowDocument,
    state: State<'_, AppState>,
) -> AppResult<crate::discovery::WorkflowDocument> {
    crate::discovery::save_workflow(&state.db, workflow)
}
#[tauri::command]
pub fn get_discovery_graph(
    session_id: String,
    revision: Option<i64>,
    state: State<'_, AppState>,
) -> AppResult<crate::discovery::graph::WorkflowGraph> {
    match revision {
        Some(r) => crate::discovery::graph::get_graph_revision(&state.db.conn(), &session_id, r),
        None => crate::discovery::graph::get_graph(&state.db.conn(), &session_id),
    }
}
#[tauri::command]
pub fn get_discovery_graph_history(
    session_id: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<crate::discovery::graph::GraphRevision>> {
    crate::discovery::graph::get_history(&state.db.conn(), &session_id)
}

#[tauri::command]
pub fn delete_discovery_interview(session_id: String, state: State<'_, AppState>) -> AppResult<()> {
    crate::discovery::delete_session(&state.db, &session_id)
}
