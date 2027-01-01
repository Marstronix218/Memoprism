import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { clearResourceCache } from "../hooks/useResource";
import { FORGET_FACT_EVENT, FORGET_MEMORY_EVENT } from "./privacyEvents";
import type { ImportDraft } from "./projectImport";
import type {
  GraphRevision,
  ScreenContextData,
  InterviewGraph,
  InterviewSession,
  WorkflowDocument,
  ActivityEvent,
  ActivityPreview,
  NowActivity,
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
  DecisionDetails,
  PersonalFactAction,
  PersonalFacts,
  SharedProfile,
  ProfileData,
  PredictionDashboard,
  PredictionFeedback,
  PredictionHistoryItem,
  PauseRequest,
  ProjectCorrectionKind,
  PurgeCounts,
  ActivityRange,
  SettingsData,
  ThreadContext,
  UpdateStatus,
  Workflow,
  ProjectWorkflow,
  WorkSearchResult,
  AgentProjectReport,
  BriefSectionId,
  MemoryKind,
  ProjectBrief,
  ProjectMemory,
  ProjectMemoryAction,
  ProjectMemoryItem,
  ProjectUnderstanding,
  MergePreview,
  ProjectAssociation,
  AssociationKind,
  ProjectContext,
  ProjectContextField,
  ProjectHistoryEntry,
  ProjectRecord,
  ProjectRecordPatch,
  AboutSuggestion,
  ProjectResourceInput,
  ProjectResourcePatch,
  ProjectResourceRecord,
  ProjectAgentAccess,
  DeliverableEdit, ProgressHandoff, ProgressHandoffRequest, ProgressRange, ProgressReport, ProgressReportRequest, ProjectProgressDetail,
  ProjectsProgress, ReviewAnswer, ReviewDecision, ReviewOffer, TaskImportPreview, TaskList, TaskRow, TimeBlock, TimeCorrection,
  AgentContextPreview,
  AgentProfilePreview,
} from "../types";
import {
  previewActivity,
  mockActivity,
  mockContextOverview,
  mockWorkflows,
  mockBrowsers,
  mockDashboard,
  mockModelInfo,
  mockPredictionDashboard,
  mockPredictions,
  mockSettings,
  mockSearchWork,
  mockAgentReports,
  mockProjectBrief,
  mockProjectMemory,
  mockProjectUnderstanding,
  mockProjectIdentity,
  previewAboutSuggestions,
  previewAcceptAboutSuggestion,
  previewAcceptSuggestion,
  previewCreateProject,
  previewDeleteProject,
  previewDismissAboutSuggestion,
  previewGetProject,
  previewIgnoreSuggestion,
  previewListProjects,
  previewMergePreview,
  previewMergeProjects,
  previewProjectContext,
  previewProjectHistory,
  previewProjectNames,
  previewProjectResources,
  previewProjectAssociations,
  previewAddProjectAssociation,
  previewRemoveProjectAssociation,
  previewGetResource,
  previewAddResource,
  previewUpdateResource,
  previewRefreshResource,
  previewRemoveResource,
  previewSaveProjectContext,
  previewSetProjectStatus,
  previewUpdateProject,
} from "./mockData";
import { previewAddDecision, previewAgentProfile, previewConfirmProfileItem, previewFactAction, previewFacts, previewProfile, previewSharedProfile, previewUndo } from "./factsPreview";
import {
  previewAnswerReview, previewCorrectTime, previewEditDeliverable, previewImportTasks, previewProgressHandoff, previewProgressReport, previewProjectProgress,
  previewHideReview, previewOfferReview, previewProjectsProgress, previewRemoveTasks, previewTaskImport, previewUnassignedTime, previewUndoReview, previewUndoTime,
} from "./progressPreview";
import { previewAgentContext, previewDecideAgentRequest, previewProjectAgentAccess, previewSetProjectAgentRead } from "./agentAccessPreview";

const isTauri = () => "__TAURI_INTERNALS__" in window;
export const isDesktopRuntime = isTauri;
const previewUpdateStatus: UpdateStatus = { currentVersion: "0.1.1", available: null };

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
const INVALIDATING_COMMAND = /^(save_|set_|purge_|remove_|dismiss_|reimport_|review_|undo_change$|personal_fact_action$|add_personal_decision$|confirm_profile_item$|refresh_profile$|start_bootstrap$|delete_all_data$|project_memory_action$|add_project_memory$|delete_agent_report$|create_project$|update_project$|delete_project$|accept_project_suggestion$|accept_project_about_suggestion$|ignore_project_suggestion$|merge_projects$|reassign_work_session$|correct_project_time$|edit_project_deliverable$|answer_progress_review$|undo_progress_review$|import_project_tasks$|add_project_association$|add_project_resource$|add_project_import$|update_project_resource$|refresh_project_resource$)/;

