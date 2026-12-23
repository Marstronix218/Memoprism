use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEvent {
    pub id: Option<i64>,
    pub occurred_at: i64,
    pub ended_at: Option<i64>,
    pub duration_seconds: i64,
    pub app_name: String,
    pub window_title: Option<String>,
    pub url: Option<String>,
    pub page_title: Option<String>,
    pub search_query: Option<String>,
    pub browser_profile_id: Option<String>,
    pub source: ActivitySource,
    pub is_bootstrap: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActivitySource {
    AppFocus,
    ChromeHistory,
    ChromeExtension,
    EditorHistory,
    /// A commit from a repository the editor integration already found
    /// (opt-in, `Settings::git_context_enabled`).
    GitCommit,
}

impl ActivitySource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AppFocus => "app_focus",
            Self::ChromeHistory => "chrome_history",
            Self::ChromeExtension => "chrome_extension",
            Self::EditorHistory => "editor_history",
            Self::GitCommit => "git_commit",
        }
    }
}

impl TryFrom<&str> for ActivitySource {
    type Error = String;
    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "app_focus" => Ok(Self::AppFocus),
            "chrome_history" => Ok(Self::ChromeHistory),
            "chrome_extension" => Ok(Self::ChromeExtension),
            "editor_history" => Ok(Self::EditorHistory),
            "git_commit" => Ok(Self::GitCommit),
            _ => Err(format!("unknown activity source: {value}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeProfile {
    pub id: String,
    pub name: String,
    pub path: String,
    pub selected: bool,
    pub support_level: String,
    /// Google account photo as a `data:` URL, when Chrome has one on disk.
    pub avatar_url: Option<String>,
    /// Chrome's profile colour as `#rrggbb`, for the initial fallback.
    pub color: Option<String>,
    /// Which Chromium browser the profile belongs to (`chrome`, `brave`…).
    pub browser: String,
    /// The browser's app name, e.g. "Brave Browser".
    pub browser_name: String,
    /// Why the profile cannot be imported right now, with what to do about
    /// it (e.g. "Allow Full Disk Access…"). Set only when `support_level` is
    /// `unavailable`.
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDocument {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub interests: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub active_projects: Vec<String>,
    #[serde(default)]
    pub patterns: Vec<String>,
    #[serde(default)]
    pub updated_at: i64,
}

/// What a correction says. Notes are free text; project kinds are typed edits of
/// the project list (`subject` is the project name).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionKind {
    #[default]
    Note,
    ProjectAdd,
    /// `subject` is the new name and `target` the original one.
    ProjectRename,
    ProjectRetire,
}

impl CorrectionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::ProjectAdd => "project_add",
            Self::ProjectRename => "project_rename",
            Self::ProjectRetire => "project_retire",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::Note,
            Self::ProjectAdd,
            Self::ProjectRename,
            Self::ProjectRetire,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == value)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserCorrection {
    pub id: String,
    #[serde(default)]
    pub kind: CorrectionKind,
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub value: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recommendation {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub title: String,
    pub text: String,
    pub evidence: String,
    pub dismissed: bool,
    pub feedback: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardRequest {
    pub start_at: i64,
    pub end_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageItem {
    pub key: String,
    pub seconds: i64,
    pub percentage: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dashboard {
    pub total_seconds: i64,
    pub focused_seconds: i64,
    pub applications: Vec<UsageItem>,
    pub websites: Vec<UsageItem>,
    pub recommendations: Vec<Recommendation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRequest {
    pub start_at: i64,
    pub end_at: i64,
    pub search: Option<String>,
    pub source: Option<ActivitySource>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct Settings {
    pub collection_enabled: bool,
    pub sampling_interval_seconds: u64,
    pub excluded_apps: Vec<String>,
    pub excluded_domains: Vec<String>,
    /// Recurring local-time windows during which nothing is captured.
    pub excluded_time_windows: Vec<crate::exclusions::TimeWindow>,
    /// `None` = not paused; `Some(PAUSE_UNTIL_RESUMED)` (i64::MAX) = paused
    /// until the user resumes; otherwise a Unix timestamp. A timestamp in the
    /// past means the pause has expired (capture resumes automatically).
    pub capture_paused_until: Option<i64>,
    /// When the current pause started; set together with `capture_paused_until`.
    pub capture_paused_at: Option<i64>,
    /// Recent finished pauses, so a later backfill (Chrome history) never
    /// imports activity that happened while capture was paused.
    pub capture_pause_history: Vec<crate::exclusions::PauseSpan>,
    /// When collection was last turned off, while it is off; `None` while it
    /// is on. Turning it back on moves the span into `capture_pause_history`,
    /// so backfills (Git commits, browser history) skip it like a pause.
    pub collection_off_since: Option<i64>,
    pub selected_chrome_profiles: Vec<String>,
    pub behavioral_guidance_enabled: bool,
    pub launch_at_login: bool,
    pub suppressed_profile_items: Vec<String>,
    pub last_profile_refresh_day: Option<String>,
    pub initial_profile_completed: bool,
    pub prediction_experiment_enabled: bool,
    pub prediction_display_threshold: f64,
    pub prediction_cooldown_minutes: i64,
    /// Pause all external agents independently of capture.
    pub agent_sharing_paused: bool,
    pub labs_enabled: bool,
    pub crash_reporting_enabled: bool,
    pub usage_reporting_enabled: bool,
    pub usage_reporting_started_at: Option<i64>,
    /// Set once API keys stored by earlier versions have been removed from
    /// the macOS Keychain.
    pub legacy_keys_purged: bool,
    /// Prototype: read the focused window's text through Accessibility and
    /// summarize it with the local model. Off by default.
    pub screen_context_enabled: bool,
    /// Prototype, needs `screen_context_enabled`: also read the window each
    /// other display shows, marked as visible but not focused. Off by default.
    pub screen_context_all_displays: bool,
    /// Independently permissioned extension of editor metadata: read commit
    /// subjects, branch and changed file names (your own commits only) from
    /// Git repositories the editor integration already found. Off by default.
    pub git_context_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            collection_enabled: false,
            sampling_interval_seconds: 5,
            excluded_apps: vec![],
            excluded_domains: vec![],
            excluded_time_windows: vec![],
            capture_paused_until: None,
            capture_paused_at: None,
            capture_pause_history: vec![],
            collection_off_since: None,
            selected_chrome_profiles: vec![],
            behavioral_guidance_enabled: true,
            launch_at_login: false,
            suppressed_profile_items: vec![],
            last_profile_refresh_day: None,
            initial_profile_completed: false,
            prediction_experiment_enabled: false,
            prediction_display_threshold: 0.65,
            prediction_cooldown_minutes: 15,
            agent_sharing_paused: false,
            labs_enabled: false,
            crash_reporting_enabled: false,
            usage_reporting_enabled: false,
            usage_reporting_started_at: None,
            legacy_keys_purged: false,
            screen_context_enabled: false,
            screen_context_all_displays: false,
            git_context_enabled: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionStatus {
    pub enabled: bool,
    pub accessibility_available: bool,
    pub accessibility_message: Option<String>,
    pub extension_connected: bool,
    pub extension_last_seen_at: Option<i64>,
    pub data_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadContextEvent {
    pub observed_at: String,
    pub app_name: String,
    pub source: String,
    pub title: Option<String>,
    pub resource: Option<String>,
    pub search_query: Option<String>,
    pub observed_active_seconds: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadContext {
    pub version: u8,
    pub subject: String,
    pub signal_count: usize,
    pub apps: Vec<String>,
    #[serde(default)]
    pub modified_files: Vec<String>,
    pub observed_from: Option<String>,
    pub observed_through: Option<String>,
    pub events: Vec<ThreadContextEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QueryActivityFacts {
    pub subject: String,
    pub match_basis: String,
    pub matched_events: i64,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub observed_span_seconds: i64,
    pub observed_active_seconds: i64,
    pub app_focus_seconds: i64,
    pub live_browser_seconds: i64,
    pub historical_visits: i64,
    pub historical_reported_seconds: i64,
    pub editor_changes: i64,
    #[serde(default)]
    pub modified_files: Vec<String>,
    /// The newest distinct pages or windows behind this subject, newest
    /// first, so Ask can name what was seen and not only count it. They hold
    /// raw titles and URLs, so they never serialize: only the context packer
    /// reads them, and it strips URL queries and credential-like text.
    #[serde(skip)]
    pub recent_items: Vec<RecentActivityItem>,
    pub coverage_start_at: i64,
    pub coverage_end_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RecentActivityItem {
    pub title: Option<String>,
    pub url: Option<String>,
    pub app_name: String,
    pub source: String,
    pub last_seen_at: i64,
    pub occurrences: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshResult {
    pub profile: ProfileDocument,
    pub recommendations: Vec<Recommendation>,
    pub completed_at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_saved_by_cloud_provider_versions_still_load() {
        let settings: Settings = serde_json::from_str(
            r#"{"collectionEnabled":true,"selectedProvider":"anthropic","excludedApps":["1Password"]}"#,
        )
        .unwrap();
        assert!(settings.collection_enabled);
        assert_eq!(settings.excluded_apps, ["1Password"]);
        assert!(!settings.legacy_keys_purged);
        assert!(!serde_json::to_string(&settings)
            .unwrap()
            .contains("selectedProvider"));
    }
}
