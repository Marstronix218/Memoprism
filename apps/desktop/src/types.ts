export type RangeKey = "today" | "7d" | "30d";
/** One local calendar day, `day:YYYY-MM-DD`. */
export type DayRange = `day:${string}`;
export type ActivityRange = RangeKey | DayRange;

/** Lifecycle of the on-device model, as reported by `get_model_status`. */
export type ModelStatus =
  | { state: "notInstalled" }
  | { state: "downloading"; detail: { progress: number; bytes: number; total: number } }
  | { state: "verifying" }
  | { state: "starting" }
  | { state: "ready" }
  | { state: "error"; detail: string };

/** The pinned local model and its download, as reported by `get_model_info`. */
export interface ModelInfo {
  name: string;
  fileName: string;
  sizeBytes: number;
  license: string;
  directory: string;
  partialBytes: number;
  installed: boolean;
  runtimeAvailable: boolean;
  status: ModelStatus;
}

export interface UsageSlice {
  name: string;
  seconds: number;
  percentage: number;
  color: string;
  detail?: string;
}

export interface ActivityEvent {
  id: string;
  appName: string;
  windowTitle?: string;
  url?: string;
  pageTitle?: string;
  searchQuery?: string;
  browserProfile?: string;
  startedAt: string;
  durationSeconds: number;
  modifiedFiles?: string[];
  topic?: string;
  source: "collector" | "chrome" | "history" | "editor" | "commit" | "firefox" | "safari";
}

export interface ActivityPreview {
  kind: "youtube" | "link";
  url: string;
  title?: string;
}

export interface TopicInsight {
  id: string;
  title: string;
  description: string;
  metric: string;
  evidence: string;
}

export type RecommendationKind = "continuity" | "behavioral";

export interface Recommendation {
  id: string;
  kind: RecommendationKind;
  title: string;
  body: string;
  evidence: string;
  createdAt: string;
}

export interface DashboardData {
  range: ActivityRange;
  trackedSeconds: number;
  focusedSeconds: number;
  activeTopics: ActiveTopic[];
  appUsage: UsageSlice[];
  siteUsage: UsageSlice[];
  recentActivity: ActivityEvent[];
  insights: TopicInsight[];
  recommendations: Recommendation[];
  /** Work threads over at least the last seven days, newest evidence first. */
  threads: WorkThread[];
  generatedAt?: string;
}

/**
 * A work stream anchored on a profile project (or a local topic when there are no
 * projects). "discovered" means a project without qualifying recent evidence.
 */
export interface WorkThread {
  id: string;
  title: string;
  summary: string;
  nextMove: string;
  status: "active" | "cooling" | "discovered";
  origin: "project" | "topic";
  /** Newest first; may be capped, see signalCount. */
  events: ActivityEvent[];
  signalCount: number;
  /** Observed foreground seconds; browser-history and editor durations excluded. */
  totalSeconds: number;
  editorSaves: number;
  lastActiveAt?: string;
  /** Oldest evidence, even when `events` is capped. */
  firstActiveAt?: string;
}

export interface ActiveTopic {
  name: string;
  count: number;
}

export type ProjectCorrectionKind = "project_add" | "project_rename" | "project_retire";

export interface ProfileItem {
  id: string;
  label: string;
  description?: string;
  confidence?: number;
  provenance: "observed" | "inferred" | "user";
  /** Project rows: the user's add, rename or retire correction behind the row. */
  correctionId?: string;
  correctionKind?: ProjectCorrectionKind;
  renamedFrom?: string;
  aliases?: string[];
}

export interface ProfileSection {
  id: string;
  title: string;
  items: ProfileItem[];
  /** Projects section only: projects the user retired, restorable. */
  retired?: ProfileItem[];
}

export interface ProfileData {
  summary: string;
  sections: ProfileSection[];
  updatedAt?: string;
  /** Set by a project correction save, so the change can be undone. */
  savedCorrectionId?: string;
  /** Set when adding a retired project restored it. */
  restoredProject?: string;
}

