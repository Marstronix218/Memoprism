export type RangeKey = "today" | "7d" | "30d";
/** One local calendar day, `day:YYYY-MM-DD`. */
export type DayRange = `day:${string}`;
export type ActivityRange = RangeKey | DayRange;

/** Only the fields displayed on Now. URLs with a query or fragment stay in Activity. */
export interface RecentWorkItem {
  title: string;
  appName: string;
  startedAt: string;
  source: "app_focus" | "chrome_history" | "chrome_extension" | "editor_history" | "git_commit";
  domain?: string;
  url?: string;
}

export interface NowActivity {
  lastRecordedAt: number | null;
  recent: RecentWorkItem[];
}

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
  /** Takes back the removal this follows, for a short time. */
  undoId?: string;
}

export type PersonalFactCategory = "interest" | "preference" | "plan" | "skill" | "routine" | "decision";
/** `expired` is a confirmed plan without recent activity: no longer shared until the user answers "Still true?". `replaced` is a decision the user has changed: kept as history, never shared. */
export type PersonalFactStatus = "suggested" | "confirmed" | "expired" | "replaced";
export type PersonalFactAction = "approve" | "edit" | "change" | "reject" | "delete" | "still_true" | "no_longer_true";

/** What only the user can say about a choice. An empty text clears the field. */
export interface DecisionDetails {
  reason: string;
  ruledOut: string;
  /** A plan's last day, "YYYY-MM-DD", or empty for none; left out for anything else. */
  endsOn?: string;
}

/** One activity event a fact cites. Times are Unix seconds. */
export interface PersonalFactEvidence {
  eventId: number;
  at: number;
  source: "app" | "page" | "search";
  app: string;
  title: string | null;
  site: string | null;
}

export interface PersonalFact {
  id: string;
  text: string;
  category: PersonalFactCategory;
  status: PersonalFactStatus;
  confidence: "low" | "medium" | "high";
  firstSupportedAt: number;
  lastSupportedAt: number;
  confirmedAt: number | null;
  userEdited: boolean;
  evidence: PersonalFactEvidence[];
  /** Cited activity passed its 30-day retention and was deleted. */
  evidenceExpired: boolean;
  /** Cited activity is still stored, but current exclusions hide it. */
  evidenceHidden: boolean;
  /** Agents allowed to read the profile can see it (false when it names an excluded app). */
  shared: boolean;
  /** Why the user chose this and what they decided against, in their words. Never inferred. */
  reason: string | null;
  ruledOut: string | null;
  /** When the user replaced this decision with another. */
  replacedAt: number | null;
  /** A plan's last day, "YYYY-MM-DD", when the user gave one. Sharing stops the day after. */
  endsOn: string | null;
  /** That day has passed. */
  ended: boolean;
}

/** Why a model suggestion was dropped before the user saw it. */
export type PersonalFactDropReason = "evidence" | "relevance" | "sensitive" | "duplicate" | "limit" | "wording";

export interface PersonalFacts {
  suggested: PersonalFact[];
  confirmed: PersonalFact[];
  /** Plans that ended and approved facts that went quiet, waiting for "Still true?". */
  needsReview: PersonalFact[];
  /** Decisions the user has changed, newest first. Never shared. */
  earlier: PersonalFact[];
  counts: { approvedUnchanged: number; approvedEdited: number; rejected: number };
  dropped: Record<PersonalFactDropReason, number>;
  /** Takes back the No this follows, for a short time. */
  undoId?: string;
}

/** A fact or decision as an AI app with the Profile permission could read it. */
export interface SharedProfileFact {
  text: string;
  category: PersonalFactCategory;
  reason: string | null;
  ruledOut: string | null;
}

export interface SharedProfile {
  facts: SharedProfileFact[];
  notes: string[];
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
  /** The signed-in account's email, when the browser lists one */
  account?: string | null;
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
  /** Look for a new version by itself, shortly after opening and about once a day. */
  updateChecksEnabled?: boolean;
  launchAtLogin: boolean;
  selectedBrowserProfileIds: string[];
  excludedApps: string[];
  excludedDomains: string[];
  excludedTimeWindows: TimeWindow[];
  captureState?: CaptureState;
  collectionStatus: CollectionStatus;
}

