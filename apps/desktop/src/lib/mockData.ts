import type {
  ActivityEvent,
  ContextOverview,
  BrowserProfile,
  DashboardData,
  ModelInfo,
  ProfileData,
  SettingsData,
  PredictionDashboard,
  Workflow,
  WorkflowStep,
  WorkPrediction,
  WorkThread,
  WorkSearchResult,
  AgentProjectReport,
  BriefSectionId,
  ProjectBrief,
  ProjectIdentity,
  ProjectMemory,
  ProjectMemoryItem,
  ProjectUnderstanding,
} from "../types";

const now = Date.now();
const minutesAgo = (minutes: number) => new Date(now - minutes * 60_000).toISOString();
const secondsAgo = (minutes: number) => Math.floor((now - minutes * 60_000) / 1000);

export const mockModelInfo: ModelInfo = {
  name: "Qwen3 4B Instruct 2507 (Q4_K_M)",
  fileName: "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
  sizeBytes: 2_497_281_120,
  license: "Apache-2.0",
  directory: "~/Library/Application Support/com.memoprism.desktop/models",
  partialBytes: 0,
  installed: false,
  runtimeAvailable: true,
  status: { state: "notInstalled" },
};

export const mockActivity: ActivityEvent[] = [
  {
    id: "event-1",
    appName: "Google Chrome",
    pageTitle: "Tauri 2 — Security Capabilities",
    windowTitle: "Tauri 2 — Security Capabilities - Google Chrome",
    url: "https://v2.tauri.app/security/capabilities/",
    browserProfile: "Work",
    startedAt: minutesAgo(12),
    durationSeconds: 1_440,
    topic: "Memoprism implementation",
    source: "chrome",
  },
  {
    id: "event-2-save",
    appName: "Visual Studio Code",
    windowTitle: "Memoprism — apps/desktop/src/App.tsx",
    pageTitle: "apps/desktop/src/App.tsx",
    startedAt: minutesAgo(28),
    durationSeconds: 0,
    topic: "Memoprism implementation",
    source: "editor",
  },
  {
    id: "event-2",
    appName: "Visual Studio Code",
    windowTitle: "Memoprism — App.tsx",
    startedAt: minutesAgo(42),
    durationSeconds: 1_680,
    topic: "Memoprism implementation",
    source: "collector",
  },
  {
    id: "event-3",
    appName: "Notion",
    pageTitle: "Memoprism launch notes",
    url: "https://notion.so/example",
    browserProfile: "Work",
    startedAt: minutesAgo(78),
    durationSeconds: 1_260,
    topic: "Product planning",
    source: "chrome",
  },
  {
    id: "event-4",
    appName: "YouTube",
    pageTitle: "Building native macOS apps with Tauri",
    url: "https://youtube.com/watch?v=example",
    browserProfile: "Personal",
    startedAt: minutesAgo(110),
    durationSeconds: 980,
    topic: "Desktop development",
    source: "history",
  },
];

/** Mirrors the native thread payload for a group of evidence events (newest first). */
export function mockThread(title: string, events: ActivityEvent[], overrides: Partial<WorkThread> = {}): WorkThread {
  const sorted = [...events].sort((a, b) => Date.parse(b.startedAt) - Date.parse(a.startedAt));
  const apps = [...new Set(sorted.map((event) => event.appName))];
  const latest = sorted[0];
  return {
    id: title.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/(^-|-$)/g, ""),
    title,
    summary: sorted.length
      ? `${sorted.length} recent signal${sorted.length === 1 ? "" : "s"} across ${apps.slice(0, 3).join(", ")}.`
      : "Memoprism inferred this project from your profile, but no matching activity was observed recently.",
    nextMove: latest
      ? `Return to ${latest.pageTitle || latest.windowTitle || latest.appName}.`
      : "Review this project in Memory and confirm whether it is still active.",
    status: sorted.length ? "active" : "discovered",
    origin: "topic",
    events: sorted,
    signalCount: sorted.length,
    totalSeconds: sorted
      .filter((event) => event.source !== "history" && event.source !== "editor")
      .reduce((sum, event) => sum + event.durationSeconds, 0),
    editorSaves: sorted.filter((event) => event.source === "editor").length,
    lastActiveAt: latest?.startedAt,
    firstActiveAt: sorted[sorted.length - 1]?.startedAt,
    ...overrides,
  };
}

const continuityRecommendation = {
  title: "Continue the native collector",
  body: "Your recent work moved from product requirements into Tauri security research. The next coherent step is validating the macOS permission bridge.",
};

