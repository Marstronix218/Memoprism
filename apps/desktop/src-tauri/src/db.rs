use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};

use crate::{
    analytics::InferenceRun,
    error::{AppError, AppResult},
    exclusions::Exclusions,
    models::{
        ActivityEvent, ActivitySource, CorrectionKind, Dashboard, DashboardRequest, HistoryRequest,
        ProfileDocument, QueryActivityFacts, RecentActivityItem, Recommendation, Settings,
        UsageItem, UserCorrection,
    },
};

/// Current `mcp_grants` columns and CHECKs, shared by the consent DDL that is
/// re-run on open and by the migration that rebuilds the table.
macro_rules! mcp_grants_columns {
    () => {
        "
  id TEXT PRIMARY KEY,
  client_id TEXT REFERENCES mcp_clients(id) ON DELETE CASCADE,  -- NULL = all agents
  scope TEXT NOT NULL CHECK(scope IN ('profile','projects','recent_activity','search','raw_activity','project_updates')),
  mode TEXT NOT NULL CHECK(mode IN ('allow','ask','deny')),
  max_range TEXT CHECK(max_range IS NULL OR max_range IN ('1h','24h','7d','30d')),
  include_search_queries INTEGER NOT NULL DEFAULT 0 CHECK(include_search_queries IN (0,1)),
  source TEXT NOT NULL CHECK(source IN ('wizard','user','approval')),
  created_at INTEGER NOT NULL, expires_at INTEGER, revoked_at INTEGER,
  CHECK(expires_at IS NULL OR expires_at > created_at),
  CHECK(mode='deny' OR scope IN ('profile','projects','project_updates') OR max_range IS NOT NULL),
  CHECK(scope<>'raw_activity' OR mode<>'allow' OR (client_id IS NOT NULL AND expires_at IS NOT NULL AND expires_at-created_at<=86400 AND max_range IN ('1h','24h'))),
  CHECK(scope<>'project_updates' OR max_range IS NULL),
  CHECK(scope<>'project_updates' OR mode='deny' OR (client_id IS NOT NULL AND source<>'wizard'))"
    };
}

macro_rules! predictions_v1_columns {
    () => {
        "id TEXT PRIMARY KEY, batch_id TEXT NOT NULL, rank INTEGER NOT NULL, created_at INTEGER NOT NULL,
  prediction_source TEXT NOT NULL CHECK(prediction_source IN ('heuristic','provider')),
  predicted_intent TEXT NOT NULL, predicted_action TEXT NOT NULL, predicted_resource_type TEXT,
  predicted_resource_label TEXT, predicted_resource_locator TEXT, predicted_thread_id TEXT,
  confidence REAL NOT NULL CHECK(confidence >= 0 AND confidence <= 1), horizon_minutes INTEGER NOT NULL,
  reasoning_summary TEXT NOT NULL, evidence_json TEXT NOT NULL, sanitized_state_summary TEXT NOT NULL,
  evaluation_status TEXT NOT NULL DEFAULT 'pending'
    CHECK(evaluation_status IN ('pending','matched','partial','missed','expired')),
  observed_outcome TEXT, match_score REAL, user_feedback TEXT, feedback_reason TEXT, evaluated_at INTEGER"
    };
}

macro_rules! predictions_v2_columns {
    () => {
        "id TEXT PRIMARY KEY, batch_id TEXT NOT NULL, rank INTEGER NOT NULL, created_at INTEGER NOT NULL,
  prediction_source TEXT NOT NULL CHECK(prediction_source IN ('heuristic','provider','workflow')),
  predicted_intent TEXT NOT NULL, predicted_action TEXT NOT NULL, predicted_resource_type TEXT,
  predicted_resource_label TEXT, predicted_resource_locator TEXT, predicted_thread_id TEXT,
  predicted_goal TEXT, predicted_workflow_id TEXT,
  confidence REAL NOT NULL CHECK(confidence >= 0 AND confidence <= 1), horizon_minutes INTEGER NOT NULL,
  reasoning_summary TEXT NOT NULL, evidence_json TEXT NOT NULL, sanitized_state_summary TEXT NOT NULL,
  evaluation_status TEXT NOT NULL DEFAULT 'pending'
    CHECK(evaluation_status IN ('pending','matched','partial','missed','expired')),
  observed_outcome TEXT, match_score REAL, user_feedback TEXT, feedback_reason TEXT, evaluated_at INTEGER"
    };
}

const MIGRATION_DROP_AGENT_EXECUTION: &str = r#"DROP TABLE IF EXISTS agent_actions; DROP TABLE IF EXISTS agent_runs; DROP TABLE IF EXISTS skills;
DROP TABLE IF EXISTS autonomy_grants; DROP TABLE IF EXISTS autonomy_proposal_dismissals;
DROP TABLE IF EXISTS approved_workspaces; DROP TABLE IF EXISTS state_snapshots;

"#;
/// Typed project corrections. Uniqueness moves from `subject` to the kind: a note
/// and a retirement may name the same project, and a rename is keyed by the
/// project it renames so two projects can be renamed onto one (a merge).
/// Existing rows become notes.
const MIGRATION_TYPED_CORRECTIONS: &str = r#"
CREATE TABLE user_corrections_next (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL DEFAULT 'note'
    CHECK(kind IN ('note','project_add','project_rename','project_retire')),
  subject TEXT NOT NULL,
  target TEXT,
  value TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  CHECK((kind = 'project_rename') = (target IS NOT NULL))
);
INSERT INTO user_corrections_next (id,kind,subject,target,value,created_at,updated_at)
SELECT id,'note',subject,NULL,value,created_at,updated_at FROM user_corrections;
DROP TABLE user_corrections;
ALTER TABLE user_corrections_next RENAME TO user_corrections;
CREATE UNIQUE INDEX user_corrections_subject_idx ON user_corrections(kind, subject)
  WHERE kind <> 'project_rename';
CREATE UNIQUE INDEX user_corrections_rename_idx ON user_corrections(target COLLATE NOCASE)
  WHERE kind = 'project_rename';
"#;

/// Names the local model writes for mined workflows, between the user's own
/// title and the rule-based one. `model_input` is a hash of the payload the
/// name was made from, so a workflow is only renamed when that changes. The
/// table is created first for databases that only got it from schema repair.
const MIGRATION_WORKFLOW_MODEL_NAMES: &str = r#"CREATE TABLE IF NOT EXISTS workflows (
  id TEXT PRIMARY KEY,
  generated_title TEXT NOT NULL,
  user_title TEXT,
  status TEXT NOT NULL DEFAULT 'discovered' CHECK(status IN ('discovered','confirmed','dismissed')),
  active INTEGER NOT NULL DEFAULT 1,
  steps_json TEXT NOT NULL,
  stats_json TEXT NOT NULL,
  evidence_json TEXT NOT NULL,
  first_seen_at INTEGER NOT NULL,
  last_seen_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
ALTER TABLE workflows ADD COLUMN model_title TEXT;
ALTER TABLE workflows ADD COLUMN model_summary TEXT;
ALTER TABLE workflows ADD COLUMN model_input TEXT;
"#;
/// Work sessions, project memory with provenance and evidence links, memory
/// tombstones, agent reports and intelligence watermarks.
const MIGRATION_CONTEXT_INTELLIGENCE: &str = r#"
CREATE TABLE IF NOT EXISTS work_sessions (
  id TEXT PRIMARY KEY,
  project_key TEXT,
  project_name TEXT,
  started_at INTEGER NOT NULL,
  ended_at INTEGER NOT NULL,
  active_seconds INTEGER NOT NULL DEFAULT 0,
  event_count INTEGER NOT NULL DEFAULT 0,
  facts_json TEXT NOT NULL,
  input_hash TEXT NOT NULL,
  summary_json TEXT,
  summary_input_hash TEXT,
  summary_status TEXT NOT NULL DEFAULT 'pending'
    CHECK(summary_status IN ('pending','done','rejected','skipped')),
  updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS work_sessions_project_idx ON work_sessions(project_key, ended_at DESC);
CREATE INDEX IF NOT EXISTS work_sessions_time_idx ON work_sessions(started_at, ended_at);
CREATE TABLE IF NOT EXISTS work_session_events (
  session_id TEXT NOT NULL REFERENCES work_sessions(id) ON DELETE CASCADE,
  event_id INTEGER NOT NULL,
  attribution TEXT NOT NULL CHECK(attribution IN ('direct','contextual','interruption')),
  PRIMARY KEY(session_id, event_id)
);
CREATE INDEX IF NOT EXISTS work_session_events_event_idx ON work_session_events(event_id);
CREATE TABLE IF NOT EXISTS project_memory_items (
  id TEXT PRIMARY KEY,
  project_key TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('objective','decision','blocker','open_question',
    'completed','finding','constraint','preference','fact')),
  text TEXT NOT NULL,
  dedupe_key TEXT NOT NULL,
  provenance TEXT NOT NULL CHECK(provenance IN ('observed','inferred','user_confirmed','agent_reported')),
  status TEXT NOT NULL,
  certainty TEXT NOT NULL CHECK(certainty IN ('high','medium','low')),
  reasoning TEXT,
  source_agent TEXT,
  source_agent_name TEXT,
  superseded_by TEXT,
  resolved_by TEXT,
  conflicts_with TEXT,
  created_at INTEGER NOT NULL,
  last_supported_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  user_edited INTEGER NOT NULL DEFAULT 0,
  UNIQUE(project_key, kind, dedupe_key)
);
CREATE INDEX IF NOT EXISTS project_memory_items_project_idx ON project_memory_items(project_key, kind, status);
CREATE TABLE IF NOT EXISTS project_memory_evidence (
  item_id TEXT NOT NULL REFERENCES project_memory_items(id) ON DELETE CASCADE,
  ref_kind TEXT NOT NULL CHECK(ref_kind IN ('event','segment','session','agent_report','correction')),
  ref_id TEXT NOT NULL,
  model_derived INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(item_id, ref_kind, ref_id)
);
CREATE INDEX IF NOT EXISTS project_memory_evidence_ref_idx ON project_memory_evidence(ref_kind, ref_id);
CREATE TABLE IF NOT EXISTS project_memory_tombstones (
  project_key TEXT NOT NULL,
  kind TEXT NOT NULL,
  dedupe_key TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY(project_key, kind, dedupe_key)
);
CREATE TABLE IF NOT EXISTS agent_project_reports (
  id TEXT PRIMARY KEY,
  client_id TEXT NOT NULL,
  client_name TEXT NOT NULL,
  project_key TEXT NOT NULL,
  received_at INTEGER NOT NULL,
  payload_json TEXT NOT NULL,
  request_id TEXT NOT NULL UNIQUE,
  status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active','deleted'))
);
CREATE INDEX IF NOT EXISTS agent_project_reports_project_idx ON agent_project_reports(project_key, received_at DESC);
CREATE TABLE IF NOT EXISTS intelligence_state (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"#;

/// MCP grant rules. Re-run on every open by schema repair, so fresh installs
/// get the current CHECKs; existing tables change only through migrations.
const MIGRATION_MCP_CONSENT: &str = concat!(
    r#"CREATE TABLE IF NOT EXISTS mcp_clients (
  id TEXT PRIMARY KEY,
  label TEXT NOT NULL CHECK(length(label) BETWEEN 1 AND 80),
  kind TEXT NOT NULL CHECK(kind IN ('claude_desktop','claude_code','cursor','codex','other')),
  status TEXT NOT NULL CHECK(status IN ('pending','approved','revoked')),
  token_hash TEXT UNIQUE CHECK(token_hash IS NULL OR length(token_hash)=64),
  token_hint TEXT, token_created_at INTEGER,
  reported_name TEXT, reported_version TEXT, approved_name TEXT,
  created_at INTEGER NOT NULL, approved_at INTEGER, revoked_at INTEGER, last_seen_at INTEGER,
  CHECK((status='revoked') = (revoked_at IS NOT NULL)),
  CHECK(status<>'approved' OR (token_hash IS NOT NULL AND approved_at IS NOT NULL)));
CREATE UNIQUE INDEX IF NOT EXISTS mcp_clients_anon_idx ON mcp_clients(COALESCE(reported_name,'')) WHERE token_hash IS NULL AND status='pending';
CREATE INDEX IF NOT EXISTS mcp_clients_status_idx ON mcp_clients(status, last_seen_at DESC);

"#,
    "CREATE TABLE IF NOT EXISTS mcp_grants (",
    mcp_grants_columns!(),
    ");\n",
    r#"CREATE UNIQUE INDEX IF NOT EXISTS mcp_grants_active_idx ON mcp_grants(COALESCE(client_id,''), scope) WHERE revoked_at IS NULL;

CREATE TABLE IF NOT EXISTS mcp_requests (
  id TEXT PRIMARY KEY,
  client_id TEXT NOT NULL REFERENCES mcp_clients(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('connect','scope','widen','raw','once')),
  scope TEXT, range TEXT, tool TEXT,
  dedupe_key TEXT NOT NULL,  -- client|kind|scope|range
  status TEXT NOT NULL CHECK(status IN ('pending','approved','denied','expired','cancelled')),
  created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, decided_at INTEGER, consumed_at INTEGER,
  CHECK(expires_at > created_at), CHECK((status='pending') = (decided_at IS NULL)));
CREATE UNIQUE INDEX IF NOT EXISTS mcp_requests_open_idx ON mcp_requests(dedupe_key) WHERE status='pending';
CREATE INDEX IF NOT EXISTS mcp_requests_recent_idx ON mcp_requests(client_id, status, decided_at DESC);

CREATE TABLE IF NOT EXISTS mcp_audit (
  id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL,
  client_id TEXT, client_label TEXT NOT NULL, reported_name TEXT,  -- no FK; outlives removal
  tool TEXT NOT NULL, scope TEXT, range TEXT, query_preview TEXT,
  decision TEXT NOT NULL CHECK(decision IN ('allowed','denied','pending','error','unavailable')),
  reason TEXT NOT NULL, grant_id TEXT, request_id TEXT,
  item_count INTEGER NOT NULL DEFAULT 0 CHECK(item_count>=0),
  bytes INTEGER NOT NULL DEFAULT 0 CHECK(bytes>=0),
  duration_ms INTEGER NOT NULL DEFAULT 0 CHECK(duration_ms>=0));
CREATE INDEX IF NOT EXISTS mcp_audit_time_idx ON mcp_audit(at DESC);
CREATE INDEX IF NOT EXISTS mcp_audit_client_idx ON mcp_audit(client_id, at DESC);
"#
);
/// Adds the `project_updates` write scope: rangeless, and an allow rule only
/// for one agent and never from the setup wizard. Rebuilds `mcp_grants` so its
/// scope CHECK includes the new scope; every existing row is kept.
const MIGRATION_MCP_PROJECT_UPDATES: &str = concat!(
    // Databases whose migration history diverged may lack the table.
    "CREATE TABLE IF NOT EXISTS mcp_grants (",
    mcp_grants_columns!(),
    ");\n",
    "CREATE TABLE mcp_grants_next (",
    mcp_grants_columns!(),
    ");\n",
    r#"INSERT INTO mcp_grants_next (id,client_id,scope,mode,max_range,include_search_queries,source,
  created_at,expires_at,revoked_at)
SELECT id,client_id,scope,mode,max_range,include_search_queries,source,created_at,expires_at,revoked_at
FROM mcp_grants;
DROP TABLE mcp_grants;
ALTER TABLE mcp_grants_next RENAME TO mcp_grants;
CREATE UNIQUE INDEX IF NOT EXISTS mcp_grants_active_idx ON mcp_grants(COALESCE(client_id,''), scope) WHERE revoked_at IS NULL;
"#
);
/// Optional per-agent project allowlist: a JSON array of project keys
/// (`projects::project_key`), NULL = every project. Existing agents keep
/// NULL, so their access is unchanged. Schema repair adds the column to a
/// table recreated by [`MIGRATION_MCP_CONSENT`].
const MIGRATION_MCP_PROJECT_ALLOWLIST: &str = "ALTER TABLE mcp_clients ADD COLUMN project_allowlist TEXT CHECK(project_allowlist IS NULL OR json_type(project_allowlist)='array');";
/// v17: a database whose collection is off gets an open collection-off span
/// starting now (never earlier: when it was turned off is unknown), so later
/// backfills skip the time from here until collection is turned on.
const MIGRATION_COLLECTION_OFF_SINCE: &str = "UPDATE settings
SET value=json_set(value,'$.collectionOffSince',CAST(strftime('%s','now') AS INTEGER))
WHERE key='settings' AND CASE
  WHEN NOT json_valid(value) THEN 0
  WHEN json_type(value)<>'object' THEN 0
  ELSE COALESCE(json_extract(value,'$.collectionEnabled'),0)=0
    AND json_extract(value,'$.collectionOffSince') IS NULL
  END;";
/// v18: the project registry. Each project gets a stable id; every name key
/// (current name, earlier names, model names) belongs to at most one project
/// through `project_names`. Downstream tables stay keyed by `project_key`
/// and resolve through it. Schema only: the rows are filled by
/// `project_registry::sync_in` after migrations, never here. Re-run by
/// schema repair (every statement is `IF NOT EXISTS`).
const MIGRATION_PROJECT_REGISTRY: &str = r#"
CREATE TABLE IF NOT EXISTS projects (
  id TEXT PRIMARY KEY CHECK(id LIKE 'prj_%'),
  name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 120),
  description TEXT NOT NULL DEFAULT '',
  about TEXT NOT NULL DEFAULT '',
  objective TEXT NOT NULL DEFAULT '',
  instructions TEXT NOT NULL DEFAULT '',
  color TEXT,
  status TEXT NOT NULL CHECK(status IN ('active','archived','suggested','ignored','merged')),
  origin TEXT NOT NULL CHECK(origin IN ('user','discovered','migrated')),
  pinned INTEGER NOT NULL DEFAULT 0,
  merged_into TEXT,
  suggestion_reason TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  archived_at INTEGER,
  context_updated_at INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS projects_status_idx ON projects(status);
CREATE TABLE IF NOT EXISTS project_names (
  key TEXT PRIMARY KEY CHECK(length(key) > 0),
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  display TEXT NOT NULL,
  source TEXT NOT NULL CHECK(source IN ('name','alias','model','merged')),
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS project_names_project_idx ON project_names(project_id);
CREATE TABLE IF NOT EXISTS project_associations (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('folder','repository','domain','urlPrefix')),
  value TEXT NOT NULL,
  mode TEXT NOT NULL CHECK(mode IN ('include','exclude')),
  created_at INTEGER NOT NULL,
  UNIQUE(project_id, kind, value, mode)
);
CREATE INDEX IF NOT EXISTS project_associations_project_idx ON project_associations(project_id);
CREATE TABLE IF NOT EXISTS project_resources (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('note','text','file','folder','url')),
  label TEXT NOT NULL,
  location TEXT,
  mode TEXT NOT NULL CHECK(mode IN ('reference','imported')),
  content TEXT,
  content_hash TEXT,
  byte_size INTEGER,
  status TEXT NOT NULL DEFAULT 'ready'
    CHECK(status IN ('ready','missing','unsupported','tooLarge','error')),
  error TEXT,
  pinned INTEGER NOT NULL DEFAULT 0,
  shared_with_agents INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  refreshed_at INTEGER
);
CREATE INDEX IF NOT EXISTS project_resources_project_idx ON project_resources(project_id, created_at DESC);
CREATE TABLE IF NOT EXISTS project_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id TEXT NOT NULL,
  at INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('created','renamed','archived','restored','merged','contextEdited')),
  title TEXT NOT NULL,
  detail TEXT
);
CREATE INDEX IF NOT EXISTS project_events_project_idx ON project_events(project_id, at DESC);
CREATE TABLE IF NOT EXISTS work_session_overrides (
  session_id TEXT PRIMARY KEY,
  project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL
);
"#;
/// v19: the audit log records which registry project a project tool call
/// (`get_project_context`, `report_project_update`) was about, so a project
/// page can show when each agent last asked for it. NULL for other tools and
/// for rows written before. Schema repair adds the column to a table
/// recreated by [`MIGRATION_MCP_CONSENT`].
const MIGRATION_MCP_AUDIT_PROJECT: &str = "ALTER TABLE mcp_audit ADD COLUMN project_id TEXT;
CREATE INDEX IF NOT EXISTS mcp_audit_project_idx ON mcp_audit(project_id, client_id, at DESC) WHERE project_id IS NOT NULL;";
/// v20: `project_events` may log `resource` (added and removed project
/// resources, for History). v21: a folder resource remembers the association
/// it created, removed with it. Schema repair re-applies each when missing.
const MIGRATION_PROJECT_RESOURCES_EVENTS: &str = r#"
CREATE TABLE project_events_next (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id TEXT NOT NULL,
  at INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('created','renamed','archived','restored','merged','contextEdited','resource')),
  title TEXT NOT NULL,
  detail TEXT
);
INSERT INTO project_events_next(id,project_id,at,kind,title,detail)
  SELECT id,project_id,at,kind,title,detail FROM project_events;
DROP TABLE project_events;
ALTER TABLE project_events_next RENAME TO project_events;
CREATE INDEX IF NOT EXISTS project_events_project_idx ON project_events(project_id, at DESC);
"#;
const MIGRATION_PROJECT_RESOURCES_ASSOCIATION: &str =
    "ALTER TABLE project_resources ADD COLUMN association_id TEXT;";
/// v22: short facts about the user, kept apart from project memory because
/// they belong to no project. Evidence links name activity events by id. A
/// rejected fact keeps its dates and category but not its text or evidence;
/// `personal_fact_tombstones` holds keyed hashes of its words. Counters are
/// numbers only: the daily limit, review outcomes and why suggestions were
/// dropped. Schema repair re-creates the tables when missing.
const MIGRATION_PERSONAL_FACTS: &str = r#"
CREATE TABLE IF NOT EXISTS personal_facts (
  id TEXT PRIMARY KEY,
  text TEXT NOT NULL,
  category TEXT NOT NULL CHECK(category IN ('interest','preference','plan','skill','routine')),
  status TEXT NOT NULL CHECK(status IN ('suggested','confirmed','rejected','expired')),
  confidence TEXT NOT NULL CHECK(confidence IN ('low','medium','high')),
  origin TEXT NOT NULL CHECK(origin IN ('suggestion','profile')),
  first_supported_at INTEGER NOT NULL,
  last_supported_at INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  confirmed_at INTEGER,
  updated_at INTEGER NOT NULL,
  user_edited INTEGER NOT NULL DEFAULT 0 CHECK(user_edited IN (0,1)),
  CHECK(status<>'rejected' OR text='')
);
CREATE INDEX IF NOT EXISTS personal_facts_status_idx ON personal_facts(status, created_at DESC);
CREATE TABLE IF NOT EXISTS personal_fact_evidence (
  fact_id TEXT NOT NULL REFERENCES personal_facts(id) ON DELETE CASCADE,
  event_id INTEGER NOT NULL,
  PRIMARY KEY(fact_id, event_id)
);
CREATE INDEX IF NOT EXISTS personal_fact_evidence_event_idx ON personal_fact_evidence(event_id);
CREATE TABLE IF NOT EXISTS personal_fact_tombstones (
  words TEXT NOT NULL,
  category TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY(words, category)
);
CREATE TABLE IF NOT EXISTS personal_fact_counters (
  key TEXT PRIMARY KEY,
  value INTEGER NOT NULL
);
"#;
/// v23: decisions. Rebuilds `personal_facts` so a confirmed fact can also hold
/// why the user chose it (`reason`) and what they decided against
/// (`ruled_out`), admits decisions the user enters themselves, and keeps a
/// changed decision as `replaced`. The checks refuse a reason on a suggestion.
/// Every fact and evidence link is copied unchanged. Evidence is rebuilt and
/// dropped first because dropping the facts would cascade into it. Schema
/// repair re-applies it when the columns are missing.
const MIGRATION_PERSONAL_DECISIONS: &str = r#"
CREATE TABLE personal_facts_next (
  id TEXT PRIMARY KEY,
  text TEXT NOT NULL,
  category TEXT NOT NULL CHECK(category IN ('interest','preference','plan','skill','routine','decision')),
  status TEXT NOT NULL CHECK(status IN ('suggested','confirmed','rejected','expired','replaced')),
  confidence TEXT NOT NULL CHECK(confidence IN ('low','medium','high')),
  origin TEXT NOT NULL CHECK(origin IN ('suggestion','profile','user')),
  first_supported_at INTEGER NOT NULL,
  last_supported_at INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  confirmed_at INTEGER,
  updated_at INTEGER NOT NULL,
  user_edited INTEGER NOT NULL DEFAULT 0 CHECK(user_edited IN (0,1)),
  reason TEXT,
  ruled_out TEXT,
  CHECK(status<>'rejected' OR text=''),
  CHECK(status NOT IN ('suggested','rejected')
        OR (category<>'decision' AND reason IS NULL AND ruled_out IS NULL))
);
INSERT INTO personal_facts_next(id,text,category,status,confidence,origin,first_supported_at,
    last_supported_at,created_at,confirmed_at,updated_at,user_edited)
  SELECT id,text,category,status,confidence,origin,first_supported_at,
    last_supported_at,created_at,confirmed_at,updated_at,user_edited FROM personal_facts;