export interface BrowserProfile {
  id: string;
  /** chrome, brave, edge, arc, vivaldi, chromium, firefox or safari */
  browser: string;
  /** The browser's app name, e.g. "Brave Browser" */
  browserName?: string;
  name: string;
  path: string;
  selected: boolean;
  support: "required" | "best-effort" | "unavailable";
  /** Why an unavailable profile cannot be imported, and what to do about it */
  note?: string | null;
  /** Google account photo as a data: URL, when Chrome has one */
  avatarUrl?: string | null;
  /** Chrome's profile colour (#rrggbb), used behind the initial fallback */
  color?: string | null;
}

export interface CollectionStatus {
  enabled: boolean;
  accessibilityGranted: boolean;
  dataPath?: string;
  degradedReasons: string[];
}

/** A recurring excluded period in local time. Days: 0 = Sunday … 6 = Saturday. */
export interface TimeWindow {
  days: number[];
  /** Minutes after midnight, inclusive. */
  startMinute: number;
  /** Minutes after midnight, exclusive; not after the start means overnight. */
  endMinute: number;
}

export interface CaptureState {
  state: "capturing" | "paused" | "off";
  /** Unix seconds for a timed pause; absent for "until I resume". */
  pausedUntil?: number | null;
  inExcludedWindow: boolean;
  label: string;
}

export type PauseRequest = "1h" | "tomorrow" | "indefinite" | "resume";

export interface ExclusionSpec {
  apps?: string[];
  domains?: string[];
  timeWindows?: TimeWindow[];
}

export interface PurgeCounts {
  activityEvents: number;
  derivedItems: number;
  total: number;
}

export interface SettingsData {
  behavioralGuidanceEnabled: boolean;
  predictionExperimentEnabled: boolean;
  predictionDisplayThreshold: number;
  agentSharingPaused?: boolean;
  labsEnabled?: boolean;
  /** Prototype: summarize focused-window text read through Accessibility. */
  screenContextEnabled?: boolean;
  screenContextAllDisplays?: boolean;
  /** Opt-in: your own commit subjects, branch and changed file names from editor repositories. */
  gitContextEnabled?: boolean;
  crashReportingEnabled?: boolean;
  usageReportingEnabled?: boolean;
  launchAtLogin: boolean;
  selectedBrowserProfileIds: string[];
  excludedApps: string[];
  excludedDomains: string[];
  excludedTimeWindows: TimeWindow[];
  captureState?: CaptureState;
  collectionStatus: CollectionStatus;
}

export interface DiagnosticReport {
  version: string;
  platform: string;
  architecture: string;
  periodDays: number;
  crashes: number | null;
  usage: Record<string, number> | null;
}

export type PredictionSource = "heuristic" | "provider" | "workflow";
export type PredictionEvaluationStatus = "pending" | "matched" | "partial" | "missed" | "expired";
export type PredictionFeedback = "correct" | "incorrect" | "dismissed";

export interface PredictionResource {
  type: "thread" | "url" | "domain" | "application" | "document" | "repository" | "unknown";
  label: string;
  safeLocator?: string;
}

export interface WorkPrediction {
  id: string;
  createdAt: number;
  source: PredictionSource;
  intent: string;
  nextAction: string;
  nextResource?: PredictionResource;
  threadId?: string;
  confidence: number;
  horizonMinutes: number;
  reasoningSummary: string;
  evidence: string[];
  evaluationStatus: PredictionEvaluationStatus;
  expiresAt: number;
  observedOutcome?: string;
  matchScore?: number;
  userFeedback?: PredictionFeedback;
  evaluatedAt?: number;
  goal?: string;
  workflowId?: string;
}

export interface PredictionHistoryItem extends WorkPrediction {
  feedbackReason?: string;
}