export const mockDashboard: DashboardData = {
  range: "today",
  trackedSeconds: 21_960,
  focusedSeconds: 16_740,
  activeTopics: [
    { name: "Software development", count: 18 },
    { name: "Planning and notes", count: 8 },
    { name: "Web research", count: 7 },
  ],
  appUsage: [
    { name: "Chrome", seconds: 7_900, percentage: 36, color: "#bdaaff", detail: "42 pages" },
    { name: "VS Code", seconds: 6_140, percentage: 28, color: "#79dbd4", detail: "3 projects" },
    { name: "Notion", seconds: 3_520, percentage: 16, color: "#f5aad9", detail: "8 pages" },
    { name: "Terminal", seconds: 2_420, percentage: 11, color: "#ffc77a", detail: "7 sessions" },
    { name: "Other", seconds: 1_980, percentage: 9, color: "#9393a0" },
  ],
  siteUsage: [
    { name: "github.com", seconds: 4_160, percentage: 31, color: "#bdaaff" },
    { name: "tauri.app", seconds: 2_730, percentage: 20, color: "#79dbd4" },
    { name: "notion.so", seconds: 2_190, percentage: 16, color: "#f5aad9" },
    { name: "youtube.com", seconds: 1_940, percentage: 14, color: "#ffc77a" },
    { name: "Other", seconds: 2_620, percentage: 19, color: "#9393a0" },
  ],
  recentActivity: mockActivity,
  insights: [
    {
      id: "insight-1",
      title: "Native desktop development",
      description: "Your research clustered around Tauri security, macOS permissions, and browser messaging.",
      metric: "18 resources",
      evidence: "Based on active page titles and URLs from the last 7 days.",
    },
    {
      id: "insight-2",
      title: "Focused implementation block",
      description: "Your longest uninterrupted focused session today was in VS Code.",
      metric: "1h 34m",
      evidence: "Foreground-app focus excluding idle and locked time.",
    },
    {
      id: "insight-3",
      title: "Video research",
      description: "Several active video pages were related to local AI and macOS development.",
      metric: "7 video pages",
      evidence: "This counts active pages, not completed videos.",
    },
  ],
  threads: [
    mockThread("Memoprism implementation", mockActivity.slice(0, 3), {
      origin: "project",
      summary: continuityRecommendation.body,
      nextMove: continuityRecommendation.title,
    }),
    mockThread("Product planning", [mockActivity[3]]),
    mockThread("Desktop development", [mockActivity[4]]),
    mockThread("Memoprism website", [], { origin: "project" }),
  ],
  recommendations: [
    {
      id: "recommendation-1",
      kind: "continuity",
      title: "Continue the native collector",
      body: "Your recent work moved from product requirements into Tauri security research. The next coherent step is validating the macOS permission bridge.",
      evidence: "Tauri documentation, Xcode, and the Memoprism repository were your strongest recent cluster.",
      createdAt: minutesAgo(5),
    },
    {
      id: "recommendation-2",
      kind: "behavioral",
      title: "A short reset may help",
      body: "You have been active for a sustained block. Consider stepping away before the next implementation pass.",
      evidence: "1h 34m of continuous foreground activity with no idle period longer than five minutes.",
      createdAt: minutesAgo(5),
    },
  ],
};

export const mockProfile: ProfileData = {
  summary:
    "You are building Memoprism, a memory-efficient personal AI agent. Your recent work is concentrated on local-first architecture, selective memory retrieval, and measurable context reduction.",
  sections: [
    {
      id: "projects",
      title: "Active projects",
      items: [
        {
          id: "project-memoprism",
          label: "Memoprism",
          description: "Apple Silicon macOS alpha using Tauri, React, Rust, SQLite, and local browser-history import.",
          confidence: 0.99,
          provenance: "inferred",
        },
        {
          id: "rename-capture",
          label: "Native capture",
          description: "Renamed from Chrome companion",
          provenance: "user",
          correctionId: "rename-capture",
          correctionKind: "project_rename",
          renamedFrom: "Chrome companion",
          aliases: ["Chrome companion"],
        },
        {
          id: "add-launch",
          label: "Beta launch",
          provenance: "user",
          correctionId: "add-launch",
          correctionKind: "project_add",
          aliases: [],
        },
      ],
      retired: [
        {
          id: "retire-payroll",
          label: "Payroll export",
          provenance: "user",
          correctionId: "retire-payroll",
          correctionKind: "project_retire",
        },
      ],
    },
    {
      id: "skills",
      title: "Skills and tools",
      items: [
        { id: "skill-ts", label: "TypeScript & React", confidence: 0.95, provenance: "inferred" },
        { id: "skill-ai", label: "AI-assisted product development", confidence: 0.88, provenance: "inferred" },
        { id: "skill-product", label: "Product specification", confidence: 0.84, provenance: "observed" },
      ],
    },
    {
      id: "truth",
      title: "Your corrections",
      items: [
        {
          id: "truth-local",
          label: "Memoprism is local-first",
          description: "Raw behavioral history must stay on this Mac.",
          provenance: "user",
        },
      ],
    },
  ],
  updatedAt: minutesAgo(5),
};