CREATE TABLE personal_fact_evidence_next (
  fact_id TEXT NOT NULL REFERENCES personal_facts_next(id) ON DELETE CASCADE,
  event_id INTEGER NOT NULL,
  PRIMARY KEY(fact_id, event_id)
);
INSERT INTO personal_fact_evidence_next(fact_id,event_id)
  SELECT fact_id,event_id FROM personal_fact_evidence
  WHERE fact_id IN (SELECT id FROM personal_facts_next);
DROP TABLE personal_fact_evidence;
DROP TABLE personal_facts;
ALTER TABLE personal_facts_next RENAME TO personal_facts;
ALTER TABLE personal_fact_evidence_next RENAME TO personal_fact_evidence;
CREATE INDEX IF NOT EXISTS personal_facts_status_idx ON personal_facts(status, created_at DESC);
CREATE INDEX IF NOT EXISTS personal_fact_evidence_event_idx ON personal_fact_evidence(event_id);
"#;
/// v24: what only the user can say about a project decision: why, what they
/// ruled out, and when they changed their mind about it. A table of its own,
/// so no existing row is rewritten, and an item's row goes when the item does.
const MIGRATION_PROJECT_DECISION_DETAILS: &str = r#"
CREATE TABLE IF NOT EXISTS project_decision_details (
  item_id TEXT PRIMARY KEY REFERENCES project_memory_items(id) ON DELETE CASCADE,
  reason TEXT,
  ruled_out TEXT,
  changed_at INTEGER
);
"#;
/// v26: the email addresses in the user's own decisions, apart from the redacted
/// text that agents and prompts read (see `intelligence::private_addresses`).
/// Numbers are never used again, and a row goes when its decision does.
const MIGRATION_PRIVATE_ADDRESSES: &str = r#"
CREATE TABLE IF NOT EXISTS private_addresses (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  item_id TEXT REFERENCES project_memory_items(id) ON DELETE CASCADE,
  fact_id TEXT REFERENCES personal_facts(id) ON DELETE CASCADE,
  field TEXT NOT NULL CHECK(field IN ('text','reason','ruled_out')),
  place INTEGER NOT NULL,
  word TEXT NOT NULL,
  CHECK((item_id IS NULL) <> (fact_id IS NULL))
);
CREATE INDEX IF NOT EXISTS private_addresses_item_idx ON private_addresses(item_id);
CREATE INDEX IF NOT EXISTS private_addresses_fact_idx ON private_addresses(fact_id);
"#;
/// v27: text AI apps suggested for a project's `about`. Only a pending one
/// holds its text; afterwards a hash is left (see
/// `project_registry::about_suggestions`).
const MIGRATION_ABOUT_SUGGESTIONS: &str = r#"
CREATE TABLE IF NOT EXISTS project_about_suggestions (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  client_id TEXT NOT NULL,
  client_name TEXT NOT NULL,
  text TEXT,
  text_hash TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('pending','accepted','dismissed')),
  created_at INTEGER NOT NULL,
  settled_at INTEGER,
  CHECK((status='pending') = (text IS NOT NULL)),
  CHECK((status='pending') = (settled_at IS NULL))
);
CREATE UNIQUE INDEX IF NOT EXISTS project_about_suggestions_pending_idx ON project_about_suggestions(project_id, client_id) WHERE status='pending';
CREATE INDEX IF NOT EXISTS project_about_suggestions_project_idx ON project_about_suggestions(project_id, client_id);
"#;
/// The user's answers about progress: which events belong where, what a
/// deliverable is called, whether something is finished, and task lists they
/// imported. Only tables; ids of deliverables, subjects and evidence are keyed
/// hashes, so no answer keeps words from activity.
const MIGRATION_PROJECT_PROGRESS: &str = r#"
CREATE TABLE IF NOT EXISTS activity_corrections (
  event_id INTEGER PRIMARY KEY REFERENCES activity_events(id) ON DELETE CASCADE,
  project_set INTEGER NOT NULL DEFAULT 0,
  project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
  deliverable_set INTEGER NOT NULL DEFAULT 0,
  deliverable_id TEXT,
  work_type TEXT,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS project_deliverables (
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  id TEXT NOT NULL,
  name TEXT,
  state TEXT NOT NULL CHECK(state IN ('active','dismissed','merged')),
  merged_into TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY(project_id, id)
);
CREATE TABLE IF NOT EXISTS progress_reviews (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  subject_key TEXT NOT NULL,
  evidence_key TEXT NOT NULL,
  decision TEXT NOT NULL CHECK(decision IN ('confirmed','dismissed','still_working')),
  text TEXT,
  item_id TEXT,
  prior_json TEXT,
  decided_at INTEGER NOT NULL,
  UNIQUE(project_id, subject_key)
);
CREATE TABLE IF NOT EXISTS project_tasks (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  source TEXT NOT NULL,
  task_key TEXT NOT NULL,
  source_id TEXT,
  title TEXT NOT NULL,
  status TEXT,
  state TEXT NOT NULL CHECK(state IN ('open','in_progress','waiting','testing','done','cancelled','unknown')),
  previous_state TEXT,
  due_on TEXT,
  state_since INTEGER NOT NULL,
  imported_at INTEGER NOT NULL,
  UNIQUE(project_id, source, task_key)
);
"#;

/// Development builds made `project_tasks` before it had this column. Only
/// `repair_schema` adds it: a released v25 always has it.
const PROJECT_TASK_PREVIOUS_STATE: &str =
    "ALTER TABLE project_tasks ADD COLUMN previous_state TEXT;";

const CONTEXT_SCHEMA_REPAIR: &str = r#"CREATE TABLE IF NOT EXISTS workflows (
  id TEXT PRIMARY KEY,
  generated_title TEXT NOT NULL,
  user_title TEXT,
  status TEXT NOT NULL DEFAULT 'discovered' CHECK(status IN ('discovered','confirmed','dismissed')),
  active INTEGER NOT NULL DEFAULT 1,
  steps_json TEXT NOT NULL,
  stats_json TEXT NOT NULL,
  evidence_json TEXT NOT NULL,
  first_seen_at INTEGER NOT NULL,
  last_seen_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  model_title TEXT,
  model_summary TEXT,
  model_input TEXT
);
CREATE TABLE IF NOT EXISTS goal_reviews (
  id TEXT PRIMARY KEY,
  status TEXT NOT NULL CHECK(status IN ('confirmed','dismissed','completed')),
  user_title TEXT,
  updated_at INTEGER NOT NULL
);
"#;

/// Whether the description an update suggested was kept for review, so a
/// repeated request gets its first answer. NULL when it suggested none. Only
/// `repair_schema` adds it, like [`MCP_AUDIT_DETAILS`]; it changes no row.
const AGENT_REPORT_ABOUT: &str =
    "ALTER TABLE agent_project_reports ADD COLUMN about_waiting INTEGER;";

/// What an allowed request got: counts by kind and project ids, never
/// content. Rows written before this have none. Only `repair_schema` adds it,
/// so it isn't in `MIGRATIONS`.
const MCP_AUDIT_DETAILS: &str = "ALTER TABLE mcp_audit ADD COLUMN details TEXT;";

/// A connection made for the other Claude app on the same key: which one owns
/// the key. It has no key of its own (its `token_hash` matches none). Only
/// `repair_schema` adds it, like [`MCP_AUDIT_DETAILS`]; it changes no row.
const MCP_SHARED_KEY: &str = "ALTER TABLE mcp_clients ADD COLUMN shares_key_with TEXT REFERENCES mcp_clients(id) ON DELETE CASCADE;";
const MCP_SHARED_KEY_INDEX: &str = "CREATE UNIQUE INDEX IF NOT EXISTS mcp_clients_shared_key_idx ON mcp_clients(shares_key_with,kind) WHERE shares_key_with IS NOT NULL;";

/// The last local day of a plan, as "YYYY-MM-DD", when the user gave one. Only
/// `repair_schema` adds it, like [`MCP_AUDIT_DETAILS`]; it changes no row.
const PERSONAL_FACT_END: &str = "ALTER TABLE personal_facts ADD COLUMN ends_on TEXT;";

