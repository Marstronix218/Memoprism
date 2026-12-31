import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { api } from "./lib/api";
import { mockBrowsers, mockDashboard, mockPredictionDashboard, mockProfile, mockSettings, mockThread } from "./lib/mockData";
import type { ActivityEvent, ChatMessage, ChatRunResult, ProfileData } from "./types";

function clone<T>(value: T): T {
  return structuredClone(value);
}

function chatRun(message: ChatMessage): ChatRunResult {
  return {
    message,
    retrievedMemories: [
      {
        id: "memory-1",
        text: "Privacy is more important than feature count.",
        memoryType: "preference",
        source: "explicit_user",
        createdAt: 1,
        score: 0.95,
      },
    ],
  };
}

function stubApi() {
  sessionStorage.clear();
  localStorage.removeItem("memoprism.selected-thread");
  vi.spyOn(api, "settings").mockResolvedValue(clone(mockSettings));
  vi.spyOn(api, "predictionsDashboard").mockResolvedValue(clone(mockPredictionDashboard));
  vi.spyOn(api, "predictionHistory").mockResolvedValue(clone(mockPredictionDashboard.predictions));
  vi.spyOn(api, "generatePredictions").mockResolvedValue({ ...clone(mockPredictionDashboard), enabled: true });
  vi.spyOn(api, "recordPredictionFeedback").mockResolvedValue(undefined);
  vi.spyOn(api, "openResource").mockResolvedValue(undefined);
  vi.spyOn(api, "openApplication").mockResolvedValue(undefined);
  vi.spyOn(api, "activityIcon").mockResolvedValue(null);
  vi.spyOn(api, "dashboard").mockResolvedValue(clone(mockDashboard));
  vi.spyOn(api, "activity").mockResolvedValue(clone(mockDashboard.recentActivity));
  vi.spyOn(api, "screenContext").mockResolvedValue({ enabled: false, accessibilityTrusted: false, modelReady: false, pendingSnapshots: 0, nextSummaryAt: null, segments: [] });
  vi.spyOn(api, "profile").mockResolvedValue(clone(mockProfile));
  vi.spyOn(api, "browserProfiles").mockResolvedValue(clone(mockBrowsers));
  vi.spyOn(api, "setCollectionEnabled").mockImplementation(async (enabled) => ({
    ...clone(mockSettings),
    collectionStatus: { ...clone(mockSettings.collectionStatus), enabled },
  }));
  vi.spyOn(api, "saveSettings").mockImplementation(async (settings) => ({
    ...clone(mockSettings),
    ...settings,
  }));
  vi.spyOn(api, "setBrowserProfiles").mockResolvedValue(undefined);
  vi.spyOn(api, "reimportChromeHistory").mockResolvedValue(clone(mockProfile));
  vi.spyOn(api, "dismissRecommendation").mockResolvedValue(undefined);
  vi.spyOn(api, "recordProductEvent").mockResolvedValue(undefined);
  vi.spyOn(api, "refreshProfile").mockResolvedValue(clone(mockProfile));
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "notInstalled" });
  // These tests cover Now's local recap; NowPage.test.tsx covers Memoprism's project understanding.
  vi.spyOn(api, "projectUnderstanding").mockResolvedValue(null);
  vi.spyOn(api, "projectBrief").mockResolvedValue(null);
}

async function renderRoute(hash: string) {
  window.location.hash = hash;
  render(<App />);
  await screen.findByText("Memoprism");
}

function editorActivity(): ActivityEvent[] {
  return [
    { id: "editor-1", appName: "Visual Studio Code", pageTitle: "src/App.tsx", windowTitle: "Memoprism — src/App.tsx", startedAt: "2026-08-07T18:00:00.000Z", durationSeconds: 0, topic: "Software development", source: "editor" },
    { id: "editor-2", appName: "Visual Studio Code", pageTitle: "src/App.tsx", windowTitle: "Memoprism — src/App.tsx", startedAt: "2026-08-07T17:45:00.000Z", durationSeconds: 0, topic: "Software development", source: "editor" },
    { id: "editor-3", appName: "Visual Studio Code", pageTitle: "src/App.css", windowTitle: "Memoprism — src/App.css", startedAt: "2026-08-07T17:30:00.000Z", durationSeconds: 0, topic: "Software development", source: "editor" },
  ];
}

describe("application navigation", () => {
  beforeEach(stubApi);

  it("redirects unknown routes to the dashboard", async () => {
    await renderRoute("#/unknown");

    expect(await screen.findByRole("heading", { level: 1, name: "Now" })).toBeInTheDocument();
    expect(window.location.hash).toBe("#/dashboard");
  });

  it("orders the sidebar from Now, the profile and Search, through projects, to what is shared, and keeps Threads, Knowledge and Ask out of it", async () => {
    await renderRoute("#/dashboard");

    const nav = screen.getByRole("navigation", { name: "Primary navigation" });
    const labels = within(nav).getAllByRole("link").map((link) => link.textContent);
    expect(labels).toEqual(["Now", "About you", "Search", "Projects", "AI apps", "Activity", "Settings"]);
  });

  it("maps ⌘ number shortcuts to the on-screen order", async () => {
    await renderRoute("#/dashboard");

    fireEvent.keyDown(window, { key: "2", metaKey: true });
    await waitFor(() => expect(window.location.hash).toBe("#/profile"));
    fireEvent.keyDown(window, { key: "4", metaKey: true });
    await waitFor(() => expect(window.location.hash).toBe("#/projects"));
    fireEvent.keyDown(window, { key: "5", metaKey: true });
    await waitFor(() => expect(window.location.hash).toBe("#/agents"));
    fireEvent.keyDown(window, { key: "7", metaKey: true });
    await waitFor(() => expect(window.location.hash).toBe("#/settings"));
  });


  it("keeps saved interview workflows behind Labs", async () => {
    await renderRoute("#/knowledge");

    expect(await screen.findByText("Labs is off")).toBeInTheDocument();
  });

  it("navigates from the dashboard to activity history", async () => {
    await renderRoute("#/dashboard");

    fireEvent.click(screen.getByRole("link", { name: "Activity" }));

    expect(await screen.findByRole("heading", { name: "Your local timeline" })).toBeInTheDocument();
  });

  it("sends old Threads links to All projects, where unassigned topic work keeps its evidence", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([]);
    await renderRoute("#/threads");

    expect(await screen.findByRole("heading", { level: 1, name: "Projects" })).toBeInTheDocument();
    expect(window.location.hash).toBe("#/projects");
    fireEvent.click(await screen.findByRole("button", { name: /Product planning/ }));
    expect(screen.getByText("Why this thread?")).toBeInTheDocument();
    // Topic threads have no work-session id, so there is nothing to assign yet.
    expect(screen.queryByRole("button", { name: /Assign to project/ })).not.toBeInTheDocument();
  });
});