export interface UpdateStatus {
  currentVersion: string;
  available: { version: string; notes: string | null } | null;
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
  matchScore?: number | null;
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
  providerTop1Accuracy?: number | null;
  baselineTop1Accuracy?: number | null;
  workflowTop1Accuracy?: number | null;
  highConfidenceAccuracy?: number | null;
  userPositiveFeedbackRate?: number | null;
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
  /** The address behind each stand-in ("email-address-3") in `content`. Kept apart, because `content` goes back to the model with a follow-up. */
  addresses?: Record<string, string>;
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

/** A workflow linked to a project: most of its recorded occurrences happened in the project's work sessions. */
export interface ProjectWorkflow extends Workflow {
  /** Recorded occurrences that overlap one of the project's sessions. */
  projectOccurrences: number;
  /** Occurrences recorded for the workflow (its evidence). */
  recordedOccurrences: number;
}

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
  /** The name it had when the user approved it; a different one needs approval again. */
  approvedName?: string;
  lastSeenAt?: number;
  grants: McpGrant[];
  /** Project keys this agent may see; null/absent = every project. */
  projectAllowlist?: string[] | null;
  /** The connection whose key it uses, when it has none of its own. */
  sharesKeyWith?: string | null;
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
  /** Puts back the key this one replaced, for a short time. */
  undoId?: string;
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
  /** What it got, as counts by kind; absent when it got nothing or the entry is older. */
  details?: { kinds: Record<string, number>; projects: string[] };
  projectNames?: string[];
  /** Projects involved that no longer exist. */
  projectsGone?: number;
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
/** One thing Memoprism saw that matches a question; `kind` says where it came from. */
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
  /** Activity only: the `ActivityEvent.id` this was last seen in. */
  eventId?: string;
}

export interface WorkSearchResult {
  query: string;
  /** Plain-language range searched, e.g. "yesterday", "the last 30 days". */
  rangeLabel: string;
  terms: string[];
  hits: WorkSearchHit[];
  /** The question named a time and no topic: the hits are what that time held. */
  wholePeriod?: boolean;
  /** Activity from the time asked about has been deleted: `all` of it, or only its beginning. */
  deleted?: { all: boolean; note: string };
  /** Set when the search was limited to one project (its current name). */
  project?: string;
}

/* Project understanding (Rust `intelligence::understanding`) --------------- */
/* Timestamps in this block are Unix seconds. */

export type MemoryKind =
  | "objective" | "decision" | "blocker" | "open_question" | "completed"
  | "finding" | "constraint" | "preference" | "fact";
/** observed: seen in activity; inferred: Memoprism's validated guess; user_confirmed: from the user; agent_reported: from a connected agent. */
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
  /** Inferred only: when the session it describes started. */
  at?: number;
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
  /** The user's own reason for a decision, and what they ruled out. */
  reason?: string;
  ruledOut?: string;
  sourceAgentName?: string;
  conflictsWith?: string;
  createdAt: number;
  lastSupportedAt: number;
  updatedAt: number;
  /** Short labels of supporting evidence (app only). */
  evidence?: string[];
  /** Supporting activity that current exclusions allow, to open in Activity (app only). */
  sources?: EvidenceSource[];
}

export interface EvidenceSource {
  label: string;
  at: number;
}

export interface ProjectProgressItem {
  text: string;
  at: number;
  provenance: MemoryProvenance;
  sourceAgentName?: string;
  itemId?: string;
  sessionId?: string;
  sources?: EvidenceSource[];
}