export const mockBrowsers: BrowserProfile[] = [
  {
    id: "chrome-default",
    browser: "chrome",
    browserName: "Google Chrome",
    name: "Default",
    path: "~/Library/Application Support/Google/Chrome/Default",
    selected: true,
    support: "required",
    color: "#1a73e8",
  },
  {
    id: "chrome-profile-1",
    browser: "chrome",
    browserName: "Google Chrome",
    name: "Work",
    path: "~/Library/Application Support/Google/Chrome/Profile 1",
    selected: true,
    support: "required",
    color: "#188038",
  },
  {
    id: "brave:Default",
    browser: "brave",
    browserName: "Brave Browser",
    name: "Personal",
    path: "~/Library/Application Support/BraveSoftware/Brave-Browser/Default",
    selected: false,
    support: "required",
    color: "#fb542b",
  },
  {
    id: "firefox:abcd1234.default-release",
    browser: "firefox",
    browserName: "Firefox",
    name: "default-release",
    path: "~/Library/Application Support/Firefox/Profiles/abcd1234.default-release",
    selected: false,
    support: "required",
  },
  {
    id: "safari:Default",
    browser: "safari",
    browserName: "Safari",
    name: "Safari",
    path: "~/Library/Safari",
    selected: false,
    support: "unavailable",
    note: "Allow Memoprism in System Settings → Privacy & Security → Full Disk Access, then reopen Memoprism.",
  },
];

export const mockSettings: SettingsData = {
  behavioralGuidanceEnabled: true,
  predictionExperimentEnabled: false,
  predictionDisplayThreshold: 0.65,
  agentSharingPaused: false,
  labsEnabled: false,
  crashReportingEnabled: false,
  usageReportingEnabled: false,
  launchAtLogin: false,
  selectedBrowserProfileIds: ["chrome-default", "chrome-profile-1"],
  excludedApps: ["1Password"],
  excludedDomains: ["bank.example"],
  excludedTimeWindows: [],
  captureState: { state: "capturing", inExcludedWindow: false, label: "Capturing" },
  collectionStatus: {
    enabled: true,
    accessibilityGranted: false,
    degradedReasons: ["Accessibility permission is not granted."],
  },
};

export const mockPredictions: WorkPrediction[] = [
  {
    id: "prediction-provider-1",
    createdAt: secondsAgo(4),
    source: "provider",
    intent: "Continue validating the Memoprism permission bridge",
    nextAction: "Review the Tauri capability settings and continue the desktop implementation.",
    nextResource: {
      type: "url",
      label: "Tauri security capabilities",
      safeLocator: "https://v2.tauri.app/security/capabilities/",
    },
    threadId: "memoprism-implementation",
    confidence: 0.78,
    horizonMinutes: 20,
    reasoningSummary: "Your recent work stayed in the Memoprism implementation thread and moved between code and Tauri security guidance.",
    evidence: [
      "28 min in Visual Studio Code",
      "Recent Tauri security reference",
      "Same work thread across recent activity",
    ],
    evaluationStatus: "pending",
    expiresAt: secondsAgo(-16),
  },
  {
    id: "prediction-baseline-1",
    createdAt: secondsAgo(4),
    source: "heuristic",
    intent: "Return to Memoprism implementation",
    nextAction: "Resume the most recently active work thread.",
    threadId: "memoprism-implementation",
    confidence: 0.61,
    horizonMinutes: 20,
    reasoningSummary: "This was the most recently active thread.",
    evidence: ["Most recently active thread"],
    evaluationStatus: "pending",
    expiresAt: secondsAgo(-16),
  },
];