export interface PredictionStats {
  totalPredictions: number;
  evaluatedPredictions: number;
  matched: number;
  partial: number;
  missed: number;
  providerTop1Accuracy?: number;
  baselineTop1Accuracy?: number;
  workflowTop1Accuracy?: number;
  highConfidenceAccuracy?: number;
  userPositiveFeedbackRate?: number;
  calibration?: CalibrationBin[];
}

export interface CalibrationBin {
  label: string;
  minConfidence: number;
  maxConfidence: number;
  count: number;
  meanConfidence?: number;
  observedAccuracy?: number;
}

export interface PredictionDashboard {
  enabled: boolean;
  predictions: WorkPrediction[];
  stats: PredictionStats;
}

export interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  content: string;
  createdAt: string;
}

export interface ThreadContextEvent {
  observedAt: string;
  appName: string;
  source: ActivityEvent["source"];
  title?: string;
  resource?: string;
  searchQuery?: string;
  observedActiveSeconds?: number;
}

export interface ThreadContext {
  version: 1;
  subject: string;
  signalCount: number;
  apps: string[];
  modifiedFiles: string[];
  observedFrom?: string;
  observedThrough?: string;
  events: ThreadContextEvent[];
}

export type ChatMode = "optimized";

export interface MemoryRecord {
  id: string;
  text: string;
  memoryType: string;
  source: string;
  createdAt: number;
  importance?: number;
  score?: number;
}

export interface ChatRunResult {
  message: ChatMessage;
  retrievedMemories: MemoryRecord[];
}

export interface BootstrapStatus {
  phase: "not-started" | "importing" | "profiling" | "complete" | "error";
  importedEvents: number;
  progress: number;
  message: string;
}

/* Autonomous work agent ------------------------------------------------- */

export type StepCategory =
  | "code" | "terminal" | "code-hosting" | "docs" | "search" | "communication" | "email"
  | "notes" | "spreadsheet" | "calendar" | "video" | "ai" | "design" | "project" | "browser"
  | "sensitive" | "web" | "other";

export interface WorkflowStep {
  key: string;
  kind: "app" | "web" | "search";
  category: StepCategory | string;
  label: string;
  title: string;
  resource?: string;
  averageSeconds: number;
}

export interface WorkflowOccurrence {
  startedAt: number;
  endedAt: number;
  thread?: string;
  details: string[];
}

export interface WorkflowStats {
  occurrences: number;
  distinctDays: number;
  perWeek: number;
  averageDurationSeconds: number;
  completionRate: number;
  typicalWeekday?: string;
  typicalHour?: number;
  thread?: string;
}

export type WorkflowStatus = "discovered" | "confirmed" | "dismissed";

export interface Workflow {
  id: string;
  /** The user's title, else the local model's, else the rule-based one. */
  title: string;
  generatedTitle: string;
  titleSource: "user" | "model" | "rule";
  /** One line from the local model about what the workflow does. */
  summary: string | null;
  status: WorkflowStatus;
  active: boolean;
  steps: WorkflowStep[];
  stats: WorkflowStats;
  evidence: WorkflowOccurrence[];
  firstSeenAt: number;
  lastSeenAt: number;
  updatedAt: number;
}

export interface Goal {
  id: string;
  title: string;
  topic: string;
  status: "inferred" | "confirmed";
  confidence: number;
  evidence: string[];
  activeDays: number;
  observedSeconds: number;
  lastActiveAt: number;
}

export interface StateStep {
  label: string;
  title: string;
  category: string;
  at: number;
  seconds: number;
}

export interface StateResource {
  label: string;
  kind: string;
  locator?: string;
  at: number;
}

export interface WorkflowProgress {
  workflowId: string;
  title: string;
  matchedSteps: number;
  totalSteps: number;
  nextStep: WorkflowStep;
  confidence: number;
}

export interface UnresolvedItem {
  kind: "awaiting_approval" | "needs_attention" | "workflow_in_progress" | string;
  title: string;
  detail: string;
  at: number;
}