describe("onboarding", () => {
  beforeEach(stubApi);

  it("completes consent without changing the hook order", async () => {
    localStorage.clear();
    const bootstrap = vi.spyOn(api, "startBootstrap");
    vi.mocked(api.recordProductEvent).mockRejectedValueOnce(new Error("local metrics unavailable"));
    window.location.hash = "";
    render(<App />);

    const profiles = await screen.findAllByRole("checkbox");
    fireEvent.click(profiles[0]);
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    expect(await screen.findByText("Excluded apps, sites and times are never recorded.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    expect(await screen.findByRole("heading", { name: "Create your first project." })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Skip" }));
    expect(await screen.findByRole("heading", { name: /Downloading the local model/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    expect(screen.getByRole("heading", { level: 1, name: "Review your choices" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 2, name: "Connect an AI app." })).toBeInTheDocument();
    expect(screen.queryByLabelText("API key")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Finish setup/ }));

    expect(await screen.findByRole("heading", { level: 1, name: "Now" })).toBeInTheDocument();
    expect(localStorage.getItem("memoprism.setup-complete")).toBe("true");
    expect(vi.mocked(api.setCollectionEnabled).mock.invocationCallOrder[0]).toBeLessThan(bootstrap.mock.invocationCallOrder[0]);
  });
});

