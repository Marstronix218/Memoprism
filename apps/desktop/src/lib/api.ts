import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { clearResourceCache } from "../hooks/useResource";
import type {
  GraphRevision,
  ScreenContextData,
  InterviewGraph,
  InterviewSession,
  WorkflowDocument,
  ActivityEvent,
  ActivityPreview,
  ContextOverview,
  McpOverview, McpClientKind, McpGrantInput, McpClientSetup, McpDecision, McpAuditFilter, McpAuditEntry,
  BootstrapStatus,
  BrowserProfile,
  CaptureState,
  ChatMode,
  ChatMessage,
  ChatRunResult,
  DashboardData,
  DiagnosticReport,
  ExclusionSpec,
  ModelInfo,
  ModelStatus,
  ProfileData,
  PredictionDashboard,
  PredictionFeedback,
  PredictionHistoryItem,
  PauseRequest,
  ProjectCorrectionKind,
  PurgeCounts,
  RangeKey,
  SettingsData,
  ThreadContext,
  Workflow,
  WorkSearchResult,
} from "../types";
import {
  mockActivity,
  mockContextOverview,
  mockWorkflows,
  mockBrowsers,
  mockDashboard,
  mockModelInfo,
  mockProfile,
  mockPredictionDashboard,
  mockPredictions,
  mockSettings,
  mockSearchWork,
} from "./mockData";

const isTauri = () => "__TAURI_INTERNALS__" in window;
export const isDesktopRuntime = isTauri;

function browserPreview(url: string): ActivityPreview {
  try {
    const parsed = new URL(url);
    const host = parsed.hostname.replace(/^www\./, "").toLowerCase();
    let videoId: string | undefined;
    if (["youtube.com", "m.youtube.com"].includes(host)) {
      videoId = parsed.pathname === "/watch"
        ? parsed.searchParams.get("v") ?? undefined
        : parsed.pathname.match(/^\/(?:shorts|embed|live)\/([^/]+)/)?.[1];
    } else if (host === "youtu.be") {
      videoId = parsed.pathname.split("/").filter(Boolean)[0];
    }
    if (videoId && /^[A-Za-z0-9_-]{6,64}$/.test(videoId)) {
      return { kind: "youtube", url };
    }
  } catch {
    // Invalid preview URLs fall back to a metadata-only resource card.
  }
  return { kind: "link", url };
}

/** Commands that change settings, exclusions or stored data; cached views must not outlive them. */
const INVALIDATING_COMMAND = /^(save_|set_|purge_|remove_|dismiss_|reimport_|review_|refresh_profile$|start_bootstrap$|delete_all_data$)/;

async function call<T>(command: string, args?: Record<string, unknown>, fallback?: T): Promise<T> {
  const invalidates = INVALIDATING_COMMAND.test(command);
  if (invalidates) clearResourceCache(command);
  if (!isTauri()) {
    return fallback === undefined ? (undefined as T) : structuredClone(fallback);
  }
  try {
    return await invoke<T>(command, args);
  } finally {
    // Again after the change lands, so a read that raced it is not kept.
    if (invalidates) clearResourceCache(command);
  }
}

async function discoveryCall<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) throw new Error("Workflow Discovery requires the desktop app. Browser preview cannot save interviews or run the local model.");
  return invoke<T>(command, args);
}