export interface WorkState {
  generatedAt: number;
  activeThread?: string;
  goal?: Goal;
  goals: Goal[];
  recentSteps: StateStep[];
  openResources: StateResource[];
  workflowProgress?: WorkflowProgress;
  unresolved: UnresolvedItem[];
}

export interface ContextOverview {
  state: WorkState;
  workflowCount: number;
}

/* Interview-derived workflow memory ------------------------------------- */
export interface WorkflowEvidence {
  source: "observed" | "user_reported" | "hypothesis" | "user_confirmed";
  detail: string;
}
export interface DiscoveredStep {
  id: string;
  name: string;
  description: string;
  actor: string;
  application: string;
  inputs: string[];
  outputs: string[];
  dependsOn: string[];
  decision: string | null;
  requiresApproval: boolean;
  evidence: string[];
  confidence: number;
}
export interface WorkflowDocument {
  id: string;
  sessionId: string;
  name: string;
  description: string;
  businessGoal: string;
  trigger: string;
  actors: string[];
  steps: DiscoveredStep[];
  applications: string[];
  resources: string[];
  inputs: string[];
  outputs: string[];
  decisions: string[];
  dependencies: string[];
  approvals: string[];
  exceptions: string[];
  bottlenecks: string[];
  frequency: string;
  estimatedMinutes: number | null;
  desiredOutcome: string;
  automationOpportunities: string[];
  evidence: WorkflowEvidence[];
  confidence: number;
  confirmed: boolean;
  updatedAt: number;
}
export interface InterviewSession {
  id: string;
  status: "active" | "paused" | "completed";
  threadContext: ThreadContext | null;
  messages: { role: "user" | "assistant"; content: string; createdAt: number }[];
  workflow: WorkflowDocument;
  missingInformation: string[];
  createdAt: number;
  updatedAt: number;
  revision: number;
}
export interface GraphEvidence {
  sourceType: string;
  sourceRef: string;
  timestamp: string;
  confidence: number;
  status: string;
  userConfirmed: boolean;
  detail: string;
}
export interface InterviewGraph {
  sessionId: string;
  revision: number;
  nodes: { id: string; kind: string; label: string; description: string; evidence: GraphEvidence[] }[];
  edges: { id: string; source: string; target: string; relationship: string; evidence: GraphEvidence[] }[];
}

export interface GraphRevision { revision: number; timestamp: string; nodes: number; edges: number; }

export type McpClientKind = "claude_desktop" | "claude_code" | "cursor" | "codex" | "other";
export type McpScope = "profile" | "projects" | "recent_activity" | "search" | "raw_activity" | "project_updates";
export type McpRange = "1h" | "24h" | "7d" | "30d";
export type McpDecision = "allow_once" | "allow" | "allow_hour" | "deny" | "always_deny";
export interface McpGrantInput {
  scope: McpScope;
  mode: "allow" | "ask" | "deny";
  maxRange?: McpRange;
  includeSearchQueries: boolean;
  expiresAt?: number;
}
export interface McpGrant extends McpGrantInput {
  id: string;
  clientId?: string;
  createdAt: number;
  revokedAt?: number;
}
export interface McpClient {
  id: string;
  label: string;
  kind: McpClientKind;
  status: "pending" | "approved" | "revoked";
  tokenHint?: string;
  reportedName?: string;
  lastSeenAt?: number;
  grants: McpGrant[];
  /** Project keys this agent may see; null/absent = every project. */
  projectAllowlist?: string[] | null;
}
/** A current project, as offered by the per-agent project control. */
export interface McpProjectChoice {
  name: string;
  /** What an allowlist stores for this project. */
  key: string;
  /** `key` and the keys of earlier names, which keep access after a rename. */
  keys: string[];
}
export interface McpRequest {
  id: string;
  clientId: string;
  kind: "connect" | "scope" | "widen" | "raw" | "once";
  scope?: McpScope;
  range?: McpRange;
  tool?: string;
  status: string;
  createdAt: number;
  expiresAt: number;
}
export interface McpOverview {
  globalGrants?: McpGrant[];
  clients: McpClient[];
  pending: McpRequest[];
  projects?: McpProjectChoice[];
  sharingPaused: boolean;
  binaryPath?: string;
  serverRunning: boolean;
}
export interface McpClientSetup {
  client: McpClient;
  token: string;
  snippets: Record<McpClientKind, string>;
}
export interface McpAuditFilter {
  clientId?: string;
  decision?: string;
  tool?: string;
  range: "24h" | "7d" | "30d" | "90d";
  beforeId?: number;
  limit: number;
}
export interface McpAuditEntry {
  id: number;
  at: number;
  clientId?: string;
  clientLabel: string;
  reportedName?: string;
  tool: string;
  scope?: McpScope;
  range?: McpRange;
  queryPreview?: string;
  decision: string;
  reason: string;
  itemCount: number;
  bytes: number;
  durationMs: number;
}