export interface ProjectResource {
  kind: "file" | "doc" | "site" | "window";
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
  windows?: string[];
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

/** The last thing worked on that is worth going back to: what was seen, never what it was for. Mirrors `intelligence::artifact`. */
export interface LastArtifact {
  label: string;
  app: string;
  at: number;
  /** `edited` only for a recorded save or commit. */
  verb: "viewed" | "edited";
  /** Only a recorded page that may be opened again. */
  url: string | null;
  /** Whether `app` may be opened by name. */
  canOpenApp: boolean;
}

/** What Memoprism understands about one project; absent parts have no supporting data. */
export interface ProjectUnderstanding {
  project: ProjectIdentity;
  lastActiveAt?: number;
  /** From everything retained, whatever period is on screen. */
  lastArtifact?: LastArtifact | null;
  /** Deterministic recap of the last meaningful session. */
  recap?: UnderstandingStatement;
  /** Validated model narrative; always inferred. */
  narrative?: UnderstandingStatement;
  /** Only one the user wrote or confirmed. */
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
  | "project" | "instructions" | "about" | "knowledge" | "objective" | "current_work" | "recent_progress"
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
  /** When the activity happened; only for events and screen summaries current exclusions allow. */
  at?: number | null;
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
  /** The user's own reason for a decision, and what they ruled out. */
  reason?: string | null;
  ruledOut?: string | null;
  /** When the user changed their mind about it; kept in the app, never sent to an AI app. */
  changedAt?: number | null;
  /** An earlier guess at an objective or open item. Kept only so it can be deleted; never shown as current. */
  retired?: boolean;
  evidence: MemoryEvidenceRef[];
}

export interface ProjectMemory {
  project: ProjectIdentity;
  /** Current items and their history, by kind then most recently supported. */
  items: ProjectMemoryItem[];
}

export type ProjectMemoryAction = "confirm" | "edit" | "dispute" | "forget" | "resolve" | "reopen" | "change" | "explain";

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

/* Project registry (Rust `project_registry`) -------------------------------- */
/* Shared contract: docs/project-workspaces-progress.md. Timestamps are Unix seconds. */

export type ProjectStatus = "active" | "archived" | "suggested";

export interface ProjectRecord {
  /** Stable id (`prj_…`); survives renames. */
  id: string;
  name: string;
  description: string;
  color?: string;
  status: ProjectStatus;
  origin: "user" | "discovered" | "migrated";
  pinned: boolean;
  aliases: string[];
  createdAt: number;
  updatedAt: number;
  archivedAt?: number;
  /** From work sessions. */
  lastActiveAt?: number;
  /** Most recent meaningful session headline. */
  latestHeadline?: string;
  /** Only for suggested projects. */
  suggestionReason?: string;
  /** Only for suggested projects: the active project this looks like another spelling of. */
  variantOf?: { id: string; name: string };
}

/** What the user wrote about a project; never passes through the model. */
export interface ProjectContext {
  projectId: string;
  /** Long-form Markdown. */
  about: string;
  objective: string;
  /** One the user confirmed in memory, in force while `objective` is empty. */
  confirmedObjective?: string;
  /** Markdown, delivered to agents as user-authored project instructions. */
  instructions: string;
  /** Optimistic concurrency token for `save_project_user_context`. */
  updatedAt: number;
}

export type ProjectContextField = "about" | "objective" | "instructions";

/** Text an AI app suggested for a project's `about`. A draft: nothing uses it until the user accepts it. */
export interface AboutSuggestion {
  id: string;
  clientName: string;
  /** Markdown from outside Memoprism. */
  text: string;
  /** Unix seconds. */
  createdAt: number;
}

export interface ProjectRecordPatch {
  name?: string;
  description?: string;
  color?: string;
  pinned?: boolean;
}

export type ResourceKind = "note" | "text" | "file" | "folder" | "url";

/**
 * A resource the user attached to a project (contract name `ProjectResource`;
 * renamed here because `ProjectResource` is the understanding's observed resource).
 */
export interface ProjectResourceRecord {
  id: string;
  projectId: string;
  kind: ResourceKind;
  label: string;
  /** Path or URL (never for note/text). */
  location?: string;
  /** imported = text copy stored locally. */
  mode: "reference" | "imported";
  status: "ready" | "missing" | "unsupported" | "tooLarge" | "error";
  error?: string;
  pinned: boolean;
  sharedWithAgents: boolean;
  byteSize?: number;
  preview?: string;
  /** Only from get. */
  content?: string;
  createdAt: number;
  updatedAt: number;
  refreshedAt?: number;
}

/** What `add_project_resource` takes: typed text, or a path or URL to attach. */
export type ProjectResourceInput =
  | { kind: "note" | "text"; label?: string; content: string }
  | { kind: "file" | "folder"; path: string; label?: string }
  | { kind: "url"; url: string; label?: string };

export interface ProjectResourcePatch {
  label?: string;
  pinned?: boolean;
  sharedWithAgents?: boolean;
  /** Notes and pasted text only. */
  content?: string;
}

export type AssociationKind = "folder" | "repository" | "domain" | "urlPrefix";

export interface ProjectAssociation {
  id: string;
  projectId: string;
  kind: AssociationKind;
  value: string;
  mode: "include" | "exclude";
  createdAt: number;
}

export interface MergePreview {
  source: ProjectRecord;
  target: ProjectRecord;
  names: string[];
  sessions: number;
  memoryItems: number;
  resources: number;
  agentReports: number;
  conflicts: { field: "objective" | "instructions" | "about"; source: string; target: string }[];
  agentsGainingAccess: { clientId: string; label: string }[];
  agentsLosingAccess: { clientId: string; label: string }[];
}

export type ProjectHistoryKind =
  | "session" | "decision" | "completed" | "objective" | "blocker" | "resolved"
  | "agentReport" | "resource" | "created" | "renamed" | "archived" | "restored"
  | "merged" | "contextEdited";

export interface ProjectHistoryEntry {
  id: string;
  at: number;
  kind: ProjectHistoryKind;
  title: string;
  detail?: string;
  provenance?: string;
  /** The AI app that reported it, when one did. */
  agentName?: string;
  sessionId?: string;
  itemId?: string;
}

export interface ProjectAgentAccess {
  clientId: string;
  label: string;
  kind: string;
  status: "pending" | "approved" | "revoked";
  /** approved + `projects` grant + allowlist covers project. */
  canRead: boolean;
  /** canRead + active `project_updates` grant. */
  canReport: boolean;
  allowlist: "all" | "listed" | "notListed";
  /** Last `get_project_context` or `report_project_update` call about this project. */
  lastRequestedAt?: number;
  /** Why the agent can't read; `needsPermission` = a rule is missing (managed on Agents). */
  readBlockedBy?: "notApproved" | "sharingPaused" | "archived" | "notActive" | "notListed" | "needsPermission";
  /** Why the agent can't report while it can read: no `project_updates` rule. */
  reportBlockedBy?: "needsPermission";
  /** Widest range the agent may read without asking. */
  maxRange?: McpRange;
  /** This agent's approval requests waiting for you. */
  pendingRequests: McpRequest[];
}

/** What a connected app would get from the profile for a topic. */
export interface AgentProfilePreview {
  clientId: string;
  allowed: boolean;
  reason?: string;
  text: string;
}

export interface AgentContextPreview {
  clientId: string;
  projectId: string;
  allowed: boolean;
  reason?: string;
  range: string;
  budgetTokens: number;
  text: string;
  included: string[];
  excluded: string[];
}

/* Project progress ---------------------------------------------------------
 * Mirrors src-tauri/src/progress. Durations are whole seconds, moments Unix
 * seconds. Both breakdowns of a project sum to its `seconds`. */

export type ProgressRange = "today" | "7d" | "30d";
export type WorkType = "design" | "development" | "research" | "planning" | "writing" | "communication" | "unclassified";
/** Who says so. Only `user_confirmed` is something the user approved. */
export type FactSource = "observed" | "external" | "task_list" | "agent_reported" | "inferred" | "user_confirmed";

export interface ProgressPeriod {
  range: ProgressRange;
  start: number;
  /** Now: today is always partial. */
  end: number;
  previousStart: number;
  /** The same local time of day as `end`, one range earlier. */
  previousEnd: number;
}

export interface ProgressCoverage {
  recordedSince: number | null;
  collectionEnabled: boolean;
  pausedSeconds: number;
  previousPausedSeconds: number;
  /** First second of each earlier local day of the period with nothing recorded. */
  emptyDays: number[];
  /** `unavailable`: never show a difference. */
  comparison: "full" | "partial" | "unavailable";
  comparisonNote: string | null;
  /** Window titles are missing: Accessibility permission is likely off. */
  titlesMissing: boolean;
  /** Browsers whose recent windows mostly have no title: Automation permission is likely off. */
  untitledBrowsers: string[];
}

export interface ProgressFact {
  text: string;
  source: FactSource;
  sourceLabel: string;
  at: number;
  evidence: EvidenceSource[];
  itemId?: string;
}

export type ProjectStateKind = "review_needed" | "blocked" | "waiting" | "testing" | "in_progress" | "open_items" | "recorded" | "no_activity";

export interface ProjectWorkState {
  kind: ProjectStateKind;
  label: string;
  detail: string | null;
  source: FactSource | null;
  sourceLabel: string | null;
  at: number | null;
}

export interface ProgressOpenItem {
  /** `item:<memory id>` or `task:<task id>`. */
  id: string;
  text: string;
  kind: "blocker" | "question" | "waiting" | "testing" | "task";
  source: FactSource;
  sourceLabel: string;
  at: number;
  /** YYYY-MM-DD from a task list. */
  dueOn: string | null;
  overdue: boolean;
  /** Ids of the same thing in another list or in memory. */
  also: string[];
}

export interface WorkTypeTime {
  workType: WorkType;
  seconds: number;
  previousSeconds: number;
}

export interface DeliverableRow {
  /** null is "Other project work". */
  id: string | null;
  name: string;
  seconds: number;
  previousSeconds: number;
  renamed: boolean;
  /** Why this is a deliverable. */
  why: string[];
  /** Apps its time in the period was recorded in, most time first. */
  apps: string[];
  /** Different versions ("v2", "v3") seen in the period; 0 when titles name none. */
  versions: number;
  lastAt: number | null;
  change: ProgressFact | null;
  openIssue: ProgressOpenItem | null;
}

export interface ProjectProgressRow {
  projectId: string;
  name: string;
  lifecycle: ProjectStatus;
  seconds: number;
  previousSeconds: number;
  workTypes: WorkTypeTime[];
  deliverables: DeliverableRow[];
  lastAt: number | null;
  /** From everything retained, whatever period is on screen. */
  last: LastArtifact | null;
  change: ProgressFact | null;
  state: ProjectWorkState | null;
  next: ProgressOpenItem | null;
  openCount: number;
  milestones: { done: number; total: number; basis: string } | null;
}

export interface ReviewCandidate {
  id: string;
  projectId: string;
  /** `recheck`: newer evidence disagrees with an outcome the user confirmed. */
  kind: "finished" | "recheck";
  question: string;
  /** The outcome a Yes records; editable. */
  text: string;
  why: string;
  source: FactSource;
  at: number;
  evidence: EvidenceSource[];
  /** Open items on the same subject; only `sameTask` ones are preselected. */
  closes: { id: string; text: string; sameTask: boolean }[];
}

/** The one question that may be shown without being asked for, if any. The rest wait in the full list. */
export interface ReviewOffer {
  reviewId: string | null;
}

export type ReviewDecisionKind = "confirmed" | "dismissed" | "still_working";

export interface ReviewAnswer {
  decision: ReviewDecisionKind;
  text?: string;
  close?: string[];
}

export interface ReviewDecision {
  id: string;
  projectId: string;
  decision: ReviewDecisionKind;
  text: string | null;
  decidedAt: number;
}

export interface ProjectsProgress {
  period: ProgressPeriod;
  coverage: ProgressCoverage;
  totals: {
    assignedSeconds: number;
    previousAssignedSeconds: number;
    unassignedSeconds: number;
    previousUnassignedSeconds: number;
    suggestedSeconds: number;
    archivedSeconds: number;
  };
  projects: ProjectProgressRow[];
  reviews: ReviewCandidate[];
  /** Recent answers, each of which can be undone. */
  decisions: ReviewDecision[];
}

export interface TimeBlock {
  id: string;
  /** What a correction of this block names. */
  eventIds: number[];
  start: number;
  end: number;
  seconds: number;
  title: string | null;
  app: string;
  workType: WorkType;
  deliverableId: string | null;
  deliverableName: string | null;
  corrected: boolean;
}

export type TaskState = "open" | "in_progress" | "waiting" | "testing" | "done" | "cancelled" | "unknown";

export interface ProjectTask {
  id: string;
  title: string;
  sourceId: string | null;
  status: string | null;
  state: TaskState;
  dueOn: string | null;
  inLatest: boolean;
  stateSince: number;
}

export interface TaskList {
  projectId: string;
  source: string;
  importedAt: number;
  tasks: ProjectTask[];
}

export interface TaskRow {
  title: string;
  sourceId?: string;
  status?: string;
  due?: string;
  /** For an ambiguous row: the stored task it is, or "" for a new one. */
  sameAs?: string;
}

export interface TaskPreviewRow {
  title: string;
  sourceId: string | null;
  status: string | null;
  state: TaskState;
  dueOn: string | null;
  note: string | null;
  match: "new" | "updated" | "unchanged" | "ambiguous" | "duplicate" | "skipped";
  previousTitle: string | null;
  previousStatus: string | null;
  candidates: { id: string; title: string }[];
}

export interface TaskImportPreview {
  rows: TaskPreviewRow[];
  missing: { id: string; title: string }[];
}

export interface ProjectProgressDetail {
  period: ProgressPeriod;
  coverage: ProgressCoverage;
  project: ProjectProgressRow;
  /** Newest first. */
  blocks: TimeBlock[];
  outcomes: ProgressFact[];
  /** Everything the user confirmed as finished, whatever the range, with a word where something newer disagrees. Newest first. */
  confirmed: ProgressFact[];
  open: ProgressOpenItem[];
  reviews: ReviewCandidate[];
  decisions: ReviewDecision[];
  taskLists: TaskList[];
}

/** A field left out stays as it is. */
export interface TimeCorrection {
  eventIds: number[];
  /** `id: null` is unassigned. */
  project?: { id: string | null };
  /** An existing deliverable, a new `name`, or neither for "Other project work". */
  deliverable?: { id?: string | null; name?: string };
  workType?: WorkType;
}

export type DeliverableEdit =
  | { action: "rename"; name: string }
  | { action: "merge"; targetId: string }
  | { action: "dismiss" };

export type ReportSectionId = "time" | "outcomes" | "questions" | "waiting" | "quiet";

export interface ProgressReportRequest {
  range: ProgressRange;
  projectIds?: string[];
  sections?: ReportSectionId[];
}

export interface ProgressReport {
  period: ProgressPeriod;
  title: string;
  projects: { id: string; name: string; included: boolean }[];
  sections: { id: ReportSectionId; label: string; available: boolean; included: boolean }[];
  lines: { section: ReportSectionId; projectId: string | null; text: string; source: FactSource | null; sourceLabel: string | null; evidence: EvidenceSource[] }[];
  /** Markdown of the included lines. */
  text: string;
}

export interface ProgressHandoffRequest {
  projectId: string;
  range: ProgressRange;
  /** The imported task list is private: only in when the user says so. */
  includeTasks?: boolean;
  includeTime?: boolean;
}

export interface ProgressHandoff {
  projectId: string;
  projectName: string;
  approved: { task: string; change: string; because: ProgressFact }[];
  unconfirmed: ProgressFact[];
  leftOut: string[];
  text: string;
}