pub(crate) const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE activity_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  occurred_at INTEGER NOT NULL,
  ended_at INTEGER,
  duration_seconds INTEGER NOT NULL DEFAULT 0,
  app_name TEXT NOT NULL,
  window_title TEXT,
  url TEXT,
  page_title TEXT,
  search_query TEXT,
  browser_profile_id TEXT,
  source TEXT NOT NULL,
  is_bootstrap INTEGER NOT NULL DEFAULT 0,
  fingerprint TEXT UNIQUE
);
CREATE INDEX activity_time_idx ON activity_events(occurred_at DESC);
CREATE INDEX activity_source_idx ON activity_events(source, occurred_at DESC);
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE chrome_profiles (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL, selected INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE profile_versions (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  created_at INTEGER NOT NULL,
  run_day TEXT NOT NULL,
  run_kind TEXT NOT NULL,
  document TEXT NOT NULL,
  UNIQUE(run_day, run_kind)
);
CREATE TABLE user_corrections (
  id TEXT PRIMARY KEY, subject TEXT NOT NULL UNIQUE, value TEXT NOT NULL,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE TABLE recommendations (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, text TEXT NOT NULL, evidence TEXT NOT NULL,
  dismissed INTEGER NOT NULL DEFAULT 0, feedback TEXT, created_at INTEGER NOT NULL
);
CREATE TABLE refresh_runs (
  run_day TEXT PRIMARY KEY, started_at INTEGER NOT NULL, completed_at INTEGER, status TEXT NOT NULL
);
CREATE TABLE extension_state (
  singleton INTEGER PRIMARY KEY CHECK(singleton=1), pairing_token TEXT NOT NULL, last_seen_at INTEGER
);
"#,
    r#"ALTER TABLE extension_state ADD COLUMN extension_id TEXT;"#,
    r#"
CREATE TABLE inference_runs (
  id TEXT PRIMARY KEY,
  timestamp TEXT NOT NULL,
  model TEXT NOT NULL,
  baseline_input_tokens INTEGER NOT NULL,
  optimized_input_tokens INTEGER NOT NULL,
  tokens_saved INTEGER NOT NULL,
  reduction_percent REAL NOT NULL,
  actual_input_tokens INTEGER,
  output_tokens INTEGER,
  latency_ms INTEGER NOT NULL,
  estimated_cost_usd REAL,
  memory_count INTEGER NOT NULL,
  mode TEXT NOT NULL,
  memory_provider TEXT NOT NULL,
  measurement_method TEXT NOT NULL,
  stored_locally INTEGER NOT NULL DEFAULT 1,
  persistence_error TEXT
);
CREATE INDEX inference_runs_time_idx ON inference_runs(timestamp DESC);
"#,
    r#"
ALTER TABLE inference_runs ADD COLUMN context_budget_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE inference_runs ADD COLUMN context_estimated_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE inference_runs ADD COLUMN context_units_considered INTEGER NOT NULL DEFAULT 0;
ALTER TABLE inference_runs ADD COLUMN context_units_sent INTEGER NOT NULL DEFAULT 0;
ALTER TABLE inference_runs ADD COLUMN context_units_omitted INTEGER NOT NULL DEFAULT 0;
ALTER TABLE inference_runs ADD COLUMN context_detail_level TEXT NOT NULL DEFAULT 'legacy';
ALTER TABLE inference_runs ADD COLUMN provider_preflight_input_tokens INTEGER;
ALTER TABLE inference_runs ADD COLUMN cache_read_input_tokens INTEGER;
ALTER TABLE inference_runs ADD COLUMN cache_write_input_tokens INTEGER;
"#,
    r#"
CREATE TABLE product_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  event_type TEXT NOT NULL,
  thread_id TEXT,
  occurred_at INTEGER NOT NULL
);
CREATE INDEX product_events_time_idx ON product_events(occurred_at DESC);
CREATE INDEX product_events_type_idx ON product_events(event_type, occurred_at DESC);
"#,
    r#"
CREATE TABLE predictions (
  id TEXT PRIMARY KEY,
  batch_id TEXT NOT NULL,
  rank INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  prediction_source TEXT NOT NULL CHECK(prediction_source IN ('heuristic','provider')),
  predicted_intent TEXT NOT NULL,
  predicted_action TEXT NOT NULL,
  predicted_resource_type TEXT,
  predicted_resource_label TEXT,
  predicted_resource_locator TEXT,
  predicted_thread_id TEXT,
  confidence REAL NOT NULL CHECK(confidence >= 0 AND confidence <= 1),
  horizon_minutes INTEGER NOT NULL,
  reasoning_summary TEXT NOT NULL,
  evidence_json TEXT NOT NULL,
  sanitized_state_summary TEXT NOT NULL,
  evaluation_status TEXT NOT NULL DEFAULT 'pending'
    CHECK(evaluation_status IN ('pending','matched','partial','missed','expired')),
  observed_outcome TEXT,
  match_score REAL,
  user_feedback TEXT,
  feedback_reason TEXT,
  evaluated_at INTEGER
);
CREATE INDEX predictions_created_idx ON predictions(created_at DESC);
CREATE INDEX predictions_pending_idx ON predictions(evaluation_status, created_at);
"#,
    r#"
CREATE TABLE IF NOT EXISTS workflows (
  id TEXT PRIMARY KEY,
  generated_title TEXT NOT NULL,
  user_title TEXT,
  status TEXT NOT NULL DEFAULT 'discovered' CHECK(status IN ('discovered','confirmed','dismissed')),
  active INTEGER NOT NULL DEFAULT 1,
  steps_json TEXT NOT NULL,
  stats_json TEXT NOT NULL,
  evidence_json TEXT NOT NULL,
  first_seen_at INTEGER NOT NULL,
  last_seen_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS skills (
  id TEXT PRIMARY KEY,
  workflow_id TEXT,
  definition_json TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  last_triggered_at INTEGER
);
CREATE TABLE IF NOT EXISTS agent_runs (
  id TEXT PRIMARY KEY,
  skill_id TEXT,
  title TEXT NOT NULL,
  origin TEXT NOT NULL CHECK(origin IN ('manual','schedule','context')),
  status TEXT NOT NULL,
  on_exception TEXT NOT NULL DEFAULT 'stop',
  state_json TEXT NOT NULL,
  manual_steps_json TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL,
  finished_at INTEGER,
  acknowledged_at INTEGER
);
CREATE INDEX IF NOT EXISTS agent_runs_created_idx ON agent_runs(created_at DESC);
CREATE INDEX IF NOT EXISTS agent_runs_status_idx ON agent_runs(status, created_at DESC);
CREATE TABLE IF NOT EXISTS agent_actions (
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL REFERENCES agent_runs(id),
  step_id TEXT NOT NULL,
  position INTEGER NOT NULL,
  action_type TEXT NOT NULL,
  title TEXT NOT NULL,
  risk_class TEXT NOT NULL,
  spec_json TEXT,
  target_label TEXT NOT NULL,
  rationale TEXT NOT NULL,
  scope_kind TEXT NOT NULL,
  scope_value TEXT,
  scope_label TEXT NOT NULL,
  decision TEXT NOT NULL,
  decision_reason TEXT NOT NULL DEFAULT '',
  grant_id TEXT,
  status TEXT NOT NULL,
  result_summary TEXT,
  output_excerpt TEXT,
  verification_json TEXT,
  rollback_json TEXT,
  created_at INTEGER NOT NULL,
  started_at INTEGER,
  finished_at INTEGER
);
CREATE INDEX IF NOT EXISTS agent_actions_run_idx ON agent_actions(run_id, position);
CREATE INDEX IF NOT EXISTS agent_actions_status_idx ON agent_actions(status, created_at);
CREATE TABLE IF NOT EXISTS autonomy_grants (
  id TEXT PRIMARY KEY,
  action_type TEXT NOT NULL,
  scope_kind TEXT NOT NULL CHECK(scope_kind IN ('global','skill','workspace')),
  scope_value TEXT,
  scope_label TEXT NOT NULL,
  mode TEXT NOT NULL CHECK(mode IN ('auto','ask','never')),
  source TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  expires_at INTEGER,
  revoked_at INTEGER
);
CREATE TABLE IF NOT EXISTS autonomy_proposal_dismissals (
  action_type TEXT NOT NULL,
  scope_kind TEXT NOT NULL,
  scope_value TEXT NOT NULL DEFAULT '',
  approvals_at_dismissal INTEGER NOT NULL,
  dismissed_at INTEGER NOT NULL,
  PRIMARY KEY(action_type, scope_kind, scope_value)
);
CREATE TABLE IF NOT EXISTS approved_workspaces (
  id TEXT PRIMARY KEY,
  label TEXT NOT NULL,
  path TEXT NOT NULL UNIQUE,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS goal_reviews (
  id TEXT PRIMARY KEY,
  status TEXT NOT NULL CHECK(status IN ('confirmed','dismissed','completed')),
  user_title TEXT,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS state_snapshots (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  created_at INTEGER NOT NULL,
  snapshot_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS state_snapshots_time_idx ON state_snapshots(created_at DESC);
"#,
    concat!(
        // Databases whose migration history diverged may lack the table.
        "CREATE TABLE IF NOT EXISTS predictions (",
        predictions_v1_columns!(),
        ");\n",
        "CREATE TABLE predictions_next (",
        predictions_v2_columns!(),
        ");\n",
        r#"
INSERT INTO predictions_next (id,batch_id,rank,created_at,prediction_source,predicted_intent,
  predicted_action,predicted_resource_type,predicted_resource_label,predicted_resource_locator,
  predicted_thread_id,confidence,horizon_minutes,reasoning_summary,evidence_json,
  sanitized_state_summary,evaluation_status,observed_outcome,match_score,user_feedback,
  feedback_reason,evaluated_at)
SELECT id,batch_id,rank,created_at,prediction_source,predicted_intent,predicted_action,
  predicted_resource_type,predicted_resource_label,predicted_resource_locator,predicted_thread_id,
  confidence,horizon_minutes,reasoning_summary,evidence_json,sanitized_state_summary,
  evaluation_status,observed_outcome,match_score,user_feedback,feedback_reason,evaluated_at
FROM predictions;
DROP TABLE predictions;
ALTER TABLE predictions_next RENAME TO predictions;
CREATE INDEX predictions_created_idx ON predictions(created_at DESC);
CREATE INDEX predictions_pending_idx ON predictions(evaluation_status, created_at);
"#
    ),
    r#"ALTER TABLE recommendations ADD COLUMN title TEXT NOT NULL DEFAULT '';"#,
    MIGRATION_DROP_AGENT_EXECUTION,
    MIGRATION_MCP_CONSENT,
    MIGRATION_TYPED_CORRECTIONS,
    MIGRATION_WORKFLOW_MODEL_NAMES,
    MIGRATION_CONTEXT_INTELLIGENCE,
    MIGRATION_MCP_PROJECT_UPDATES,
    MIGRATION_MCP_PROJECT_ALLOWLIST,
    MIGRATION_COLLECTION_OFF_SINCE,
    MIGRATION_PROJECT_REGISTRY,
    MIGRATION_MCP_AUDIT_PROJECT,
    MIGRATION_PROJECT_RESOURCES_EVENTS,
    MIGRATION_PROJECT_RESOURCES_ASSOCIATION,
    MIGRATION_PERSONAL_FACTS,
    MIGRATION_PERSONAL_DECISIONS,
    MIGRATION_PROJECT_DECISION_DETAILS,
    MIGRATION_PROJECT_PROGRESS,
    MIGRATION_PRIVATE_ADDRESSES,
    MIGRATION_ABOUT_SUGGESTIONS,
];

const SCHEMA_REPAIR: &str = concat!(
    "CREATE TABLE IF NOT EXISTS predictions (", predictions_v2_columns!(), ");\n",
    "CREATE INDEX IF NOT EXISTS predictions_created_idx ON predictions(created_at DESC);\n",
    "CREATE INDEX IF NOT EXISTS predictions_pending_idx ON predictions(evaluation_status, created_at);\n",
    "CREATE TABLE IF NOT EXISTS product_events (id INTEGER PRIMARY KEY AUTOINCREMENT, event_type TEXT NOT NULL,\n",
    "  thread_id TEXT, occurred_at INTEGER NOT NULL);\n",
);

/// Number of pre-migration backups kept in `<app_data>/backups`.
const BACKUP_RETENTION: usize = 3;

/// A backup is needed before any write to an existing database (one that
/// already has user tables) when migrations are pending or the every-open
/// schema repair would change the schema. Fresh installs and databases that
/// are already in shape skip it.
fn needs_backup(
    has_user_tables: bool,
    pending_migrations: bool,
    repair_changes_schema: bool,
) -> bool {
    has_user_tables && (pending_migrations || repair_changes_schema)
}

/// Deletes old backups in `dir`, keeping the newest `keep` plus the earliest
/// backup of each schema version, so repeated failed starts never evict the
/// only pristine copy. Names are `memoprism-v{version}-{timestamp}.sqlite3` with a
/// sortable UTC timestamp, so ordering does not depend on mtime. Zero-length
/// files are never considered.
fn prune_backups(dir: &Path, keep: usize) -> AppResult<()> {
    let mut backups: Vec<(String, String, PathBuf)> = std::fs::read_dir(dir)?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0))
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?;
            let stem = name.strip_prefix("memoprism-v")?.strip_suffix(".sqlite3")?;
            let (version, timestamp) = stem.split_once('-')?;
            Some((version.to_string(), timestamp.to_string(), path))
        })
        .collect();
    backups.sort_by(|a, b| b.1.cmp(&a.1));
    // Walking oldest-first, the first backup seen for a version is its earliest.
    let mut seen_versions = HashSet::new();
    let protected: HashSet<&PathBuf> = backups
        .iter()
        .rev()
        .filter(|(version, _, _)| seen_versions.insert(version.as_str()))
        .map(|(_, _, path)| path)
        .collect();
    for (_, _, path) in backups.iter().skip(keep) {
        if !protected.contains(path) {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

pub struct Database {
    connection: Mutex<Connection>,
    session_refresh: Mutex<()>,
    progress: crate::progress::snapshot::Cache,
    path: PathBuf,
}

impl Database {
    /// Opens (and migrates) the database, then brings the project registry
    /// up to date. Both the app and the MCP helper open it this way, so they
    /// read the same registry. A failed registry sync is logged and does not
    /// block startup: the stored registry stays readable.
    pub fn open(path: impl AsRef<Path>) -> AppResult<Self> {
        let db = Self::open_with_migrations(path, MIGRATIONS)?;
        if let Err(error) = db.sync_project_registry() {
            eprintln!("project registry sync failed: {error}");
        }
        Ok(db)
    }

    /// Runs [`crate::project_registry::sync_in`] in its own transaction.
    pub fn sync_project_registry(&self) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        crate::project_registry::sync_in(&tx)?;
        tx.commit()?;
        Ok(())
    }

    fn open_with_migrations(path: impl AsRef<Path>, migrations: &[&str]) -> AppResult<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        let connection = Connection::open(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        // Deleted rows are overwritten with zeros, so removed notes and
        // imported files do not linger in free pages of the file.
        connection.pragma_update(None, "secure_delete", "ON")?;
        let db = Self {
            connection: Mutex::new(connection),
            session_refresh: Mutex::new(()),
            progress: Default::default(),
            path,
        };
        db.migrate(migrations)?;
        db.ensure_defaults()?;
        Ok(db)
    }

    /// Best effort: folds the write-ahead log into the database and empties
    /// it, so pages of just-deleted content do not remain in the `-wal` file.
    /// Nor does what project progress keeps of it in memory.
    pub(crate) fn checkpoint_truncate(&self) {
        self.progress.forget();
        let _ = self
            .conn()
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    }

    #[cfg(test)]
    pub fn in_memory() -> AppResult<Self> {
        let connection = Connection::open_in_memory()?;
        let db = Self {
            connection: Mutex::new(connection),
            session_refresh: Mutex::new(()),
            progress: Default::default(),
            path: PathBuf::from(":memory:"),
        };
        db.migrate(MIGRATIONS)?;
        db.ensure_defaults()?;
        Ok(db)
    }

    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits for the work in progress and lets nothing follow it: the lock is
    /// never given back. Only for when this process is about to end.
    pub(crate) fn stop(&self, patience: std::time::Duration) {
        let started = std::time::Instant::now();
        while started.elapsed() < patience {
            match self.connection.try_lock() {
                Ok(guard) => return std::mem::forget(guard),
                Err(std::sync::TryLockError::Poisoned(error)) => {
                    return std::mem::forget(error.into_inner())
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(20))
                }
            }
        }
    }

    /// Serializes the scheduler and on-demand work-session rebuilds. Acquire
    /// before the connection lock, since a rebuild reads in several batches.
    pub(crate) fn session_refresh_guard(&self) -> MutexGuard<'_, ()> {
        self.session_refresh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// What project progress keeps of this database in memory. Whatever
    /// deletes or excludes activity has to make it forget once committed.
    pub(crate) fn progress(&self) -> &crate::progress::snapshot::Cache {
        &self.progress
    }

    fn migrate(&self, migrations: &[&str]) -> AppResult<()> {
        let mut conn = self.conn();
        let current: usize = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        // In-memory databases (tests) have no file to back up.
        let has_user_tables = self.path != Path::new(":memory:")
            && conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%')",
                [],
                |row| row.get(0),
            )?;
        let pending = current < migrations.len();
        // Kept generic on purpose: Phase 5 appends migrations that drop agent
        // tables and stops re-running AGENT_SCHEMA_MIGRATION, so the decision
        // is based on whether the repair changes the schema at all, not on a
        // list of expected tables.
        let repair_changes_schema = has_user_tables && !pending && {
            let transaction = conn.transaction()?;
            let before: i64 =
                transaction.query_row("PRAGMA schema_version", [], |row| row.get(0))?;
            Self::repair_schema(&transaction)?;
            let after: i64 =
                transaction.query_row("PRAGMA schema_version", [], |row| row.get(0))?;
            transaction.rollback()?;
            before != after
        };
        if needs_backup(has_user_tables, pending, repair_changes_schema) {
            self.backup_before_migration(&conn, current)?;
        }
        for (index, sql) in migrations.iter().enumerate().skip(current) {
            let transaction = conn.transaction()?;
            transaction.execute_batch(sql)?;
            transaction.pragma_update(None, "user_version", index + 1)?;
            transaction.commit()?;
        }
        let transaction = conn.transaction()?;
        Self::repair_schema(&transaction)?;
        transaction.commit()?;
        Ok(())
    }

    /// Idempotent schema repair re-applied on every open.
    fn repair_schema(conn: &Connection) -> AppResult<()> {
        conn.execute_batch(CONTEXT_SCHEMA_REPAIR)?;
        conn.execute_batch(MIGRATION_DROP_AGENT_EXECUTION)?;
        conn.execute_batch(MIGRATION_MCP_CONSENT)?;
        let allowlist = conn
            .prepare(
                "SELECT 1 FROM pragma_table_info('mcp_clients') WHERE name='project_allowlist'",
            )?
            .exists([])?;
        if !allowlist {
            conn.execute_batch(MIGRATION_MCP_PROJECT_ALLOWLIST)?;
        }
        let shared_key = conn
            .prepare("SELECT 1 FROM pragma_table_info('mcp_clients') WHERE name='shares_key_with'")?
            .exists([])?;
        if !shared_key {
            conn.execute_batch(MCP_SHARED_KEY)?;
        }
        conn.execute_batch(MCP_SHARED_KEY_INDEX)?;
        let audit_project = conn
            .prepare("SELECT 1 FROM pragma_table_info('mcp_audit') WHERE name='project_id'")?
            .exists([])?;
        if !audit_project {
            conn.execute_batch(MIGRATION_MCP_AUDIT_PROJECT)?;
        }
        let audit_details = conn
            .prepare("SELECT 1 FROM pragma_table_info('mcp_audit') WHERE name='details'")?
            .exists([])?;
        if !audit_details {
            conn.execute_batch(MCP_AUDIT_DETAILS)?;
        }
        conn.execute_batch(SCHEMA_REPAIR)?;
        conn.execute_batch(MIGRATION_PROJECT_REGISTRY)?;
        let resource_events = conn
            .prepare(
                "SELECT 1 FROM sqlite_master WHERE name='project_events' AND sql LIKE '%''resource''%'",
            )?
            .exists([])?;
        if !resource_events {
            conn.execute_batch(MIGRATION_PROJECT_RESOURCES_EVENTS)?;
        }
        let resource_association = conn
            .prepare(
                "SELECT 1 FROM pragma_table_info('project_resources') WHERE name='association_id'",
            )?
            .exists([])?;
        if !resource_association {
            conn.execute_batch(MIGRATION_PROJECT_RESOURCES_ASSOCIATION)?;
        }
        conn.execute_batch(MIGRATION_PERSONAL_FACTS)?;
        let decisions = conn
            .prepare("SELECT 1 FROM pragma_table_info('personal_facts') WHERE name='reason'")?
            .exists([])?;
        if !decisions {
            conn.execute_batch(MIGRATION_PERSONAL_DECISIONS)?;
        }
        let fact_end = conn
            .prepare("SELECT 1 FROM pragma_table_info('personal_facts') WHERE name='ends_on'")?
            .exists([])?;
        if !fact_end {
            conn.execute_batch(PERSONAL_FACT_END)?;
        }
        conn.execute_batch(MIGRATION_PROJECT_DECISION_DETAILS)?;
        conn.execute_batch(MIGRATION_PROJECT_PROGRESS)?;
        conn.execute_batch(MIGRATION_PRIVATE_ADDRESSES)?;
        conn.execute_batch(MIGRATION_ABOUT_SUGGESTIONS)?;
        let no_report_about = conn
            .prepare(
                "SELECT 1 FROM sqlite_master WHERE name='agent_project_reports'
                   AND sql NOT LIKE '%about_waiting%'",
            )?
            .exists([])?;
        if no_report_about {
            conn.execute_batch(AGENT_REPORT_ABOUT)?;
        }
        let previous_state = conn
            .prepare(
                "SELECT 1 FROM pragma_table_info('project_tasks') WHERE name='previous_state'",
            )?
            .exists([])?;
        if !previous_state {
            conn.execute_batch(PROJECT_TASK_PREVIOUS_STATE)?;
        }
        crate::discovery::initialize_schema(conn)?;
        crate::screen_context::initialize_schema(conn)?;
        Ok(())
    }

    /// Writes a consistent copy of the database to
    /// `<app_data>/backups/memoprism-v{version}-{UTC timestamp}.sqlite3`. Any failure
    /// aborts the migration so user data is never migrated without a backup.
    fn backup_before_migration(&self, conn: &Connection, version: usize) -> AppResult<()> {
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        let dir = parent.join("backups");
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let timestamp = Utc::now().format("%Y%m%dT%H%M%S%3fZ").to_string();
        // Create the empty target first so it never exists with looser permissions;
        // VACUUM INTO accepts an existing empty file.
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut target = dir.join(format!("memoprism-v{version}-{timestamp}.sqlite3"));
        if let Err(error) = options.open(&target) {
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(error.into());
            }
            // Same-millisecond name collision: retry once with a suffix that
            // still sorts after the original timestamp.
            target = dir.join(format!("memoprism-v{version}-{timestamp}.1.sqlite3"));
            options.open(&target)?;
        }
        if let Err(error) = conn.execute("VACUUM INTO ?1", [target.to_string_lossy()]) {
            if let Err(remove_error) = std::fs::remove_file(&target) {
                eprintln!(
                    "partial database backup {} could not be removed: {remove_error}",
                    target.display()
                );
            }
            return Err(error.into());
        }
        // The new backup exists; failing to delete old ones must not block startup.
        if let Err(error) = prune_backups(&dir, BACKUP_RETENTION) {
            eprintln!("old database backups could not be pruned: {error}");
        }
        Ok(())
    }

    fn ensure_defaults(&self) -> AppResult<()> {
        if self.get_setting::<Settings>("settings")?.is_none() {
            self.set_setting("settings", &Settings::for_new_installation())?;
        }
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn set_setting<T: serde::Serialize>(&self, key: &str, value: &T) -> AppResult<()> {
        let value = serde_json::to_string(value)?;
        self.conn().execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_setting<T: serde::de::DeserializeOwned>(&self, key: &str) -> AppResult<Option<T>> {
        let raw: Option<String> = self
            .conn()
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        raw.map(|value| serde_json::from_str(&value).map_err(AppError::from))
            .transpose()
    }

    pub fn settings(&self) -> AppResult<Settings> {
        Ok(self.get_setting("settings")?.unwrap_or_default())
    }

    pub fn save_settings(&self, settings: &Settings) -> AppResult<()> {
        self.set_setting("settings", settings)?;
        self.progress.forget();
        crate::intelligence::personal_facts::drop_excluded(
            &self.conn(),
            &Exclusions::from_settings(settings),
        )
    }

    /// Read-modify-write of the settings document under the connection lock,
    /// so concurrent writers (a settings save, a background job recording a
    /// flag) cannot overwrite each other's changes. Nothing is written when
    /// `change` fails. `change` must not call back into the database.
    pub fn update_settings<R>(
        &self,
        change: impl FnOnce(&mut Settings) -> AppResult<R>,
    ) -> AppResult<R> {
        let mut conn = self.conn();
        let mut settings = read_settings(&conn)?;
        let before = settings.clone();
        let result = change(&mut settings)?;
        let dismissed = settings.suppressed_profile_items != before.suppressed_profile_items;
        let excluded = settings.excluded_apps != before.excluded_apps
            || settings.excluded_domains != before.excluded_domains
            || settings.excluded_time_windows != before.excluded_time_windows;
        if !dismissed && !excluded {
            write_settings(&conn, &settings)?;
            drop(conn);
            self.progress.forget();
            return Ok(result);
        }
        let tx = conn.transaction()?;
        write_settings(&tx, &settings)?;
        if dismissed {
            // A dismissed model project changes the registry in the same transaction.
            crate::project_registry::sync_in(&tx)?;
        }
        if excluded {
            // A suggested fact from activity excluded now is gone for good.
            crate::intelligence::personal_facts::drop_excluded(
                &tx,
                &Exclusions::from_settings(&settings),
            )?;
        }
        tx.commit()?;
        drop(conn);
        self.progress.forget();
        Ok(result)
    }

    /// Stores one event. Exclusions and pauses are enforced here as well as in
    /// every collector, so no write path can store excluded activity: an
    /// excluded event is dropped (returns `false`) and one that overlaps an
    /// excluded time is clipped.
    pub fn insert_event(&self, event: &ActivityEvent, fingerprint: &str) -> AppResult<bool> {
        let conn = self.conn();
        let settings = read_settings(&conn)?;
        if crate::capture::is_paused(&settings, Utc::now().timestamp()) {
            // Only an already stored foreground event may be closed at the
            // pause boundary. A collector racing the pause cannot backfill
            // even historical events until capture resumes.
            let closing = event.source == ActivitySource::AppFocus
                && settings.capture_paused_at.is_some_and(|start| event.occurred_at < start)
                && conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM activity_events WHERE fingerprint=?1 AND source='app_focus')",
                    [fingerprint],
                    |row| row.get::<_, bool>(0),
                )?;
            if !closing {
                return Ok(false);
            }
        }
        let exclusions = Exclusions::from_settings(&settings);
        let Some(event) = exclusions.apply(event) else {
            return Ok(false);
        };
        let stored = upsert_event(&conn, &event, fingerprint)?;
        drop(conn);
        // Out of date now, and a view may not ask again for hours.
        self.progress.forget();
        Ok(stored)
    }

    /// Batch form of [`Self::insert_event`]; exclusions are read once.
    pub fn insert_events(&self, events: &[(ActivityEvent, String)]) -> AppResult<usize> {
        if events.is_empty() {
            return Ok(0);
        }

        let mut conn = self.conn();
        let settings = read_settings(&conn)?;
        if crate::capture::is_paused(&settings, Utc::now().timestamp()) {
            return Ok(0);
        }
        let exclusions = Exclusions::from_settings(&settings);
        let transaction = conn.transaction()?;
        let mut inserted = 0;
        for (event, fingerprint) in events {
            if let Some(event) = exclusions.apply(event) {
                inserted += upsert_event(&transaction, &event, fingerprint)? as usize;
            }
        }
        transaction.commit()?;
        drop(conn);
        self.progress.forget();
        Ok(inserted)
    }

    /// Apps seen in foreground or editor activity since `since`, most used
    /// first (for the exclusions picker).
    pub fn recent_app_names(&self, since: i64, limit: usize) -> AppResult<Vec<String>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT app_name FROM activity_events
             WHERE occurred_at>=?1 AND source IN ('app_focus','editor_history')
             GROUP BY app_name ORDER BY SUM(duration_seconds) DESC, MAX(occurred_at) DESC
             LIMIT ?2",
        )?;
        let rows = statement.query_map(params![since, limit as i64], |row| row.get(0))?;
        rows.collect::<Result<Vec<String>, _>>()
            .map_err(AppError::from)
    }

    /// How much stored data `exclusions` matches; nothing is changed.
    pub fn exclusion_purge_preview(&self, exclusions: &Exclusions) -> AppResult<PurgeCounts> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let matches = excluded_rows(&tx, exclusions)?;
        Ok(matches.counts())
    }

    /// Deletes stored data `exclusions` matches: activity events (any
    /// overlap with an excluded time counts), plus derived rows that name an
    /// excluded app or site (predictions and workflows).
    pub fn purge_excluded_data(&self, exclusions: &Exclusions) -> AppResult<PurgeCounts> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let matches = excluded_rows(&tx, exclusions)?;
        for (table, ids) in [
            ("activity_events", &matches.activity_events),
            ("predictions", &matches.predictions),
            ("workflows", &matches.workflows),
        ] {
            let mut statement = tx.prepare(&format!("DELETE FROM {table} WHERE id=?1"))?;
            for id in ids {
                statement.execute([id])?;
            }
        }
        let segments_before = segment_ids(&tx)?;
        crate::screen_context::purge_excluded(&tx, exclusions)?;
        let segments_after = segment_ids(&tx)?;
        let purged_events = matches
            .activity_events
            .iter()
            .filter_map(|id| match id {
                rusqlite::types::Value::Integer(id) => Some(*id),
                _ => None,
            })
            .collect::<Vec<_>>();
        let purged_segments = segments_before
            .difference(&segments_after)
            .copied()
            .collect::<Vec<_>>();
        crate::intelligence::purge_derived(&tx, exclusions, &purged_events, &purged_segments)?;
        crate::progress::deliverables::purge_in(&tx, exclusions)?;
        crate::progress::tasks::purge_in(&tx, exclusions)?;
        crate::progress::review::purge_in(&tx, exclusions)?;
        tx.commit()?;
        drop(conn);
        self.progress.forget();
        Ok(matches.counts())
    }

    pub fn history(&self, request: &HistoryRequest) -> AppResult<Vec<ActivityEvent>> {
        let search = request.search.as_deref().unwrap_or("");
        let pattern = format!("%{search}%");
        let source = request.source.map(ActivitySource::as_str);
        let limit = request.limit.unwrap_or(250).min(1000);
        let offset = request.offset.unwrap_or(0);
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT id,occurred_at,ended_at,duration_seconds,app_name,window_title,url,page_title,
                    search_query,browser_profile_id,source,is_bootstrap
             FROM activity_events
             WHERE occurred_at BETWEEN ?1 AND ?2
               AND (?3='' OR app_name LIKE ?4 OR COALESCE(window_title,'') LIKE ?4
                    OR COALESCE(url,'') LIKE ?4 OR COALESCE(page_title,'') LIKE ?4)
               AND (?5 IS NULL OR source=?5)
             ORDER BY occurred_at DESC, id DESC LIMIT ?6 OFFSET ?7",
        )?;
        let rows = statement.query_map(
            params![
                request.start_at,
                request.end_at,
                search,
                pattern,
                source,
                limit,
                offset
            ],
            map_activity,
        )?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
    }

    pub fn dashboard(&self, request: &DashboardRequest) -> AppResult<Dashboard> {
        let (start_at, end_at) = (request.start_at, request.end_at);
        let events = events_between(&self.conn(), start_at, end_at)?;
        // Concurrent intervals are attributed once, so totals stay within the
        // wall-clock length of the window.
        let shares = attribute_time(&events, start_at, end_at);
        let total = whole_seconds(shares.app.iter().sum());
        let focused = whole_seconds(
            events
                .iter()
                .zip(&shares.app)
                .filter(|(event, _)| event.duration_seconds >= 300)
                .map(|(_, seconds)| *seconds)
                .sum(),
        );
        let applications = usage_items(
            events
                .iter()
                .zip(&shares.app)
                .filter(|(event, _)| is_live(event))
                .map(|(event, seconds)| (Some(event.app_name.clone()), *seconds)),
        );
        let websites = usage_items(
            events
                .iter()
                .zip(&shares.site)
                .map(|(event, seconds)| (event.url.as_deref().and_then(url_domain), *seconds)),
        );
        // Only foreground windows: a browser's own visit times keep running
        // for background tabs.
        let longest_session = events
            .iter()
            .filter(|event| event.source == ActivitySource::AppFocus && event.duration_seconds > 0)
            .max_by_key(|event| event.duration_seconds)
            .map(|event| (event.app_name.clone(), event.duration_seconds));
        let distinct_pages = events
            .iter()
            .filter_map(|event| event.url.as_deref())
            .collect::<HashSet<_>>()
            .len();
        Ok(Dashboard {
            total_seconds: total,
            focused_seconds: focused,
            longest_session,
            distinct_pages,
            applications,
            websites,
            recommendations: self.recommendations(false)?,
        })
    }

    pub fn purge_expired(&self, now: i64, include_bootstrap: bool) -> AppResult<usize> {
        let cutoff = now - crate::intelligence::dates::ACTIVITY_DAYS * 86_400;
        let sql = if include_bootstrap {
            "DELETE FROM activity_events WHERE occurred_at < ?1"
        } else {
            "DELETE FROM activity_events WHERE occurred_at < ?1 AND is_bootstrap=0"
        };
        let conn = self.conn();
        crate::intelligence::personal_facts::before_expiry(&conn, cutoff)?;
        let purged = conn.execute(sql, [cutoff])?;
        conn.execute("DELETE FROM mcp_audit WHERE at < ?1", [now - 90 * 86_400])?;
        conn.execute("DELETE FROM mcp_requests WHERE decided_at < ?1", [cutoff])?;
        conn.execute(
            "DELETE FROM product_events WHERE occurred_at < ?1",
            [cutoff],
        )?;
        // Agent reports follow the same window as the activity they describe.
        let expired_reports =
            crate::intelligence::memory_store::expire_agent_reports(&conn, cutoff)?;
        crate::project_registry::about_suggestions::expire(&conn, cutoff)?;
        if purged > 0 || expired_reports > 0 {
            crate::intelligence::reconcile(&conn)?;
            drop(conn);
            // Only then: this runs every few seconds.
            self.progress.forget();
        }
        Ok(purged)
    }

    pub fn profile(&self) -> AppResult<ProfileDocument> {
        read_profile(&self.conn())
    }

    pub fn update_latest_profile(&self, profile: &ProfileDocument) -> AppResult<()> {
        let changed = self.conn().execute(
            "UPDATE profile_versions SET document=?1
             WHERE id=(SELECT id FROM profile_versions ORDER BY created_at DESC,id DESC LIMIT 1)",
            [serde_json::to_string(profile)?],
        )?;
        if changed == 0 {
            return Err(AppError::InvalidInput(
                "Generate a profile before editing its summary.".into(),
            ));
        }
        Ok(())
    }

    /// Saves a note; a note with the same subject is updated in place.
    pub fn upsert_correction(&self, correction: &UserCorrection) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO user_corrections(id,kind,subject,target,value,created_at,updated_at)
             VALUES(?1,'note',?2,NULL,?3,?4,?5)
             ON CONFLICT(kind,subject) WHERE kind <> 'project_rename'
             DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
            params![
                correction.id,
                correction.subject,
                correction.value,
                correction.created_at,
                correction.updated_at
            ],
        )?;
        // A note can say a project ended; the registry applies it once.
        crate::project_registry::sync_in(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Saves a typed project correction under its id. Another correction with the
    /// same key (kind and name, or the renamed project) is replaced, so editing
    /// never leaves two answers to one question.
    pub fn upsert_project_correction(&self, correction: &UserCorrection) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM user_corrections WHERE id<>?1 AND kind=?2 AND (
               (kind <> 'project_rename' AND subject=?3)
               OR (kind = 'project_rename' AND target=?4 COLLATE NOCASE))",
            params![
                correction.id,
                correction.kind.as_str(),
                correction.subject,
                correction.target
            ],
        )?;
        tx.execute(
            "INSERT INTO user_corrections(id,kind,subject,target,value,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(id) DO UPDATE SET kind=excluded.kind,subject=excluded.subject,
               target=excluded.target,value=excluded.value,updated_at=excluded.updated_at",
            params![
                correction.id,
                correction.kind.as_str(),
                correction.subject,
                correction.target,
                correction.value,
                correction.created_at,
                correction.updated_at
            ],
        )?;
        // A retired, renamed-over or replaced project name leaves the agents'
        // allowlists before the change is visible, so it can never come back.
        crate::project_registry::sync_in(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn corrections(&self) -> AppResult<Vec<UserCorrection>> {
        read_corrections(&self.conn())
    }

    /// Removes a correction. Agent project allowlists are pruned in the same
    /// transaction: removing a rename or an added project can retire a name.
    pub fn remove_correction(&self, id: &str) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM user_corrections WHERE id=?1", [id])?;
        crate::project_registry::sync_in(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Stores a generated profile and marks the refresh in settings. The
    /// settings are re-read inside the transaction so changes saved while the
    /// model was running are kept.
    pub fn commit_profile_refresh(
        &self,
        profile: &ProfileDocument,
        recommendations: &[Recommendation],
        run_day: &str,
        run_kind: &str,
        bootstrap_cutoff: Option<i64>,
    ) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO profile_versions(created_at,run_day,run_kind,document)
             VALUES(?1,?2,?3,?4)
             ON CONFLICT(run_day,run_kind) DO UPDATE SET
               created_at=excluded.created_at, document=excluded.document",
            params![
                Utc::now().timestamp(),
                run_day,
                run_kind,
                serde_json::to_string(profile)?
            ],
        )?;
        tx.execute("DELETE FROM recommendations WHERE dismissed=0", [])?;
        for item in recommendations {
            tx.execute(
                "INSERT OR REPLACE INTO recommendations
                 (id,kind,text,evidence,dismissed,feedback,created_at,title)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    item.id,
                    item.kind,
                    item.text,
                    item.evidence,
                    item.dismissed,
                    item.feedback,
                    item.created_at,
                    item.title
                ],
            )?;
        }
        if let Some(cutoff) = bootstrap_cutoff {
            crate::intelligence::personal_facts::before_expiry(&tx, cutoff)?;
            let deleted = tx.execute(
                "DELETE FROM activity_events WHERE is_bootstrap=1 AND occurred_at < ?1",
                [cutoff],
            )?;
            if deleted > 0 {
                crate::intelligence::reconcile(&tx)?;
            }
        }
        let mut settings = read_settings(&tx)?;
        settings.initial_profile_completed = true;
        settings.last_profile_refresh_day = Some(run_day.into());
        write_settings(&tx, &settings)?;
        // Projects the model no longer lists leave the agents' allowlists in
        // the same transaction, before a later refresh could list them again.
        crate::project_registry::sync_in(&tx)?;
        tx.commit()?;
        drop(conn);
        self.progress.forget();
        Ok(())
    }

    pub fn recommendations(&self, include_dismissed: bool) -> AppResult<Vec<Recommendation>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id,kind,text,evidence,dismissed,feedback,created_at,title FROM recommendations
             WHERE ?1 OR dismissed=0 ORDER BY created_at DESC",
        )?;
        let values = stmt
            .query_map([include_dismissed], |r| {
                Ok(Recommendation {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    text: r.get(2)?,
                    evidence: r.get(3)?,
                    dismissed: r.get(4)?,
                    feedback: r.get(5)?,
                    created_at: r.get(6)?,
                    title: r.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(values)
    }

    pub fn dismiss_recommendation(&self, id: &str, feedback: Option<&str>) -> AppResult<()> {
        self.conn().execute(
            "UPDATE recommendations SET dismissed=1,feedback=?2 WHERE id=?1",
            params![id, feedback],
        )?;
        Ok(())
    }

    pub fn profile_digest(&self, since: i64) -> AppResult<serde_json::Value> {
        let now = Utc::now().timestamp();
        let events = allowed_events_between(&self.conn(), since, now)?;
        // Overlapping focus rows share time instead of each claiming it, so
        // per-app totals never exceed wall-clock time. History visits keep
        // their occurrence counts but claim no app time, as on the dashboard.
        let shares = attribute_time(&events, since, now);
        let entries = ranked_usage(
            events.iter().zip(&shares.app).map(|(event, seconds)| {
                (
                    (
                        event.app_name.clone(),
                        event.window_title.clone().unwrap_or_default(),
                        event.url.clone().unwrap_or_default(),
                    ),
                    *seconds,
                )
            }),
            200,
        )
        .into_iter()
        .map(|((app, title, url), seconds, visits)| {
            // The model repeats these names and values in text people read.
            let mut entry = serde_json::json!({
                "app": app,
                "title": redact(&title),
                "site": domain_only(&url),
                "visits": visits
            });
            if seconds > 0 {
                entry["time"] = crate::commands::format_duration(seconds).into();
            }
            entry
        })
        .collect::<Vec<_>>();
        Ok(serde_json::json!({ "activitySummary": entries }))
    }

    pub fn chat_activity_summary(
        &self,
        start_at: i64,
        end_at: i64,
    ) -> AppResult<serde_json::Value> {
        let conn = self.conn();
        let rules = Exclusions::from_settings(&read_settings(&conn)?);
        let mut events = events_between(&conn, start_at, end_at)?;
        events.retain(|event| !rules.matches_event(event));
        let shares = attribute_time(&events, start_at, end_at);
        let tracked_seconds = whole_seconds(shares.app.iter().sum());
        let sustained_seconds = whole_seconds(
            events
                .iter()
                .zip(&shares.app)
                .filter(|(event, _)| event.duration_seconds >= 300)
                .map(|(_, seconds)| *seconds)
                .sum(),
        );
        let applications = ranked_usage(
            events
                .iter()
                .zip(&shares.app)
                .filter(|(event, _)| is_live(event))
                .map(|(event, seconds)| (event.app_name.clone(), *seconds)),
            15,
        )
        .into_iter()
        .map(|(name, seconds, sessions)| {
            serde_json::json!({"name":name,"seconds":seconds,"sessions":sessions})
        })
        .collect::<Vec<_>>();

        let tabs = events
            .iter()
            .zip(&shares.site)
            .filter(|(e, _)| e.source == ActivitySource::ChromeExtension)
            .filter_map(|(e, seconds)| Some((e.url.as_deref().and_then(url_domain)?, *seconds)))
            .collect::<Vec<_>>();
        let live_browser_seconds = whole_seconds(tabs.iter().map(|(_, seconds)| seconds).sum());
        let live_sites = ranked_usage(tabs, 15)
        .into_iter()
        .map(|(domain, seconds, sessions)| {
            serde_json::json!({"domain":domain,"seconds":seconds,"sessions":sessions})
        })
        .collect::<Vec<_>>();

        let domain_expression = "replace(substr(url,instr(url,'//')+2,
               CASE WHEN instr(substr(url,instr(url,'//')+2),'/')=0
                 THEN length(url)
                 ELSE instr(substr(url,instr(url,'//')+2),'/')-1 END),'www.','')";

        let mut history_site_statement = conn.prepare(&format!(
            "SELECT {domain_expression},COUNT(*) FROM activity_events
             WHERE occurred_at BETWEEN ?1 AND ?2
               AND source='chrome_history' AND url LIKE 'http%'
             GROUP BY {domain_expression} ORDER BY COUNT(*) DESC LIMIT 15"
        ))?;
        let historical_sites = history_site_statement
            .query_map(params![start_at, end_at], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|(domain, _)| !rules.excludes_url(&format!("https://{domain}/")))
            .map(|(domain, visits)| serde_json::json!({"domain":domain,"visits":visits}))
            .collect::<Vec<_>>();

        let mut editor_statement = conn.prepare(
            "SELECT app_name,COALESCE(window_title,''),MAX(occurred_at),COUNT(*)
             FROM activity_events
             WHERE occurred_at BETWEEN ?1 AND ?2 AND source='editor_history'
             GROUP BY app_name,window_title
             ORDER BY MAX(occurred_at) DESC LIMIT 20",
        )?;
        let recent_editor_changes = editor_statement
            .query_map(params![start_at, end_at], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|(editor, resource, _, _)| {
                !rules.excludes_app(editor) && !rules.mentions_excluded(resource)
            })
            .map(|(editor, resource, last_changed_at, changes)| {
                serde_json::json!({
                    "editor":editor,
                    "resource":resource,
                    "lastChangedAt":last_changed_at,
                    "changes":changes
                })
            })
            .collect::<Vec<_>>();

        Ok(serde_json::json!({
            "startAt":start_at,
            "endAt":end_at,
            "trackedSeconds":tracked_seconds,
            "sustainedSeconds":sustained_seconds,
            "liveBrowserSeconds":live_browser_seconds,
            "applicationTime":applications,
            "liveWebsiteTime":live_sites,
            "historicalWebsiteVisits":historical_sites,
            "recentEditorChanges":recent_editor_changes
        }))
    }

    pub fn query_activity_facts(
        &self,
        query: &str,
        start_at: i64,
        end_at: i64,
        exclusions: &Exclusions,
    ) -> AppResult<Vec<QueryActivityFacts>> {
        self.query_activity_facts_in(query, start_at, end_at, exclusions, None)
    }

    /// [`Self::query_activity_facts`] over only the events in `scope` (event
    /// ids) when one is given, e.g. one project's work sessions.
    pub(crate) fn query_activity_facts_in(
        &self,
        query: &str,
        start_at: i64,
        end_at: i64,
        exclusions: &Exclusions,
        scope: Option<&HashSet<i64>>,
    ) -> AppResult<Vec<QueryActivityFacts>> {
        let terms = meaningful_query_terms(query);
        let whole_period = crate::intelligence::period::asks_about_period(query);
        let searches = if whole_period || (terms.is_empty() && activity_metric_intent(query)) {
            vec![None]
        } else {
            terms.iter().cloned().map(Some).collect::<Vec<_>>()
        };
        if searches.is_empty() {
            return Ok(Vec::new());
        }

        let conn = self.conn();
        let mut facts = Vec::new();
        for term in searches {
            let mut sql = String::from(FACT_EVENTS_SQL);
            if term.is_some() {
                sql.push_str(
                    " AND lower(COALESCE(app_name,'') || ' ' || COALESCE(window_title,'') || ' ' ||
                     COALESCE(url,'') || ' ' || COALESCE(page_title,'') || ' ' ||
                     COALESCE(search_query,'')) LIKE ?3",
                );
            }
            let mut statement = conn.prepare(&sql)?;
            let pattern = term.as_ref().map(|value| format!("%{value}%"));
            let rows = if let Some(pattern) = pattern.as_deref() {
                statement.query_map(params![start_at, end_at, pattern], map_fact_event)?
            } else {
                statement.query_map(params![start_at, end_at], map_fact_event)?
            };

            let mut matched_events = 0_i64;
            let mut first_seen_at = i64::MAX;
            let mut last_seen_at = i64::MIN;
            let mut active_intervals = Vec::new();
            let mut app_focus_seconds = 0_i64;
            let mut live_browser_seconds = 0_i64;
            let mut historical_visits = 0_i64;
            let mut history_intervals = Vec::new();
            let mut editor_changes = 0_i64;
            let mut recent_items = HashMap::<String, RecentActivityItem>::new();

            for row in rows {
                let event = row?;
                if scope.is_some_and(|scope| !scope.contains(&event.id)) {
                    continue;
                }
                let (occurred_at, ended_at, duration_seconds, source) = (
                    event.occurred_at,
                    event.ended_at,
                    event.duration_seconds,
                    event.source,
                );
                if term
                    .as_deref()
                    .is_some_and(|term| !metadata_contains_query_term(&event.searchable_text, term))
                {
                    continue;
                }
                let excluded = exclusions.matches_event(&event.to_activity_event());
                // Totals for everything leave out what is excluded.
                if term.is_none() && excluded {
                    continue;
                }
                matched_events += 1;
                // A general time question needs totals, not a page list.
                let list_item = term.is_some();
                let is_live = matches!(
                    source,
                    ActivitySource::AppFocus | ActivitySource::ChromeExtension
                );
                let observed_start = if is_live {
                    occurred_at.max(start_at)
                } else {
                    occurred_at
                };
                first_seen_at = first_seen_at.min(observed_start);
                let reliable_end = if is_live {
                    ended_at
                        .unwrap_or(occurred_at)
                        .max(occurred_at.saturating_add(duration_seconds.max(0)))
                        .min(end_at)
                } else {
                    occurred_at
                };
                last_seen_at = last_seen_at.max(reliable_end);
                // Listed titles obey today's exclusions event by event, by the
                // same rule as every other read path.
                if list_item && !excluded {
                    collect_recent_item(&mut recent_items, &event, reliable_end);
                }

                match source {
                    ActivitySource::AppFocus => {
                        app_focus_seconds = app_focus_seconds
                            .saturating_add(reliable_end.saturating_sub(observed_start));
                        active_intervals.push((observed_start, reliable_end));
                    }
                    ActivitySource::ChromeExtension => {
                        live_browser_seconds = live_browser_seconds
                            .saturating_add(reliable_end.saturating_sub(observed_start));
                        active_intervals.push((observed_start, reliable_end));
                    }
                    ActivitySource::ChromeHistory => {
                        historical_visits += 1;
                        // Concurrent tabs overlap; count their union, not their sum.
                        history_intervals.push((
                            occurred_at.max(start_at),
                            occurred_at
                                .saturating_add(duration_seconds.max(0))
                                .min(end_at),
                        ));
                    }
                    ActivitySource::EditorHistory => editor_changes += 1,
                    // A commit is an instant with no observed time.
                    ActivitySource::GitCommit => {}
                }
            }

            if matched_events == 0 {
                continue;
            }
            let subject = term
                .as_deref()
                .map(display_query_subject)
                .unwrap_or_else(|| "All tracked activity".into());
            facts.push(QueryActivityFacts {
                subject,
                match_basis: if term.is_some() {
                    "exact query-term metadata match".into()
                } else {
                    "general activity-time request".into()
                },
                matched_events,
                first_seen_at,
                last_seen_at,
                observed_span_seconds: last_seen_at.saturating_sub(first_seen_at),
                observed_active_seconds: merged_interval_seconds(&mut active_intervals),
                app_focus_seconds,
                live_browser_seconds,
                historical_visits,
                historical_reported_seconds: merged_interval_seconds(&mut history_intervals),
                editor_changes,
                modified_files: Vec::new(),
                recent_items: recent_items.into_values().collect(),
                coverage_start_at: start_at,
                coverage_end_at: end_at,
            });
        }
        rank_recent_items(&mut facts, &terms);
        facts.truncate(3);
        Ok(facts)
    }

    /// Everything seen in `[start_at, end_at]` that the exclusions allow:
    /// distinct pages and windows, and when each app was in front.
    pub(crate) fn period_activity(
        &self,
        start_at: i64,
        end_at: i64,
        exclusions: &Exclusions,
        scope: Option<&HashSet<i64>>,
    ) -> AppResult<PeriodActivity> {
        let conn = self.conn();
        let mut statement = conn.prepare(FACT_EVENTS_SQL)?;
        let rows = statement.query_map(params![start_at, end_at], map_fact_event)?;
        let mut items = HashMap::new();
        let mut app_intervals = HashMap::<String, Vec<(i64, i64)>>::new();
        for row in rows {
            let event = row?;
            if scope.is_some_and(|scope| !scope.contains(&event.id))
                || exclusions.matches_event(&event.to_activity_event())
            {
                continue;
            }
            let ended_at = event
                .ended_at
                .unwrap_or(event.occurred_at)
                .max(
                    event
                        .occurred_at
                        .saturating_add(event.duration_seconds.max(0)),
                )
                .min(end_at);
            let live = matches!(
                event.source,
                ActivitySource::AppFocus | ActivitySource::ChromeExtension
            );
            let seen_at = if live { ended_at } else { event.occurred_at };
            // An inbox or a calendar view names no work; its app time counts.
            if !crate::work_threads::is_navigation_event(&event.to_activity_event()) {
                collect_recent_item(&mut items, &event, seen_at);
            }
            if event.source == ActivitySource::AppFocus {
                app_intervals
                    .entry(event.app_name)
                    .or_default()
                    .push((event.occurred_at.max(start_at), ended_at));
            }
        }
        Ok(PeriodActivity {
            items: items.into_values().collect(),
            app_intervals,
        })
    }

    pub fn record_inference_run(&self, run: &InferenceRun) -> AppResult<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO inference_runs
             (id,timestamp,model,baseline_input_tokens,optimized_input_tokens,tokens_saved,
              reduction_percent,actual_input_tokens,output_tokens,context_budget_tokens,
              context_estimated_tokens,context_units_considered,context_units_sent,
              context_units_omitted,context_detail_level,latency_ms,
              memory_count,mode,memory_provider,measurement_method,stored_locally,persistence_error)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,
                    ?21,?22)",
            params![
                run.id,
                run.timestamp,
                run.model,
                run.baseline_input_tokens,
                run.optimized_input_tokens,
                run.tokens_saved,
                run.reduction_percent,
                run.actual_input_tokens,
                run.output_tokens,
                run.context_budget_tokens,
                run.context_estimated_tokens,
                run.context_units_considered,
                run.context_units_sent,
                run.context_units_omitted,
                run.context_detail_level,
                run.latency_ms,
                run.memory_count,
                run.mode,
                run.memory_provider,
                run.measurement_method,
                true,
                Option::<&str>::None,
            ],
        )?;
        Ok(())
    }

    pub fn record_product_event(
        &self,
        event_type: &str,
        _thread_id: Option<&str>,
        occurred_at: i64,
    ) -> AppResult<()> {
        let conn = self.conn();
        if !crate::diagnostics::PRODUCT_EVENTS.contains(&event_type) {
            return Err(AppError::InvalidInput("Unsupported product event.".into()));
        }
        let settings = read_settings(&conn)?;
        if settings.usage_reporting_enabled {
            if crate::diagnostics::DAILY_EVENTS.contains(&event_type) {
                let day = crate::diagnostics::local_day(occurred_at);
                let recorded = conn
                    .prepare(
                        "SELECT occurred_at FROM product_events WHERE event_type=?1 AND occurred_at>=?2",
                    )?
                    .query_map(
                        params![
                            event_type,
                            settings.usage_reporting_started_at.unwrap_or(i64::MIN)
                        ],
                        |row| row.get(0),
                    )?
                    .collect::<Result<Vec<i64>, _>>()?;
                if recorded
                    .into_iter()
                    .any(|at| crate::diagnostics::local_day(at) == day)
                {
                    return Ok(());
                }
            }
            conn.execute(
                "INSERT INTO product_events(event_type,thread_id,occurred_at) VALUES(?1,NULL,?2)",
                params![event_type, occurred_at],
            )?;
        }
        Ok(())
    }

    pub fn delete_all_local_data(&self) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for table in [
            "discovery_graph_evidence",
            "discovery_graph_edges",
            "discovery_graph_nodes",
            "discovery_graph_revisions",
            "discovered_workflows",
            "discovery_sessions",
            "activity_events",
            "chrome_profiles",
            "profile_versions",
            "user_corrections",
            "recommendations",
            "refresh_runs",
            "inference_runs",
            "product_events",
            "predictions",
            "workflows",
            "goal_reviews",
            "mcp_audit",
            "mcp_requests",
            "mcp_grants",
            "mcp_clients",
            "extension_state",
            "screen_snapshots",
            "screen_segments",
            "work_session_events",
            "work_sessions",
            "project_memory_evidence",
            "private_addresses",
            "project_decision_details",
            "project_memory_items",
            "project_memory_tombstones",
            "agent_project_reports",
            "project_about_suggestions",
            "personal_fact_evidence",
            "personal_facts",
            "personal_fact_tombstones",
            "personal_fact_counters",
            "work_session_overrides",
            "activity_corrections",
            "project_deliverables",
            "progress_reviews",
            "project_tasks",
            "project_events",
            "project_resources",
            "project_associations",
            "project_names",
            "projects",
            "intelligence_state",
            "settings",
        ] {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        tx.commit()?;
        drop(conn);
        self.progress.forget();
        self.ensure_defaults()
    }

    #[cfg(feature = "chrome-extension")]
    pub fn mark_extension_seen(&self, token: &str, at: i64) -> AppResult<bool> {
        let changed = self.conn().execute(
            "UPDATE extension_state SET last_seen_at=?2 WHERE singleton=1 AND pairing_token=?1",
            params![token, at],
        )?;
        Ok(changed == 1)
    }

    #[cfg(any(feature = "chrome-extension", test))]
    pub fn authenticate_native_extension(
        &self,
        token: &str,
        extension_id: &str,
        at: i64,
    ) -> AppResult<bool> {
        // Firefox names the add-on by its fixed ID, which its native host
        // manifest alone allows, so it never takes the Chromium ID slot.
        if extension_id == crate::platform::FIREFOX_EXTENSION_ID {
            let accepted = self.conn().execute(
                "UPDATE extension_state SET last_seen_at=?2 WHERE singleton=1 AND pairing_token=?1",
                params![token, at],
            )?;
            return Ok(accepted == 1);
        }
        if extension_id.len() != 32
            || !extension_id
                .chars()
                .all(|character| ('a'..='p').contains(&character))
        {
            return Ok(false);
        }
        let conn = self.conn();
        let accepted = conn.execute(
            "UPDATE extension_state SET extension_id=COALESCE(extension_id,?2),last_seen_at=?3
             WHERE singleton=1 AND pairing_token=?1
               AND (extension_id IS NULL OR extension_id=?2)",
            params![token, extension_id, at],
        )?;
        Ok(accepted == 1)
    }

    pub fn extension_state(&self) -> AppResult<Option<(String, Option<i64>)>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT pairing_token,last_seen_at FROM extension_state WHERE singleton=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn set_pairing_token(&self, token: &str) -> AppResult<()> {
        self.conn().execute(
            "INSERT INTO extension_state(singleton,pairing_token,extension_id,last_seen_at) VALUES(1,?1,NULL,NULL)
             ON CONFLICT(singleton) DO UPDATE SET pairing_token=excluded.pairing_token,
               extension_id=NULL,last_seen_at=NULL",
            [token],
        )?;
        Ok(())
    }

    pub fn selected_profile_paths(&self) -> AppResult<HashMap<String, PathBuf>> {
        let settings = self.settings()?;
        let mut result = HashMap::new();
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT id,path FROM chrome_profiles WHERE id=?1")?;
        for id in settings.selected_chrome_profiles {
            if let Some(path) = stmt
                .query_row([&id], |r| Ok(PathBuf::from(r.get::<_, String>(1)?)))
                .optional()?
            {
                result.insert(id, path);
            }
        }
        Ok(result)
    }

    /// Upserts discovered profiles. Stored rows that were not discovered and
    /// for which `prune_missing` says yes (their browser's profile list was
    /// read) are removed so they cannot be imported from.
    pub fn save_chrome_profiles(
        &self,
        profiles: &[(String, String, String)],
        prune_missing: impl Fn(&str) -> bool,
    ) -> AppResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for (id, name, path) in profiles {
            tx.execute(
                "INSERT INTO chrome_profiles(id,name,path,selected) VALUES(?1,?2,?3,0)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name,path=excluded.path",
                params![id, name, path],
            )?;
        }
        let current = profiles
            .iter()
            .map(|(id, _, _)| id.as_str())
            .collect::<HashSet<_>>();
        let existing = {
            let mut statement = tx.prepare("SELECT id FROM chrome_profiles")?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for id in existing
            .iter()
            .filter(|id| !current.contains(id.as_str()) && prune_missing(id))
        {
            tx.execute("DELETE FROM chrome_profiles WHERE id=?1", [id])?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// The latest profile document, read on `conn`.
pub(crate) fn read_profile(conn: &Connection) -> AppResult<ProfileDocument> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT document FROM profile_versions ORDER BY created_at DESC,id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .map(|v| serde_json::from_str(&v))
        .transpose()?
        .unwrap_or_default())
}