/** A model summary of a few minutes of focused-window text. */
export interface ScreenSegment {
  id: number;
  startedAt: number;
  endedAt: number;
  apps: string[];
  title: string;
  summary: string;
  artifacts: string[];
  actions: string[];
}

export interface ScreenContextData {
  enabled: boolean;
  allDisplays?: boolean;
  accessibilityTrusted: boolean;
  modelReady: boolean;
  pendingSnapshots: number;
  /** Unix seconds when the oldest buffered window becomes due, if any. */
  nextSummaryAt: number | null;
  segments: ScreenSegment[];
}

/* Local work search (Now) ------------------------------------------------ */
/** One thing Hushprism saw that matches a question; `kind` says where it came from. */
export interface WorkSearchHit {
  /** activity: an observed window, page or file; screen: an on-device screen summary; memory: Memory. */
  kind: "activity" | "screen" | "memory";
  title: string;
  detail?: string;
  /** Web URLs only, query strings removed. */
  url?: string;
  appName?: string;
  source?: string;
  /** ISO 8601 */
  lastSeenAt?: string;
  occurrences?: number;
  /** Memory only: whether the user wrote or confirmed it. */
  userConfirmed?: boolean;
}

export interface WorkSearchResult {
  query: string;
  /** Plain-language range searched, e.g. "yesterday", "the last 30 days". */
  rangeLabel: string;
  terms: string[];
  hits: WorkSearchHit[];
  /** Set when the search was limited to one project (its current name). */
  project?: string;
}

/* Project understanding (Rust `intelligence::understanding`) --------------- */
/* Timestamps in this block are Unix seconds. */

export type MemoryKind =
  | "objective" | "decision" | "blocker" | "open_question" | "completed"
  | "finding" | "constraint" | "preference" | "fact";
/** observed: seen in activity; inferred: Hushprism's validated guess; user_confirmed: from the user; agent_reported: from a connected agent. */
export type MemoryProvenance = "observed" | "inferred" | "user_confirmed" | "agent_reported";
export type MemoryCertainty = "low" | "medium" | "high";

export interface ProjectIdentity {
  /** The Now/Threads thread id of the current name. */
  id: string;
  key: string;
  name: string;
  /** Earlier names; their history is included. */
  aliases: string[];
}

export interface UnderstandingStatement {
  text: string;
  basis: "observed" | "inferred";
}

export interface UnderstandingItem {
  id: string;
  kind: MemoryKind;
  text: string;
  provenance: MemoryProvenance;
  /** objective: current|historical; decision/constraint/preference: current|superseded; blocker/open_question: open|resolved|stale; completed/finding/fact: recorded. */
  status: string;
  certainty: MemoryCertainty;
  reasoning?: string;
  sourceAgentName?: string;
  conflictsWith?: string;
  createdAt: number;
  lastSupportedAt: number;
  updatedAt: number;
  /** Short labels of supporting evidence (app only). */
  evidence?: string[];
}