export const mockPredictionDashboard: PredictionDashboard = {
  enabled: false,
  predictions: mockPredictions,
  stats: {
    totalPredictions: 18,
    evaluatedPredictions: 14,
    matched: 7,
    partial: 4,
    missed: 3,
    providerTop1Accuracy: 0.64,
    baselineTop1Accuracy: 0.43,
    workflowTop1Accuracy: 0.69,
    highConfidenceAccuracy: 0.71,
    userPositiveFeedbackRate: 0.75,
    calibration: [
      { label: "Below 50%", minConfidence: 0, maxConfidence: 0.5, count: 3, meanConfidence: 0.42, observedAccuracy: 0.33 },
      { label: "50–65%", minConfidence: 0.5, maxConfidence: 0.65, count: 5, meanConfidence: 0.58, observedAccuracy: 0.4 },
      { label: "65–80%", minConfidence: 0.65, maxConfidence: 0.8, count: 4, meanConfidence: 0.72, observedAccuracy: 0.75 },
      { label: "80% and above", minConfidence: 0.8, maxConfidence: 1, count: 2, meanConfidence: 0.86, observedAccuracy: 1 },
    ],
  },
};

/* Autonomous work agent sample data ------------------------------------ */

const githubStep: WorkflowStep = {
  key: "web:github.com",
  kind: "web",
  category: "code-hosting",
  label: "github.com",
  title: "Review on github.com",
  resource: "https://github.com/Marstronix218/Memoprism/issues",
  averageSeconds: 260,
};
const editorStep: WorkflowStep = {
  key: "app:visual studio code",
  kind: "app",
  category: "code",
  label: "Visual Studio Code",
  title: "Edit code in Visual Studio Code",
  resource: "Visual Studio Code",
  averageSeconds: 1_520,
};
const terminalStep: WorkflowStep = {
  key: "app:terminal",
  kind: "app",
  category: "terminal",
  label: "Terminal",
  title: "Run commands in Terminal",
  resource: "Terminal",
  averageSeconds: 310,
};

export const mockWorkflows: Workflow[] = [
  {
    id: "wf-build-test",
    title: "Fix and test desktop issues",
    generatedTitle: "Build and test · Memoprism desktop",
    titleSource: "model",
    summary: "Picks up a GitHub issue, edits the desktop code, then runs the tests.",
    status: "confirmed",
    active: true,
    steps: [githubStep, editorStep, terminalStep, { ...githubStep, averageSeconds: 140 }],
    stats: {
      occurrences: 11,
      distinctDays: 9,
      perWeek: 3.8,
      averageDurationSeconds: 2_460,
      completionRate: 0.79,
      typicalHour: 10,
      thread: "Memoprism desktop",
    },
    evidence: [
      { startedAt: secondsAgo(26 * 60), endedAt: secondsAgo(25 * 60), thread: "Memoprism desktop", details: ["github.com/Marstronix218/Memoprism/issues/43", "Visual Studio Code", "Terminal", "github.com/Marstronix218/Memoprism/pull/44"] },
      { startedAt: secondsAgo(50 * 60), endedAt: secondsAgo(49 * 60), thread: "Memoprism desktop", details: ["github.com/Marstronix218/Memoprism/issues/41", "Visual Studio Code", "Terminal", "github.com/Marstronix218/Memoprism/issues/41"] },
      { startedAt: secondsAgo(74 * 60), endedAt: secondsAgo(73 * 60), thread: "Memoprism desktop", details: ["github.com/Marstronix218/Memoprism/issues/38", "Visual Studio Code", "Terminal", "github.com/Marstronix218/Memoprism/pull/39"] },
    ],
    firstSeenAt: secondsAgo(26 * 24 * 60),
    lastSeenAt: secondsAgo(25 * 60),
    updatedAt: secondsAgo(30),
  },
  {
    id: "wf-research",
    title: "Research loop · Tauri security",
    generatedTitle: "Research loop · Tauri security",
    titleSource: "rule",
    summary: null,
    status: "discovered",
    active: true,
    steps: [
      { key: "search", kind: "search", category: "search", label: "Web search", title: "Search the web", averageSeconds: 40 },
      { key: "web:v2.tauri.app", kind: "web", category: "docs", label: "v2.tauri.app", title: "Read v2.tauri.app", resource: "https://v2.tauri.app/security/capabilities/", averageSeconds: 620 },
      { key: "web:github.com", kind: "web", category: "code-hosting", label: "github.com", title: "Review on github.com", resource: "https://github.com/tauri-apps/tauri/issues", averageSeconds: 300 },
    ],
    stats: { occurrences: 6, distinctDays: 5, perWeek: 2.1, averageDurationSeconds: 1_140, completionRate: 0.55, thread: "Tauri security" },
    evidence: [
      { startedAt: secondsAgo(2 * 24 * 60), endedAt: secondsAgo(2 * 24 * 60 - 18), thread: "Tauri security", details: ["Web search", "v2.tauri.app/security/capabilities", "github.com/tauri-apps/tauri/issues"] },
      { startedAt: secondsAgo(4 * 24 * 60), endedAt: secondsAgo(4 * 24 * 60 - 20), thread: "Tauri security", details: ["Web search", "v2.tauri.app/security/permissions", "github.com/tauri-apps/tauri/discussions"] },
    ],
    firstSeenAt: secondsAgo(18 * 24 * 60),
    lastSeenAt: secondsAgo(2 * 24 * 60),
    updatedAt: secondsAgo(30),
  },
  {
    id: "wf-friday-report",
    title: "Reporting routine",
    generatedTitle: "Reporting routine",
    titleSource: "rule",
    summary: null,
    status: "discovered",
    active: true,
    steps: [
      { key: "web:docs.google.com/spreadsheets", kind: "web", category: "spreadsheet", label: "Google Sheets", title: "Update Google Sheets", resource: "https://docs.google.com/spreadsheets", averageSeconds: 900 },
      { key: "web:notion.so", kind: "web", category: "notes", label: "notion.so", title: "Write in notion.so", resource: "https://notion.so", averageSeconds: 700 },
      { key: "app:slack", kind: "app", category: "communication", label: "Slack", title: "Check Slack", resource: "Slack", averageSeconds: 240 },
    ],
    stats: { occurrences: 4, distinctDays: 4, perWeek: 1, averageDurationSeconds: 1_980, completionRate: 1, typicalWeekday: "Friday", typicalHour: 16 },
    evidence: [
      { startedAt: secondsAgo(7 * 24 * 60), endedAt: secondsAgo(7 * 24 * 60 - 33), details: ["docs.google.com/spreadsheets", "notion.so/weekly", "Slack"] },
    ],
    firstSeenAt: secondsAgo(28 * 24 * 60),
    lastSeenAt: secondsAgo(7 * 24 * 60),
    updatedAt: secondsAgo(30),
  },
  {
    id: "wf-inbox",
    title: "Mail → github.com → Slack",
    generatedTitle: "Mail → github.com → Slack",
    titleSource: "rule",
    summary: null,
    status: "discovered",
    active: true,
    steps: [
      { key: "app:mail", kind: "app", category: "email", label: "Mail", title: "Handle email in Mail", resource: "Mail", averageSeconds: 200 },
      { ...githubStep, averageSeconds: 90 },
      { key: "app:slack", kind: "app", category: "communication", label: "Slack", title: "Check Slack", resource: "Slack", averageSeconds: 120 },
    ],
    stats: { occurrences: 3, distinctDays: 3, perWeek: 0.7, averageDurationSeconds: 410, completionRate: 0.38 },
    evidence: [],
    firstSeenAt: secondsAgo(12 * 24 * 60),
    lastSeenAt: secondsAgo(3 * 24 * 60),
    updatedAt: secondsAgo(30),
  },
];