/// Every user correction, read on `conn`.
pub(crate) fn read_corrections(conn: &Connection) -> AppResult<Vec<UserCorrection>> {
    let mut stmt = conn.prepare(
        "SELECT id,kind,subject,target,value,created_at,updated_at FROM user_corrections
         ORDER BY created_at,subject,id",
    )?;
    let values = stmt
        .query_map([], |r| {
            Ok(UserCorrection {
                id: r.get(0)?,
                kind: CorrectionKind::parse(&r.get::<_, String>(1)?).unwrap_or_default(),
                subject: r.get(2)?,
                target: r.get(3)?,
                value: r.get(4)?,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(values)
}

pub(crate) fn read_settings(conn: &Connection) -> AppResult<Settings> {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key='settings'", [], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(raw
        .map(|value| serde_json::from_str(&value))
        .transpose()?
        .unwrap_or_default())
}

pub(crate) fn write_settings(conn: &Connection, settings: &Settings) -> AppResult<()> {
    conn.execute(
        "INSERT INTO settings(key,value) VALUES('settings',?1)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [serde_json::to_string(settings)?],
    )?;
    Ok(())
}

fn upsert_event(conn: &Connection, event: &ActivityEvent, fingerprint: &str) -> AppResult<bool> {
    let existed: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM activity_events WHERE fingerprint=?1)",
        [fingerprint],
        |row| row.get(0),
    )?;
    conn.execute(
        "INSERT INTO activity_events
         (occurred_at,ended_at,duration_seconds,app_name,window_title,url,page_title,
          search_query,browser_profile_id,source,is_bootstrap,fingerprint)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
         ON CONFLICT(fingerprint) DO UPDATE SET
           ended_at=excluded.ended_at,
           duration_seconds=CASE
             WHEN excluded.source='chrome_history' THEN excluded.duration_seconds
             ELSE MAX(activity_events.duration_seconds,excluded.duration_seconds)
           END,
           page_title=COALESCE(excluded.page_title,activity_events.page_title),
           search_query=COALESCE(excluded.search_query,activity_events.search_query)",
        params![
            event.occurred_at,
            event.ended_at,
            event.duration_seconds.max(0),
            event.app_name,
            event.window_title,
            event.url,
            event.page_title,
            event.search_query,
            event.browser_profile_id,
            event.source.as_str(),
            event.is_bootstrap,
            fingerprint
        ],
    )?;
    Ok(!existed)
}

/// Rows a retroactive purge would delete, per table.
#[derive(Default)]
struct ExcludedRows {
    activity_events: Vec<rusqlite::types::Value>,
    predictions: Vec<rusqlite::types::Value>,
    workflows: Vec<rusqlite::types::Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeCounts {
    pub activity_events: usize,
    /// Predictions and workflows naming an excluded app or site.
    pub derived_items: usize,
    pub total: usize,
}

impl ExcludedRows {
    fn counts(&self) -> PurgeCounts {
        let derived_items = self.predictions.len() + self.workflows.len();
        PurgeCounts {
            activity_events: self.activity_events.len(),
            derived_items,
            total: self.activity_events.len() + derived_items,
        }
    }
}

fn segment_ids(conn: &Connection) -> AppResult<std::collections::HashSet<i64>> {
    let mut statement = conn.prepare("SELECT id FROM screen_segments")?;
    let rows = statement.query_map([], |row| row.get::<_, i64>(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn excluded_rows(conn: &Connection, exclusions: &Exclusions) -> AppResult<ExcludedRows> {
    let mut rows = ExcludedRows::default();
    if exclusions.is_empty() {
        return Ok(rows);
    }
    let mut statement = conn.prepare(
        "SELECT id,occurred_at,ended_at,duration_seconds,app_name,window_title,url,page_title,
                search_query,browser_profile_id,source,is_bootstrap
         FROM activity_events",
    )?;
    for event in statement.query_map([], map_activity)? {
        let event = event?;
        if let Some(id) = event.id.filter(|_| exclusions.matches_event(&event)) {
            rows.activity_events.push(id.into());
        }
    }
    // Derived tables keep free text rather than events, so they are matched
    // by mention of an excluded app or site.
    let derived = |table: &str, text_sql: &str| -> AppResult<Vec<rusqlite::types::Value>> {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(Vec::new());
        }
        let mut statement = conn.prepare(&format!("SELECT id,{text_sql} FROM {table}"))?;
        let found = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, rusqlite::types::Value>(0)?,
                    row.get::<_, String>(1)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|(_, text)| exclusions.mentions_excluded(text))
            .map(|(id, _)| id)
            .collect();
        Ok(found)
    };
    rows.predictions = derived(
        "predictions",
        "COALESCE(predicted_resource_label,'')||' '||COALESCE(predicted_resource_locator,'')||' '||\
         predicted_intent||' '||predicted_action||' '||evidence_json||' '||sanitized_state_summary",
    )?;
    rows.workflows = derived(
        "workflows",
        "generated_title||' '||COALESCE(user_title,'')||' '||COALESCE(model_title,'')||' '||\
         COALESCE(model_summary,'')||' '||steps_json||' '||evidence_json",
    )?;
    Ok(rows)
}

pub(crate) fn map_activity(row: &rusqlite::Row<'_>) -> rusqlite::Result<ActivityEvent> {
    let source: String = row.get(10)?;
    Ok(ActivityEvent {
        id: row.get(0)?,
        occurred_at: row.get(1)?,
        ended_at: row.get(2)?,
        duration_seconds: row.get(3)?,
        app_name: row.get(4)?,
        window_title: row.get(5)?,
        url: row.get(6)?,
        page_title: row.get(7)?,
        search_query: row.get(8)?,
        browser_profile_id: row.get(9)?,
        source: source.parse().unwrap_or(ActivitySource::AppFocus),
        is_bootstrap: row.get(11)?,
    })
}

/// See [`Database::period_activity`].
pub(crate) struct PeriodActivity {
    pub items: Vec<RecentActivityItem>,
    pub app_intervals: HashMap<String, Vec<(i64, i64)>>,
}

/// Events overlapping `[?1, ?2]`, in [`map_fact_event`]'s column order.
const FACT_EVENTS_SQL: &str = "SELECT occurred_at,ended_at,duration_seconds,source,
            lower(COALESCE(app_name,'') || ' ' || COALESCE(window_title,'') || ' ' ||
                  COALESCE(url,'') || ' ' || COALESCE(page_title,'') || ' ' ||
                  COALESCE(search_query,'')),
            COALESCE(app_name,''),window_title,page_title,url,search_query,id
     FROM activity_events
     WHERE (
       (source IN ('app_focus','chrome_extension')
        AND occurred_at<=?2
        AND MAX(COALESCE(ended_at,occurred_at),
                occurred_at + MAX(duration_seconds,0))>=?1)
       OR
       (source NOT IN ('app_focus','chrome_extension')
        AND occurred_at BETWEEN ?1 AND ?2)
     )";

struct FactEvent {
    id: i64,
    occurred_at: i64,
    ended_at: Option<i64>,
    duration_seconds: i64,
    source: ActivitySource,
    searchable_text: String,
    app_name: String,
    window_title: Option<String>,
    page_title: Option<String>,
    url: Option<String>,
    search_query: Option<String>,
}

impl FactEvent {
    fn to_activity_event(&self) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: self.occurred_at,
            ended_at: self.ended_at,
            duration_seconds: self.duration_seconds,
            app_name: self.app_name.clone(),
            window_title: self.window_title.clone(),
            url: self.url.clone(),
            page_title: self.page_title.clone(),
            search_query: self.search_query.clone(),
            browser_profile_id: None,
            source: self.source,
            is_bootstrap: false,
        }
    }

    fn title(&self) -> Option<String> {
        [&self.page_title, &self.window_title]
            .into_iter()
            .flatten()
            .map(|title| title.trim())
            .find(|title| !title.is_empty())
            .map(str::to_owned)
    }
}

fn map_fact_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<FactEvent> {
    let source = row.get::<_, String>(3)?;
    Ok(FactEvent {
        occurred_at: row.get(0)?,
        ended_at: row.get(1)?,
        duration_seconds: row.get(2)?,
        source: source.parse().unwrap_or(ActivitySource::AppFocus),
        searchable_text: row.get(4)?,
        app_name: row.get(5)?,
        window_title: row.get(6)?,
        page_title: row.get(7)?,
        url: row.get(8)?,
        search_query: row.get(9)?,
        id: row.get(10)?,
    })
}

const MAX_RECENT_ITEMS_PER_SUBJECT: usize = 8;

/// Folds one matched event into the distinct pages or windows seen for a
/// subject. Events with the same title (or, untitled, the same URL) are one
/// item, so a video reopened ten times is listed once.
fn collect_recent_item(
    items: &mut HashMap<String, RecentActivityItem>,
    event: &FactEvent,
    seen_at: i64,
) {
    if event.source == ActivitySource::EditorHistory {
        // Editor saves are reported as modified files, not as pages.
        return;
    }
    let url = event
        .url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty());
    let title = event.title();
    let key = match (title.as_deref(), url) {
        (Some(title), _) => format!("title:{}", title.to_lowercase()),
        (None, Some(url)) => format!("url:{url}"),
        // An app without a window title is still something that was in front.
        (None, None) => format!("app:{}", event.app_name.to_lowercase()),
    };
    let item = items.entry(key).or_insert_with(|| RecentActivityItem {
        title,
        url: url.map(str::to_owned),
        app_name: event.app_name.clone(),
        source: event.source.as_str().into(),
        last_seen_at: seen_at,
        occurrences: 0,
        event_id: Some(event.id),
    });
    item.occurrences += 1;
    if seen_at >= item.last_seen_at {
        item.last_seen_at = seen_at;
        item.event_id = Some(event.id);
        item.app_name.clone_from(&event.app_name);
        item.source = event.source.as_str().into();
        if url.is_some() {
            item.url = url.map(str::to_owned);
        }
    }
}