export interface ProjectProgressItem {
  text: string;
  at: number;
  provenance: MemoryProvenance;
  sourceAgentName?: string;
  itemId?: string;
  sessionId?: string;
}

export interface ProjectResource {
  kind: "file" | "doc" | "site";
  label: string;
  /** Relative path for files, domain for pages. */
  detail?: string;
  /** Web URL without query string or fragment. */
  url?: string;
  count: number;
  lastAt: number;
}

export interface ProjectSessionView {
  id: string;
  startedAt: number;
  endedAt: number;
  activeSeconds: number;
  headline: string;
  narrative?: string;
  files: string[];
  pages: string[];
  searches: string[];
}

export interface ProjectEvidenceBasis {
  sessions: number;
  events: number;
  files: number;
  pages: number;
  searches: number;
  screenSummaries: number;
  memoryItems: number;
  agentReports: number;
  samples: string[];
}

/** What Hushprism understands about one project; absent parts have no supporting data. */
export interface ProjectUnderstanding {
  project: ProjectIdentity;
  lastActiveAt?: number;
  /** Deterministic recap of the last meaningful session. */
  recap?: UnderstandingStatement;
  /** Validated model narrative; always inferred. */
  narrative?: UnderstandingStatement;
  objective?: UnderstandingItem;
  /** Current decisions and constraints, user-confirmed first. */
  decisions: UnderstandingItem[];
  open: UnderstandingItem[];
  /** Open items without support for three weeks (never "abandoned"). */
  stale: UnderstandingItem[];
  /** Newest first. */
  progress: ProjectProgressItem[];
  resources: ProjectResource[];
  uncertainties: string[];
  /** Newest first, at most five. */
  sessions: ProjectSessionView[];
  /** Recently resolved, superseded or historical items. */
  history: UnderstandingItem[];
  basedOn: ProjectEvidenceBasis;
  generatedAt: number;
}

export type BriefSectionId =
  | "project" | "objective" | "current_work" | "recent_progress"
  | "decisions" | "outstanding" | "resources" | "uncertainties";

export interface BriefSection {
  id: BriefSectionId;
  title: string;
  markdown: string;
  /** Whether there is anything to say in this section. */
  available: boolean;
  /** Whether it is part of the brief's markdown (asked for, available and within budget). */
  included: boolean;
}

export interface ProjectBrief {
  markdown: string;
  sections: BriefSection[];
  estimatedTokens: number;
  budgetTokens: number;
}

export interface MemoryEvidenceRef {
  refKind: "event" | "segment" | "session" | "agent_report" | "correction";
  refId: string;
  modelDerived: boolean;
  label: string | null;
}

/** One stored project memory item, as the Memory page lists it. */
export interface ProjectMemoryItem {
  id: string;
  projectKey: string;
  kind: MemoryKind;
  text: string;
  provenance: MemoryProvenance;
  status: string;
  certainty: MemoryCertainty;
  reasoning: string | null;
  sourceAgent: string | null;
  sourceAgentName: string | null;
  supersededBy: string | null;
  resolvedBy: string | null;
  conflictsWith: string | null;
  createdAt: number;
  lastSupportedAt: number;
  updatedAt: number;
  userEdited: boolean;
  evidence: MemoryEvidenceRef[];
}

export interface ProjectMemory {
  project: ProjectIdentity;
  /** Current items and their history, by kind then most recently supported. */
  items: ProjectMemoryItem[];
}

export type ProjectMemoryAction = "confirm" | "edit" | "dispute" | "forget" | "resolve" | "reopen";

/** A report a connected agent sent about a project. */
export interface AgentProjectReport {
  id: string;
  clientId: string;
  clientName: string;
  projectKey: string;
  /** Current project name, when the project still exists. */
  projectName?: string;
  receivedAt: number;
  summary?: string;
  completed: string[];
  decisions: string[];
  openItems: string[];
  resolved: string[];
  constraints: string[];
}
