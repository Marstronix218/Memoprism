use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStep {
    pub key: String,
    pub kind: String,
    pub category: String,
    pub label: String,
    pub title: String,
    #[serde(default)]
    pub resource: Option<String>,
    pub average_seconds: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowOccurrence {
    pub started_at: i64,
    pub ended_at: i64,
    #[serde(default)]
    pub thread: Option<String>,
    pub details: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStats {
    pub occurrences: i64,
    pub distinct_days: i64,
    pub per_week: f64,
    pub average_duration_seconds: i64,
    pub completion_rate: f64,
    #[serde(default)]
    pub typical_weekday: Option<String>,
    #[serde(default)]
    pub typical_hour: Option<u32>,
    #[serde(default)]
    pub thread: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Workflow {
    pub id: String,
    /// The user's title, else the local model's, else the rule-based one.
    pub title: String,
    pub generated_title: String,
    /// Where `title` came from: "user", "model" or "rule".
    pub title_source: String,
    /// One line from the local model about what the workflow does.
    pub summary: Option<String>,
    pub status: String,
    pub active: bool,
    pub steps: Vec<WorkflowStep>,
    pub stats: WorkflowStats,
    pub evidence: Vec<WorkflowOccurrence>,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    pub id: String,
    pub title: String,
    pub topic: String,
    pub status: String,
    pub confidence: f64,
    pub evidence: Vec<String>,
    pub active_days: i64,
    pub observed_seconds: i64,
    pub last_active_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StateStep {
    pub label: String,
    pub title: String,
    pub category: String,
    pub at: i64,
    pub seconds: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StateResource {
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub locator: Option<String>,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowProgress {
    pub workflow_id: String,
    pub title: String,
    pub matched_steps: i64,
    pub total_steps: i64,
    pub next_step: WorkflowStep,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UnresolvedItem {
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkState {
    pub generated_at: i64,
    #[serde(default)]
    pub active_thread: Option<String>,
    #[serde(default)]
    pub goal: Option<Goal>,
    pub goals: Vec<Goal>,
    pub recent_steps: Vec<StateStep>,
    pub open_resources: Vec<StateResource>,
    #[serde(default)]
    pub workflow_progress: Option<WorkflowProgress>,
    pub unresolved: Vec<UnresolvedItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ContextOverview {
    pub state: WorkState,
    pub workflow_count: i64,
}