describe("dashboard", () => {
  beforeEach(stubApi);

  it("copies only the reviewed text and preserves edits after a clipboard failure", async () => {
    const writeText = vi.fn().mockRejectedValueOnce(new Error("denied")).mockResolvedValue(undefined);
    const previous = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    try {
      await renderRoute("#/dashboard");
      fireEvent.click(await screen.findByRole("button", { name: "Prepare an AI brief for Memoprism" }));
      const field = await screen.findByRole("textbox", { name: "Brief for your AI" });
      expect(writeText).not.toHaveBeenCalled();
      fireEvent.change(field, { target: { value: "Share this only" } });
      fireEvent.click(screen.getByRole("button", { name: "Copy brief" }));
      expect(await screen.findByText(/Couldn't copy automatically/)).toBeInTheDocument();
      expect(field).toHaveValue("Share this only");
      fireEvent.click(screen.getByRole("button", { name: "Copy brief" }));
      expect(await screen.findByText(/On your clipboard/)).toBeInTheDocument();
      expect(writeText).toHaveBeenLastCalledWith("Share this only");
    } finally {
      if (previous) Object.defineProperty(navigator, "clipboard", previous);
      else Reflect.deleteProperty(navigator, "clipboard");
    }
  });

  it("keeps each project's last-active time current while the page stays open", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      await renderRoute("#/dashboard");
      const continuing = (await screen.findByRole("heading", { level: 2, name: "Continue working" })).closest("section")!;
      expect(await within(continuing).findByText("12 minutes ago")).toBeInTheDocument();

      act(() => {
        vi.setSystemTime(Date.now() + 60 * 60_000);
        vi.advanceTimersByTime(60_000);
      });

      expect(within(continuing).getByText("1 hour ago")).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("formats foreground application percentages to one decimal place", async () => {
    vi.mocked(api.dashboard).mockResolvedValue({
      ...clone(mockDashboard),
      appUsage: [
        { name: "Code", seconds: 60, percentage: 58.333333333333336, color: "#58c7ff" },
        { name: "Google Chrome", seconds: 60, percentage: 41.666666666666664, color: "#adff2f" },
        { name: "Other", seconds: 0, percentage: 0, color: "#78828f" },
      ],
      siteUsage: [
        { name: "example.com", seconds: 60, percentage: 66.66666666666667, color: "#58c7ff" },
        { name: "Other", seconds: 30, percentage: 33.333333333333336, color: "#78828f" },
      ],
    });

    await renderRoute("#/activity");
    fireEvent.click(await screen.findByRole("radio", { name: "Attention" }));

    expect(await screen.findByText("58.3%")).toBeInTheDocument();
    expect(screen.getByText("41.7%")).toBeInTheDocument();
    expect(screen.getByText("0.0%")).toBeInTheDocument();
    expect(screen.getByText("66.7%")).toBeInTheDocument();
    expect(screen.getByText("33.3%")).toBeInTheDocument();
  });

  it("shows the attention summary as its own Activity tab without a disclosure toggle", async () => {
    await renderRoute("#/activity");
    const tab = await screen.findByRole("radio", { name: "Attention" });
    expect(screen.queryByText("Attention summary")).not.toBeInTheDocument();
    expect(document.querySelector("details.attention-disclosure")).not.toBeInTheDocument();

    fireEvent.click(tab);

    expect(tab).toBeChecked();
    expect(await screen.findByRole("heading", { name: "Attention summary" })).toBeInTheDocument();
    expect(screen.getByText(/not a productivity score/)).toBeInTheDocument();
    expect(screen.getByText("Application attention")).toBeVisible();
    expect(screen.queryByRole("textbox", { name: "Filter activity" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("radio", { name: "Timeline" }));
    expect(screen.getByRole("textbox", { name: "Filter activity" })).toBeInTheDocument();
  });

  it("keeps the sidebar capture card to one line until expanded, and remembers the choice", async () => {
    await renderRoute("#/dashboard");
    const toggle = await screen.findByRole("button", { name: "Show pause choices" });
    expect(screen.getByRole("status", { name: "Capture status" })).toBeInTheDocument();
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("group", { name: "Pause capture" })).not.toBeInTheDocument();

    fireEvent.click(toggle);

    expect(screen.getByRole("button", { name: "Hide pause choices" })).toHaveAttribute("aria-expanded", "true");
    expect(localStorage.getItem("memoprism.sidebar.capture-expanded")).toBe("true");
    expect(document.querySelector(".capture-options")).toBeInTheDocument();
  });

  it("uses local app placeholders without requesting remote favicons", async () => {
    await renderRoute("#/activity");

    await screen.findByRole("heading", { name: "Your local timeline" });
    await waitFor(() => expect(document.querySelector(".activity-row")).toBeInTheDocument());
    expect(document.querySelector(".activity-row .app-token img")).not.toBeInTheDocument();
    expect(document.querySelector(".activity-row .app-token")?.textContent).toMatch(/[A-Z]/);
  });

  it("keeps the range picker on Attention only and requests a new summary when it changes", async () => {
    const dashboardSpy = vi.mocked(api.dashboard);
    await renderRoute("#/activity");

    await screen.findByRole("button", { name: "Next day" });
    expect(screen.queryByRole("radio", { name: "7 days" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("radio", { name: "Attention" }));
    expect(screen.queryByRole("button", { name: "Next day" })).not.toBeInTheDocument();
    fireEvent.click(await screen.findByRole("radio", { name: "7 days" }));

    await waitFor(() => expect(dashboardSpy).toHaveBeenCalledWith("7d"));
  });

  it("jumps the Activity timeline to one calendar day", async () => {
    const activitySpy = vi.mocked(api.activity);
    const pad = (value: number) => String(value).padStart(2, "0");
    const key = (date: Date) => `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
    const now = new Date();
    const yesterday = key(new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1));
    const twoDaysAgo = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 2);
    await renderRoute("#/activity");

    expect(await screen.findByRole("button", { name: "Next day" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Previous day" }));
    await waitFor(() => expect(activitySpy).toHaveBeenCalledWith(`day:${yesterday}`));
    expect(screen.getByRole("button", { name: /Choose a date/ })).not.toHaveTextContent("Today");

    fireEvent.click(screen.getByRole("button", { name: /Choose a date/ }));
    const calendar = screen.getByRole("dialog", { name: "Choose a date" });
    const cellName = twoDaysAgo.toLocaleDateString(undefined, { dateStyle: "full" });
    if (!within(calendar).queryByRole("gridcell", { name: cellName })) fireEvent.click(within(calendar).getByRole("button", { name: "Previous month" }));
    fireEvent.click(within(calendar).getByRole("gridcell", { name: cellName }));
    await waitFor(() => expect(activitySpy).toHaveBeenCalledWith(`day:${key(twoDaysAgo)}`));
    expect(screen.queryByRole("dialog", { name: "Choose a date" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /Choose a date/ }));
    fireEvent.click(within(screen.getByRole("dialog", { name: "Choose a date" })).getByRole("button", { name: "Today" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Next day" })).toBeDisabled());
    expect(activitySpy).toHaveBeenLastCalledWith("today");
  });

});

describe("activity days and links", () => {
  beforeEach(stubApi);

  const daysAgo = (days: number, hour = 12, minute = 0) => {
    const now = new Date();
    return new Date(now.getFullYear(), now.getMonth(), now.getDate() - days, hour, minute);
  };
  const row = (id: string, at: Date, extra: Partial<ActivityEvent> = {}): ActivityEvent => ({
    id, appName: "Terminal", windowTitle: `Window ${id}`, startedAt: at.toISOString(), durationSeconds: 5, source: "collector", ...extra,
  });
  const range = (date: Date) => `day:${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;

  it("never shows one day's rows under another day, even when answers arrive out of order", async () => {
    const answers = new Map<string, (events: ActivityEvent[]) => void>();
    vi.mocked(api.activity).mockImplementation((wanted) => wanted === "today"
      ? Promise.resolve([row("today", new Date())])
      : new Promise((resolve) => answers.set(wanted, resolve)));
    await renderRoute("#/activity");
    expect(await screen.findByText("Window today")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Previous day" }));
    expect(screen.queryByText("Window today")).not.toBeInTheDocument();
    expect(screen.getByText("Loading…")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Previous day" }));
    await waitFor(() => expect(answers.size).toBe(2));

    await act(async () => answers.get(range(daysAgo(2)))!([row("two", daysAgo(2))]));
    expect(await screen.findByText("Window two")).toBeInTheDocument();
    await act(async () => answers.get(range(daysAgo(1)))!([row("one", daysAgo(1))]));
    expect(screen.getByText("Window two")).toBeInTheDocument();
    expect(screen.queryByText("Window one")).not.toBeInTheDocument();
  });

  it("opens a link on its local day at the nearest row, past the first page, and follows a new link", async () => {
    const scroll = vi.spyOn(Element.prototype, "scrollIntoView");
    const first = daysAgo(3, 23, 0);
    vi.mocked(api.activity).mockImplementation(async (wanted) => wanted === range(first)
      ? Array.from({ length: 250 }, (_, index) => row(`r${index}`, new Date(first.getTime() - index * 60_000)))
      : wanted === range(daysAgo(5)) ? [row("other", daysAgo(5))] : []);
    const at = new Date(first.getTime() - 149 * 60_000 + 1_000);
    await renderRoute(`#/activity?at=${encodeURIComponent(at.toISOString())}`);

    const linked = (await screen.findByText("Window r149")).closest("article")!;
    expect(linked).toHaveAttribute("aria-current", "true");
    expect(screen.getByText("Showing 200 of 250 rows")).toBeInTheDocument();
    await waitFor(() => expect(scroll.mock.contexts).toContain(linked));

    act(() => { window.location.hash = `#/activity?at=${encodeURIComponent(daysAgo(5, 9).toISOString())}`; });
    const next = (await screen.findByText("Window other")).closest("article")!;
    expect(next).toHaveAttribute("aria-current", "true");
    await waitFor(() => expect(scroll.mock.contexts).toContain(next));
    scroll.mockRestore();
  });

  it("opens today, without a highlight, for a link that names no moment", async () => {
    await renderRoute("#/activity?at=not-a-time");
    await waitFor(() => expect(document.querySelector(".activity-row")).toBeInTheDocument());
    expect(api.activity).toHaveBeenLastCalledWith("today");
    expect(document.querySelector("[aria-current='true'].activity-row")).not.toBeInTheDocument();
  });

  it("says what each duration is and never shows seconds as 0m", async () => {
    vi.mocked(api.activity).mockResolvedValue([
      row("short", new Date()),
      row("visit", new Date(Date.now() - 1_000), { source: "history", durationSeconds: 0 }),
    ]);
    await renderRoute("#/activity");
    expect(await screen.findByText("<1m")).toBeInTheDocument();
    expect(screen.getByText("visited")).toBeInTheDocument();
    expect(screen.getByText(/how long a page stayed open, even in the background/)).toBeInTheDocument();
    expect(screen.getByText(/Cards marked Screen context are summaries/)).toBeInTheDocument();
    expect(screen.queryByText(/no reconstructed stories/)).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("radio", { name: "Attention" }));
    expect(await screen.findByText(/Where your time went since midnight today/)).toBeInTheDocument();
  });

  it("doesn't claim everything belongs to a project when no topic is listed", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([]);
    vi.mocked(api.dashboard).mockResolvedValue({ ...clone(mockDashboard), threads: [mockThread("Atlas", [], { origin: "project" })] });
    await renderRoute("#/projects");
    expect(await screen.findByText(/No topic had enough activity in the last 7 days to list here\./)).toBeInTheDocument();
    expect(within(screen.getByRole("region", { name: "Unassigned work" })).queryByRole("radio", { name: "Today" })).not.toBeInTheDocument();
  });
});

describe("suggestions in Activity", () => {
  beforeEach(stubApi);

  async function openAttention() {
    await renderRoute("#/activity");
    fireEvent.click(await screen.findByRole("radio", { name: "Attention" }));
    return screen.findByRole("region", { name: "Suggestions" });
  }

  it("shows patterns alongside recommendations in one suggestions block", async () => {
    const suggestions = await openAttention();

    expect(within(suggestions).getByText("Native desktop development")).toBeInTheDocument();
    expect(within(suggestions).getByText("Next step")).toBeInTheDocument();
    expect(within(suggestions).queryByText(/break|reset/i)).not.toBeInTheDocument();
  });

  it("labels suggestions as inferences and attention as not a productivity score", async () => {
    await openAttention();

    expect(screen.getByText(/Guesses, not conclusions/)).toBeInTheDocument();
    expect(screen.getByText(/not a productivity score/)).toBeInTheDocument();
  });

  it("puts the attention charts above suggestions", async () => {
    const suggestions = await openAttention();

    const charts = screen.getByText("Application attention");
    expect(Boolean(charts.compareDocumentPosition(suggestions) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
  });

  it("keeps suggestions off Now", async () => {
    await renderRoute("#/dashboard");
    await screen.findByRole("heading", { level: 2, name: "Continue working" });

    expect(screen.queryByRole("region", { name: "Suggestions" })).not.toBeInTheDocument();
    expect(screen.queryByText("Continue the native collector")).not.toBeInTheDocument();
  });

  it("shows recommendation evidence and records irrelevant guidance", async () => {
    await openAttention();

    expect(screen.getByText("Continue the native collector")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Not relevant" }));

    await waitFor(() => {
      expect(api.dismissRecommendation).toHaveBeenCalledWith(
        "recommendation-1",
        "not-relevant",
      );
    });
    expect(screen.queryByText("Continue the native collector")).not.toBeInTheDocument();
  });

  it("shows recommendations before enough activity exists to form a thread", async () => {
    vi.mocked(api.dashboard).mockResolvedValue({
      ...clone(mockDashboard),
      activeTopics: [],
      recentActivity: [],
      threads: [],
    });

    await openAttention();

    expect(screen.getByText("Continue the native collector")).toBeInTheDocument();
  });

  it("keeps a recommendation visible when local dismissal fails", async () => {
    vi.mocked(api.dismissRecommendation).mockRejectedValueOnce(new Error("storage unavailable"));
    await openAttention();

    fireEvent.click(screen.getAllByRole("button", { name: "Not relevant" })[0]);

    expect(await screen.findByText(/could not save that change/i)).toBeInTheDocument();
    expect(screen.getAllByText("Continue the native collector")).not.toHaveLength(0);
  });
});


describe("prediction experiment", () => {
  beforeEach(() => {
    stubApi();
    vi.mocked(api.settings).mockResolvedValue({ ...clone(mockSettings), labsEnabled: true });
  });

  it("renders a high-confidence pending prediction with evidence", async () => {
    vi.mocked(api.predictionsDashboard).mockResolvedValue({
      ...clone(mockPredictionDashboard),
      enabled: true,
    });

    await renderRoute("#/dashboard");

    const predictionHeading = await screen.findByRole("heading", { name: "Continue validating the Memoprism permission bridge" });
    const section = predictionHeading.closest("section")!;
    expect(predictionHeading).toBeInTheDocument();
    expect(within(section).getByText("78% confidence")).toBeInTheDocument();
    expect(within(section).getByText("Recent Tauri security reference")).toBeInTheDocument();
    expect(within(section).getByRole("button", { name: /Resume predicted work/ })).toBeInTheDocument();
  });

  it("keeps low-confidence predictions in shadow mode", async () => {
    vi.mocked(api.predictionsDashboard).mockResolvedValue({
      ...clone(mockPredictionDashboard),
      enabled: true,
      predictions: [{ ...clone(mockPredictionDashboard.predictions[0]), confidence: 0.64 }],
    });

    await renderRoute("#/dashboard");
    await screen.findByRole("heading", { level: 2, name: "Continue working" });

    await waitFor(() => expect(screen.queryByRole("region", { name: "Likely next" })).not.toBeInTheDocument());
    expect(screen.queryByText("Continue validating the Memoprism permission bridge")).not.toBeInTheDocument();
  });

  it("records explicit prediction feedback locally", async () => {
    vi.mocked(api.predictionsDashboard).mockResolvedValue({
      ...clone(mockPredictionDashboard),
      enabled: true,
    });

    await renderRoute("#/dashboard");
    const predictionHeading = await screen.findByRole("heading", { name: "Continue validating the Memoprism permission bridge" });
    const section = predictionHeading.closest("section")!;
    fireEvent.click(within(section).getByRole("button", { name: "Not what I’m doing" }));

    await waitFor(() => {
      expect(api.recordPredictionFeedback).toHaveBeenCalledWith("prediction-provider-1", "incorrect");
      expect(within(section).getByRole("status")).toHaveTextContent("stored locally for evaluation");
    });
  });

  it("shows a non-blocking loading state", async () => {
    vi.mocked(api.predictionsDashboard).mockReturnValue(new Promise(() => undefined));

    await renderRoute("#/dashboard");

    expect(await screen.findByText("Checking for a likely next step…")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Continue working" })).toBeInTheDocument();
  });

  it("shows a non-blocking error state", async () => {
    vi.mocked(api.predictionsDashboard).mockRejectedValue(new Error("prediction service unavailable"));

    await renderRoute("#/dashboard");

    expect(await screen.findByText(/Likely next is unavailable/)).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Continue working" })).toBeInTheDocument();
  });

  it("says there is no data yet for rates with nothing evaluated", async () => {
    // Rust sends null, not undefined, for an empty rate.
    const dashboard = clone(mockPredictionDashboard);
    vi.mocked(api.predictionsDashboard).mockResolvedValue({
      ...dashboard,
      stats: { ...dashboard.stats, evaluatedPredictions: 0, providerTop1Accuracy: null, baselineTop1Accuracy: null, workflowTop1Accuracy: null, highConfidenceAccuracy: null, userPositiveFeedbackRate: null },
    });

    await renderRoute("#/settings");

    const stats = await screen.findByLabelText("Prediction statistics");
    expect(within(stats).getAllByText("No data yet")).toHaveLength(5);
    expect(stats).not.toHaveTextContent("0.0%");
  });

  it("shows the default-off disabled state in Settings", async () => {
    await renderRoute("#/settings");

    expect(await screen.findByText("Experiment disabled")).toBeInTheDocument();
    expect(screen.getByText("No new prediction sets are generated or shown on Now.")).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: /Prediction experiment/ })).not.toBeChecked();
  });
});

describe("editor file changes", () => {
  beforeEach(stubApi);

  it("keeps the timeline filter on screen only, so clearing it after a day change restores every row", async () => {
    const event = (id: string, windowTitle: string): ActivityEvent => ({
      id,
      appName: "Terminal",
      windowTitle,
      startedAt: new Date(1_700_000_000_000).toISOString(),
      durationSeconds: 5,
      source: "collector",
    });
    const activitySpy = vi.mocked(api.activity);
    // Like the backend, narrow the result when a query is sent.
    const all = [event("a", "Alpha build"), event("b", "Beta deploy")];
    activitySpy.mockImplementation(async (_range, query = "") => all.filter((item) => item.windowTitle?.toLowerCase().includes(query.toLowerCase())));
    await renderRoute("#/activity");
    expect(await screen.findByText("Alpha build")).toBeInTheDocument();

    const filter = screen.getByRole("textbox", { name: "Filter activity" });
    fireEvent.change(filter, { target: { value: "alpha" } });
    expect(screen.queryByText("Beta deploy")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Previous day" }));
    await waitFor(() => expect(activitySpy).toHaveBeenLastCalledWith(expect.stringMatching(/^day:/)));

    fireEvent.change(filter, { target: { value: "" } });
    expect(await screen.findByText("Beta deploy")).toBeInTheDocument();
    expect(screen.getByText("Alpha build")).toBeInTheDocument();
  });

  it("renders a large timeline incrementally without discarding stored events", async () => {
    const events = Array.from({ length: 150 }, (_, index): ActivityEvent => ({
      id: `event-${index}`,
      appName: "Terminal",
      windowTitle: `Command ${index}`,
      startedAt: new Date(1_700_000_000_000 - index * 1_000).toISOString(),
      durationSeconds: 5,
      source: "collector",
    }));
    vi.mocked(api.activity).mockResolvedValue(events);

    await renderRoute("#/activity");

    expect(await screen.findByText("Showing 100 of 150 rows")).toBeInTheDocument();
    expect(document.querySelectorAll(".activity-row")).toHaveLength(100);

    fireEvent.click(screen.getByRole("button", { name: "Show more" }));

    expect(document.querySelectorAll(".activity-row")).toHaveLength(150);
    expect(screen.queryByRole("button", { name: "Show more" })).not.toBeInTheDocument();
  });

  it("folds back-to-back repeats of the same page into one row", async () => {
    const visit = (id: string, minute: number, durationSeconds: number, title: string, url: string): ActivityEvent => ({
      id,
      appName: "Google Chrome",
      pageTitle: title,
      url,
      startedAt: new Date(Date.UTC(2026, 11, 21, 16, minute)).toISOString(),
      durationSeconds,
      source: "history",
    });
    vi.mocked(api.activity).mockResolvedValue([
      visit("a", 28, 0, "Signing form", "https://sign.example/a?step=1"),
      visit("b", 28, 0, "Signing form", "https://sign.example/a?step=2"),
      visit("c", 28, 0, "Signing form", "https://sign.example/a"),
      visit("d", 27, 660, "Prepare", "https://school.example/prep"),
      visit("e", 27, 0, "Prepare", "https://school.example/prep#top"),
    ]);

    await renderRoute("#/activity");

    await screen.findByText("Signing form");
    expect(document.querySelectorAll(".activity-row")).toHaveLength(2);
    expect(screen.getByLabelText("3 recorded events")).toBeInTheDocument();
    expect(screen.getByLabelText("2 recorded events")).toBeInTheDocument();
    expect(screen.getByText("11m")).toBeInTheDocument();
  });

  it("shows recent workspace changes when Code activity has no window metadata", async () => {
    vi.mocked(api.activity).mockResolvedValue([{
      id: "code-without-title",
      appName: "Code",
      startedAt: "2026-08-07T18:00:00.000Z",
      durationSeconds: 120,
      modifiedFiles: ["apps/desktop/src/App.tsx", "apps/desktop/src/App.css"],
      topic: "Software development",
      source: "collector",
    }]);

    await renderRoute("#/activity");

    expect(await screen.findByText("Code · Changed App.tsx, App.css")).toBeInTheDocument();
  });

  it("summarizes saved VS Code files in the activity timeline", async () => {
    const focusedEditorActivity: ActivityEvent = {
      id: "editor-focus",
      appName: "Visual Studio Code",
      windowTitle: "Memoprism — App.tsx",
      startedAt: "2026-08-07T17:20:00.000Z",
      durationSeconds: 3_000,
      topic: "Software development",
      source: "collector",
    };
    vi.mocked(api.activity).mockResolvedValue([focusedEditorActivity, ...editorActivity()]);

    await renderRoute("#/activity");

    const summary = await screen.findByRole("region", { name: "Saved files" });
    expect(within(summary).getByText("2 files · 3 saves")).toBeInTheDocument();
    expect(within(summary).getByText("src/App.tsx")).toBeInTheDocument();
    expect(within(summary).getByText("src/App.css")).toBeInTheDocument();
    expect(within(summary).getByText(/does not read code or compute line diffs/i)).toBeInTheDocument();
    expect(screen.getAllByText("file save")).toHaveLength(3);
    expect(screen.getByText("Visual Studio Code · Modified App.tsx, App.css")).toBeInTheDocument();
    expect(screen.getAllByText("Visual Studio Code · Modified App.tsx")).toHaveLength(2);
    expect(screen.getByText("Visual Studio Code · Modified App.css")).toBeInTheDocument();
  });

  it("shows saved files inside Software Development thread evidence", async () => {
    const events = editorActivity().map((event) => ({ ...event, topic: "Memoprism implementation" }));
    vi.mocked(api.dashboard).mockResolvedValue({
      ...clone(mockDashboard),
      activeTopics: [{ name: "Software development", count: events.length }],
      recentActivity: events,
      threads: [mockThread("Software development", events)],
      recommendations: [],
    });

    vi.spyOn(api, "listProjects").mockResolvedValue([]);
    await renderRoute("#/threads");
    fireEvent.click(await screen.findByRole("button", { name: /Software development/i }));

    const summary = await screen.findByRole("region", { name: "Saved files" });
    expect(within(summary).getByText("2 files · 3 saves")).toBeInTheDocument();
    expect(within(summary).getByText("src/App.tsx")).toBeInTheDocument();
    expect(within(summary).getByText("src/App.css")).toBeInTheDocument();
  });
});

describe("profile corrections", () => {
  beforeEach(stubApi);

  it("saves a correction as authoritative user-authored truth", async () => {
    const correctedProfile: ProfileData = {
      ...clone(mockProfile),
      sections: [
        ...clone(mockProfile.sections),
        {
          id: "new-truth",
          title: "Authoritative truth",
          items: [
            {
              id: "correction-2",
              label: "Project Atlas is complete",
              description: "Do not infer that it is active.",
              provenance: "user",
            },
          ],
        },
      ],
    };
    const saveCorrection = vi.spyOn(api, "saveCorrection").mockResolvedValue(correctedProfile);
    await renderRoute("#/profile");
    await screen.findByText(mockProfile.summary);

    fireEvent.click(screen.getByRole("button", { name: "Add note" }));
    const dialog = screen.getByRole("dialog", { name: "Add a note about you" });
    fireEvent.change(within(dialog).getByLabelText("What should Memoprism know?"), {
      target: { value: "Project Atlas is complete" },
    });
    fireEvent.change(within(dialog).getByLabelText("More detail (optional)"), {
      target: { value: "Do not infer that it is active." },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(saveCorrection).toHaveBeenCalledWith(
        "Project Atlas is complete",
        "Do not infer that it is active.",
      ),
    );
    const told = screen.getByRole("heading", { level: 3, name: "Your notes" }).closest(".memory-group") as HTMLElement;
    expect(await within(told).findByText("Project Atlas is complete")).toBeInTheDocument();
    expect(within(told).getAllByText("Added by you").length).toBeGreaterThan(0);
  });

  it("removes a correction by its stable identifier", async () => {
    const updatedProfile: ProfileData = {
      ...clone(mockProfile),
      sections: mockProfile.sections.map((section) => ({
        ...section,
        items: section.items.filter((item) => item.id !== "truth-local"),
      })),
    };
    const removeCorrection = vi.spyOn(api, "removeCorrection").mockResolvedValue(updatedProfile);
    await renderRoute("#/profile");
    await screen.findByText("Memoprism is local-first");

    fireEvent.click(screen.getByRole("button", { name: "Remove note: Memoprism is local-first" }));

    await waitFor(() => expect(removeCorrection).toHaveBeenCalledWith("truth-local"));
    await waitFor(() => expect(screen.queryByText("Memoprism is local-first")).not.toBeInTheDocument());
  });
});

describe("settings privacy disclosures", () => {
  beforeEach(stubApi);

  it("shows the local model status instead of any API key setup", async () => {
    await renderRoute("#/settings");

    expect(await screen.findByText("Profiles, chat, and workflow interviews run on this Mac.")).toBeInTheDocument();
    expect(await screen.findByText("Status: Waiting to download")).toBeInTheDocument();
    expect(screen.queryByLabelText("API key")).not.toBeInTheDocument();
    expect(screen.queryByText(/OpenAI|Anthropic|Bedrock/)).not.toBeInTheDocument();
  });

  it("states which metadata collection includes", async () => {
    await renderRoute("#/settings");

    expect(
      await screen.findByText(
        "App names, window titles, times, and the browser history you choose. It all stays on this Mac.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByText(/which files changed in Git/i)).toBeInTheDocument();
    expect(
      screen.getByText(/never opens the files themselves/i),
    ).toBeInTheDocument();
  });

  it("keeps extension pairing out of the baseline settings flow", async () => {
    await renderRoute("#/settings");

    expect(
      await screen.findByText("Choose which browsers Memoprism reads page visits from: Chrome, Brave, Edge, Arc, Vivaldi, Chromium, Firefox or Safari."),
    ).toBeInTheDocument();
    expect(screen.queryByText("Chrome companion pairing")).not.toBeInTheDocument();
    expect(screen.queryByText(/Chrome extension is disconnected/i)).not.toBeInTheDocument();
  });

  it("re-imports Chrome history without a separate profile refresh", async () => {
    const reimport = vi.mocked(api.reimportChromeHistory);
    const refresh = vi.mocked(api.refreshProfile);
    await renderRoute("#/settings");

    fireEvent.click(await screen.findByRole("button", { name: "Re-import browser history" }));

    await waitFor(() => expect(reimport).toHaveBeenCalledOnce());
    expect(refresh).not.toHaveBeenCalled();
    expect(
      await screen.findByText("Browser history imported."),
    ).toBeInTheDocument();
  });

  it("groups browser profiles by browser, starts them collapsed, expands them and selects a whole browser", async () => {
    const save = vi.mocked(api.setBrowserProfiles);
    await renderRoute("#/settings");

    const chrome = await screen.findByRole("button", { name: /Google Chrome\s*2 of 2 selected/ });
    const brave = screen.getByRole("button", { name: /Brave Browser\s*0 of 1 selected/ });
    // Every browser starts collapsed, even one with a selection.
    expect(chrome).toHaveAttribute("aria-expanded", "false");
    expect(brave).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("checkbox", { name: /Personal/ })).not.toBeInTheDocument();

    fireEvent.click(brave);
    expect(brave).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("checkbox", { name: /Personal/ })).not.toBeChecked();

    fireEvent.click(screen.getByRole("checkbox", { name: "Select all Brave Browser profiles" }));
    await waitFor(() => expect(save).toHaveBeenCalledWith(["chrome-default", "chrome-profile-1", "brave:Default"]));
    expect(await screen.findByText(/Added 1 Brave Browser profile\./)).toBeInTheDocument();

    fireEvent.click(chrome);
    expect(chrome).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(screen.getByRole("checkbox", { name: "Select all Google Chrome profiles" }));
    await waitFor(() => expect(save).toHaveBeenLastCalledWith(["brave:Default"]));
  });

  it("explains why a browser profile cannot be imported yet", async () => {
    await renderRoute("#/settings");

    fireEvent.click(await screen.findByRole("button", { name: /Safari\s*0 of 0 selected/ }));
    const profile = screen.getByRole("checkbox", { name: /^Safari/ });
    expect(profile).toBeDisabled();
    expect(screen.getByText(/Full Disk Access, then reopen Memoprism/)).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Select all Safari profiles" })).toBeDisabled();
  });

  it.each([
    [{ screenContextEnabled: false }, "Used only to read window titles."],
    [{ screenContextEnabled: true, screenContextAllDisplays: false }, "because Screen context is on, the text in the window you're using."],
    [{ screenContextEnabled: true, screenContextAllDisplays: true }, "and in the window each other display shows."],
  ])("says what Accessibility is used for with %o", async (choice, copy) => {
    vi.spyOn(api, "settings").mockResolvedValue({ ...structuredClone(mockSettings), ...choice });
    window.location.hash = "#/settings";
    render(<App />);
    const row = (await screen.findByText("Accessibility permission")).closest("div")!;
    expect(row).toHaveTextContent(copy);
  });

  it("jumps to a part of Settings and marks it as the current one", async () => {
    const scroll = vi.fn();
    const original = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = scroll;
    try {
      await renderRoute("#/settings");
      const jump = within(screen.getByRole("navigation", { name: "Settings sections" })).getByRole("button", { name: "Privacy" });
      fireEvent.click(jump);
      expect(scroll).toHaveBeenCalled();
      expect(screen.getByRole("heading", { level: 2, name: "Privacy" })).toHaveFocus();
      expect(jump).toHaveAttribute("aria-current", "true");
      expect(window.location.hash).toBe("#/settings");
    } finally {
      Element.prototype.scrollIntoView = original;
    }
  });

  it("groups settings into Recording, Privacy and Advanced, without folder paths, IDs or a required label", async () => {
    await renderRoute("#/settings");

    const groups = ["Recording", "Privacy", "Advanced"].map((name) => screen.getByRole("heading", { level: 2, name }));
    const follows = (a: Element, b: Element) => Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
    expect(follows(groups[0], groups[1]) && follows(groups[1], groups[2])).toBe(true);
    expect(follows(groups[0], screen.getByText("Browser profiles"))).toBe(true);
    expect(follows(screen.getByText("Exclusions"), groups[2])).toBe(true);
    expect(follows(groups[2], screen.getByRole("switch", { name: /^Labs/ }))).toBe(true);
    fireEvent.click(await screen.findByRole("button", { name: /Google Chrome\s*2 of 2 selected/ }));
    const page = document.querySelector(".settings-grid")!;
    expect(page).not.toHaveTextContent(/chrome-default|Application Support|Local database/);
    expect(within(page as HTMLElement).queryByText("required")).not.toBeInTheDocument();
    expect(screen.queryByText("Behavioral guidance")).not.toBeInTheDocument();
  });

  it("offers Try again, in plain words, when a page can't load", async () => {
    vi.mocked(api.activity).mockRejectedValueOnce("database error: database is locked");
    await renderRoute("#/activity");

    expect(await screen.findByText("Memoprism is busy saving something. Try again in a moment.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByText(/busy saving something/)).not.toBeInTheDocument());
  });

  it("discloses the full scope of permanent deletion", async () => {
    await renderRoute("#/settings");

    expect(
      await screen.findByText(
        "Permanently removes everything Memoprism stored: your activity, profile, facts, decisions, notes, projects and settings, and any API keys earlier versions stored in Keychain.",
      ),
    ).toBeInTheDocument();
  });
});

describe("asking from Now", () => {
  beforeEach(stubApi);

  async function ask(question: string) {
    fireEvent.change(await screen.findByRole("textbox", { name: "Ask about your work" }), { target: { value: question } });
    fireEvent.click(screen.getByRole("button", { name: "Ask" }));
  }

  it("sends the full visible conversation and renders the assistant response", async () => {
    const first: ChatMessage = { id: "a1", role: "assistant", content: "Continue validating the macOS permission bridge.", createdAt: "2026-07-27T17:05:00.000Z" };
    const second: ChatMessage = { id: "a2", role: "assistant", content: "Then wire up the Tauri capabilities.", createdAt: "2026-07-27T17:06:00.000Z" };
    const chat = vi.spyOn(api, "chat").mockResolvedValueOnce(chatRun(first)).mockResolvedValueOnce(chatRun(second));
    await renderRoute("#/dashboard");

    await ask("What should I work on?");
    expect(await screen.findByText(first.content)).toBeInTheDocument();
    await ask("And after that?");

    await waitFor(() => expect(chat).toHaveBeenCalledTimes(2));
    expect(chat.mock.calls[0][1]).toBe("optimized");
    expect(chat.mock.calls[0][0].map(({ role, content }) => ({ role, content }))).toEqual([
      { role: "user", content: "What should I work on?" },
    ]);
    expect(chat.mock.calls[1][0].map(({ role, content }) => ({ role, content }))).toEqual([
      { role: "user", content: "What should I work on?" },
      { role: "assistant", content: first.content },
      { role: "user", content: "And after that?" },
    ]);
    expect(await screen.findByText(second.content)).toBeInTheDocument();
  });

  it("uses one query-complete answer path without a token comparison", async () => {
    const response: ChatMessage = {
      id: "baseline-response",
      role: "assistant",
      content: "Baseline answer.",
      createdAt: "2026-07-27T17:05:00.000Z",
    };
    const chat = vi.spyOn(api, "chat").mockResolvedValue(chatRun(response));
    await renderRoute("#/dashboard");

    await ask("Compare this.");

    await waitFor(() => expect(chat).toHaveBeenCalled());
    expect(chat.mock.calls[0][1]).toBe("optimized");
    expect(screen.queryByRole("button", { name: "Full Context" })).not.toBeInTheDocument();
    expect(await screen.findByText("Baseline answer.")).toBeInTheDocument();
    expect(screen.queryByText("Compare context payloads")).not.toBeInTheDocument();
  });

  it("sends a message when Enter is pressed", async () => {
    const response: ChatMessage = {
      id: "assistant-response",
      role: "assistant",
      content: "Sent from the keyboard.",
      createdAt: "2026-07-27T17:05:00.000Z",
    };
    const chat = vi.spyOn(api, "chat").mockResolvedValue(chatRun(response));
    await renderRoute("#/dashboard");

    const composer = await screen.findByRole("textbox", { name: "Ask about your work" });
    fireEvent.change(composer, { target: { value: "Send this with Enter" } });
    fireEvent.keyDown(composer, { key: "Enter", code: "Enter" });

    await waitFor(() => expect(chat).toHaveBeenCalledTimes(1));
    const sentMessages = chat.mock.calls[0][0];
    expect(sentMessages[sentMessages.length - 1]?.content).toBe("Send this with Enter");
    expect(await screen.findByText(response.content)).toBeInTheDocument();
  });

  it("inserts a newline with Shift+Enter instead of sending", async () => {
    const chat = vi.spyOn(api, "chat");
    await renderRoute("#/dashboard");

    const composer = await screen.findByRole("textbox", { name: "Ask about your work" });
    fireEvent.change(composer, { target: { value: "First line" } });
    fireEvent.keyDown(composer, { key: "Enter", code: "Enter", shiftKey: true });

    expect(chat).not.toHaveBeenCalled();
  });

  it("does not send whitespace-only messages", async () => {
    const chat = vi.spyOn(api, "chat");
    await renderRoute("#/dashboard");

    fireEvent.change(await screen.findByRole("textbox", { name: "Ask about your work" }), {
      target: { value: "   " },
    });

    expect(screen.getByRole("button", { name: "Ask" })).toBeDisabled();
    expect(chat).not.toHaveBeenCalled();
  });

  it("renders assistant Markdown as structured content", async () => {
    const response: ChatMessage = {
      id: "markdown-response",
      role: "assistant",
      content: [
        "Here are the **next steps**:",
        "",
        "## Immediate",
        "",
        "- Create a short TODO list",
        "- Update the README",
        "",
        "1. Run the app",
        "2. Check the tests",
      ].join("\n"),
      createdAt: "2026-07-27T17:05:00.000Z",
    };
    vi.spyOn(api, "chat").mockResolvedValue(chatRun(response));
    await renderRoute("#/dashboard");

    await ask("What should I work on?");

    expect(await screen.findByRole("heading", { name: "Immediate" })).toBeInTheDocument();
    expect(screen.getByText("next steps").tagName).toBe("STRONG");

    const answer = screen.getByRole("heading", { name: "Immediate" }).closest("article")!;
    const lists = within(answer).getAllByRole("list");
    expect(lists).toHaveLength(2);
    expect(within(lists[0]).getAllByRole("listitem")).toHaveLength(2);
    expect(within(lists[1]).getAllByRole("listitem")).toHaveLength(2);
  });
});