export const api = {
  interviewGraphHistory: (sessionId: string) => discoveryCall<GraphRevision[]>("get_discovery_graph_history", { sessionId }),
  interviewGraph: (sessionId: string, revision?: number) => discoveryCall<InterviewGraph>("get_discovery_graph", { sessionId, revision }),
  deleteDiscovery: (sessionId: string) => discoveryCall<void>("delete_discovery_interview", { sessionId }),
  discoverySessions: () => discoveryCall<InterviewSession[]>("get_discovery_sessions"),
  startDiscovery: (description: string, threadContext?: ThreadContext) => discoveryCall<InterviewSession>("start_discovery_interview", { description, threadContext }),
  advanceDiscovery: (sessionId: string, action: "answer" | "skip" | "end", answer?: string) => discoveryCall<InterviewSession>("advance_discovery_interview", { sessionId, action, answer }),
  setDiscoveryStatus: (sessionId: string, status: "paused" | "active") => discoveryCall<InterviewSession>("set_discovery_interview_status", { sessionId, status }),
  discoveredWorkflows: () => discoveryCall<WorkflowDocument[]>("get_discovered_workflows"),
  saveDiscoveredWorkflow: (workflow: WorkflowDocument) => discoveryCall<WorkflowDocument>("save_discovered_workflow", { workflow }),
  openResource: async (url: string) => {
    if (!isTauri()) {
      const opened = window.open(url, "_blank");
      if (!opened) throw new Error("The browser blocked the new tab.");
      opened.opener = null;
      return;
    }
    await invoke<void>("open_resource", { url });
  },
  openApplication: async (appName: string) => {
    if (!isTauri()) {
      throw new Error("Opening local applications is only available in the desktop app.");
    }
    await invoke<void>("open_application", { appName });
  },
  activityPreview: (url: string) =>
    call<ActivityPreview>("get_activity_preview", { url }, browserPreview(url)),
  activityIcon: (appName: string, url?: string) =>
    call<string | null>("get_activity_icon", { appName, url }, null),
  dashboard: (range: RangeKey) =>
    call<DashboardData>("get_dashboard", { range }, { ...mockDashboard, range }),
  activity: (range: RangeKey, query = "") =>
    call<ActivityEvent[]>("get_activity_history", { range, query }, mockActivity),
  profile: () => call<ProfileData>("get_profile", undefined, mockProfile),
  settings: () => call<SettingsData>("get_settings", undefined, mockSettings),
  predictionsDashboard: () =>
    call<PredictionDashboard>("get_predictions_dashboard", undefined, mockPredictionDashboard),
  predictionHistory: () =>
    call<PredictionHistoryItem[]>("get_prediction_history", undefined, mockPredictions),
  generatePredictions: () =>
    call<PredictionDashboard>("generate_predictions", undefined, {
      ...mockPredictionDashboard,
      enabled: true,
    }),
  recordPredictionFeedback: (predictionId: string, feedback: PredictionFeedback) =>
    call<void>("record_prediction_feedback", { predictionId, feedback }, undefined),
  browserProfiles: () => call<BrowserProfile[]>("get_browser_profiles", undefined, mockBrowsers),
  bootstrapStatus: () =>
    call<BootstrapStatus>(
      "get_bootstrap_status",
      undefined,
      { phase: "not-started", importedEvents: 0, progress: 0, message: "Ready to import browser history." },
    ),
  setCollectionEnabled: (enabled: boolean) =>
    call<SettingsData>("set_collection_enabled", { enabled }, { ...mockSettings, collectionStatus: { ...mockSettings.collectionStatus, enabled } }),
  requestAccessibility: () => call<boolean>("request_accessibility_permission", undefined, false),
  /** With a range, every summary overlapping it; without, the 100 most recent. */
  screenContext: (range?: RangeKey) =>
    call<ScreenContextData>("get_screen_context", range ? { range } : undefined, { enabled: false, accessibilityTrusted: false, modelReady: false, pendingSnapshots: 0, nextSummaryAt: null, segments: [] }),
  /** Local, model-free search over activity, screen summaries and Memory; respects exclusions. */
  searchWork: (query: string) =>
    call<WorkSearchResult>("search_work", { query }, mockSearchWork(query)),
  summarizeScreenContextNow: () => call<number>("summarize_screen_context_now", undefined, 0),
  setBrowserProfiles: (profileIds: string[]) =>
    call<void>("set_browser_profiles", { profileIds }, undefined),
  startBootstrap: () =>
    call<BootstrapStatus>("start_bootstrap", undefined, {
      phase: "complete",
      importedEvents: 0,
      progress: 100,
      message: "Local context is ready.",
    }),
  reimportChromeHistory: () =>
    call<ProfileData>("reimport_chrome_history", undefined, mockProfile),
  refreshProfile: () => call<ProfileData>("refresh_profile", undefined, mockProfile),
  saveCorrection: (label: string, description?: string, id?: string) =>
    call<ProfileData>("save_profile_correction", { id, label, description }, mockProfile),
  saveProjectCorrection: (kind: ProjectCorrectionKind, name: string, target?: string, id?: string) =>
    call<ProfileData>("save_project_correction", { kind, name, target, id }, mockProfile),
  removeCorrection: (id: string) =>
    call<ProfileData>("remove_profile_correction", { id }, mockProfile),
  dismissInference: (id: string) =>
    call<ProfileData>("dismiss_profile_inference", { id }, mockProfile),
  saveProfileSummary: (summary: string) =>
    call<ProfileData>("save_profile_summary", { summary }, { ...mockProfile, summary }),
  modelStatus: () => call<ModelStatus>("get_model_status", undefined, { state: "notInstalled" }),
  modelInfo: () => call<ModelInfo>("get_model_info", undefined, mockModelInfo),
  downloadModel: () => call<ModelInfo>("download_model", undefined, mockModelInfo),
  cancelModelDownload: () => call<ModelInfo>("cancel_model_download", undefined, mockModelInfo),
  deleteModel: () => call<ModelInfo>("delete_model", undefined, mockModelInfo),
  /** Subscribes to live `model-status` events; resolves to an unsubscribe function. */
  onModelStatus: async (handler: (status: ModelStatus) => void): Promise<() => void> => {
    if (!isTauri()) return () => undefined;
    return listen<ModelStatus>("model-status", (event) => handler(event.payload));
  },
  captureState: () =>
    call<CaptureState>("get_capture_state", undefined, { state: "capturing", inExcludedWindow: false, label: "Capturing" }),
  setCapturePause: (duration: PauseRequest) =>
    call<CaptureState>("set_capture_pause", { duration }, duration === "resume"
      ? { state: "capturing", inExcludedWindow: false, label: "Capturing" }
      : { state: "paused", inExcludedWindow: false, label: "Paused (preview)" }),
  /** Subscribes to live `capture-state` events; resolves to an unsubscribe function. */
  onCaptureState: async (handler: (state: CaptureState) => void): Promise<() => void> => {
    if (!isTauri()) return () => undefined;
    return listen<CaptureState>("capture-state", (event) => handler(event.payload));
  },
  previewExclusionPurge: (exclusion?: ExclusionSpec) =>
    call<PurgeCounts>("preview_exclusion_purge", { exclusion }, { activityEvents: 0, derivedItems: 0, total: 0 }),
  purgeExcludedData: (exclusion?: ExclusionSpec) =>
    call<PurgeCounts>("purge_excluded_data", { exclusion }, { activityEvents: 0, derivedItems: 0, total: 0 }),
  recentApps: () => call<string[]>("get_recent_apps", undefined, ["Slack", "Mail", "Visual Studio Code", "Google Chrome"]),
  saveSettings: (settings: Partial<SettingsData>) =>
    call<SettingsData>("save_settings", { settings }, { ...mockSettings, ...settings }),
  dismissRecommendation: (id: string, feedback?: string) =>
    call<void>("dismiss_recommendation", { id, feedback }, undefined),
  diagnosticReport: () => call<DiagnosticReport>("get_diagnostic_report", undefined, { version: "0.1.0", platform: "macos", architecture: "aarch64", periodDays: 30, crashes: 0, usage: null }),
  clearCrashReports: () => call<void>("clear_crash_reports"),
  openFeedback: (report?: DiagnosticReport) => call<void>("open_feedback", { report }),
  recordProductEvent: (eventType: string, threadId?: string) =>
    call<void>("record_product_event", { eventType, threadId }, undefined),
  chat: (messages: ChatMessage[], mode: ChatMode = "optimized", threadContext?: ThreadContext) =>
    call<ChatRunResult>(
      "chat",
      { messages, mode, threadContext },
      {
        message: {
          id: crypto.randomUUID(),
          role: "assistant",
          content:
            "I’m running in browser preview mode, so this is a sample Knov answer. The native app retrieves relevant profile memories and answers with the on-device model.",
          createdAt: new Date().toISOString(),
        },
        retrievedMemories: [
          {
            id: "preview-memory",
            text: "Prefers local-first architecture and explicit privacy boundaries.",
            memoryType: "preference",
            source: "preview",
            createdAt: Math.floor(Date.now() / 1000),
            score: 0.94,
          },
        ],
      },
    ),
  deleteAllData: () => call<void>("delete_all_data", undefined, undefined),

  contextOverview: () => call<ContextOverview>("get_context_overview", undefined, mockContextOverview),
  reviewGoal: (goalId: string, status: "confirmed" | "dismissed" | "completed" | "inferred", title?: string) =>
    call<ContextOverview>("review_goal", { goalId, status, title }, previewGoalReview(goalId, status, title)),
  workflows: () => call<Workflow[]>("get_workflows", undefined, mockWorkflows),
  rescanWorkflows: () => call<Workflow[]>("rescan_workflows", undefined, mockWorkflows),
  reviewWorkflow: (workflowId: string, status: Workflow["status"], title?: string) =>
    call<Workflow>("review_workflow", { workflowId, status, title }, previewWorkflowReview(workflowId, status, title)),

  mcpOverview: () => call<McpOverview>("get_mcp_overview", undefined, { clients: [], pending: [], sharingPaused: false, serverRunning: false }),
  createMcpClient: async (kind: McpClientKind, label: string, grants: McpGrantInput[], clientId?: string) => {
    if (!isTauri()) throw new Error("Connect agents in the Knov desktop app.");
    return invoke<McpClientSetup>("create_mcp_client", { kind, label, grants, clientId });
  },
  rotateMcpClientToken: async (clientId: string) => {
    if (!isTauri()) throw new Error("Rotate agent tokens in the Knov desktop app.");
    return invoke<McpClientSetup>("rotate_mcp_client_token", { clientId });
  },
  revokeMcpClient: (clientId: string) => call<void>("revoke_mcp_client", { clientId }, undefined),
  removeMcpClient: (clientId: string) => call<void>("remove_mcp_client", { clientId }, undefined),
  setMcpGrant: (clientId: string | undefined, input: McpGrantInput) => call<void>("set_mcp_grant", { clientId, input }, undefined),
  revokeMcpGrant: (grantId: string) => call<void>("revoke_mcp_grant", { grantId }, undefined),
  decideMcpRequest: (requestId: string, decision: McpDecision) => call<void>("decide_mcp_request", { requestId, decision }, undefined),
  mcpAudit: (filter: McpAuditFilter) => call<McpAuditEntry[]>("get_mcp_audit", { filter }, []),
  exportMcpAudit: (format: "csv" | "json") => call<string>("export_mcp_audit", { format }),
  setAgentSharingPaused: (paused: boolean) => call<void>("set_agent_sharing_paused", { paused }, undefined),
  onMcpRequest: async (handler: () => void): Promise<() => void> => {
    if (!isTauri()) return () => undefined;
    return listen("mcp://request", handler);
  },

};

/* Browser-preview fallbacks: deterministic sample transitions so the
   preview can demonstrate approval, execution, and rollback states. */

function previewGoalReview(goalId: string, status: string, title?: string): ContextOverview {
  const overview = structuredClone(mockContextOverview);
  const goals = overview.state.goals
    .filter((goal) => !(goal.id === goalId && (status === "dismissed" || status === "completed")))
    .map((goal) => goal.id === goalId
      ? { ...goal, status: status === "confirmed" ? "confirmed" as const : "inferred" as const, title: title || goal.title, confidence: status === "confirmed" ? 1 : goal.confidence }
      : goal);
  overview.state.goals = goals;
  overview.state.goal = goals.find((goal) => goal.id === overview.state.goal?.id) ?? goals[0];
  return overview;
}

function previewWorkflowReview(workflowId: string, status: Workflow["status"], title?: string): Workflow {
  const workflow = structuredClone(mockWorkflows.find((item) => item.id === workflowId) ?? mockWorkflows[0]);
  return { ...workflow, status, title: title?.trim() || workflow.title };
}