/// The text a listed item is matched and ranked by.
pub(crate) fn recent_item_text(item: &RecentActivityItem) -> String {
    format!(
        "{} {} {}",
        item.app_name,
        item.title.as_deref().unwrap_or_default(),
        item.url.as_deref().unwrap_or_default()
    )
}

/// How well each text matches the query terms: every matched term counts one,
/// two terms side by side as in the query count one more, and terms few of the
/// texts hold break ties, so an exact hit outranks newer generic ones.
pub(crate) fn query_relevance(texts: &[String], terms: &[String]) -> Vec<f64> {
    let texts = texts
        .iter()
        .map(|text| {
            let words = text
                .to_lowercase()
                .split(|character: char| !character.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            format!(" {words} ")
        })
        .collect::<Vec<_>>();
    let held_by = terms
        .iter()
        .map(|term| {
            let word = format!(" {term} ");
            texts.iter().filter(|text| text.contains(&word)).count()
        })
        .collect::<Vec<_>>();
    texts
        .iter()
        .map(|text| {
            let mut score = 0.0;
            for (term, held_by) in terms.iter().zip(&held_by) {
                if text.contains(&format!(" {term} ")) {
                    score += 1.0 + 0.9 / (*held_by as f64 * terms.len() as f64);
                }
            }
            let phrases = terms
                .windows(2)
                .filter(|pair| text.contains(&format!(" {} {} ", pair[0], pair[1])))
                .count();
            score + phrases as f64
        })
        .collect()
}

/// Orders the subjects and their items by the best match to the whole query,
/// then newest, and keeps the first few items of each. Subjects lead with
/// known products, then the best match.
fn rank_recent_items(facts: &mut Vec<QueryActivityFacts>, terms: &[String]) {
    let texts = facts
        .iter()
        .flat_map(|facts| &facts.recent_items)
        .map(recent_item_text)
        .collect::<Vec<_>>();
    let mut scores = query_relevance(&texts, terms).into_iter();
    let mut ranked = std::mem::take(facts)
        .into_iter()
        .map(|mut facts| {
            let mut items = std::mem::take(&mut facts.recent_items)
                .into_iter()
                .map(|item| (scores.next().unwrap_or_default(), item))
                .collect::<Vec<_>>();
            items.sort_by(|(left_score, left), (right_score, right)| {
                right_score
                    .total_cmp(left_score)
                    .then_with(|| right.last_seen_at.cmp(&left.last_seen_at))
                    .then_with(|| left.title.cmp(&right.title))
            });
            items.truncate(MAX_RECENT_ITEMS_PER_SUBJECT);
            let best = items.first().map_or(0.0, |(score, _)| *score);
            facts.recent_items = items.into_iter().map(|(_, item)| item).collect();
            (best, facts)
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|(left_best, left), (right_best, right)| {
        query_subject_priority(&right.subject)
            .cmp(&query_subject_priority(&left.subject))
            .then_with(|| right_best.total_cmp(left_best))
            .then_with(|| right.matched_events.cmp(&left.matched_events))
            .then_with(|| right.subject.len().cmp(&left.subject.len()))
    });
    *facts = ranked.into_iter().map(|(_, facts)| facts).collect();
}

pub(crate) fn metadata_contains_query_term(text: &str, term: &str) -> bool {
    let tokens = text
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect::<HashSet<_>>();
    if !tokens.contains(term) {
        return false;
    }
    !(term == "snowflake" && crate::threading::is_natural_snowflake_context(text))
}

fn query_subject_priority(subject: &str) -> usize {
    matches!(
        subject,
        "BigQuery" | "Databricks" | "OpenAI" | "PostgreSQL" | "Snowflake"
    ) as usize
}

/// The words to look for. A date the question names ("on December 3") says when
/// to look, not what for. Short subjects ("SQL", "AI") are useful too;
/// question phrasing is removed by the stopword list rather than word length.
pub(crate) fn meaningful_query_terms(query: &str) -> Vec<String> {
    let query = crate::intelligence::dates::without(query);
    let mut terms = Vec::new();
    let mut seen = HashSet::new();
    for term in query
        .split(|character: char| !character.is_alphanumeric())
        .map(str::to_ascii_lowercase)
        .filter(|term| {
            term.chars().count() >= 2
                && !term.chars().all(|character| character.is_numeric())
                && !is_activity_query_stopword(term)
        })
    {
        if seen.insert(term.clone()) {
            terms.push(term);
        }
    }
    terms
}

pub(crate) fn has_meaningful_activity_subject(query: &str) -> bool {
    !meaningful_query_terms(query).is_empty()
}

pub(crate) fn is_activity_query_stopword(value: &str) -> bool {
    matches!(
        value,
        "all"
            | "am"
            | "an"
            | "and"
            | "any"
            | "app"
            | "are"
            | "as"
            | "at"
            | "be"
            | "but"
            | "by"
            | "can"
            | "day"
            | "did"
            | "do"
            | "for"
            | "get"
            | "got"
            | "had"
            | "has"
            | "her"
            | "him"
            | "his"
            | "how"
            | "if"
            | "in"
            | "is"
            | "it"
            | "its"
            | "let"
            | "me"
            | "my"
            | "no"
            | "nor"
            | "not"
            | "of"
            | "off"
            | "on"
            | "or"
            | "our"
            | "out"
            | "own"
            | "per"
            | "put"
            | "say"
            | "see"
            | "she"
            | "so"
            | "the"
            | "to"
            | "too"
            | "up"
            | "us"
            | "use"
            | "was"
            | "we"
            | "who"
            | "why"
            | "yes"
            | "yet"
            | "you"
            | "about"
            | "answer"
            | "activity"
            | "after"
            | "architecture"
            | "around"
            | "been"
            | "before"
            | "between"
            | "browser"
            | "chrome"
            | "chronological"
            | "chronologically"
            | "could"
            | "days"
            | "does"
            | "doing"
            | "done"
            | "during"
            | "earliest"
            | "first"
            | "file"
            | "files"
            | "filename"
            | "filenames"
            | "from"
            | "have"
            | "hours"
            | "information"
            | "last"
            | "long"
            | "many"
            | "midnight"
            | "minutes"
            | "month"
            | "most"
            | "much"
            | "noon"
            | "oldest"
            | "overall"
            | "please"
            | "project"
            | "recap"
            | "recent"
            | "recently"
            | "change"
            | "changed"
            | "edit"
            | "edited"
            | "modify"
            | "modified"
            | "save"
            | "saved"
            | "show"
            | "should"
            | "since"
            | "spend"
            | "spent"
            | "start"
            | "started"
            | "tell"
            | "that"
            | "these"
            | "this"
            | "time"
            | "today"
            | "total"
            | "tracked"
            | "until"
            | "touch"
            | "touched"
            | "using"
            | "week"
            | "were"
            | "what"
            | "when"
            | "where"
            | "which"
            | "while"
            | "with"
            | "work"
            | "worked"
            | "working"
            | "would"
            | "your"
            | "yesterday"
    )
}

pub(crate) fn activity_metric_intent(query: &str) -> bool {
    let query = query.to_ascii_lowercase();
    let words = query
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<HashSet<_>>();
    let time_intent = [
        "work", "worked", "working", "spend", "spent", "activity", "tracked",
    ]
    .iter()
    .any(|term| words.contains(term))
        && ["how long", "how much", "time", "hours", "minutes"]
            .iter()
            .any(|term| query.contains(term));
    time_intent || recent_file_activity_intent(&query)
}

pub(crate) fn recent_file_activity_intent(query: &str) -> bool {
    let words = query
        .split(|character: char| !character.is_alphanumeric())
        .map(str::to_ascii_lowercase)
        .filter(|word| !word.is_empty())
        .collect::<HashSet<_>>();
    ["file", "files", "filename", "filenames"]
        .iter()
        .any(|term| words.contains(*term))
        && [
            "work", "worked", "working", "change", "changed", "edit", "edited", "modify",
            "modified", "save", "saved", "touch", "touched", "recent", "recently",
        ]
        .iter()
        .any(|term| words.contains(*term))
}

fn display_query_subject(value: &str) -> String {
    match value {
        "bigquery" => "BigQuery".into(),
        "databricks" => "Databricks".into(),
        "openai" => "OpenAI".into(),
        "postgresql" => "PostgreSQL".into(),
        "snowflake" => "Snowflake".into(),
        _ => {
            let mut characters = value.chars();
            characters
                .next()
                .map(|first| first.to_uppercase().collect::<String>() + characters.as_str())
                .unwrap_or_default()
        }
    }
}

pub(crate) fn merged_interval_seconds(intervals: &mut [(i64, i64)]) -> i64 {
    intervals.sort_unstable_by_key(|(start, _)| *start);
    let mut total = 0_i64;
    let mut current: Option<(i64, i64)> = None;
    for &(start, end) in intervals.iter() {
        if end <= start {
            continue;
        }
        current = match current {
            None => Some((start, end)),
            Some((current_start, current_end)) if start <= current_end => {
                Some((current_start, current_end.max(end)))
            }
            Some((current_start, current_end)) => {
                total = total.saturating_add(current_end.saturating_sub(current_start));
                Some((start, end))
            }
        };
    }
    if let Some((start, end)) = current {
        total = total.saturating_add(end.saturating_sub(start));
    }
    total
}

/// Overlap-free time shares per event, in input order (fractional seconds).
pub(crate) struct Attribution {
    /// Foreground app time: app focus outranks the live Chrome extension.
    /// Imported history never counts as app time, since Chrome's
    /// `visit_duration` keeps running for background tabs.
    pub app: Vec<f64>,
    /// Site time for rows with a URL. Focus on a non-browser app blocks it;
    /// focus on the browser itself does not, so history and live tabs can
    /// say which site that browser time went to.
    pub site: Vec<f64>,
}

/// Attributes `[window_start, window_end)` so concurrent activity (several
/// open tabs, Chrome focus plus its extension, a background tab while another
/// app is focused) is never counted twice. Each pass sums to at most the
/// union of its clipped intervals, and site time is never credited while a
/// non-browser app has focus.
pub(crate) fn attribute_time(
    events: &[ActivityEvent],
    window_start: i64,
    window_end: i64,
) -> Attribution {
    // A browser is any app that has produced URL-bearing activity.
    let browsers = events
        .iter()
        .filter(|event| {
            event.url.is_some()
                || matches!(
                    event.source,
                    ActivitySource::ChromeHistory | ActivitySource::ChromeExtension
                )
        })
        .map(|event| event.app_name.as_str())
        .collect::<HashSet<_>>();
    let span = |event: &ActivityEvent| {
        (
            event.occurred_at.max(window_start),
            event
                .occurred_at
                .saturating_add(event.duration_seconds.max(0))
                .min(window_end),
        )
    };
    let app = shared_seconds(events.iter().map(|event| {
        let tier = match event.source {
            ActivitySource::AppFocus => Some(2),
            ActivitySource::ChromeExtension => Some(1),
            ActivitySource::ChromeHistory
            | ActivitySource::EditorHistory
            | ActivitySource::GitCommit => None,
        };
        (span(event), tier)
    }));
    let blocks = |event: &ActivityEvent| {
        event.source == ActivitySource::AppFocus
            && event.url.is_none()
            && !browsers.contains(event.app_name.as_str())
    };
    let mut site = shared_seconds(events.iter().map(|event| {
        let tier = match event.source {
            ActivitySource::AppFocus if event.url.is_some() || blocks(event) => Some(2),
            ActivitySource::ChromeExtension => Some(1),
            ActivitySource::ChromeHistory => Some(0),
            ActivitySource::AppFocus
            | ActivitySource::EditorHistory
            | ActivitySource::GitCommit => None,
        };
        (span(event), tier)
    }));
    for (share, event) in site.iter_mut().zip(events) {
        if blocks(event) {
            *share = 0.0;
        }
    }
    Attribution { app, site }
}

/// Even sharing among the highest tier active at each instant (tiers 0..=2;
/// `None` takes no part). Per tier, an accumulator tracks the time one member
/// has received so far, so each event's share is the accumulator's growth
/// between its start and end: O(n log n) overall.
fn shared_seconds(intervals: impl IntoIterator<Item = ((i64, i64), Option<usize>)>) -> Vec<f64> {
    let intervals = intervals.into_iter().collect::<Vec<_>>();
    let mut points = Vec::with_capacity(intervals.len() * 2);
    for (index, &((start, end), tier)) in intervals.iter().enumerate() {
        if tier.is_some() && end > start {
            // Ends sort before starts at the same instant.
            points.push((start, 1_u8, index));
            points.push((end, 0_u8, index));
        }
    }
    points.sort_unstable();
    let mut shares = vec![0_f64; intervals.len()];
    let mut members = [0_usize; 3];
    let mut received = [0_f64; 3];
    let mut previous = None;
    for (time, is_start, index) in points {
        if let Some(previous) = previous.filter(|&previous| time > previous) {
            if let Some(top) = (0..3).rev().find(|&tier| members[tier] > 0) {
                received[top] += (time - previous) as f64 / members[top] as f64;
            }
        }
        previous = Some(time);
        let Some(tier) = intervals[index].1 else {
            continue;
        };
        if is_start == 1 {
            members[tier] += 1;
            shares[index] = -received[tier];
        } else {
            members[tier] -= 1;
            shares[index] += received[tier];
        }
    }
    shares
}

fn is_live(event: &ActivityEvent) -> bool {
    matches!(
        event.source,
        ActivitySource::AppFocus | ActivitySource::ChromeExtension
    )
}

/// Whole seconds from summed fractional shares; flooring keeps totals within
/// wall-clock time.
fn whole_seconds(seconds: f64) -> i64 {
    (seconds + 1e-6).floor() as i64
}

/// Host of an http(s) URL without `www.`, matching the SQL domain expression.
fn url_domain(url: &str) -> Option<String> {
    if !url.starts_with("http") {
        return None;
    }
    let rest = url.find("//").map_or(url, |index| &url[index + 2..]);
    let host = rest.split('/').next().unwrap_or_default();
    Some(host.replace("www.", ""))
}

/// Groups fractional seconds by key into usage rows, largest first.
fn usage_items(entries: impl IntoIterator<Item = (Option<String>, f64)>) -> Vec<UsageItem> {
    let mut totals = HashMap::<String, f64>::new();
    for (key, seconds) in entries {
        if let Some(key) = key {
            *totals.entry(key).or_default() += seconds;
        }
    }
    let totals = totals
        .into_iter()
        .map(|(key, seconds)| (key, whole_seconds(seconds)))
        .collect::<Vec<_>>();
    let denominator = totals.iter().map(|(_, seconds)| seconds).sum::<i64>();
    let mut items = totals
        .into_iter()
        .map(|(key, seconds)| UsageItem {
            key,
            seconds,
            percentage: if denominator == 0 {
                0.0
            } else {
                seconds as f64 * 100.0 / denominator as f64
            },
        })
        .collect::<Vec<_>>();
    items.sort_by(|a, b| b.seconds.cmp(&a.seconds).then_with(|| a.key.cmp(&b.key)));
    items.truncate(25);
    items
}

/// Groups fractional seconds by key as `(key, seconds, occurrences)`, largest
/// first.
fn ranked_usage<K: Ord + std::hash::Hash>(
    entries: impl IntoIterator<Item = (K, f64)>,
    limit: usize,
) -> Vec<(K, i64, i64)> {
    let mut totals = HashMap::<K, (f64, i64)>::new();
    for (key, seconds) in entries {
        let total = totals.entry(key).or_default();
        total.0 += seconds;
        total.1 += 1;
    }
    let mut rows = totals
        .into_iter()
        .map(|(key, (seconds, count))| (key, whole_seconds(seconds), count))
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    rows.truncate(limit);
    rows
}

/// Only the columns time attribution and grouping read are loaded.
/// [`events_between`] without events the current exclusions match (read side).
fn allowed_events_between(
    conn: &Connection,
    start_at: i64,
    end_at: i64,
) -> AppResult<Vec<ActivityEvent>> {
    let rules = Exclusions::from_settings(&read_settings(conn)?);
    let mut events = events_between(conn, start_at, end_at)?;
    events.retain(|event| !rules.matches_event(event));
    Ok(events)
}

fn events_between(conn: &Connection, start_at: i64, end_at: i64) -> AppResult<Vec<ActivityEvent>> {
    let mut statement = conn.prepare(
        "SELECT NULL,occurred_at,NULL,duration_seconds,app_name,window_title,url,NULL,
                NULL,NULL,source,0
         FROM activity_events WHERE occurred_at BETWEEN ?1 AND ?2",
    )?;
    let rows = statement.query_map(params![start_at, end_at], map_activity)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
}

fn domain_only(value: &str) -> String {
    url::Url::parse(value)
        .ok()
        .and_then(|u| u.host_str().map(ToOwned::to_owned))
        .unwrap_or_default()
}

fn redact(value: &str) -> String {
    value
        .split_whitespace()
        .map(|word| {
            let lower = word.to_ascii_lowercase();
            let credential_marker = [
                "token=",
                "key=",
                "password=",
                "secret=",
                "bearer",
                "sk-",
                "api_key",
            ]
            .iter()
            .any(|marker| lower.contains(marker));
            let email = word.contains('@') && word.contains('.');
            let local_path = word.starts_with("/Users/") || word.starts_with("~/");
            let long_identifier = word.len() > 36
                && word
                    .chars()
                    .filter(|character| character.is_ascii_alphanumeric())
                    .count()
                    > 30;
            if credential_marker || email || local_path || long_identifier {
                "[redacted]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(180)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(at: i64, bootstrap: bool) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: at,
            ended_at: Some(at + 60),
            duration_seconds: 60,
            app_name: "Code".into(),
            window_title: Some("Memoprism".into()),
            url: None,
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: bootstrap,
        }
    }

    #[test]
    fn chrome_profile_rows_for_deleted_profiles_are_pruned_only_when_listed() {
        let db = Database::in_memory().unwrap();
        let row = |id: &str| (id.to_string(), id.to_string(), format!("/tmp/{id}"));
        let count = |db: &Database| -> i64 {
            db.conn()
                .query_row("SELECT COUNT(*) FROM chrome_profiles", [], |row| row.get(0))
                .unwrap()
        };
        db.save_chrome_profiles(
            &[row("Default"), row("Profile 7"), row("brave:Default")],
            |_| true,
        )
        .unwrap();
        db.save_chrome_profiles(&[row("Default")], |_| false)
            .unwrap();
        assert_eq!(count(&db), 3);
        // Only Brave's list was read: Chrome's unlisted Profile 7 stays.
        db.save_chrome_profiles(&[row("Default")], |id| id.starts_with("brave:"))
            .unwrap();
        assert_eq!(count(&db), 2);
        db.save_chrome_profiles(&[row("Default")], |_| true)
            .unwrap();
        assert_eq!(count(&db), 1);
    }

    const FIXTURE_TABLES: &[&str] = &[
        "activity_events",
        "settings",
        "profile_versions",
        "user_corrections",
        "chrome_profiles",
        "extension_state",
        "workflows",
        "goal_reviews",
    ];

    /// Builds a realistic database at user_version 9 (the first nine
    /// migrations) populated with representative user data.
    fn build_v9_fixture(path: &Path) {
        let conn = Connection::open(path).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        for sql in &MIGRATIONS[..9] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 9).unwrap();
        // Settings as written by versions that still had cloud providers.
        let mut settings = serde_json::to_value(Settings::default()).unwrap();
        settings["selectedProvider"] = "anthropic".into();
        settings["collectionEnabled"] = true.into();
        conn.execute(
            "INSERT INTO settings(key,value) VALUES('settings',?1)",
            [settings.to_string()],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO activity_events (occurred_at,ended_at,duration_seconds,app_name,window_title,
               url,page_title,source,is_bootstrap)
             VALUES (100,160,60,'Code','Memoprism',NULL,NULL,'app_focus',0),
                    (200,260,60,'Google Chrome',NULL,'https://example.com','Example','chrome_history',1);
             INSERT INTO profile_versions (created_at,run_day,run_kind,document)
             VALUES (300,'2026-12-01','daily','{\"summary\":\"builder\"}');
             INSERT INTO user_corrections (id,subject,value,created_at,updated_at)
             VALUES ('c1','role','Founder',400,400);
             INSERT INTO chrome_profiles (id,name,path,selected)
             VALUES ('Default','Person 1','/tmp/Default',1);
             INSERT INTO extension_state (singleton,pairing_token,last_seen_at,extension_id)
             VALUES (1,'token-hash',500,'ext-1');
             INSERT INTO workflows (id,generated_title,steps_json,stats_json,evidence_json,
               first_seen_at,last_seen_at,updated_at)
             VALUES ('wf-1','Triage inbox','[]','{}','[]',600,700,700);
             INSERT INTO skills (id,workflow_id,definition_json,created_at,updated_at)
             VALUES ('skill-1','wf-1','{\"name\":\"triage\"}',800,800);
             INSERT INTO goal_reviews (id,status,updated_at) VALUES ('goal-1','confirmed',800);",
        )
        .unwrap();
    }

    fn table_counts(conn: &Connection) -> Vec<i64> {
        FIXTURE_TABLES
            .iter()
            .map(|table| {
                conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap()
            })
            .collect()
    }

    fn backup_files(directory: &Path) -> Vec<PathBuf> {
        match std::fs::read_dir(directory.join("backups")) {
            Ok(entries) => entries.map(|entry| entry.unwrap().path()).collect(),
            Err(_) => Vec::new(),
        }
    }

    #[test]
    fn needs_backup_only_for_existing_databases_that_will_change() {
        // Fresh install: nothing to protect, whatever would run.
        assert!(!needs_backup(false, true, false));
        assert!(!needs_backup(false, false, true));
        // Existing data with pending migrations (including user_version 0 with tables).
        assert!(needs_backup(true, true, false));
        // Divergent or downgraded database whose schema repair would change it.
        assert!(needs_backup(true, false, true));
        // Existing database already in shape.
        assert!(!needs_backup(true, false, false));
    }

    #[test]
    fn prune_backups_keeps_newest_and_earliest_per_version() {
        let directory = tempfile::tempdir().unwrap();
        let names = [
            "memoprism-v10-20261130T000000000Z.sqlite3",
            "memoprism-v9-20261201T000000000Z.sqlite3",
            "memoprism-v10-20261202T000000000Z.sqlite3",
            "memoprism-v8-20261203T000000000Z.sqlite3",
            "memoprism-v9-20261204T000000000Z.sqlite3",
            "memoprism-v9-20261205T000000000Z.sqlite3",
            "memoprism-v9-20261206T000000000Z.sqlite3",
            "memoprism-v9-20261206T000000000Z.1.sqlite3",
            "unrelated.txt",
        ];
        for name in names {
            std::fs::write(directory.path().join(name), b"x").unwrap();
        }
        // A zero-length (partial) file is neither counted nor deleted.
        std::fs::write(
            directory
                .path()
                .join("memoprism-v9-20261207T000000000Z.sqlite3"),
            b"",
        )
        .unwrap();
        prune_backups(directory.path(), 3).unwrap();
        let mut remaining: Vec<String> = std::fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        remaining.sort();
        assert_eq!(
            remaining,
            [
                // Earliest per version, protected.
                "memoprism-v10-20261130T000000000Z.sqlite3",
                "memoprism-v8-20261203T000000000Z.sqlite3",
                "memoprism-v9-20261201T000000000Z.sqlite3",
                // Newest three.
                "memoprism-v9-20261205T000000000Z.sqlite3",
                "memoprism-v9-20261206T000000000Z.1.sqlite3",
                "memoprism-v9-20261206T000000000Z.sqlite3",
                "memoprism-v9-20261207T000000000Z.sqlite3",
                "unrelated.txt",
            ]
        );
    }

    #[test]
    fn opened_database_zeroes_deleted_content() {
        let directory = tempfile::tempdir().unwrap();
        let db = Database::open(directory.path().join("memoprism.sqlite3")).unwrap();
        let secure: i64 = db
            .conn()
            .query_row("PRAGMA secure_delete", [], |row| row.get(0))
            .unwrap();
        assert_eq!(secure, 1);
        db.checkpoint_truncate();
    }

    #[test]
    fn fresh_install_and_current_database_take_no_backup() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        drop(Database::open(&path).unwrap());
        drop(Database::open(&path).unwrap());
        assert!(!directory.path().join("backups").exists());
    }

    #[test]
    fn resurrected_agent_tables_are_backed_up_before_removal() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        drop(Database::open(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE skills (id TEXT PRIMARY KEY); INSERT INTO skills VALUES ('legacy');",
            )
            .unwrap();
        let db = Database::open(&path).unwrap();
        assert_eq!(
            db.conn()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name='skills'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        let backups = backup_files(directory.path());
        assert_eq!(backups.len(), 1);
        let backup = Connection::open(&backups[0]).unwrap();
        assert_eq!(
            backup
                .query_row("SELECT COUNT(*) FROM skills", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        drop(db);
        drop(Database::open(&path).unwrap());
        assert_eq!(backup_files(directory.path()).len(), 1);
    }

    #[test]
    fn newer_user_version_with_complete_schema_takes_no_backup() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        drop(Database::open(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", MIGRATIONS.len() + 3)
            .unwrap();
        drop(Database::open(&path).unwrap());
        assert!(backup_files(directory.path()).is_empty());
    }

    #[test]
    fn divergent_database_missing_context_table_is_backed_up_before_repair() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        drop(Database::open(&path).unwrap());
        let version = MIGRATIONS.len() + 3;
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("DROP TABLE workflows;").unwrap();
            conn.pragma_update(None, "user_version", version).unwrap();
        }
        let db = Database::open(&path).unwrap();
        let restored: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name='workflows'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(restored, 1);
        let backups = backup_files(directory.path());
        assert_eq!(backups.len(), 1);
        let name = backups[0].file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with(&format!("memoprism-v{version}-")));
        let missing: i64 = Connection::open(&backups[0])
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name='workflows'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(missing, 0);
    }

    #[test]
    fn version_zero_database_with_tables_is_backed_up() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE legacy_notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
                 INSERT INTO legacy_notes (body) VALUES ('keep me');",
            )
            .unwrap();
        }
        drop(Database::open(&path).unwrap());
        let backups = backup_files(directory.path());
        assert_eq!(backups.len(), 1);
        let name = backups[0].file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("memoprism-v0-"));
        let legacy: i64 = Connection::open(&backups[0])
            .unwrap()
            .query_row("SELECT COUNT(*) FROM legacy_notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(legacy, 1);
    }

    #[test]
    fn pending_migration_backs_up_v9_data_and_preserves_rows() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        build_v9_fixture(&path);
        // A second connection holds rows that exist only in the WAL while Memoprism opens.
        let writer = Connection::open(&path).unwrap();
        writer.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        writer
            .execute(
                "INSERT INTO activity_events (occurred_at,duration_seconds,app_name,source)
                 VALUES (900,0,'Uncheckpointed','app_focus')",
                [],
            )
            .unwrap();
        let wal = directory.path().join("memoprism.sqlite3-wal");
        assert!(std::fs::metadata(&wal).unwrap().len() > 0);
        let original = table_counts(&writer);
        assert!(original.iter().all(|count| *count > 0));

        let mut migrations = MIGRATIONS.to_vec();
        migrations.push("CREATE TABLE migration_probe (id INTEGER PRIMARY KEY);");
        let db = Database::open_with_migrations(&path, &migrations).unwrap();

        let version: usize = db
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len() + 1);
        assert_eq!(table_counts(&db.conn()), original);
        for table in [
            "skills",
            "agent_actions",
            "agent_runs",
            "autonomy_grants",
            "autonomy_proposal_dismissals",
            "approved_workspaces",
            "state_snapshots",
        ] {
            assert!(!db
                .conn()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=?1)",
                    [table],
                    |r| r.get::<_, bool>(0)
                )
                .unwrap());
        }
        for table in ["mcp_clients", "mcp_grants", "mcp_requests", "mcp_audit"] {
            assert!(db
                .conn()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=?1)",
                    [table],
                    |r| r.get::<_, bool>(0)
                )
                .unwrap());
        }
        let settings = db.get_setting::<Settings>("settings").unwrap().unwrap();
        assert!(settings.collection_enabled);

        let backups = backup_files(directory.path());
        assert_eq!(backups.len(), 1);
        let name = backups[0].file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("memoprism-v9-") && name.ends_with(".sqlite3"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&backups[0]), 0o600);
            assert_eq!(mode(&directory.path().join("backups")), 0o700);
        }
        let backup = Connection::open(&backups[0]).unwrap();
        let backup_version: usize = backup
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(backup_version, 9);
        assert_eq!(table_counts(&backup), original);
        let uncheckpointed: i64 = backup
            .query_row(
                "SELECT COUNT(*) FROM activity_events WHERE app_name='Uncheckpointed'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(uncheckpointed, 1);
        let probe: i64 = backup
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name='migration_probe'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(probe, 0);
        drop(writer);
    }

    #[test]
    fn typed_corrections_migration_keeps_notes_and_allows_project_kinds() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        build_v9_fixture(&path);
        let db = Database::open(&path).unwrap();

        let existing = db.corrections().unwrap();
        assert_eq!(existing.len(), 1);
        assert_eq!(existing[0].kind, CorrectionKind::Note);
        assert_eq!(existing[0].target, None);
        assert_eq!(
            (existing[0].subject.as_str(), existing[0].value.as_str()),
            ("role", "Founder")
        );

        // Notes still update in place by subject.
        db.upsert_correction(&UserCorrection {
            id: "c2".into(),
            subject: "role".into(),
            value: "CEO".into(),
            created_at: 401,
            updated_at: 401,
            ..Default::default()
        })
        .unwrap();
        let typed = |id: &str, kind, subject: &str, target: Option<&str>| UserCorrection {
            id: id.into(),
            kind,
            subject: subject.into(),
            target: target.map(Into::into),
            created_at: 500,
            updated_at: 500,
            ..Default::default()
        };
        // A note, an addition and a retirement may all name one project, and two
        // projects may be renamed onto one name.
        for correction in [
            typed("note", CorrectionKind::Note, "Orion", None),
            typed("add", CorrectionKind::ProjectAdd, "Orion", None),
            typed("retire", CorrectionKind::ProjectRetire, "Orion", None),
            typed(
                "r1",
                CorrectionKind::ProjectRename,
                "Memoprism",
                Some("Memoprism app"),
            ),
            typed(
                "r2",
                CorrectionKind::ProjectRename,
                "Memoprism",
                Some("Memoprism site"),
            ),
        ] {
            if correction.kind == CorrectionKind::Note {
                db.upsert_correction(&correction).unwrap();
            } else {
                db.upsert_project_correction(&correction).unwrap();
            }
        }
        // Renaming one project again replaces its earlier rename.
        db.upsert_project_correction(&typed(
            "r3",
            CorrectionKind::ProjectRename,
            "Memoprism 2",
            Some("MEMOPRISM APP"),
        ))
        .unwrap();
        let rows = db
            .corrections()
            .unwrap()
            .into_iter()
            .map(|c| (c.id, c.kind.as_str(), c.subject, c.target, c.value))
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [
                ("c1".into(), "note", "role".into(), None, "CEO".into()),
                (
                    "r2".into(),
                    "project_rename",
                    "Memoprism".into(),
                    Some("Memoprism site".into()),
                    String::new()
                ),
                (
                    "r3".into(),
                    "project_rename",
                    "Memoprism 2".into(),
                    Some("MEMOPRISM APP".into()),
                    String::new()
                ),
                (
                    "add".into(),
                    "project_add",
                    "Orion".into(),
                    None,
                    String::new()
                ),
                ("note".into(), "note", "Orion".into(), None, String::new()),
                (
                    "retire".into(),
                    "project_retire",
                    "Orion".into(),
                    None,
                    String::new()
                ),
            ]
        );
        // A rename needs its original name, and unknown kinds are rejected.
        assert!(db
            .conn()
            .execute(
                "INSERT INTO user_corrections(id,kind,subject,value,created_at,updated_at)
                 VALUES('bad','project_rename','X','',1,1)",
                [],
            )
            .is_err());
        assert!(db
            .conn()
            .execute(
                "INSERT INTO user_corrections(id,kind,subject,value,created_at,updated_at)
                 VALUES('bad','project_merge','X','',1,1)",
                [],
            )
            .is_err());
        db.delete_all_local_data().unwrap();
        assert!(db.corrections().unwrap().is_empty());
    }

    #[test]
    fn project_decision_details_migration_changes_no_existing_item() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        let dump = |conn: &Connection| -> Vec<Vec<rusqlite::types::Value>> {
            conn.prepare("SELECT * FROM project_memory_items ORDER BY id")
                .unwrap()
                .query_map([], |row| (0..18).map(|i| row.get(i)).collect())
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let before = {
            let db = Database::open_with_migrations(&path, &MIGRATIONS[..23]).unwrap();
            let conn = db.conn();
            conn.execute_batch(
                "DROP TABLE project_decision_details;
                 INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                   status,certainty,reasoning,superseded_by,created_at,last_supported_at,updated_at)
                 VALUES('a','ledger','decision','Use SQLite','sqlite','user_confirmed','superseded','high',NULL,'b',1,2,3),
                       ('b','ledger','decision','Use Postgres','postgres','inferred','current','low','Seen',NULL,1,2,3);",
            )
            .unwrap();
            dump(&conn)
        };
        let db = Database::open(&path).unwrap();
        assert_eq!(dump(&db.conn()), before);
        assert_eq!(backup_files(directory.path()).len(), 1);
        let one = |sql: &str| -> i64 { db.conn().query_row(sql, [], |row| row.get(0)).unwrap() };
        assert_eq!(one("PRAGMA user_version"), MIGRATIONS.len() as i64);
        assert_eq!(one("SELECT COUNT(*) FROM project_decision_details"), 0);
    }

    #[test]
    fn about_suggestions_migration_backs_up_and_keeps_project_text() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        let about = |db: &Database| -> String {
            db.conn()
                .query_row("SELECT about FROM projects", [], |row| row.get(0))
                .unwrap()
        };
        {
            let db = Database::open_with_migrations(&path, &MIGRATIONS[..26]).unwrap();
            crate::project_registry::create_project(&db, "Acme", None).unwrap();
            db.conn()
                .execute_batch(
                    "UPDATE projects SET about='Mine';
                     DROP TABLE project_about_suggestions;",
                )
                .unwrap();
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(about(&db), "Mine");
        assert_eq!(backup_files(directory.path()).len(), 1);
        let count: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM project_about_suggestions",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn project_progress_migration_backs_up_and_changes_no_existing_row() {
        const NEW: [&str; 4] = [
            "activity_corrections",
            "project_deliverables",
            "progress_reviews",
            "project_tasks",
        ];
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        let kept = ["projects", "activity_events", "project_memory_items"];
        let dump = |conn: &Connection| -> Vec<Vec<rusqlite::types::Value>> {
            kept.iter()
                .flat_map(|table| {
                    let mut rows = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
                    let columns = rows.column_count();
                    rows.query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
                        .unwrap()
                        .collect::<Result<Vec<_>, _>>()
                        .unwrap()
                })
                .collect()
        };
        let before = {
            let db = Database::open_with_migrations(&path, &MIGRATIONS[..24]).unwrap();
            let conn = db.conn();
            for table in NEW {
                conn.execute_batch(&format!("DROP TABLE {table}")).unwrap();
            }
            conn.execute_batch(
                "INSERT INTO projects(id,name,status,origin,created_at,updated_at) VALUES('prj_ledger','Ledger','active','user',1,1);
                 INSERT INTO activity_events(occurred_at,ended_at,duration_seconds,app_name,source,fingerprint)
                 VALUES(1,61,60,'Notes','app_focus','k');
                 INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                   status,certainty,created_at,last_supported_at,updated_at)
                 VALUES('a','ledger','completed','Draft done','draft','user_confirmed','recorded','high',1,2,3);",
            )
            .unwrap();
            dump(&conn)
        };
        assert_eq!(before.len(), 3);
        let db = Database::open(&path).unwrap();
        let conn = db.conn();
        assert_eq!(dump(&conn), before);
        assert_eq!(backup_files(directory.path()).len(), 1);
        for table in NEW {
            let rows: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(rows, 0, "{table}");
        }
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len() as i64);
    }

    #[test]
    fn audit_details_are_added_to_an_existing_log_after_a_backup() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        drop(Database::open(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "ALTER TABLE mcp_audit DROP COLUMN details;
                 INSERT INTO mcp_audit(at,client_label,tool,decision,reason) VALUES(1,'Cursor','get_profile','allowed','granted');",
            )
            .unwrap();
        let db = Database::open(&path).unwrap();
        let row: (String, Option<String>) = db
            .conn()
            .query_row("SELECT tool,details FROM mcp_audit", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(row, ("get_profile".into(), None));
        assert_eq!(backup_files(directory.path()).len(), 1);
    }

    #[test]
    fn decisions_migration_keeps_every_fact_and_its_evidence() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        build_v9_fixture(&path);
        drop(Database::open_with_migrations(&path, &MIGRATIONS[..22]).unwrap());
        for file in backup_files(directory.path()) {
            std::fs::remove_file(file).unwrap();
        }
        let dump = |conn: &Connection| {
            let read = |sql: &str, columns: usize| {
                conn.prepare(sql)
                    .unwrap()
                    .query_map([], |row| {
                        (0..columns)
                            .map(|i| row.get::<_, rusqlite::types::Value>(i))
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .unwrap()
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap()
            };
            (
                read(
                    "SELECT id,text,category,status,confidence,origin,first_supported_at,
                       last_supported_at,created_at,confirmed_at,updated_at,user_edited
                     FROM personal_facts ORDER BY id",
                    12,
                ),
                read(
                    "SELECT fact_id,event_id FROM personal_fact_evidence ORDER BY 1,2",
                    2,
                ),
                read("SELECT * FROM personal_fact_tombstones", 3),
                read("SELECT * FROM personal_fact_counters", 2),
            )
        };
        let before = {
            // Exactly v22: schema repair already made the new columns.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("DROP TABLE personal_fact_evidence; DROP TABLE personal_facts;")
                .unwrap();
            conn.execute_batch(MIGRATION_PERSONAL_FACTS).unwrap();
            conn.execute_batch(
                "PRAGMA foreign_keys=OFF;
                 INSERT INTO personal_facts VALUES
                   ('a','Planning a trip','plan','confirmed','high','suggestion',1,2,3,4,5,1),
                   ('b','Learning Rust','skill','suggested','low','suggestion',1,2,3,NULL,5,0),
                   ('c','','interest','rejected','low','suggestion',1,2,3,NULL,5,0),
                   ('d','Often codes','routine','confirmed','medium','profile',1,2,3,4,5,0),
                   ('e','Planning a move','plan','expired','low','suggestion',1,2,3,4,5,0);
                 INSERT INTO personal_fact_evidence VALUES('a',7),('a',8),('b',9),('gone',9);
                 INSERT INTO personal_fact_tombstones VALUES('h1 h2','plan',1);
                 INSERT INTO personal_fact_counters VALUES('rejected',3);",
            )
            .unwrap();
            let mut before = dump(&conn);
            // A link to no fact is the one row not worth keeping.
            before.1.pop();
            before
        };
        assert_eq!(before.1.len(), 3);
        let db = Database::open(&path).unwrap();
        assert_eq!(dump(&db.conn()), before);
        assert_eq!(backup_files(directory.path()).len(), 1);
        let one = |sql: &str| -> i64 { db.conn().query_row(sql, [], |row| row.get(0)).unwrap() };
        assert_eq!(one("PRAGMA user_version"), MIGRATIONS.len() as i64);
        assert_eq!(
            one("SELECT COUNT(*) FROM personal_facts WHERE reason IS NOT NULL OR ruled_out IS NOT NULL"),
            0
        );
        // Deleting a fact still takes its evidence with it.
        db.conn()
            .execute("DELETE FROM personal_facts WHERE id='a'", [])
            .unwrap();
        assert_eq!(one("SELECT COUNT(*) FROM personal_fact_evidence"), 1);
        assert_eq!(one("SELECT COUNT(*) FROM pragma_foreign_key_check"), 0);
        // Opening it again changes nothing and needs no backup.
        let after = dump(&db.conn());
        drop(db);
        let db = Database::open(&path).unwrap();
        assert_eq!(dump(&db.conn()), after);
        assert_eq!(backup_files(directory.path()).len(), 1);
    }

    #[test]
    fn a_plan_end_is_added_after_a_backup_and_keeps_every_fact() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        drop(Database::open(&path).unwrap());
        let dump = |conn: &Connection| {
            conn.prepare(
                "SELECT id,text,category,status,confidence,origin,first_supported_at,
                   last_supported_at,created_at,confirmed_at,updated_at,user_edited,reason,ruled_out
                 FROM personal_facts ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| {
                (0..14)
                    .map(|i| row.get::<_, rusqlite::types::Value>(i))
                    .collect::<Result<Vec<_>, _>>()
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
        };
        let before = {
            // As the version before this one left it.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "ALTER TABLE personal_facts DROP COLUMN ends_on;
                 INSERT INTO personal_facts VALUES
                   ('a','Planning a trip','plan','confirmed','high','suggestion',1,2,3,4,5,1,'Spring',NULL),
                   ('b','Learning Rust','skill','suggested','low','suggestion',1,2,3,NULL,5,0,NULL,NULL),
                   ('c','','interest','rejected','low','suggestion',1,2,3,NULL,5,0,NULL,NULL),
                   ('d','Use Postgres','decision','replaced','medium','user',1,2,3,4,5,0,'Known','MySQL');
                 INSERT INTO personal_fact_evidence VALUES('a',7);",
            )
            .unwrap();
            dump(&conn)
        };
        assert!(backup_files(directory.path()).is_empty());
        let db = Database::open(&path).unwrap();
        assert_eq!(dump(&db.conn()), before);
        let one = |sql: &str| -> i64 { db.conn().query_row(sql, [], |row| row.get(0)).unwrap() };
        assert_eq!(
            one("SELECT COUNT(*) FROM personal_facts WHERE ends_on IS NOT NULL"),
            0
        );
        assert_eq!(one("SELECT COUNT(*) FROM personal_fact_evidence"), 1);
        let backups = backup_files(directory.path());
        assert_eq!(backups.len(), 1);
        assert_eq!(dump(&Connection::open(&backups[0]).unwrap()), before);
        // Opening it again changes nothing and needs no backup.
        drop(db);
        drop(Database::open(&path).unwrap());
        assert_eq!(backup_files(directory.path()).len(), 1);
    }

    #[test]
    fn personal_facts_migration_backs_up_a_v21_database_and_keeps_every_row() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        build_v9_fixture(&path);
        {
            let db = Database::open_with_migrations(&path, &MIGRATIONS[..21]).unwrap();
            db.sync_project_registry().unwrap();
        }
        for file in backup_files(directory.path()) {
            std::fs::remove_file(file).unwrap();
        }
        {
            // Exactly v21: schema repair already made the new tables.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "DROP TABLE personal_fact_evidence; DROP TABLE personal_facts;
                 DROP TABLE personal_fact_tombstones; DROP TABLE personal_fact_counters;
                 INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                   status,certainty,created_at,last_supported_at,updated_at)
                 VALUES('m1','atlas','decision','Use SQLite','sqlite','observed','current','high',1,1,1);",
            )
            .unwrap();
            let version: usize = conn
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap();
            assert_eq!(version, 21);
        }
        // Every row of every table, not only counts.
        let dump = |conn: &Connection| {
            let tables: Vec<String> = conn
                .prepare(
                    "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'
                       AND name NOT LIKE 'personal_fact%' ORDER BY name",
                )
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            tables
                .into_iter()
                .map(|table| {
                    let mut statement = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
                    let columns = statement.column_count();
                    let rows = statement
                        .query_map([], |row| {
                            (0..columns)
                                .map(|i| row.get::<_, rusqlite::types::Value>(i))
                                .collect::<Result<Vec<_>, _>>()
                        })
                        .unwrap()
                        .collect::<Result<Vec<_>, _>>()
                        .unwrap();
                    (table, format!("{rows:?}"))
                })
                .collect::<Vec<_>>()
        };
        let before = dump(&Connection::open(&path).unwrap());
        let db = Database::open(&path).unwrap();
        let version: usize = db
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len());
        assert_eq!(dump(&db.conn()), before);
        assert_eq!(backup_files(directory.path()).len(), 1);
        for table in [
            "personal_facts",
            "personal_fact_evidence",
            "personal_fact_tombstones",
            "personal_fact_counters",
        ] {
            let count: i64 = db
                .conn()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
        drop(db);
        drop(Database::open(&path).unwrap());
        assert_eq!(backup_files(directory.path()).len(), 1);
    }

    #[test]
    fn delete_everything_covers_every_table_in_the_schema() {
        let db = Database::in_memory().unwrap();
        let source = include_str!("db.rs");
        let list = source
            .split_once("pub fn delete_all_local_data")
            .and_then(|(_, rest)| rest.split_once("] {"))
            .unwrap()
            .0;
        let tables: Vec<String> = db
            .conn()
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for table in tables {
            assert!(
                list.contains(&format!("\"{table}\"")),
                "{table} is not deleted"
            );
        }
    }

    #[test]
    fn context_intelligence_migration_backs_up_and_keeps_rows() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        build_v9_fixture(&path);
        let original = table_counts(&Connection::open(&path).unwrap());
        let db = Database::open(&path).unwrap();

        let version: usize = db
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len());
        assert_eq!(table_counts(&db.conn()), original);
        assert_eq!(backup_files(directory.path()).len(), 1);
        for table in [
            "work_sessions",
            "work_session_events",
            "project_memory_items",
            "project_memory_evidence",
            "project_memory_tombstones",
            "agent_project_reports",
        ] {
            let count: i64 = db
                .conn()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
        // Opening synced the project registry (its only intelligence state).
        let state: Vec<String> = db
            .conn()
            .prepare("SELECT key FROM intelligence_state ORDER BY key")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            state,
            [
                "projects_allowlist_ids_v1",
                "projects_registry_applied",
                "projects_registry_v1"
            ]
        );
        // Session links and memory evidence cascade with their parent row.
        let conn = db.conn();
        conn.execute_batch(
            "INSERT INTO work_sessions(id,project_key,project_name,started_at,ended_at,
               facts_json,input_hash,updated_at) VALUES('s1','memoprism','Memoprism',1,2,'{}','h',3);
             INSERT INTO work_session_events(session_id,event_id,attribution) VALUES('s1',1,'direct');
             INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,status,
               certainty,created_at,last_supported_at,updated_at)
             VALUES('m1','memoprism','decision','Use SQLite','sqlite','observed','current','high',1,1,1);
             INSERT INTO project_memory_evidence(item_id,ref_kind,ref_id) VALUES('m1','event','1');
             DELETE FROM work_sessions;
             DELETE FROM project_memory_items;",
        )
        .unwrap();
        for table in ["work_session_events", "project_memory_evidence"] {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
        assert!(conn
            .execute(
                "INSERT INTO project_memory_items(id,project_key,kind,text,dedupe_key,provenance,
                   status,certainty,created_at,last_supported_at,updated_at)
                 VALUES('m2','memoprism','rumor','x','x','observed','current','high',1,1,1)",
                [],
            )
            .is_err());
    }

    #[test]
    fn failed_backup_aborts_migration() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        build_v9_fixture(&path);
        // A regular file where the backups directory belongs makes the backup fail.
        std::fs::write(directory.path().join("backups"), b"").unwrap();
        let mut migrations = MIGRATIONS.to_vec();
        migrations.push("CREATE TABLE migration_probe (id INTEGER PRIMARY KEY);");
        assert!(Database::open_with_migrations(&path, &migrations).is_err());
        let version: usize = Connection::open(&path)
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 9);
    }

    #[test]
    fn divergent_schema_history_still_opens_with_every_required_table() {
        // Mirrors a database where another branch used migration slots 5–6
        // for unrelated tables, leaving user_version at 7 without predictions.
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..5] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute_batch("CREATE TABLE business_records (id INTEGER PRIMARY KEY);")
                .unwrap();
            conn.pragma_update(None, "user_version", 7).unwrap();
        }
        let db = Database::open(&path).unwrap();
        for table in [
            "predictions",
            "workflows",
            "mcp_clients",
            "mcp_grants",
            "mcp_requests",
            "mcp_audit",
            "business_records",
        ] {
            let exists: bool = db
                .conn()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "{table} should exist");
        }
        db.conn()
            .execute(
                "INSERT INTO predictions (id,batch_id,rank,created_at,prediction_source,predicted_intent,
                   predicted_action,confidence,horizon_minutes,reasoning_summary,evidence_json,
                   sanitized_state_summary) VALUES ('w','b',1,1,'workflow','I','A',0.5,20,'r','[]','{}')",
                [],
            )
            .unwrap();
        db.delete_all_local_data().unwrap();
        drop(db);
        // Reopening is idempotent.
        Database::open(&path).unwrap();
    }

    #[test]
    fn prediction_table_rebuild_preserves_rows_and_accepts_workflow_source() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..6] {
                conn.execute_batch(sql).unwrap();
            }
            conn.pragma_update(None, "user_version", 6).unwrap();
            conn.execute(
                "INSERT INTO predictions (id,batch_id,rank,created_at,prediction_source,predicted_intent,
                   predicted_action,confidence,horizon_minutes,reasoning_summary,evidence_json,
                   sanitized_state_summary,user_feedback)
                 VALUES ('old','b',1,10,'provider','Intent','Action',0.7,20,'why','[]','{}','correct')",
                [],
            )
            .unwrap();
        }
        let db = Database::open(&path).unwrap();
        let (intent, feedback, goal): (String, String, Option<String>) = db
            .conn()
            .query_row(
                "SELECT predicted_intent,user_feedback,predicted_goal FROM predictions WHERE id='old'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            (intent.as_str(), feedback.as_str(), goal),
            ("Intent", "correct", None)
        );
        db.conn()
            .execute(
                "INSERT INTO predictions (id,batch_id,rank,created_at,prediction_source,predicted_intent,
                   predicted_action,confidence,horizon_minutes,reasoning_summary,evidence_json,
                   sanitized_state_summary,predicted_workflow_id)
                 VALUES ('new','b',1,11,'workflow','Intent','Action',0.8,20,'why','[]','{}','wf-1')",
                [],
            )
            .unwrap();
        let version: usize = db
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len());
    }

    #[test]
    fn inference_run_persists_context_economics_telemetry() {
        let db = Database::in_memory().unwrap();
        let run = InferenceRun {
            id: "run-context-1".into(),
            timestamp: "2026-08-07T12:00:00Z".into(),
            model: "test-model".into(),
            baseline_input_tokens: 200,
            optimized_input_tokens: 120,
            tokens_saved: 80,
            reduction_percent: 40.0,
            actual_input_tokens: Some(125),
            output_tokens: Some(20),
            context_budget_tokens: 160,
            context_estimated_tokens: 110,
            context_units_considered: 30,
            context_units_sent: 18,
            context_units_omitted: 12,
            context_detail_level: "detailed".into(),
            latency_ms: 40,
            memory_count: 6,
            mode: "optimized".into(),
            memory_provider: "local".into(),
            measurement_method: "test".into(),
        };

        db.record_inference_run(&run).unwrap();

        let persisted = db
            .conn()
            .query_row(
                "SELECT context_budget_tokens, context_estimated_tokens,
                        context_units_considered, context_units_sent, context_units_omitted,
                        context_detail_level, provider_preflight_input_tokens,
                        cache_read_input_tokens, cache_write_input_tokens, estimated_cost_usd
                 FROM inference_runs WHERE id=?1",
                [&run.id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                        row.get::<_, Option<i64>>(7)?,
                        row.get::<_, Option<i64>>(8)?,
                        row.get::<_, Option<f64>>(9)?,
                    ))
                },
            )
            .unwrap();

        // Cost and cloud cache columns remain in the schema but are no longer written.
        assert_eq!(
            persisted,
            (
                160,
                110,
                30,
                18,
                12,
                "detailed".into(),
                None,
                None,
                None,
                None
            )
        );
    }

    #[test]
    fn product_events_are_local_and_removed_by_delete_everything() {
        let db = Database::in_memory().unwrap();
        db.update_settings(|settings| {
            settings.usage_reporting_enabled = true;
            Ok(())
        })
        .unwrap();
        db.record_product_event(
            "thread_feedback_helpful",
            Some("memoprism-implementation"),
            42,
        )
        .unwrap();

        let persisted: (String, Option<String>, i64) = db
            .conn()
            .query_row(
                "SELECT event_type,thread_id,occurred_at FROM product_events",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(persisted, ("thread_feedback_helpful".into(), None, 42,));

        db.delete_all_local_data().unwrap();
        let remaining: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM product_events", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[test]
    fn inference_run_migration_backfills_legacy_context_telemetry() {
        let connection = Connection::open_in_memory().unwrap();
        for (index, sql) in MIGRATIONS.iter().take(3).enumerate() {
            connection.execute_batch(sql).unwrap();
            connection
                .pragma_update(None, "user_version", index + 1)
                .unwrap();
        }
        connection
            .execute(
                "INSERT INTO inference_runs
                 (id,timestamp,model,baseline_input_tokens,optimized_input_tokens,tokens_saved,
                  reduction_percent,latency_ms,memory_count,mode,memory_provider,
                  measurement_method)
                 VALUES('legacy-run','2026-08-06T12:00:00Z','legacy-model',100,50,50,
                        50.0,10,2,'optimized','local','legacy')",
                [],
            )
            .unwrap();
        let db = Database {
            connection: Mutex::new(connection),
            session_refresh: Mutex::new(()),
            progress: Default::default(),
            path: PathBuf::from(":memory:"),
        };

        db.migrate(MIGRATIONS).unwrap();

        let migrated = db
            .conn()
            .query_row(
                "SELECT context_budget_tokens, context_estimated_tokens,
                        context_units_considered, context_units_sent, context_units_omitted,
                        context_detail_level, provider_preflight_input_tokens,
                        cache_read_input_tokens, cache_write_input_tokens
                 FROM inference_runs WHERE id='legacy-run'",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                        row.get::<_, Option<i64>>(7)?,
                        row.get::<_, Option<i64>>(8)?,
                    ))
                },
            )
            .unwrap();

        assert_eq!(migrated, (0, 0, 0, 0, 0, "legacy".into(), None, None, None));
    }

    #[test]
    fn migration_defaults_and_deduplication_work() {
        let db = Database::in_memory().unwrap();
        assert!(!db.settings().unwrap().collection_enabled);
        assert!(db.insert_event(&event(100, false), "same").unwrap());
        assert!(!db.insert_event(&event(100, false), "same").unwrap());
    }

    #[test]
    fn batch_insert_counts_only_new_events_and_preserves_upserts() {
        let db = Database::in_memory().unwrap();
        db.insert_event(&event(100, false), "existing").unwrap();

        let mut updated = event(100, false);
        updated.duration_seconds = 120;
        let inserted = db
            .insert_events(&[
                (updated, "existing".into()),
                (event(200, false), "new".into()),
            ])
            .unwrap();

        assert_eq!(inserted, 1);
        let stored = db
            .history(&HistoryRequest {
                start_at: 0,
                end_at: 1_000,
                search: None,
                source: None,
                limit: None,
                offset: None,
            })
            .unwrap();
        assert_eq!(stored.len(), 2);
        assert_eq!(
            stored
                .iter()
                .find(|stored_event| stored_event.occurred_at == 100)
                .map(|stored_event| stored_event.duration_seconds),
            Some(120)
        );
    }

    #[test]
    fn batch_insert_rolls_back_every_event_when_an_upsert_fails() {
        let db = Database::in_memory().unwrap();
        db.conn()
            .execute_batch(
                "CREATE TRIGGER reject_test_event
                 BEFORE INSERT ON activity_events
                 WHEN NEW.fingerprint='reject'
                 BEGIN
                   SELECT RAISE(ABORT, 'rejected test event');
                 END;",
            )
            .unwrap();

        let result = db.insert_events(&[
            (event(100, false), "accepted".into()),
            (event(200, false), "reject".into()),
        ]);

        assert!(result.is_err());
        let stored: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM activity_events", [], |row| row.get(0))
            .unwrap();
        assert_eq!(stored, 0);
    }

    #[test]
    fn reimport_can_correct_an_overstated_chrome_history_duration() {
        let db = Database::in_memory().unwrap();
        let mut imported = event(100, false);
        imported.source = ActivitySource::ChromeHistory;
        imported.duration_seconds = 50_000;
        db.insert_event(&imported, "history-correction").unwrap();

        imported.duration_seconds = 120;
        db.insert_event(&imported, "history-correction").unwrap();

        let corrected = db
            .history(&HistoryRequest {
                start_at: 0,
                end_at: 1_000,
                search: None,
                source: Some(ActivitySource::ChromeHistory),
                limit: None,
                offset: None,
            })
            .unwrap();
        assert_eq!(corrected[0].duration_seconds, 120);
    }

    #[test]
    fn dashboard_separates_imported_duration_from_live_foreground_focus() {
        let db = Database::in_memory().unwrap();
        let mut collector = event(100, false);
        collector.duration_seconds = 600;
        db.insert_event(&collector, "collector").unwrap();

        let mut imported = event(200, false);
        imported.duration_seconds = 900;
        imported.source = ActivitySource::ChromeHistory;
        db.insert_event(&imported, "history").unwrap();

        let mut chrome = event(300, false);
        chrome.duration_seconds = 300;
        chrome.source = ActivitySource::ChromeExtension;
        db.insert_event(&chrome, "extension").unwrap();

        db.insert_event(&event(400, false), "short-collector")
            .unwrap();

        let dashboard = db
            .dashboard(&DashboardRequest {
                start_at: 0,
                end_at: 1_000,
            })
            .unwrap();

        // The live rows overlap between 100 and 700, so they count once.
        assert_eq!(dashboard.total_seconds, 600);
        assert_eq!(dashboard.focused_seconds, 570);
        assert_eq!(
            dashboard
                .applications
                .iter()
                .map(|item| item.seconds)
                .sum::<i64>(),
            600
        );
    }

    fn chrome_visit(at: i64, seconds: i64, url: &str) -> ActivityEvent {
        let mut visit = event(at, false);
        visit.app_name = "Google Chrome".into();
        visit.window_title = None;
        visit.url = Some(url.into());
        visit.duration_seconds = seconds;
        visit.ended_at = Some(at + seconds);
        visit.source = ActivitySource::ChromeHistory;
        visit
    }

    #[test]
    fn three_tabs_open_for_the_same_hour_count_sixty_minutes() {
        let visits = [
            chrome_visit(0, 3_600, "https://a.example/"),
            chrome_visit(0, 3_600, "https://b.example/"),
            chrome_visit(0, 3_600, "https://c.example/"),
        ];
        let shares = attribute_time(&visits, 0, 3_600);
        assert_eq!(shares.site, vec![1_200.0, 1_200.0, 1_200.0]);
        // History alone is never foreground app time.
        assert_eq!(shares.app, vec![0.0, 0.0, 0.0]);

        let db = Database::in_memory().unwrap();
        for (index, visit) in visits.iter().enumerate() {
            db.insert_event(visit, &format!("tab-{index}")).unwrap();
        }
        let dashboard = db
            .dashboard(&DashboardRequest {
                start_at: 0,
                end_at: 86_400,
            })
            .unwrap();
        assert_eq!(
            dashboard
                .websites
                .iter()
                .map(|item| item.seconds)
                .sum::<i64>(),
            3_600
        );
    }

    #[test]
    fn overlapping_visits_share_time_and_focus_outranks_history() {
        let visits = [
            chrome_visit(0, 3_600, "https://long.example/"),
            chrome_visit(600, 600, "https://short.example/"),
        ];
        // Both tabs share 600..1200; the long tab keeps its lead.
        assert_eq!(
            attribute_time(&visits, 0, 86_400).site,
            vec![3_300.0, 300.0]
        );

        let mut focus = event(1_800, false);
        focus.duration_seconds = 600;
        let mixed = [visits[0].clone(), focus];
        // Background tab time while another app is focused is not site time.
        let shares = attribute_time(&mixed, 0, 86_400);
        assert_eq!(shares.site, vec![3_000.0, 0.0]);
        assert_eq!(shares.app, vec![0.0, 600.0]);

        // Focus on the browser itself does not hide which site it was on.
        let mut chrome_focus = event(0, false);
        chrome_focus.app_name = "Google Chrome".into();
        chrome_focus.duration_seconds = 3_600;
        let browsing = [visits[0].clone(), chrome_focus];
        let shares = attribute_time(&browsing, 0, 86_400);
        assert_eq!(shares.site, vec![3_600.0, 0.0]);
        assert_eq!(shares.app, vec![0.0, 3_600.0]);
    }

    #[test]
    fn background_history_under_a_non_browser_app_earns_no_site_time() {
        let db = Database::in_memory().unwrap();
        let mut code = event(9 * 3_600, false);
        code.app_name = "Visual Studio Code".into();
        code.duration_seconds = 8 * 3_600;
        db.insert_event(&code, "code").unwrap();
        db.insert_event(
            &chrome_visit(9 * 3_600, 8 * 3_600, "https://docs.rs/"),
            "docs",
        )
        .unwrap();
        let dashboard = db
            .dashboard(&DashboardRequest {
                start_at: 0,
                end_at: 86_400,
            })
            .unwrap();
        assert_eq!(dashboard.applications.len(), 1);
        assert_eq!(dashboard.applications[0].key, "Visual Studio Code");
        assert_eq!(dashboard.applications[0].seconds, 8 * 3_600);
        assert_eq!(
            dashboard
                .websites
                .iter()
                .map(|item| item.seconds)
                .sum::<i64>(),
            0
        );
    }

    #[test]
    fn fractional_shares_are_floored_per_site_not_per_visit() {
        let db = Database::in_memory().unwrap();
        for tab in 0..3 {
            let visit = chrome_visit(0, 1_000, &format!("https://same.example/{tab}"));
            db.insert_event(&visit, &format!("tab-{tab}")).unwrap();
        }
        let dashboard = db
            .dashboard(&DashboardRequest {
                start_at: 0,
                end_at: 1_000,
            })
            .unwrap();
        assert_eq!(dashboard.websites[0].key, "same.example");
        assert_eq!(dashboard.websites[0].seconds, 1_000);
    }

    #[test]
    fn thirty_days_of_concurrent_chrome_history_cannot_exceed_wall_clock() {
        let db = Database::in_memory().unwrap();
        let window = 30 * 86_400;
        let mut count = 0;
        // Five tabs, each reopened every 30 minutes for the 12-hour maximum.
        for slot in 0..(window / 1_800) {
            for tab in 0..5 {
                let visit = chrome_visit(
                    slot * 1_800 + tab,
                    12 * 3_600,
                    &format!("https://site{tab}.example/{slot}"),
                );
                db.insert_event(&visit, &format!("visit-{count}")).unwrap();
                count += 1;
            }
            let mut live = event(slot * 1_800, false);
            live.app_name = "Google Chrome".into();
            live.duration_seconds = 1_800;
            db.insert_event(&live, &format!("focus-{slot}")).unwrap();
            live.source = ActivitySource::ChromeExtension;
            live.url = Some(format!("https://site0.example/{slot}"));
            db.insert_event(&live, &format!("tab-{slot}")).unwrap();
        }
        let dashboard = db
            .dashboard(&DashboardRequest {
                start_at: 0,
                end_at: window,
            })
            .unwrap();
        let limit = 43_200 * 60;
        assert_eq!(dashboard.total_seconds, limit);
        assert!(
            dashboard
                .applications
                .iter()
                .map(|i| i.seconds)
                .sum::<i64>()
                <= limit
        );
        assert!(dashboard.websites.iter().map(|i| i.seconds).sum::<i64>() <= limit);

        let summary = db.chat_activity_summary(0, window).unwrap();
        assert_eq!(summary["trackedSeconds"], limit);
        assert_eq!(summary["applicationTime"][0]["seconds"], limit);
        assert_eq!(summary["liveBrowserSeconds"], limit);
    }

    #[test]
    fn chat_summary_separates_live_youtube_time_from_historical_visits() {
        let db = Database::in_memory().unwrap();
        let mut live_youtube = event(100, false);
        live_youtube.app_name = "Google Chrome".into();
        live_youtube.url = Some("https://www.youtube.com/watch?v=live".into());
        live_youtube.duration_seconds = 600;
        live_youtube.source = ActivitySource::ChromeExtension;
        db.insert_event(&live_youtube, "live-youtube").unwrap();

        let mut historical_youtube = event(200, false);
        historical_youtube.app_name = "Google Chrome".into();
        historical_youtube.url = Some("https://www.youtube.com/watch?v=history".into());
        historical_youtube.duration_seconds = 50_000;
        historical_youtube.source = ActivitySource::ChromeHistory;
        db.insert_event(&historical_youtube, "historical-youtube")
            .unwrap();

        let summary = db.chat_activity_summary(0, 1_000).unwrap();

        assert_eq!(summary["trackedSeconds"], 600);
        assert_eq!(summary["liveBrowserSeconds"], 600);
        assert_eq!(summary["liveWebsiteTime"][0]["domain"], "youtube.com");
        assert_eq!(summary["liveWebsiteTime"][0]["seconds"], 600);
        assert_eq!(
            summary["historicalWebsiteVisits"][0]["domain"],
            "youtube.com"
        );
        assert_eq!(summary["historicalWebsiteVisits"][0]["visits"], 1);
    }

    #[test]
    fn chat_summary_includes_recent_editor_metadata_without_counting_it_as_focus_time() {
        let db = Database::in_memory().unwrap();
        let mut editor_change = event(300, false);
        editor_change.app_name = "Visual Studio Code".into();
        editor_change.window_title = Some("Memoprism — src/platform.rs".into());
        editor_change.page_title = Some("src/platform.rs".into());
        editor_change.duration_seconds = 0;
        editor_change.ended_at = None;
        editor_change.source = ActivitySource::EditorHistory;
        db.insert_event(&editor_change, "editor-change").unwrap();

        let summary = db.chat_activity_summary(0, 1_000).unwrap();

        assert_eq!(summary["trackedSeconds"], 0);
        assert_eq!(
            summary["recentEditorChanges"][0]["editor"],
            "Visual Studio Code"
        );
        assert_eq!(
            summary["recentEditorChanges"][0]["resource"],
            "Memoprism — src/platform.rs"
        );
        assert_eq!(summary["recentEditorChanges"][0]["changes"], 1);
    }

    #[test]
    fn short_query_subjects_keep_names_and_drop_question_phrasing() {
        assert_eq!(
            meaningful_query_terms("How did I use SQL, Git, PDF, API, AWS, AI and UX?"),
            ["sql", "git", "pdf", "api", "aws", "ai", "ux"]
        );
        assert_eq!(meaningful_query_terms("SQL sql PDF pdf"), ["sql", "pdf"]);
        assert_eq!(meaningful_query_terms("東京"), ["東京"]);
        assert!(meaningful_query_terms("a I R x 1 42 123").is_empty());
        for question in [
            "What did I work on yesterday?",
            "How long have I been working today?",
            "Which files did I work on most recently?",
            "Show me what I was doing on December 3",
            "the an and are as at be by can for from has had how in is it its my of on or our out so to too up us was we were why you",
        ] {
            assert!(meaningful_query_terms(question).is_empty(), "{question}");
        }
        assert_eq!(
            meaningful_query_terms("What did I do on SQL yesterday?"),
            ["sql"]
        );
    }

    #[test]
    fn query_activity_facts_are_compact_and_separate_span_from_observed_time() {
        let db = Database::in_memory().unwrap();

        let mut historical = event(100, false);
        historical.app_name = "Google Chrome".into();
        historical.page_title = Some("Snowflake architecture".into());
        historical.url = Some("https://app.snowflake.com/example/secret".into());
        historical.duration_seconds = 50_000;
        historical.source = ActivitySource::ChromeHistory;
        db.insert_event(&historical, "snowflake-history").unwrap();

        let mut live_browser = event(200, false);
        live_browser.app_name = "Google Chrome".into();
        live_browser.search_query = Some("Snowflake architecture".into());
        live_browser.duration_seconds = 600;
        live_browser.source = ActivitySource::ChromeExtension;
        db.insert_event(&live_browser, "snowflake-live").unwrap();

        let mut editor = event(300, false);
        editor.app_name = "Cursor".into();
        editor.window_title = Some("Memoprism — src/snowflake_client.rs".into());
        editor.duration_seconds = 0;
        editor.ended_at = None;
        editor.source = ActivitySource::EditorHistory;
        db.insert_event(&editor, "snowflake-editor").unwrap();

        let mut app = event(400, false);
        app.window_title = Some("Snowflake hackathon notes".into());
        app.duration_seconds = 300;
        db.insert_event(&app, "snowflake-app").unwrap();

        let mut unrelated = event(500, false);
        unrelated.window_title = Some("Slack".into());
        db.insert_event(&unrelated, "unrelated").unwrap();

        let facts = db
            .query_activity_facts(
                "How long have I been working on snowflake?",
                0,
                1_000,
                &Exclusions::default(),
            )
            .unwrap();

        assert_eq!(facts.len(), 1);
        let facts = &facts[0];
        assert_eq!(facts.subject, "Snowflake");
        assert_eq!(facts.matched_events, 4);
        assert_eq!(facts.first_seen_at, 100);
        assert_eq!(facts.last_seen_at, 800);
        assert_eq!(facts.observed_span_seconds, 700);
        assert_eq!(facts.observed_active_seconds, 600);
        assert_eq!(facts.app_focus_seconds, 300);
        assert_eq!(facts.live_browser_seconds, 600);
        assert_eq!(facts.historical_visits, 1);
        // Clipped to the 0..1000 query window.
        assert_eq!(facts.historical_reported_seconds, 900);
        assert_eq!(facts.editor_changes, 1);

        let serialized = serde_json::to_string(facts).unwrap();
        for forbidden in [
            "example/secret",
            "windowTitle",
            "pageTitle",
            "searchQuery",
            "browserProfileId",
        ] {
            assert!(!serialized.contains(forbidden));
        }
    }

    #[test]
    fn query_activity_facts_support_general_time_questions_without_dumping_rows() {
        let db = Database::in_memory().unwrap();
        db.insert_event(&event(100, false), "activity").unwrap();

        let facts = db
            .query_activity_facts(
                "How long have I been working today?",
                0,
                1_000,
                &Exclusions::default(),
            )
            .unwrap();

        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].subject, "All tracked activity");
        assert_eq!(facts[0].matched_events, 1);
    }

    #[test]
    fn query_activity_facts_list_recent_youtube_videos_newest_first() {
        let db = Database::in_memory().unwrap();
        let video = |at: i64, id: &str, title: &str| {
            let mut visit = event(at, false);
            visit.app_name = "Google Chrome".into();
            visit.window_title = None;
            visit.url = Some(format!("https://www.youtube.com/watch?v={id}"));
            visit.page_title = Some(format!("{title} - YouTube"));
            visit.source = ActivitySource::ChromeHistory;
            visit
        };
        db.insert_event(&video(100, "a", "Rust ownership explained"), "v1")
            .unwrap();
        db.insert_event(&video(300, "b", "Snowflake in 10 minutes"), "v2")
            .unwrap();
        db.insert_event(&video(500, "a", "Rust ownership explained"), "v3")
            .unwrap();

        let facts = db
            .query_activity_facts(
                "Which youtube videos did I watch recently?",
                0,
                1_000,
                &Exclusions::default(),
            )
            .unwrap();
        let youtube = facts
            .iter()
            .find(|facts| facts.subject == "Youtube")
            .expect("youtube subject");

        assert_eq!(youtube.historical_visits, 3);
        let titles = youtube
            .recent_items
            .iter()
            .map(|item| item.title.as_deref().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            titles,
            [
                "Rust ownership explained - YouTube",
                "Snowflake in 10 minutes - YouTube"
            ]
        );
        assert_eq!(youtube.recent_items[0].occurrences, 2);
        assert_eq!(youtube.recent_items[0].last_seen_at, 500);
        assert_eq!(youtube.recent_items[0].source, "chrome_history");
    }

    #[test]
    fn listed_items_obey_current_exclusions_including_title_leaks() {
        let db = Database::in_memory().unwrap();
        // Stored before youtube.com was excluded; the user kept old data.
        let mut window = event(100, false);
        window.app_name = "Google Chrome".into();
        window.window_title = Some("Rust explained - YouTube - Google Chrome".into());
        db.insert_event(&window, "old-window").unwrap();
        let mut allowed = event(200, false);
        allowed.app_name = "Google Chrome".into();
        allowed.window_title = Some("Apple Watch review - Google Chrome".into());
        db.insert_event(&allowed, "allowed").unwrap();

        let rules = Exclusions::new(&[], &["youtube.com".into()], &[]);
        let facts = db
            .query_activity_facts("What did I watch recently?", 0, 1_000, &rules)
            .unwrap();

        let titles = facts
            .iter()
            .flat_map(|facts| &facts.recent_items)
            .filter_map(|item| item.title.as_deref())
            .collect::<Vec<_>>();
        assert_eq!(titles, ["Apple Watch review - Google Chrome"]);
    }

    #[test]
    fn general_time_questions_do_not_list_pages() {
        let db = Database::in_memory().unwrap();
        db.insert_event(&event(100, false), "code").unwrap();

        let facts = db
            .query_activity_facts(
                "How long have I been working today?",
                0,
                1_000,
                &Exclusions::default(),
            )
            .unwrap();

        assert!(facts.iter().all(|facts| facts.recent_items.is_empty()));
    }

    #[test]
    fn query_activity_facts_support_recent_file_questions() {
        let db = Database::in_memory().unwrap();
        let mut code = event(100, false);
        code.app_name = "Code".into();
        db.insert_event(&code, "code-activity").unwrap();

        let facts = db
            .query_activity_facts(
                "Which files did I work on most recently?",
                0,
                1_000,
                &Exclusions::default(),
            )
            .unwrap();

        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].subject, "All tracked activity");
        assert_eq!(facts[0].matched_events, 1);
        assert!(recent_file_activity_intent(
            "Which files did I work on most recently?"
        ));
        assert!(!recent_file_activity_intent(
            "Explain what a configuration file is."
        ));
    }

    #[test]
    fn query_activity_facts_do_not_mix_snowflake_weather_with_the_company() {
        let db = Database::in_memory().unwrap();
        let mut company = event(100, false);
        company.page_title = Some("Snowflake data warehouse".into());
        db.insert_event(&company, "company").unwrap();

        let mut weather = event(200, false);
        weather.page_title = Some("How a snowflake forms in winter weather".into());
        db.insert_event(&weather, "weather").unwrap();

        let mut photography = event(300, false);
        photography.page_title = Some("Snowflake macro photography".into());
        db.insert_event(&photography, "photography").unwrap();

        let mut storm = event(400, false);
        storm.page_title = Some("Snowflake forecast during a snow storm".into());
        db.insert_event(&storm, "storm").unwrap();

        let facts = db
            .query_activity_facts(
                "How long did I use Snowflake?",
                0,
                1_000,
                &Exclusions::default(),
            )
            .unwrap();

        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].matched_events, 1);
        assert_eq!(facts[0].first_seen_at, 100);
    }

    #[test]
    fn query_activity_facts_include_live_sessions_overlapping_the_range_start() {
        let db = Database::in_memory().unwrap();
        let mut session = event(50, false);
        session.window_title = Some("Snowflake worksheet".into());
        session.ended_at = Some(150);
        session.duration_seconds = 100;
        db.insert_event(&session, "cross-boundary").unwrap();

        let facts = db
            .query_activity_facts("Snowflake time today", 100, 200, &Exclusions::default())
            .unwrap();

        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].first_seen_at, 100);
        assert_eq!(facts[0].last_seen_at, 150);
        assert_eq!(facts[0].observed_active_seconds, 50);
    }

    #[test]
    fn query_activity_facts_match_metadata_tokens_not_substrings() {
        let db = Database::in_memory().unwrap();
        let mut javascript = event(100, false);
        javascript.window_title = Some("JavaScript documentation".into());
        db.insert_event(&javascript, "javascript").unwrap();

        let facts = db
            .query_activity_facts("How much Java time?", 0, 1_000, &Exclusions::default())
            .unwrap();

        assert!(facts.is_empty());
    }

    #[test]
    fn retention_preserves_temporary_bootstrap_until_profile_success() {
        let db = Database::in_memory().unwrap();
        let now = 100 * 86_400;
        db.insert_event(&event(now - 60 * 86_400, true), "old-bootstrap")
            .unwrap();
        db.insert_event(&event(now - 60 * 86_400, false), "old-normal")
            .unwrap();
        db.purge_expired(now, false).unwrap();
        let all = db
            .history(&HistoryRequest {
                start_at: 0,
                end_at: now,
                search: None,
                source: None,
                limit: None,
                offset: None,
            })
            .unwrap();
        assert_eq!(all.len(), 1);
        assert!(all[0].is_bootstrap);
        db.commit_profile_refresh(
            &ProfileDocument::default(),
            &[],
            "1970-04-11",
            "bootstrap",
            Some(now - 30 * 86_400),
        )
        .unwrap();
        assert!(db
            .history(&HistoryRequest {
                start_at: 0,
                end_at: now,
                search: None,
                source: None,
                limit: None,
                offset: None,
            })
            .unwrap()
            .is_empty());
    }

    #[test]
    fn native_extension_identity_is_bound_on_first_authenticated_request() {
        let db = Database::in_memory().unwrap();
        db.set_pairing_token("secret").unwrap();
        let first = "abcdefghijklmnopabcdefghijklmnop";
        let other = "ponmlkjihgfedcbaponmlkjihgfedcba";
        assert!(db
            .authenticate_native_extension("secret", first, 10)
            .unwrap());
        assert!(db
            .authenticate_native_extension("secret", first, 11)
            .unwrap());
        assert!(!db
            .authenticate_native_extension("secret", other, 12)
            .unwrap());
        assert!(!db
            .authenticate_native_extension("wrong", first, 13)
            .unwrap());
        // Firefox's fixed add-on ID pairs alongside the bound Chromium ID,
        // without taking its place, but still needs the token.
        let firefox = crate::platform::FIREFOX_EXTENSION_ID;
        assert!(db
            .authenticate_native_extension("secret", firefox, 14)
            .unwrap());
        assert!(!db
            .authenticate_native_extension("wrong", firefox, 15)
            .unwrap());
        assert!(db
            .authenticate_native_extension("secret", first, 16)
            .unwrap());
    }

    #[test]
    fn stopping_waits_for_the_work_in_progress_and_allows_none_after_it() {
        let db = std::sync::Arc::new(Database::in_memory().unwrap());
        let working = db.conn();
        let stopping = {
            let db = db.clone();
            std::thread::spawn(move || db.stop(std::time::Duration::from_secs(30)))
        };
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!stopping.is_finished());
        drop(working);
        stopping.join().unwrap();
        assert!(db.connection.try_lock().is_err());
    }

    #[test]
    fn concurrent_settings_updates_are_not_lost() {
        let db = std::sync::Arc::new(Database::in_memory().unwrap());
        let threads = (0..8)
            .map(|index| {
                let db = db.clone();
                std::thread::spawn(move || {
                    for item in 0..25 {
                        db.update_settings(|settings| {
                            settings
                                .suppressed_profile_items
                                .push(format!("{index}-{item}"));
                            Ok(())
                        })
                        .unwrap();
                    }
                })
            })
            .collect::<Vec<_>>();
        db.update_settings(|settings| {
            settings.legacy_keys_purged = true;
            Ok(())
        })
        .unwrap();
        for thread in threads {
            thread.join().unwrap();
        }
        let settings = db.settings().unwrap();
        assert_eq!(settings.suppressed_profile_items.len(), 200);
        assert!(settings.legacy_keys_purged);

        let failed: AppResult<()> = db.update_settings(|settings| {
            settings.collection_enabled = true;
            Err(AppError::InvalidInput("rejected".into()))
        });
        assert!(failed.is_err());
        assert!(!db.settings().unwrap().collection_enabled);
    }

    #[test]
    fn a_profile_commit_keeps_settings_saved_during_inference() {
        let db = Database::in_memory().unwrap();
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Mail".into()];
            Ok(())
        })
        .unwrap();
        db.commit_profile_refresh(
            &ProfileDocument::default(),
            &[],
            "2026-12-20",
            "manual",
            None,
        )
        .unwrap();
        let settings = db.settings().unwrap();
        assert_eq!(settings.excluded_apps, ["Mail"]);
        assert!(settings.initial_profile_completed);
        assert_eq!(
            settings.last_profile_refresh_day.as_deref(),
            Some("2026-12-20")
        );
    }

    fn guard_event(app: &str, url: Option<&str>, start: i64, seconds: i64) -> ActivityEvent {
        ActivityEvent {
            id: None,
            occurred_at: start,
            ended_at: Some(start + seconds),
            duration_seconds: seconds,
            app_name: app.into(),
            window_title: None,
            url: url.map(Into::into),
            page_title: None,
            search_query: None,
            browser_profile_id: None,
            source: ActivitySource::AppFocus,
            is_bootstrap: false,
        }
    }

    fn stored_events(db: &Database) -> Vec<ActivityEvent> {
        db.history(&HistoryRequest {
            start_at: i64::MIN,
            end_at: i64::MAX,
            search: None,
            source: None,
            limit: Some(1000),
            offset: None,
        })
        .unwrap()
    }

    fn local_time(day: u32, hour: u32) -> i64 {
        use chrono::TimeZone;
        chrono::Local
            .with_ymd_and_hms(2026, 1, day, hour, 0, 0)
            .earliest()
            .unwrap()
            .timestamp()
    }

    #[test]
    fn write_path_drops_and_clips_excluded_events_for_every_caller() {
        let db = Database::in_memory().unwrap();
        db.update_settings(|settings| {
            settings.excluded_apps = vec!["Slack".into()];
            settings.excluded_domains = vec!["bank.example".into()];
            // Friday 2026-01-09 22:00 – Saturday 07:00.
            settings.excluded_time_windows = vec![crate::exclusions::TimeWindow {
                days: vec![5],
                start_minute: 22 * 60,
                end_minute: 7 * 60,
            }];
            Ok(())
        })
        .unwrap();
        let morning = local_time(9, 10);
        assert!(!db
            .insert_event(&guard_event("slack", None, morning, 60), "slack")
            .unwrap());
        assert!(!db
            .insert_event(
                &guard_event("Safari", Some("https://app.bank.example/"), morning, 60),
                "bank"
            )
            .unwrap());
        let inserted = db
            .insert_events(&[
                (guard_event("Notes", None, morning, 60), "notes".into()),
                (
                    guard_event("Notes", None, local_time(9, 23), 60),
                    "night".into(),
                ),
                (
                    guard_event("Terminal", None, local_time(9, 21), 7_200),
                    "straddle".into(),
                ),
                (
                    guard_event("Slack", None, morning + 60, 60),
                    "slack-batch".into(),
                ),
            ])
            .unwrap();
        assert_eq!(inserted, 2);
        let mut stored = stored_events(&db)
            .into_iter()
            .map(|event| (event.app_name, event.occurred_at, event.ended_at))
            .collect::<Vec<_>>();
        stored.sort();
        assert_eq!(
            stored,
            [
                ("Notes".to_string(), morning, Some(morning + 60)),
                (
                    "Terminal".to_string(),
                    local_time(9, 21),
                    Some(local_time(9, 22))
                ),
            ]
        );
    }

    #[test]
    fn purge_previews_and_deletes_only_matching_events_and_derived_rows() {
        let db = Database::in_memory().unwrap();
        let morning = local_time(9, 10);
        db.insert_events(&[
            (guard_event("Notes", None, morning, 60), "a".into()),
            (guard_event("Slack", None, morning + 60, 60), "b".into()),
            (
                guard_event(
                    "Google Chrome",
                    Some("https://www.bank.example/x"),
                    morning + 120,
                    60,
                ),
                "c".into(),
            ),
            (
                guard_event("Notes", None, local_time(9, 23), 60),
                "d".into(),
            ),
        ])
        .unwrap();
        {
            let conn = db.conn();
            conn.execute(
                "INSERT INTO workflows(id,generated_title,steps_json,stats_json,evidence_json,first_seen_at,last_seen_at,updated_at) VALUES('w3','Read bank.example','[]','{}','[]',1,1,1)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO workflows(id,generated_title,steps_json,stats_json,evidence_json,first_seen_at,last_seen_at,updated_at)
                 VALUES('w1','Reply in Slack','[]','{}','[]',1,1,1),('w2','Write notes','[]','{}','[]',1,1,1)",
                [],
            )
            .unwrap();
        }
        let rules = Exclusions::new(
            &["slack".into()],
            &["bank.example".into()],
            &[crate::exclusions::TimeWindow {
                days: vec![5],
                start_minute: 22 * 60,
                end_minute: 7 * 60,
            }],
        );

        let preview = db.exclusion_purge_preview(&rules).unwrap();
        assert_eq!(
            preview,
            PurgeCounts {
                activity_events: 3,
                derived_items: 2,
                total: 5
            }
        );
        assert_eq!(stored_events(&db).len(), 4, "preview must not delete");

        assert_eq!(db.purge_excluded_data(&rules).unwrap(), preview);
        let remaining = stored_events(&db);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].occurred_at, morning);
        let conn = db.conn();
        let workflows: Vec<String> = conn
            .prepare("SELECT id FROM workflows")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(workflows, vec!["w2".to_string()]);
        drop(conn);
        assert_eq!(
            db.exclusion_purge_preview(&rules).unwrap(),
            PurgeCounts::default()
        );
        assert_eq!(
            db.exclusion_purge_preview(&Exclusions::default()).unwrap(),
            PurgeCounts::default()
        );
    }

    #[test]
    fn project_updates_migration_keeps_grants_and_allows_only_client_rules() {
        // `mcp_grants` as created before the project_updates scope existed.
        const OLD_MCP_GRANTS: &str = "CREATE TABLE mcp_grants (
  id TEXT PRIMARY KEY,
  client_id TEXT REFERENCES mcp_clients(id) ON DELETE CASCADE,
  scope TEXT NOT NULL CHECK(scope IN ('profile','projects','recent_activity','search','raw_activity')),
  mode TEXT NOT NULL CHECK(mode IN ('allow','ask','deny')),
  max_range TEXT CHECK(max_range IS NULL OR max_range IN ('1h','24h','7d','30d')),
  include_search_queries INTEGER NOT NULL DEFAULT 0 CHECK(include_search_queries IN (0,1)),
  source TEXT NOT NULL CHECK(source IN ('wizard','user','approval')),
  created_at INTEGER NOT NULL, expires_at INTEGER, revoked_at INTEGER,
  CHECK(expires_at IS NULL OR expires_at > created_at),
  CHECK(mode='deny' OR scope IN ('profile','projects') OR max_range IS NOT NULL),
  CHECK(scope<>'raw_activity' OR mode<>'allow' OR (client_id IS NOT NULL AND expires_at IS NOT NULL AND expires_at-created_at<=86400 AND max_range IN ('1h','24h'))));