export const mockContextOverview: ContextOverview = {
  workflowCount: 4,
  state: {
    generatedAt: secondsAgo(0),
    activeThread: "Memoprism desktop",
    goal: {
      id: "goal-memoprism-desktop",
      title: "Ship the Memoprism desktop alpha",
      topic: "Memoprism desktop",
      status: "inferred",
      confidence: 0.83,
      evidence: [
        "Active on 9 of the last 14 days",
        "214 signals, 17h 00m observed, mostly in Visual Studio Code, github.com, Terminal",
        "Work looks like building software",
      ],
      activeDays: 9,
      observedSeconds: 61_200,
      lastActiveAt: secondsAgo(12),
    },
    goals: [
      {
        id: "goal-memoprism-desktop",
        title: "Ship the Memoprism desktop alpha",
        topic: "Memoprism desktop",
        status: "inferred",
        confidence: 0.83,
        evidence: ["Active on 9 of the last 14 days"],
        activeDays: 9,
        observedSeconds: 61_200,
        lastActiveAt: secondsAgo(12),
      },
      {
        id: "goal-tauri-security",
        title: "Research Tauri security",
        topic: "Tauri security",
        status: "inferred",
        confidence: 0.64,
        evidence: ["Active on 4 of the last 14 days"],
        activeDays: 4,
        observedSeconds: 9_400,
        lastActiveAt: secondsAgo(2 * 24 * 60),
      },
    ],
    recentSteps: [
      { label: "github.com", title: "Review on github.com", category: "code-hosting", at: secondsAgo(40), seconds: 240 },
      { label: "Visual Studio Code", title: "Edit code in Visual Studio Code", category: "code", at: secondsAgo(28), seconds: 1_500 },
    ],
    openResources: [
      { label: "github.com/Marstronix218/Memoprism/issues/43", kind: "web", locator: "https://github.com/Marstronix218/Memoprism/issues/43", at: secondsAgo(40) },
      { label: "Visual Studio Code", kind: "app", at: secondsAgo(28) },
    ],
    workflowProgress: {
      workflowId: "wf-build-test",
      title: "Build and test · Memoprism desktop",
      matchedSteps: 2,
      totalSteps: 4,
      nextStep: terminalStep,
      confidence: 0.82,
    },
    unresolved: [
      { kind: "workflow_in_progress", title: "Unfinished: Build and test · Memoprism desktop", detail: "Step 2 of 4 done; next is “Run commands in Terminal”.", at: secondsAgo(0) },
    ],
  },
};