/** Commands that change the project registry; open project lists reload after them. */
export const PROJECT_COMMAND = /^(create_project|update_project|delete_project|set_project_status|accept_project_suggestion|ignore_project_suggestion|merge_projects|reassign_work_session|correct_project_time|save_project_user_context|accept_project_about_suggestion|save_project_correction|remove_profile_correction|add_project_association|remove_project_association|add_project_resource|add_project_import|remove_project_resource|undo_change)$/;

async function call<T>(command: string, args?: Record<string, unknown>, fallback?: T): Promise<T> {
  const invalidates = INVALIDATING_COMMAND.test(command);
  // The preview has already made its change.
  if (invalidates) clearResourceCache(command, !isTauri());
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

/**
 * Like `call`, but the browser-preview value is computed only in the preview,
 * so stateful sample stores are never touched (or thrown from) in the desktop app.
 */
async function callPreview<T>(command: string, args: Record<string, unknown> | undefined, preview: () => T): Promise<T> {
  if (isTauri()) return call<T>(command, args);
  return call<T>(command, args, preview());
}

/**
 * For an action that takes something out of view although its command as a
 * whole doesn't: announced like a command of its own, before it runs and after.
 */
async function withdrawing<T>(event: string, applies: boolean, work: () => Promise<T>): Promise<T> {
  if (!applies) return work();
  if (isTauri()) clearResourceCache(event, false);
  try {
    return await work();
  } finally {
    clearResourceCache(event);
  }
}

/** `save_project_user_context` rejects a stale `expectedUpdatedAt` with an error starting "conflict:". */
export function isConflictError(cause: unknown): boolean {
  const message = cause instanceof Error ? cause.message : typeof cause === "string" ? cause : "";
  return /^conflict:/i.test(message.trim());
}

/** In the preview, a registry id stands for its sample project's older name-keyed mocks. */
function previewRef(project: string): string {
  return previewProjectNames(project).find((name) => mockProjectIdentity(name)) ?? project;
}

/** The preview brief, with the registry project's own instructions, about text and picked resources. */
function previewBrief(project: string, sections?: BriefSectionId[], budgetTokens?: number, resourceIds?: string[]): ProjectBrief | null {
  let extras: Parameters<typeof mockProjectBrief>[3];
  try {
    const context = previewProjectContext(project);
    const resources = previewProjectResources(project)
      .filter((resource) => (resourceIds ? resourceIds.includes(resource.id) : resource.pinned))
      .map((resource) => `- ${resource.label} (${resource.kind})${resource.kind === "url" && resource.location ? ` — ${resource.location}` : ""}`);
    extras = { instructions: context.instructions, about: context.about, knowledge: resources };
  } catch {
    // Not a registry id: the plain preview brief.
  }
  return mockProjectBrief(previewRef(project), sections, budgetTokens, extras);
}

/** The preview links a workflow to a project whose name its topic mentions. */
function previewProjectWorkflows(projectId: string): ProjectWorkflow[] {
  const names = previewProjectNames(projectId).map((name) => name.toLowerCase());
  return mockWorkflows
    .filter((workflow) => workflow.status !== "dismissed" && names.some((name) => workflow.stats.thread?.toLowerCase().includes(name)))
    .map((workflow) => ({ ...workflow, projectOccurrences: workflow.evidence.length, recordedOccurrences: workflow.evidence.length }));
}

function previewUnderstanding(project: string): ProjectUnderstanding | null {
  const names = previewProjectNames(project);
  const found = mockProjectUnderstanding(previewRef(project));
  if (!names.length) return found;
  const [name, ...aliases] = names;
  const identity = { id: project, key: name.toLowerCase(), name, aliases };
  if (found) return { ...found, project: identity };
  const basedOn = { sessions: 0, events: 0, files: 0, pages: 0, searches: 0, screenSummaries: 0, memoryItems: 0, agentReports: 0, samples: [] };
  return { project: identity, decisions: [], open: [], stale: [], progress: [], resources: [], uncertainties: [], sessions: [], history: [], basedOn, generatedAt: Math.floor(Date.now() / 1000) };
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
  dashboard: (range: ActivityRange) =>
    call<DashboardData>("get_dashboard", { range }, { ...mockDashboard, range }),
  activity: (range: ActivityRange, query = "") =>
    call<ActivityEvent[]>("get_activity_history", { range, query }, previewActivity(range)),
  nowActivity: (includeRecent: boolean) => callPreview<NowActivity>("get_now_activity", { includeRecent }, () => ({
    lastRecordedAt: Math.floor(Date.parse(mockActivity[0].startedAt) / 1000),
    recent: includeRecent ? [mockActivity[0], mockActivity[1], mockActivity[3]].map((event) => ({
      title: event.pageTitle ?? event.appName,
      appName: event.appName,
      startedAt: event.startedAt,
      source: event.source === "editor" ? "editor_history" : "chrome_history",
      url: event.url,
    })) : [],
  })),
  profile: () => call<ProfileData>("get_profile", undefined, previewProfile()),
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
  openAutomationSettings: () => call<void>("open_automation_settings", undefined, undefined),
  requestAccessibility: () => call<boolean>("request_accessibility_permission", undefined, false),
  /** With a range, every summary overlapping it; without, the 100 most recent. */
  screenContext: (range?: ActivityRange) =>
    call<ScreenContextData>("get_screen_context", range ? { range } : undefined, { enabled: false, accessibilityTrusted: false, modelReady: false, pendingSnapshots: 0, nextSummaryAt: null, segments: [] }),
  /**
   * Local, model-free search over activity, screen summaries and Memory; respects exclusions.
   * With `project` (thread id, name or alias) only that project's memory, sessions and evidence are searched.
   */
  searchWork: (query: string, project?: string) =>
    callPreview<WorkSearchResult>("search_work", { query, project }, () => {
      const result = mockSearchWork(query, project && previewRef(project));
      const name = project ? previewProjectNames(project)[0] : undefined;
      return name ? { ...result, project: name, rangeLabel: result.rangeLabel.replace(/^[^,]+/, name) } : result;
    }),
  /** What Memoprism understands about a project (thread id, name or alias); null for an unknown project. */
  projectUnderstanding: (project: string) =>
    callPreview<ProjectUnderstanding | null>("get_project_understanding", { project }, () => previewUnderstanding(project)),
  /**
   * Markdown brief for a fresh AI session; sections default to all available ones. `resourceIds`, when
   * given, are the attached resources its knowledge section lists (the pinned ones otherwise).
   */
  projectBrief: (project: string, sections?: BriefSectionId[], budgetTokens?: number, resourceIds?: string[]) =>
    callPreview<ProjectBrief | null>("get_project_brief", { project, sections, budgetTokens, resourceIds }, () => previewBrief(project, sections, budgetTokens, resourceIds)),
  /**
   * Confirm, edit (with text), dispute, forget, resolve or reopen a memory item; null once forgotten.
   * A decision also takes `explain` (why, and what was ruled out) and `change` (the new decision, which it returns).
   */
  projectMemoryAction: (itemId: string, action: ProjectMemoryAction, text?: string, details?: DecisionDetails) =>
    // Answers already shown may cite what is forgotten or disputed, or its old wording.
    withdrawing(FORGET_MEMORY_EVENT, action === "forget" || action === "dispute" || action === "change" || action === "edit", () =>
      call<ProjectMemoryItem | null>("project_memory_action", { itemId, action, text, ...details }, previewMemoryAction(itemId, action, text, details))),
  /** A detail left out stays as it is when the decision is already saved; an empty one clears it. */
  addProjectMemory: (project: string, kind: MemoryKind, text: string, details?: Partial<DecisionDetails>) =>
    call<ProjectMemoryItem>("add_project_memory", { project, kind, text, ...details }, previewAddedMemory(project, kind, text, details)),
  /** Project memory including history, for one project or all. */
  projectMemory: (project?: string) =>
    callPreview<ProjectMemory[]>("list_project_memory", { project }, () => {
      if (!project) return mockProjectMemory;
      const ref = previewRef(project).trim().toLowerCase();
      return mockProjectMemory
        .filter((entry) => [entry.project.id, entry.project.name.toLowerCase()].includes(ref))
        .map((entry) => (previewProjectNames(project).length ? { ...entry, project: { ...entry.project, id: project } } : entry));
    }),
  /* Project progress ---------------------------------------------------- */
  /** Time, changes and open questions of every project. For this app only: no agent gets totals across projects. */
  projectsProgress: (range: ProgressRange) =>
    callPreview<ProjectsProgress>("get_projects_progress", { range }, () => previewProjectsProgress(range)),
  projectProgress: (projectId: string, range: ProgressRange) =>
    callPreview<ProjectProgressDetail>("get_project_progress", { projectId, range }, () => previewProjectProgress(projectId, range)),
  unassignedTime: (range: ProgressRange) =>
    callPreview<TimeBlock[]>("get_unassigned_time", { range }, () => previewUnassignedTime(range)),
  /** Returns the id that undoes it. */
  correctProjectTime: (correction: TimeCorrection) =>
    callPreview<string>("correct_project_time", { correction }, () => previewCorrectTime(correction)),
  /** Returns the id that undoes it. */
  editProjectDeliverable: (projectId: string, deliverableId: string, edit: DeliverableEdit) =>
    callPreview<string>("edit_project_deliverable", { projectId, deliverableId, edit }, () => previewEditDeliverable(projectId, deliverableId, edit)),
  answerProgressReview: (candidateId: string, answer: ReviewAnswer) =>
    callPreview<ReviewDecision>("answer_progress_review", { candidateId, answer }, () => previewAnswerReview(candidateId, answer)),
  /** Works after a restart too, unlike `undoChange`. */
  undoProgressReview: (decisionId: string) =>
    callPreview<void>("undo_progress_review", { decisionId }, () => previewUndoReview(decisionId)),
  /** The one question that may be shown unasked now, if any. The app counts how many it offers in a day. */
  offerProgressReview: () => callPreview<ReviewOffer>("offer_progress_review", undefined, previewOfferReview),
  /** "Not now": the question is no longer offered, but stays in the full list and settles nothing. */
  hideProgressReview: (reviewId: string) => callPreview<void>("hide_progress_review", { reviewId }, () => previewHideReview(reviewId)),
  progressReport: (request: ProgressReportRequest) =>
    callPreview<ProgressReport>("get_progress_report", { request }, () => previewProgressReport(request)),
  progressHandoff: (request: ProgressHandoffRequest) =>
    callPreview<ProgressHandoff>("get_progress_handoff", { request }, () => previewProgressHandoff(request)),
  previewTaskImport: (projectId: string, source: string, rows: TaskRow[]) =>
    callPreview<TaskImportPreview>("preview_task_import", { projectId, source, rows }, () => previewTaskImport(projectId, source, rows)),
  importProjectTasks: (projectId: string, source: string, rows: TaskRow[]) =>
    callPreview<TaskList>("import_project_tasks", { projectId, source, rows }, () => previewImportTasks(projectId, source, rows)),
  removeProjectTasks: (projectId: string, source: string) =>
    callPreview<void>("remove_project_tasks", { projectId, source }, () => previewRemoveTasks(projectId, source)),

  /* Project registry ---------------------------------------------------- */
  /** Active and suggested projects, plus archived ones when asked. */
  listProjects: (includeArchived = false) =>
    callPreview<ProjectRecord[]>("list_projects", { includeArchived }, () => previewListProjects(includeArchived)),
  getProject: (projectId: string) => callPreview<ProjectRecord>("get_project", { projectId }, () => previewGetProject(projectId)),
  createProject: (name: string, description?: string) =>
    callPreview<ProjectRecord>("create_project", { name, description }, () => previewCreateProject(name, description)),
  updateProject: (projectId: string, patch: ProjectRecordPatch) =>
    callPreview<ProjectRecord>("update_project", { projectId, patch }, () => previewUpdateProject(projectId, patch)),
  setProjectStatus: (projectId: string, status: "active" | "archived") =>
    callPreview<ProjectRecord>("set_project_status", { projectId, status }, () => previewSetProjectStatus(projectId, status)),
  acceptProjectSuggestion: (projectId: string) =>
    callPreview<ProjectRecord>("accept_project_suggestion", { projectId }, () => previewAcceptSuggestion(projectId)),
  ignoreProjectSuggestion: (projectId: string) =>
    callPreview<void>("ignore_project_suggestion", { projectId }, () => previewIgnoreSuggestion(projectId)),
  /** Raw activity is never deleted; learned memory only with `forgetLearned`. */
  deleteProject: (projectId: string, forgetLearned: boolean) =>
    callPreview<void>("delete_project", { projectId, forgetLearned }, () => previewDeleteProject(projectId)),
  projectUserContext: (projectId: string) =>
    callPreview<ProjectContext>("get_project_user_context", { projectId }, () => previewProjectContext(projectId)),
  /** Rejects with an error starting "conflict:" when `expectedUpdatedAt` is stale; see `isConflictError`. */
  saveProjectUserContext: (projectId: string, patch: Partial<Record<ProjectContextField, string>>, expectedUpdatedAt: number) =>
    callPreview<ProjectContext>("save_project_user_context", { projectId, patch, expectedUpdatedAt }, () => previewSaveProjectContext(projectId, patch, expectedUpdatedAt)),
  /** Text AI apps suggested for the project's `about` and the user hasn't settled: newest first, at most one per app. */
  projectAboutSuggestions: (projectId: string) =>
    callPreview<AboutSuggestion[]>("list_project_about_suggestions", { projectId }, () => previewAboutSuggestions(projectId)),
  /** Saves `text`, as suggested or edited, as the project's `about`. Conflicts like `saveProjectUserContext`; also rejects a suggestion that was replaced or is gone. */
  acceptProjectAboutSuggestion: (projectId: string, suggestionId: string, text: string, expectedUpdatedAt: number) =>
    callPreview<ProjectContext>("accept_project_about_suggestion", { projectId, suggestionId, text, expectedUpdatedAt }, () => previewAcceptAboutSuggestion(projectId, suggestionId, text, expectedUpdatedAt)),
  dismissProjectAboutSuggestion: (projectId: string, suggestionId: string) =>
    callPreview<void>("dismiss_project_about_suggestion", { projectId, suggestionId }, () => previewDismissAboutSuggestion(projectId, suggestionId)),
  previewProjectMerge: (sourceId: string, targetId: string) =>
    callPreview<MergePreview>("preview_project_merge", { sourceId, targetId }, () => previewMergePreview(sourceId, targetId)),
  mergeProjects: (sourceId: string, targetId: string) =>
    callPreview<ProjectRecord>("merge_projects", { sourceId, targetId }, () => previewMergeProjects(sourceId, targetId)),
  /** `projectId: null` leaves the session unassigned. */
  reassignWorkSession: (sessionId: string, projectId: string | null) =>
    call<void>("reassign_work_session", { sessionId, projectId }, undefined),
  /** Newest first; pass the oldest `at` shown as `before` for the next page. */
  projectHistory: (projectId: string, limit: number, before?: number) =>
    callPreview<ProjectHistoryEntry[]>("get_project_history", { projectId, before, limit }, () => previewProjectHistory(projectId, before, limit)),
  listProjectAssociations: (projectId: string) =>
    callPreview<ProjectAssociation[]>("list_project_associations", { projectId }, () => previewProjectAssociations(projectId)),
  addProjectAssociation: (projectId: string, kind: AssociationKind, value: string, mode: "include" | "exclude" = "include") =>
    callPreview<ProjectAssociation>("add_project_association", { projectId, kind, value, mode }, () => previewAddProjectAssociation(projectId, kind, value, mode)),
  removeProjectAssociation: (projectId: string, associationId: string) =>
    callPreview<void>("remove_project_association", { projectId, associationId }, () => previewRemoveProjectAssociation(projectId, associationId)),
  /** Resources the user attached, without their stored text. */
  listProjectResources: (projectId: string) =>
    callPreview<ProjectResourceRecord[]>("list_project_resources", { projectId }, () => previewProjectResources(projectId)),
  /** One resource with its stored text. */
  getProjectResource: (id: string) =>
    callPreview<ProjectResourceRecord>("get_project_resource", { id }, () => previewGetResource(id)),
  /** Previews stay in the dialog until the user confirms what to keep. */
  previewSelectedMail: () => callPreview<ImportDraft>("preview_selected_mail", {}, () => {
    throw new Error("Reading a selection in Mail requires the Mac app.");
  }),
  previewProjectImport: (path: string) => callPreview<string>("preview_project_import", { path }, () => {
    throw new Error("Reading files requires the Mac app. Paste the text instead.");
  }),
  addProjectImport: (projectId: string, label: string, content: string) =>
    callPreview<ProjectResourceRecord>("add_project_import", { projectId, label, content }, () => previewAddResource(projectId, { kind: "text", label, content })),
  /** Private (not shared with agents) until the user shares it. Links are never fetched. */
  addProjectResource: (projectId: string, input: ProjectResourceInput) =>
    callPreview<ProjectResourceRecord>("add_project_resource", { projectId, input }, () => previewAddResource(projectId, input)),
  updateProjectResource: (id: string, patch: ProjectResourcePatch) =>
    // New text replaces the old; answers built on it must go. Pinning or renaming leaves them.
    withdrawing(FORGET_MEMORY_EVENT, patch.content !== undefined, () =>
      callPreview<ProjectResourceRecord>("update_project_resource", { id, patch }, () => previewUpdateResource(id, patch))),
  /** Re-imports a file; a missing file comes back with status "missing". */
  refreshProjectResource: (id: string) =>
    callPreview<ProjectResourceRecord>("refresh_project_resource", { id }, () => previewRefreshResource(id)),
  /** Deletes Memoprism's stored copy only, never the original file. */
  removeProjectResource: (id: string) =>
    callPreview<void>("remove_project_resource", { id }, () => previewRemoveResource(id)),
  /** Every connected agent and what it may do with this project. */
  projectAgentAccess: (projectId: string) =>
    callPreview<ProjectAgentAccess[]>("get_project_agent_access", { projectId }, () => previewProjectAgentAccess(projectId)),
  /** Edits the agent's project list (the same one Agents edits); never grants a rule. */
  setProjectAgentRead: (projectId: string, clientId: string, allowed: boolean) =>
    callPreview<ProjectAgentAccess>("set_project_agent_read", { projectId, clientId, allowed }, () => previewSetProjectAgentRead(projectId, clientId, allowed)),
  /** Exactly what the agent would receive from get_project_context; nothing is sent. */
  previewAgentProjectContext: (projectId: string, clientId: string, task?: string) =>
    callPreview<AgentContextPreview>("preview_agent_project_context", { projectId, clientId, task }, () => previewAgentContext(projectId, clientId, task)),

  agentReports: () => call<AgentProjectReport[]>("list_agent_reports", undefined, mockAgentReports),
  deleteAgentReport: (id: string) => call<boolean>("delete_agent_report", { id }, true),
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
    call<ProfileData>("reimport_chrome_history", undefined, previewProfile()),
  refreshProfile: () => call<ProfileData>("refresh_profile", undefined, previewProfile()),
  saveCorrection: (label: string, description?: string, id?: string) =>
    call<ProfileData>("save_profile_correction", { id, label, description }, previewProfile()),
  saveProjectCorrection: (kind: ProjectCorrectionKind, name: string, target?: string, id?: string) =>
    call<ProfileData>("save_project_correction", { kind, name, target, id }, previewProfile()),
  removeCorrection: (id: string) =>
    call<ProfileData>("remove_profile_correction", { id }, previewProfile()),
  dismissInference: (id: string) =>
    call<ProfileData>("dismiss_profile_inference", { id }, previewProfile()),
  /** Facts about you: suggestions, approved facts, plans to re-check, and local counts. */
  personalFacts: () => callPreview<PersonalFacts>("get_personal_facts", undefined, previewFacts),
  /**
   * Approve (with `text`: approve that wording), edit, reject or delete a fact, or answer "Still true?".
   * `change` replaces a decision with `text`. `details` are the user's reason and what they ruled out.
   */
  personalFactAction: (id: string, action: PersonalFactAction, text?: string, details?: DecisionDetails) =>
    // Answers already shown may rest on what is removed or reworded.
    withdrawing(FORGET_FACT_EVENT, action === "reject" || action === "delete" || action === "no_longer_true" || action === "change" || action === "edit" || (action === "approve" && text !== undefined), () =>
      callPreview<PersonalFacts>("personal_fact_action", { id, action, text, ...details }, () => previewFactAction(id, action, text, details))),
  /** Every approved fact, decision and note an AI app could read (`clientId`: this one). Nothing is sent. */
  sharedProfile: (clientId?: string) => callPreview<SharedProfile>("preview_shared_profile", { clientId }, previewSharedProfile),
  /** Exactly what the app would get from the profile for a topic; nothing is sent. */
  previewAgentProfile: (clientId: string, topic?: string) =>
    callPreview<AgentProfilePreview>("preview_agent_profile", { clientId, topic }, () => previewAgentProfile(clientId, topic)),
  /** Opens the Mac's own window for choosing a file or folder; null when the user cancels. */
  chooseProjectPath: (folder: boolean) => call<string | null>("choose_project_path", { folder }, folder ? "~/code/sample-project" : "~/Documents/sample-spec.md"),
  /** Takes back a one-click removal, by the `undoId` it returned. */
  undoChange: (undoId: string) => callPreview<void>("undo_change", { undoId }, () => { if (!previewUndoTime(undoId)) previewUndo(undoId); }),
  /** The first time the window is closed, the app asks this page to explain what that does. */
  onCloseNotice: async (handler: () => void): Promise<() => void> => {
    if (!isTauri()) return () => undefined;
    return listen("close-notice", () => handler());
  },
  confirmWindowClose: () => call<void>("confirm_window_close"),
  quitApp: () => call<void>("quit_app"),
  updateStatus: () => call<UpdateStatus>("get_update_status", undefined, previewUpdateStatus),
  checkForUpdates: () => call<UpdateStatus>("check_for_updates", undefined, previewUpdateStatus),
  setUpdateChecks: (enabled: boolean) => call<SettingsData>("set_update_checks", { enabled }, { ...mockSettings, updateChecksEnabled: enabled }),
  updateChecksDisclosed: () => call<void>("update_checks_disclosed"),
  /** Asks again whether that version is still offered, then downloads, verifies and installs it; Memoprism then restarts. */
  installUpdate: (onProgress: (percent: number) => void) =>
    call<void>("install_update", { onProgress: isTauri() ? new Channel(onProgress) : undefined }),
  /** Hears what each automatic check found; resolves to an unsubscribe function. */
  onUpdateStatus: async (handler: (status: UpdateStatus) => void): Promise<() => void> => {
    if (!isTauri()) return () => undefined;
    return listen<UpdateStatus>("update-status", (event) => handler(event.payload));
  },
  /** Stores a decision the user entered themselves. */
  addPersonalDecision: (choice: string, details: DecisionDetails) =>
    callPreview<PersonalFacts>("add_personal_decision", { choice, ...details }, () => previewAddDecision(choice, details)),
  /** Turns something Memoprism inferred (an interest, skill or pattern) into an approved fact. */
  confirmProfileItem: (id: string) =>
    callPreview<ProfileData>("confirm_profile_item", { id }, () => previewConfirmProfileItem(id)),
  saveProfileSummary: (summary: string) =>
    call<ProfileData>("save_profile_summary", { summary }, { ...previewProfile(), summary }),
  modelStatus: () => call<ModelStatus>("get_model_status", undefined, { state: "notInstalled" }),
  modelInfo: () => call<ModelInfo>("get_model_info", undefined, mockModelInfo),
  downloadModel: () => call<ModelInfo>("download_model", undefined, mockModelInfo),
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
  /** Where feedback goes; null when this build has no address. */
  feedbackAddress: () => call<string | null>("get_feedback_address", undefined, null),
  openFeedback: (report: DiagnosticReport) => call<void>("open_feedback", { report }),
  recordProductEvent: (eventType: string, threadId?: string) =>
    call<void>("record_product_event", { eventType, threadId }, undefined),
  /** Stops the `chat` started with this `requestId`; the model stops working on it. */
  cancelChat: (requestId: string) => call<void>("cancel_chat", { requestId }),
  /** Has the model read what every question shares, ahead of one. */
  prepareChat: () => call<void>("prepare_chat"),
  /**
   * With `project` (thread id, name or alias) the answer is scoped to that project.
   * `onText` gets the answer piece by piece while it is written; the result is the whole of it.
   */
  chat: (messages: ChatMessage[], mode: ChatMode = "optimized", threadContext?: ThreadContext, project?: string, requestId?: string, onText: (piece: string) => void = () => undefined) =>
    call<ChatRunResult>(
      "chat",
      { messages, mode, threadContext, project, requestId, onText: isTauri() ? new Channel(onText) : undefined },
      {
        message: {
          id: crypto.randomUUID(),
          role: "assistant",
          content:
            "I’m running in browser preview mode, so this is a sample Memoprism answer. The native app retrieves relevant profile memories and answers with the on-device model.",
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
  /** Workflows seen during one project's work sessions (read only; never enables anything). */
  projectWorkflows: (projectId: string) =>
    callPreview<ProjectWorkflow[]>("list_project_workflows", { projectId }, () => previewProjectWorkflows(projectId)),
  rescanWorkflows: () => call<Workflow[]>("rescan_workflows", undefined, mockWorkflows),
  reviewWorkflow: (workflowId: string, status: Workflow["status"], title?: string) =>
    call<Workflow>("review_workflow", { workflowId, status, title }, previewWorkflowReview(workflowId, status, title)),

  mcpOverview: () => call<McpOverview>("get_mcp_overview", undefined, { clients: [], pending: [], projects: [], sharingPaused: false, serverRunning: false }),
  createMcpClient: async (kind: McpClientKind, label: string, grants: McpGrantInput[], clientId?: string) => {
    if (!isTauri()) throw new Error("Connect AI apps in the Memoprism desktop app.");
    return invoke<McpClientSetup>("create_mcp_client", { kind, label, grants, clientId });
  },
  /** Adds the connection to the Claude app's settings file, on the user's press; the rest of the file stays. */
  connectClaudeDesktop: (clientId: string, token: string) => call<void>("connect_claude_desktop", { clientId, token }),
  rotateMcpClientToken: async (clientId: string) => {
    if (!isTauri()) throw new Error("Make a new key in the Memoprism desktop app.");
    return invoke<McpClientSetup>("rotate_mcp_client_token", { clientId });
  },
  revokeMcpClient: (clientId: string) => call<{ undoId?: string } | undefined>("revoke_mcp_client", { clientId }, undefined),
  removeMcpClient: (clientId: string) => call<{ undoId?: string } | undefined>("remove_mcp_client", { clientId }, undefined),
  setMcpGrant: (clientId: string | undefined, input: McpGrantInput) => call<void>("set_mcp_grant", { clientId, input }, undefined),
  /** `null` = every project; `[]` = none; otherwise project keys. */
  setMcpProjectAllowlist: (clientId: string, projects: string[] | null) => call<void>("set_mcp_project_allowlist", { clientId, projects }, undefined),
  revokeMcpGrant: (grantId: string) => call<void>("revoke_mcp_grant", { grantId }, undefined),
  decideMcpRequest: (requestId: string, decision: McpDecision) => callPreview<void>("decide_mcp_request", { requestId, decision }, () => previewDecideAgentRequest(requestId, decision)),
  mcpAudit: (filter: McpAuditFilter) => call<McpAuditEntry[]>("get_mcp_audit", { filter }, []),
  exportMcpAudit: (format: "csv" | "json") => call<string>("export_mcp_audit", { format }),
  setAgentSharingPaused: (paused: boolean) => call<void>("set_agent_sharing_paused", { paused }, undefined),
  onMcpRequest: async (handler: () => void): Promise<() => void> => {
    if (!isTauri()) return () => undefined;
    return listen("mcp://request", handler);
  },
  /** An AI app's suggested description was stored for a project; resolves to an unsubscribe function. */
  onAboutSuggestion: async (handler: (projectId: string) => void): Promise<() => void> => {
    if (!isTauri()) return () => undefined;
    return listen<{ projectId: string }>("mcp://about-suggestion", (event) => handler(event.payload.projectId));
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

function previewMemoryAction(itemId: string, action: ProjectMemoryAction, text?: string, details?: DecisionDetails): ProjectMemoryItem | null {
  const found = mockProjectMemory.flatMap((entry) => entry.items).find((item) => item.id === itemId);
  if (!found || action === "forget") return null;
  const item = structuredClone(found);
  if (action === "dispute") return { ...item, status: "disputed" };
  const confirmed = { ...item, provenance: "user_confirmed" as const, certainty: "high" as const, sourceAgent: null, sourceAgentName: null };
  if (action === "edit") return { ...confirmed, text: text?.trim() || item.text, userEdited: true };
  const why = { reason: details?.reason || null, ruledOut: details?.ruledOut || null };
  if (action === "explain") return { ...confirmed, ...why };
  if (action === "change") return { ...confirmed, ...why, id: `${item.id}-new`, text: text?.trim() || item.text, reasoning: null };
  if (action === "resolve") return { ...confirmed, status: "resolved", resolvedBy: null };
  if (action === "reopen") return { ...confirmed, status: item.kind === "blocker" || item.kind === "open_question" ? "open" : "current" };
  return confirmed;
}

function previewAddedMemory(project: string, kind: MemoryKind, text: string, details?: Partial<DecisionDetails>): ProjectMemoryItem {
  const at = Math.floor(Date.now() / 1000);
  const status = kind === "blocker" || kind === "open_question" ? "open" : ["completed", "finding", "fact"].includes(kind) ? "recorded" : "current";
  return {
    id: `preview-${at}`, projectKey: project.trim().toLowerCase(), kind, text: text.trim(), provenance: "user_confirmed", status, certainty: "high",
    reasoning: null, sourceAgent: null, sourceAgentName: null, supersededBy: null, resolvedBy: null, conflictsWith: null,
    reason: details?.reason || null, ruledOut: details?.ruledOut || null, changedAt: null,
    createdAt: at, lastSupportedAt: at, updatedAt: at, userEdited: false, evidence: [],
  };
}