CREATE UNIQUE INDEX mcp_grants_active_idx ON mcp_grants(COALESCE(client_id,''), scope) WHERE revoked_at IS NULL;";
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        let grant_rows = |conn: &Connection| -> Vec<String> {
            conn.prepare("SELECT id,client_id,scope,mode,max_range,include_search_queries,source,created_at,expires_at,revoked_at FROM mcp_grants ORDER BY id")
                .unwrap()
                .query_map([], |r| {
                    Ok(format!(
                        "{}|{:?}|{}|{}|{:?}|{}|{}|{}|{:?}|{:?}",
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, i64>(7)?,
                        r.get::<_, Option<i64>>(8)?,
                        r.get::<_, Option<i64>>(9)?
                    ))
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let before = {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..14] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute_batch("DROP TABLE mcp_grants;").unwrap();
            conn.execute_batch(OLD_MCP_GRANTS).unwrap();
            conn.pragma_update(None, "user_version", 14).unwrap();
            conn.execute_batch(
                "INSERT INTO mcp_clients(id,label,kind,status,token_hash,token_hint,created_at,approved_at,reported_name,approved_name)
                 VALUES('c1','Codex','codex','approved','0000000000000000000000000000000000000000000000000000000000000000','0000',1,2,'Codex','Codex');
                 INSERT INTO mcp_grants(id,client_id,scope,mode,max_range,include_search_queries,source,created_at,expires_at,revoked_at) VALUES
                   ('g1',NULL,'profile','allow',NULL,0,'wizard',10,NULL,NULL),
                   ('g2','c1','recent_activity','allow','7d',1,'user',11,NULL,NULL),
                   ('g3','c1','raw_activity','allow','1h',0,'approval',12,3612,NULL),
                   ('g4','c1','search','deny',NULL,0,'approval',13,NULL,NULL),
                   ('g5','c1','projects','ask',NULL,0,'user',14,NULL,20);",
            )
            .unwrap();
            grant_rows(&conn)
        };
        let db = Database::open(&path).unwrap();
        let version: usize = db
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len());
        assert_eq!(grant_rows(&db.conn()), before);
        // The new scope: allowed for one agent, never ranged, never from the wizard
        // or for all agents (except to deny).
        let insert = |id: &str,
                      client: Option<&str>,
                      scope: &str,
                      mode: &str,
                      range: Option<&str>,
                      source: &str| {
            db.conn().execute(
                "INSERT INTO mcp_grants(id,client_id,scope,mode,max_range,source,created_at) VALUES(?1,?2,?3,?4,?5,?6,100)",
                params![id, client, scope, mode, range, source],
            )
        };
        insert(
            "n1",
            Some("c1"),
            "project_updates",
            "allow",
            None,
            "approval",
        )
        .unwrap();
        insert("n3", None, "project_updates", "deny", None, "user").unwrap();
        db.conn()
            .execute("DELETE FROM mcp_grants WHERE id IN ('n1','n3')", [])
            .unwrap();
        assert!(insert("n5", None, "project_updates", "allow", None, "user").is_err());
        assert!(insert("n6", Some("c1"), "project_updates", "allow", None, "wizard").is_err());
        assert!(insert(
            "n7",
            Some("c1"),
            "project_updates",
            "allow",
            Some("7d"),
            "user"
        )
        .is_err());
        // Old rules are unchanged.
        assert!(insert("o1", None, "recent_activity", "allow", None, "user").is_err());
        assert!(insert("o2", None, "everything", "allow", None, "user").is_err());
        assert!(db.conn().execute(
            "INSERT INTO mcp_grants(id,client_id,scope,mode,max_range,source,created_at,expires_at) VALUES('o3',NULL,'raw_activity','allow','1h','user',100,200)",
            [],
        ).is_err());
        // The active-rule index survived the rebuild.
        assert!(insert(
            "o4",
            Some("c1"),
            "recent_activity",
            "allow",
            Some("24h"),
            "user"
        )
        .is_err());
        // Re-opening (schema repair) changes nothing and takes no new backup.
        drop(db);
        let backups = backup_files(directory.path()).len();
        let db = Database::open(&path).unwrap();
        assert_eq!(backup_files(directory.path()).len(), backups);
        assert_eq!(grant_rows(&db.conn()), before);
    }

    /// v25 as development builds first made it: imported tasks stay, and the
    /// column they lacked is added after a backup, once.
    #[test]
    fn schema_repair_completes_an_early_task_table() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        {
            let db = Database::open(&path).unwrap();
            let acme = crate::project_registry::create_project(&db, "Acme", None).unwrap();
            let conn = db.conn();
            conn.execute_batch("ALTER TABLE project_tasks DROP COLUMN previous_state;")
                .unwrap();
            conn.execute(
                "INSERT INTO project_tasks(id,project_id,source,task_key,title,state,state_since,
                   imported_at) VALUES('t1',?1,'Plan','k','Draft','open',1,1)",
                [&acme.id],
            )
            .unwrap();
        }
        for _ in 0..2 {
            let db = Database::open(&path).unwrap();
            assert_eq!(backup_files(directory.path()).len(), 1);
            let lists = crate::progress::tasks::lists(&db, None).unwrap();
            assert_eq!(lists.len(), 1);
            crate::progress::overview::load(&db, Default::default(), 100).unwrap();
        }
    }

    #[test]
    fn collection_off_migration_opens_a_span_from_now_only_when_collection_is_off() {
        let open = |settings: Option<&str>| {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("memoprism.sqlite3");
            {
                let conn = Connection::open(&path).unwrap();
                for sql in &MIGRATIONS[..16] {
                    conn.execute_batch(sql).unwrap();
                }
                conn.pragma_update(None, "user_version", 16).unwrap();
                if let Some(settings) = settings {
                    conn.execute(
                        "INSERT INTO settings(key,value) VALUES('settings',?1)",
                        [settings],
                    )
                    .unwrap();
                }
            }
            let before = Utc::now().timestamp();
            let db = Database::open(&path).unwrap();
            (db.settings().unwrap(), before, directory)
        };
        // Off: an open span starting at the upgrade, never earlier.
        let (settings, before, _dir) = open(Some(
            r#"{"collectionEnabled":false,"capturePauseHistory":[{"start":10,"end":20}]}"#,
        ));
        let since = settings.collection_off_since.expect("open span");
        assert!(since >= before && since <= Utc::now().timestamp());
        assert_eq!(settings.capture_pause_history.len(), 1);
        let rules = Exclusions::from_settings(&settings);
        assert!(!rules.excludes_timestamp(since - 86_400));
        assert!(rules.excludes_timestamp(since));
        assert!(rules.excludes_timestamp(since + 86_400));
        // A missing flag means off (the serde default).
        let (settings, _, _dir) = open(Some(r#"{"excludedApps":[]}"#));
        assert!(settings.collection_off_since.is_some());
        // On, or no settings yet (a fresh install): nothing is recorded.
        let (settings, _, _dir) = open(Some(r#"{"collectionEnabled":true}"#));
        assert_eq!(settings.collection_off_since, None);
        let (settings, _, _dir) = open(None);
        assert_eq!(settings.collection_off_since, None);
        assert!(!Exclusions::from_settings(&settings).excludes_timestamp(since));
        // A span already recorded keeps its start.
        let (settings, _, _dir) = open(Some(
            r#"{"collectionEnabled":false,"collectionOffSince":1234}"#,
        ));
        assert_eq!(settings.collection_off_since, Some(1234));
        // Turning collection on closes the span into the pause history.
        let mut settings = settings;
        crate::capture::set_collection_enabled(&mut settings, true, 5_000);
        assert_eq!(settings.collection_off_since, None);
        assert_eq!(
            settings.capture_pause_history.last().copied(),
            Some(crate::exclusions::PauseSpan {
                start: 1234,
                end: 5_000
            })
        );
    }

    #[test]
    fn project_allowlist_migration_keeps_agents_and_defaults_to_all_projects() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        let client_rows = |conn: &Connection| -> Vec<String> {
            conn.prepare("SELECT id,label,kind,status,token_hash,token_hint,created_at,approved_at,reported_name,approved_name FROM mcp_clients ORDER BY id")
                .unwrap()
                .query_map([], |r| {
                    Ok(format!(
                        "{}|{}|{}|{}|{:?}|{:?}|{}|{:?}|{:?}|{:?}",
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, Option<i64>>(7)?,
                        r.get::<_, Option<String>>(8)?,
                        r.get::<_, Option<String>>(9)?
                    ))
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let before = {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..15] {
                conn.execute_batch(sql).unwrap();
            }
            conn.pragma_update(None, "user_version", 15).unwrap();
            conn.execute_batch(
                "INSERT INTO mcp_clients(id,label,kind,status,token_hash,token_hint,created_at,approved_at,reported_name,approved_name)
                 VALUES('c1','Codex','codex','approved','0000000000000000000000000000000000000000000000000000000000000000','0000',1,2,'Codex','Codex'),
                       ('c2','Pending','other','pending',NULL,NULL,3,NULL,'pending-client',NULL);",
            )
            .unwrap();
            client_rows(&conn)
        };
        let db = Database::open(&path).unwrap();
        let version: usize = db
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len());
        assert_eq!(client_rows(&db.conn()), before);
        let unset: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM mcp_clients WHERE project_allowlist IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(unset, 2);
        // Only a JSON array (or NULL) is stored.
        let set = |value: &str| {
            db.conn().execute(
                "UPDATE mcp_clients SET project_allowlist=?1 WHERE id='c1'",
                [value],
            )
        };
        set(r#"["atlas"]"#).unwrap();
        set("[]").unwrap();
        assert!(set("atlas").is_err());
        assert!(set(r#"{"atlas":true}"#).is_err());
        // Re-opening changes nothing and takes no new backup.
        drop(db);
        let backups = backup_files(directory.path()).len();
        let db = Database::open(&path).unwrap();
        assert_eq!(backup_files(directory.path()).len(), backups);
        assert_eq!(client_rows(&db.conn()), before);
    }

    #[test]
    fn schema_repair_adds_the_project_allowlist_to_a_recreated_client_table() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memoprism.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in MIGRATIONS {
                conn.execute_batch(sql).unwrap();
            }
            // A table rebuilt from MIGRATION_MCP_CONSENT alone has no allowlist.
            conn.execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE mcp_clients;")
                .unwrap();
            conn.execute_batch(MIGRATION_MCP_CONSENT).unwrap();
            conn.pragma_update(None, "user_version", MIGRATIONS.len())
                .unwrap();
        }
        let db = Database::open(&path).unwrap();
        let has_column: bool = db
            .conn()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('mcp_clients') WHERE name='project_allowlist')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_column);
        // A fresh install has it too.
        let fresh = Database::in_memory().unwrap();
        let has_column: bool = fresh
            .conn()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('mcp_clients') WHERE name='project_allowlist')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_column);
    }
}