/** Browser-preview stand-in for `search_work`: the same word matching over the sample activity. */
export function mockSearchWork(query: string, project?: string): WorkSearchResult {
  const terms = [...new Set(query.toLowerCase().split(/[^a-z0-9]+/).filter((word) => word.length >= 4))];
  const seen = new Set<string>();
  const hits = mockDashboard.recentActivity
    .filter((event) => {
      const haystack = [event.appName, event.windowTitle, event.pageTitle, event.url, event.searchQuery].join(" ").toLowerCase();
      return terms.some((term) => haystack.includes(term));
    })
    .filter((event) => {
      const key = event.url || event.pageTitle || event.windowTitle || event.appName;
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    })
    .slice(0, 8)
    .map((event) => ({
      kind: "activity" as const,
      title: event.pageTitle || event.windowTitle || event.appName,
      url: event.url,
      appName: event.appName,
      source: event.source,
      lastSeenAt: event.startedAt,
      occurrences: 1,
    }));
  if (project) {
    const identity = mockProjectIdentity(project);
    return { query, rangeLabel: `${identity?.name ?? project}, the last 60 days`, terms, hits: identity ? hits : [], project: identity?.name };
  }
  return { query, rangeLabel: "the last 30 days", terms, hits };
}

/* Project understanding (browser preview) --------------------------------- */

const unixMinutesAgo = (minutes: number) => Math.floor((now - minutes * 60_000) / 1000);
const projectId = (name: string) => name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");

export function mockProjectIdentity(project: string): ProjectIdentity | undefined {
  const wanted = project.trim().toLowerCase();
  const thread = mockDashboard.threads.find((item) => item.origin === "project" && (item.id === wanted || item.title.toLowerCase() === wanted || projectId(item.title) === wanted));
  if (!thread) return undefined;
  const name = thread.title;
  return { id: projectId(name), key: name.toLowerCase(), name, aliases: name === "Memoprism implementation" ? ["Memoprism"] : [] };
}

const mockMemoryItems: ProjectMemoryItem[] = [
  {
    id: "mem-objective", projectKey: "memoprism implementation", kind: "objective", text: "Ship the Memoprism desktop alpha with local-only collection",
    provenance: "user_confirmed", status: "current", certainty: "high", reasoning: null, sourceAgent: null, sourceAgentName: null,
    supersededBy: null, resolvedBy: null, conflictsWith: null, createdAt: unixMinutesAgo(4_320), lastSupportedAt: unixMinutesAgo(60), updatedAt: unixMinutesAgo(60), userEdited: false, evidence: [],
  },
  {
    id: "mem-decision", projectKey: "memoprism implementation", kind: "decision", text: "Use Tauri capabilities instead of a custom permission bridge",
    provenance: "agent_reported", status: "current", certainty: "medium", reasoning: "Capabilities are enforced by the runtime", sourceAgent: "preview-claude-code", sourceAgentName: "Claude Code",
    supersededBy: null, resolvedBy: null, conflictsWith: null, createdAt: unixMinutesAgo(180), lastSupportedAt: unixMinutesAgo(180), updatedAt: unixMinutesAgo(180), userEdited: false,
    evidence: [{ refKind: "agent_report", refId: "report-preview-1", modelDerived: false, label: "Reported by Claude Code" }],
  },
  {
    id: "mem-blocker", projectKey: "memoprism implementation", kind: "blocker", text: "Accessibility permission prompt fails after reinstall",
    provenance: "inferred", status: "open", certainty: "medium", reasoning: null, sourceAgent: null, sourceAgentName: null,
    supersededBy: null, resolvedBy: null, conflictsWith: null, createdAt: unixMinutesAgo(240), lastSupportedAt: unixMinutesAgo(90), updatedAt: unixMinutesAgo(90), userEdited: false,
    evidence: [{ refKind: "event", refId: "2", modelDerived: false, label: "Xcode: MemoprismPermissions.swift" }],
  },
  {
    id: "mem-done", projectKey: "memoprism", kind: "completed", text: "Resolved: collector skips Memoprism's own windows",
    provenance: "agent_reported", status: "recorded", certainty: "medium", reasoning: null, sourceAgent: "preview-claude-code", sourceAgentName: "Claude Code",
    supersededBy: null, resolvedBy: null, conflictsWith: null, createdAt: unixMinutesAgo(1_500), lastSupportedAt: unixMinutesAgo(1_500), updatedAt: unixMinutesAgo(1_500), userEdited: false,
    evidence: [{ refKind: "agent_report", refId: "report-preview-0", modelDerived: false, label: "Reported by Claude Code" }],
  },
  {
    id: "mem-old-decision", projectKey: "memoprism", kind: "decision", text: "Use Electron for the desktop shell",
    provenance: "inferred", status: "superseded", certainty: "low", reasoning: null, sourceAgent: null, sourceAgentName: null,
    supersededBy: "mem-decision", resolvedBy: null, conflictsWith: null, createdAt: unixMinutesAgo(20_000), lastSupportedAt: unixMinutesAgo(20_000), updatedAt: unixMinutesAgo(180), userEdited: false, evidence: [],
  },
];

const item = (memory: ProjectMemoryItem) => ({
  id: memory.id, kind: memory.kind, text: memory.text, provenance: memory.provenance, status: memory.status, certainty: memory.certainty,
  ...(memory.reasoning ? { reasoning: memory.reasoning } : {}),
  ...(memory.sourceAgentName ? { sourceAgentName: memory.sourceAgentName } : {}),
  createdAt: memory.createdAt, lastSupportedAt: memory.lastSupportedAt, updatedAt: memory.updatedAt,
  evidence: memory.evidence.flatMap((ref) => (ref.label ? [ref.label] : [])),
});

const emptyBasis = { sessions: 0, events: 0, files: 0, pages: 0, searches: 0, screenSummaries: 0, memoryItems: 0, agentReports: 0, samples: [] };

export function mockProjectUnderstanding(project: string): ProjectUnderstanding | null {
  const identity = mockProjectIdentity(project);
  if (!identity) return null;
  const generatedAt = unixMinutesAgo(0);
  if (identity.name !== "Memoprism implementation") {
    return { project: identity, decisions: [], open: [], stale: [], progress: [], resources: [], uncertainties: [], sessions: [], history: [], basedOn: emptyBasis, generatedAt };
  }
  const byId = (id: string) => item(mockMemoryItems.find((memory) => memory.id === id)!);
  return {
    project: identity,
    lastActiveAt: unixMinutesAgo(12),
    recap: { text: "Edited collector.rs and permissions.rs while researching Tauri capabilities (v2.tauri.app). 3 work sessions in the last 7 days.", basis: "observed" },
    narrative: { text: "Worked on the macOS permission bridge for the native collector.", basis: "inferred" },
    objective: byId("mem-objective"),
    decisions: [byId("mem-decision")],
    open: [byId("mem-blocker")],
    stale: [],
    progress: [
      { text: "Edited collector.rs and permissions.rs while researching Tauri capabilities (v2.tauri.app).", at: unixMinutesAgo(12), provenance: "observed", sessionId: "session-preview-1" },
      { text: "Resolved: collector skips Memoprism's own windows", at: unixMinutesAgo(1_500), provenance: "agent_reported", sourceAgentName: "Claude Code", itemId: "mem-done" },
    ],
    resources: [
      { kind: "file", label: "collector.rs", detail: "src-tauri/src/collector.rs", count: 6, lastAt: unixMinutesAgo(14) },
      { kind: "file", label: "permissions.rs", detail: "src-tauri/src/permissions.rs", count: 3, lastAt: unixMinutesAgo(20) },
      { kind: "doc", label: "Capabilities | Tauri", detail: "v2.tauri.app", url: "https://v2.tauri.app/security/capabilities/", count: 4, lastAt: unixMinutesAgo(25) },
      { kind: "site", label: "tauri-apps/tauri issues", detail: "github.com", url: "https://github.com/tauri-apps/tauri/issues", count: 2, lastAt: unixMinutesAgo(40) },
    ],
    uncertainties: ["The blocker \"Accessibility permission prompt fails after reinstall\" is inferred from a failing terminal run."],
    sessions: [
      { id: "session-preview-1", startedAt: unixMinutesAgo(75), endedAt: unixMinutesAgo(12), activeSeconds: 3_120, headline: "Edited collector.rs and permissions.rs while researching Tauri capabilities (v2.tauri.app).", narrative: "Worked on the macOS permission bridge for the native collector.", files: ["collector.rs", "permissions.rs"], pages: ["Capabilities | Tauri"], searches: ["tauri capabilities macos"] },
      { id: "session-preview-0", startedAt: unixMinutesAgo(1_560), endedAt: unixMinutesAgo(1_500), activeSeconds: 2_400, headline: "Edited lib.rs and capture.rs in memoprism.", files: ["lib.rs", "capture.rs"], pages: [], searches: [] },
    ],
    history: [byId("mem-old-decision")],
    basedOn: { sessions: 3, events: 48, files: 5, pages: 6, searches: 2, screenSummaries: 1, memoryItems: 5, agentReports: 2, samples: ["Edited collector.rs and permissions.rs while researching Tauri capabilities (v2.tauri.app).", "Edited lib.rs and capture.rs in memoprism."] },
    generatedAt,
  };
}

const MOCK_BRIEF_SECTIONS: { id: BriefSectionId; title: string; markdown: string }[] = [
  { id: "project", title: "Project: Memoprism implementation", markdown: "# Project: Memoprism implementation\n\nPrepared by Memoprism from my local activity (browser preview). Unmarked lines were observed; lines starting [inferred] are Memoprism's guess, [confirmed] came from me, [reported by …] came from a coding agent.\nAlso called: Memoprism." },
  { id: "objective", title: "Objective", markdown: "## Objective\n- [confirmed] Ship the Memoprism desktop alpha with local-only collection" },
  { id: "current_work", title: "Current focus: where I left off", markdown: "## Current focus: where I left off\n- Edited collector.rs and permissions.rs while researching Tauri capabilities (v2.tauri.app). 3 work sessions in the last 7 days.\n- [inferred] Worked on the macOS permission bridge for the native collector." },
  { id: "recent_progress", title: "Recent progress", markdown: "## Recent progress\n- [reported by Claude Code] Resolved: collector skips Memoprism's own windows" },
  { id: "decisions", title: "Decisions and constraints", markdown: "## Decisions and constraints\n- [reported by Claude Code] Use Tauri capabilities instead of a custom permission bridge — because Capabilities are enforced by the runtime" },
  { id: "outstanding", title: "Open items", markdown: "## Open items\n- [inferred] Blocker: Accessibility permission prompt fails after reinstall" },
  { id: "resources", title: "Files and sources", markdown: "## Files and sources\n- src-tauri/src/collector.rs\n- src-tauri/src/permissions.rs\n- Capabilities | Tauri — https://v2.tauri.app/security/capabilities/" },
  { id: "uncertainties", title: "Uncertain or unconfirmed", markdown: "## Uncertain or unconfirmed\n- The blocker \"Accessibility permission prompt fails after reinstall\" is inferred from a failing terminal run." },
];

export function mockProjectBrief(project: string, sections?: BriefSectionId[], budgetTokens = 1_500): ProjectBrief | null {
  const identity = mockProjectIdentity(project);
  if (!identity) return null;
  const rich = identity.name === "Memoprism implementation";
  const all = MOCK_BRIEF_SECTIONS.map((section) => section.id === "project"
    ? { ...section, title: `Project: ${identity.name}`, markdown: section.markdown.replace("Memoprism implementation", identity.name) }
    : section);
  const result = all.map((section) => {
    const available = rich || section.id === "project";
    const included = available && (!sections?.length || sections.includes(section.id));
    return { ...section, available, included };
  });
  const markdown = [...result.filter((section) => section.included).map((section) => section.markdown), "Ask me before assuming decisions or plans that are not listed here."].join("\n\n");
  return { markdown, sections: result, estimatedTokens: Math.ceil(markdown.length / 4), budgetTokens };
}

export const mockProjectMemory: ProjectMemory[] = mockDashboard.threads
  .filter((thread) => thread.origin === "project")
  .map((thread) => {
    const project = mockProjectIdentity(thread.title)!;
    return { project, items: project.name === "Memoprism implementation" ? mockMemoryItems : [] };
  });

export const mockAgentReports: AgentProjectReport[] = [
  {
    id: "report-preview-1", clientId: "preview-claude-code", clientName: "Claude Code", projectKey: "memoprism implementation", projectName: "Memoprism implementation",
    receivedAt: unixMinutesAgo(180), summary: "Moved permission checks to Tauri capabilities.",
    completed: [], decisions: ["Use Tauri capabilities instead of a custom permission bridge"], openItems: [], resolved: [], constraints: [],
  },
  {
    id: "report-preview-0", clientId: "preview-claude-code", clientName: "Claude Code", projectKey: "memoprism", projectName: "Memoprism implementation",
    receivedAt: unixMinutesAgo(1_500), completed: [], decisions: [], openItems: [], resolved: ["collector skips Memoprism's own windows"], constraints: [],
  },
];
