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
  localStorage.removeItem("knov.selected-thread");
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
}

async function renderRoute(hash: string) {
  window.location.hash = hash;
  render(<App />);
  await screen.findByText("Knov");
}

function dashboardWithPreviewEvents(events: ActivityEvent[]) {
  vi.mocked(api.dashboard).mockResolvedValue({
    ...clone(mockDashboard),
    activeTopics: [{ name: "Classical music", count: events.length }],
    recentActivity: events,
    threads: [mockThread("Classical music", events)],
    recommendations: [],
  });
}

function previewEvent(
  id: string,
  startedAt: string,
  url?: string,
  pageTitle = "Classical music",
): ActivityEvent {
  return {
    id,
    appName: url ? "Google Chrome" : "Music",
    pageTitle,
    url,
    startedAt,
    durationSeconds: 300,
    topic: "Classical music",
    source: url ? "history" : "collector",
  };
}

function editorActivity(): ActivityEvent[] {
  return [
    { id: "editor-1", appName: "Visual Studio Code", pageTitle: "src/App.tsx", windowTitle: "Knov — src/App.tsx", startedAt: "2026-08-07T18:00:00.000Z", durationSeconds: 0, topic: "Software development", source: "editor" },
    { id: "editor-2", appName: "Visual Studio Code", pageTitle: "src/App.tsx", windowTitle: "Knov — src/App.tsx", startedAt: "2026-08-07T17:45:00.000Z", durationSeconds: 0, topic: "Software development", source: "editor" },
    { id: "editor-3", appName: "Visual Studio Code", pageTitle: "src/App.css", windowTitle: "Knov — src/App.css", startedAt: "2026-08-07T17:30:00.000Z", durationSeconds: 0, topic: "Software development", source: "editor" },
  ];
}

describe("application navigation", () => {
  beforeEach(stubApi);

  it("redirects unknown routes to the dashboard", async () => {
    await renderRoute("#/unknown");

    expect(await screen.findByRole("heading", { name: "Pick up where you left off." })).toBeInTheDocument();
  });

  it("orders the sidebar from Now to what Knov knows, and keeps Knowledge out of it", async () => {
    await renderRoute("#/dashboard");

    const nav = screen.getByRole("navigation", { name: "Primary navigation" });
    const labels = within(nav).getAllByRole("link").map((link) => link.textContent);
    expect(labels).toEqual(["Now", "Agents", "Memory", "Workflows", "Threads", "Activity", "Ask", "Settings"]);
  });

  it("maps ⌘ number shortcuts to the on-screen order", async () => {
    await renderRoute("#/dashboard");

    fireEvent.keyDown(window, { key: "2", metaKey: true });
    await waitFor(() => expect(window.location.hash).toBe("#/agents"));
    fireEvent.keyDown(window, { key: "7", metaKey: true });
    await waitFor(() => expect(window.location.hash).toBe("#/ask"));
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

  it("navigates to reconstructed work threads", async () => {
    await renderRoute("#/dashboard");

    fireEvent.click(screen.getByRole("link", { name: "Threads" }));

    expect(await screen.findByRole("heading", { name: "Your threads" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Knov implementation/ }));
    expect(screen.getByText("Thread evidence")).toBeInTheDocument();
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
    expect(await screen.findByRole("heading", { name: /Download the local model/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    expect(screen.getByRole("heading", { name: "Connect an AI agent." })).toBeInTheDocument();
    expect(screen.queryByLabelText("API key")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Finish setup/ }));

    expect(await screen.findByRole("heading", { name: "Pick up where you left off." })).toBeInTheDocument();
    expect(localStorage.getItem("knov.setup-complete")).toBe("true");
    expect(vi.mocked(api.setCollectionEnabled).mock.invocationCallOrder[0]).toBeLessThan(bootstrap.mock.invocationCallOrder[0]);
  });
});

describe("dashboard", () => {
  beforeEach(stubApi);

  it("leads with a resumable thread and supporting context status", async () => {
    await renderRoute("#/dashboard");

    expect(await screen.findByText("Last active 12 minutes ago")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Knov implementation" })).toBeInTheDocument();
    expect(screen.getByText("6h 06m observed today")).toBeInTheDocument();
    expect(screen.queryByText(/sustained focus/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Resume thread/ })).toBeInTheDocument();
  });

  it("shows the destination and returns focus to the new thread after switching", async () => {
    await renderRoute("#/dashboard");
    expect(await screen.findByText("v2.tauri.app", { selector: ".resume-destination strong" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Switch thread" }));
    expect(screen.getByRole("heading", { name: "Recent threads" })).toHaveFocus();
    fireEvent.click(screen.getByRole("button", { name: /Product planning/ }));
    expect(screen.getByRole("heading", { name: "Product planning" })).toHaveFocus();
    expect(api.openResource).not.toHaveBeenCalled();
  });

  it("copies only the reviewed text and preserves edits after a clipboard failure", async () => {
    const writeText = vi.fn().mockRejectedValueOnce(new Error("denied")).mockResolvedValue(undefined);
    const previous = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    try {
      await renderRoute("#/dashboard");
      fireEvent.click(await screen.findByRole("button", { name: "Review brief" }));
      const field = await screen.findByRole("textbox", { name: "Text to copy" });
      expect(writeText).not.toHaveBeenCalled();
      fireEvent.change(field, { target: { value: "Share this only" } });
      fireEvent.click(screen.getByRole("button", { name: "Copy brief" }));
      expect(await screen.findByText(/Could not copy automatically/)).toBeInTheDocument();
      expect(field).toHaveValue("Share this only");
      fireEvent.click(screen.getByRole("button", { name: "Copy brief" }));
      expect(await screen.findByText("Brief copied to the clipboard.")).toBeInTheDocument();
      expect(writeText).toHaveBeenLastCalledWith("Share this only");
    } finally {
      if (previous) Object.defineProperty(navigator, "clipboard", previous);
      else Reflect.deleteProperty(navigator, "clipboard");
    }
  });

  it("opens the latest web resource through the desktop API before reporting success", async () => {
    await renderRoute("#/dashboard");

    fireEvent.click(await screen.findByRole("button", { name: /Resume thread/ }));

    await waitFor(() => {
      expect(api.openResource).toHaveBeenCalledWith("https://v2.tauri.app/security/capabilities/");
      expect(api.recordProductEvent).toHaveBeenCalledWith("thread_resumed", "knov-implementation");
      expect(api.openApplication).not.toHaveBeenCalled();
      expect(screen.getByRole("status", { name: "" })).toHaveTextContent("Opened v2.tauri.app.");
    });
  });

  it("records whether the resume suggestion avoided re-explaining context", async () => {
    await renderRoute("#/dashboard");

    fireEvent.click(await screen.findByText("Give feedback"));
    fireEvent.click(screen.getByRole("button", { name: "Yes, useful" }));

    await waitFor(() => {
      expect(api.recordProductEvent).toHaveBeenCalledWith(
        "thread_feedback_helpful",
        "knov-implementation",
      );
      expect(screen.getByRole("status", { name: "" })).toHaveTextContent(
        "feedback was stored locally",
      );
    });
  });

  it("does not claim thread feedback was stored when local persistence fails", async () => {
    vi.mocked(api.recordProductEvent).mockRejectedValueOnce(new Error("storage unavailable"));
    await renderRoute("#/dashboard");

    fireEvent.click(await screen.findByText("Give feedback"));
    fireEvent.click(screen.getByRole("button", { name: "Wrong thread" }));

    expect(await screen.findByText(/could not store that feedback/i)).toBeInTheDocument();
  });

  it("puts the resume card before thread switching, status and suggestions", async () => {
    await renderRoute("#/dashboard");

    const resume = (await screen.findByText("Last active 12 minutes ago")).closest(".resume-card")!;
    const threads = screen.getByRole("heading", { name: "Recent threads" });
    const status = screen.getByRole("region", { name: "Current context status" });
    const suggestions = screen.getByRole("region", { name: "Suggestions" });
    const follows = (a: Node, b: Node) => Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
    expect(follows(resume, threads)).toBe(true);
    expect(follows(threads, status)).toBe(true);
    expect(follows(status, suggestions)).toBe(true);
    expect(screen.queryByText("Attention details")).not.toBeInTheDocument();
  });

  it("shows patterns alongside recommendations in one suggestions block", async () => {
    await renderRoute("#/dashboard");

    const suggestions = await screen.findByRole("region", { name: "Suggestions" });
    expect(within(suggestions).getByText("Native desktop development")).toBeInTheDocument();
    expect(within(suggestions).getByText("A short reset may help")).toBeInTheDocument();
  });

  it("shows recommendation evidence and records irrelevant guidance", async () => {
    await renderRoute("#/dashboard");

    expect(await screen.findByRole("region", { name: "Suggestions" })).toBeInTheDocument();
    expect(screen.getByText("A short reset may help")).toBeInTheDocument();
    fireEvent.click(screen.getAllByRole("button", { name: "Not relevant" })[1]);

    await waitFor(() => {
      expect(api.dismissRecommendation).toHaveBeenCalledWith(
        "recommendation-2",
        "not-relevant",
      );
    });
    expect(screen.queryByText("A short reset may help")).not.toBeInTheDocument();
  });

  it("shows recommendations before enough activity exists to form a thread", async () => {
    vi.mocked(api.dashboard).mockResolvedValue({
      ...clone(mockDashboard),
      activeTopics: [],
      recentActivity: [],
      threads: [],
    });

    await renderRoute("#/dashboard");

    expect(await screen.findByText("No work threads yet")).toBeInTheDocument();
    expect(screen.getByText("A short reset may help")).toBeInTheDocument();
  });

  it("keeps a recommendation visible when local dismissal fails", async () => {
    vi.mocked(api.dismissRecommendation).mockRejectedValueOnce(new Error("storage unavailable"));
    await renderRoute("#/dashboard");

    fireEvent.click(screen.getAllByRole("button", { name: "Not relevant" })[0]);

    expect(await screen.findByText(/could not save that change/i)).toBeInTheDocument();
    expect(screen.getAllByText("Continue the native collector")).not.toHaveLength(0);
  });

  it("reports when the latest web resource cannot be opened", async () => {
    vi.mocked(api.openResource).mockRejectedValueOnce(new Error("open failed"));
    await renderRoute("#/dashboard");

    fireEvent.click(await screen.findByRole("button", { name: /Resume thread/ }));

    expect(await screen.findByText("Could not open v2.tauri.app. Try again or review the brief instead.")).toBeInTheDocument();
  });

  it("opens the most recent local application when the thread has no web resource", async () => {
    dashboardWithPreviewEvents(editorActivity());
    await renderRoute("#/dashboard");

    fireEvent.click(await screen.findByRole("button", { name: /Resume thread/ }));

    await waitFor(() => {
      expect(api.openResource).not.toHaveBeenCalled();
      expect(api.openApplication).toHaveBeenCalledWith("Visual Studio Code");
      expect(screen.getByRole("status", { name: "" })).toHaveTextContent("Opened Visual Studio Code.");
    });
  });

  it("skips a non-reopenable URL and falls back to its local application", async () => {
    dashboardWithPreviewEvents([{
      id: "local-file",
      appName: "Visual Studio Code",
      pageTitle: "src/App.tsx",
      url: "file:///Users/nori/Desktop/Knov/apps/desktop/src/App.tsx",
      startedAt: "2026-08-07T18:00:00.000Z",
      durationSeconds: 300,
      topic: "Classical music",
      source: "collector",
    }]);
    await renderRoute("#/dashboard");

    fireEvent.click(await screen.findByRole("button", { name: /Resume thread/ }));

    await waitFor(() => {
      expect(api.openResource).not.toHaveBeenCalled();
      expect(api.openApplication).toHaveBeenCalledWith("Visual Studio Code");
      expect(screen.getByRole("status", { name: "" })).toHaveTextContent("Opened Visual Studio Code.");
    });
  });

  it("reports when the most recent local application cannot be opened", async () => {
    dashboardWithPreviewEvents(editorActivity());
    vi.mocked(api.openApplication).mockRejectedValueOnce(new Error("open failed"));
    await renderRoute("#/dashboard");

    fireEvent.click(await screen.findByRole("button", { name: /Resume thread/ }));

    await waitFor(() => {
      expect(api.openApplication).toHaveBeenCalledWith("Visual Studio Code");
      expect(screen.getByRole("status", { name: "" })).toHaveTextContent("Could not open Visual Studio Code. Try again or review the brief instead.");
    });
  });

  it("keeps the context brief fallback when there is no meaningful resume target", async () => {
    const noTarget = {
      ...previewEvent("no-target", "2026-08-07T18:00:00.000Z", undefined),
      appName: "Knov",
    };
    vi.mocked(api.dashboard).mockResolvedValue({
      ...clone(mockDashboard),
      activeTopics: [{ name: "Classical music", count: 1 }],
      recentActivity: [noTarget],
      threads: [mockThread("Classical music", [noTarget])],
      recommendations: [],
    });
    await renderRoute("#/dashboard");

    expect(await screen.findByText(/No app or link to reopen/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Resume thread/ })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Review brief" })).toBeEnabled();
    expect(api.openResource).not.toHaveBeenCalled();
    expect(api.openApplication).not.toHaveBeenCalled();
  });

  it("lists reconstructed work threads and their evidence boundary", async () => {
    await renderRoute("#/dashboard");

    expect(await screen.findByRole("heading", { name: "Recent threads" })).toBeInTheDocument();
    expect(screen.getByText("Product planning")).toBeInTheDocument();
    expect(screen.getByText("Desktop development")).toBeInTheDocument();
    expect(screen.getByText("Why this thread?")).toBeInTheDocument();
    expect(screen.getByText("Detailed activity stays local")).toBeInTheDocument();
  });

  it("keeps projects without recent evidence off Now and marks them for review on Threads", async () => {
    await renderRoute("#/dashboard");

    expect(await screen.findByRole("heading", { name: "Recent threads" })).toBeInTheDocument();
    expect(screen.queryByText("Knov website")).not.toBeInTheDocument();
    expect(screen.queryByText("needs review")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("link", { name: "Threads" }));
    fireEvent.click(await screen.findByRole("button", { name: /Knov website/ }));
    expect(screen.getByText("needs review")).toBeInTheDocument();
    expect(screen.getByText("Why “needs review”?")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Rename" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retire project" })).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: /Continue in Now/ })).not.toBeInTheDocument();
  });

  it("retires a project that needs review from the thread, with undo", async () => {
    const retire = vi.spyOn(api, "saveProjectCorrection").mockResolvedValue({ ...clone(mockProfile), savedCorrectionId: "retire-1" });
    const remove = vi.spyOn(api, "removeCorrection").mockResolvedValue(clone(mockProfile));
    await renderRoute("#/threads");

    fireEvent.click(await screen.findByRole("button", { name: /Knov website/ }));
    fireEvent.click(screen.getByRole("button", { name: "Retire project" }));

    expect(retire).toHaveBeenCalledWith("project_retire", "Knov website");
    expect(await screen.findByText("Retired Knov website.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    await waitFor(() => expect(remove).toHaveBeenCalledWith("retire-1"));
  });

  it("renames a project that needs review so its activity can match", async () => {
    const rename = vi.spyOn(api, "saveProjectCorrection").mockResolvedValue({ ...clone(mockProfile), savedCorrectionId: "rename-1" });
    await renderRoute("#/threads");

    fireEvent.click(await screen.findByRole("button", { name: /Knov website/ }));
    fireEvent.click(screen.getByRole("button", { name: "Rename" }));
    fireEvent.change(screen.getByLabelText(/New project name/), { target: { value: "knov-site" } });
    fireEvent.click(screen.getByRole("button", { name: "Save name" }));

    await waitFor(() => expect(rename).toHaveBeenCalledWith("project_rename", "knov-site", "Knov website"));
    expect(await screen.findByText("Renamed Knov website to knov-site.")).toBeInTheDocument();
  });

  it("names the most recent thread instead of counting threads", async () => {
    await renderRoute("#/dashboard");

    const status = await screen.findByRole("region", { name: "Current context status" });
    expect(within(status).getByText("Last worked on: Knov implementation, 12 minutes ago")).toBeInTheDocument();
    expect(within(status).queryByText(/active thread/)).not.toBeInTheDocument();
  });

  it("keeps the last-worked time current while the page stays open", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      await renderRoute("#/dashboard");
      const status = await screen.findByRole("region", { name: "Current context status" });
      expect(within(status).getByText(/12 minutes ago/)).toBeInTheDocument();

      act(() => {
        vi.setSystemTime(Date.now() + 60 * 60_000);
        vi.advanceTimersByTime(60_000);
      });

      expect(within(status).getByText("Last worked on: Knov implementation, 1 hour ago")).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("offers a way to start capture on an empty dashboard without enabling it automatically", async () => {
    vi.mocked(api.settings).mockResolvedValue({
      ...clone(mockSettings), collectionStatus: { ...mockSettings.collectionStatus, enabled: false },
    });
    vi.mocked(api.dashboard).mockResolvedValue({ ...clone(mockDashboard), threads: [] });
    await renderRoute("#/dashboard");
    const start = await screen.findByRole("button", { name: "Turn capture on" });
    expect(api.setCollectionEnabled).not.toHaveBeenCalled();
    fireEvent.click(start);
    expect(api.setCollectionEnabled).toHaveBeenCalledWith(true);
    expect(await screen.findByRole("link", { name: "View activity" })).toBeInTheDocument();
  });

  it("omits the last-worked line when there are no threads", async () => {
    vi.mocked(api.dashboard).mockResolvedValue({ ...clone(mockDashboard), threads: [] });
    await renderRoute("#/dashboard");

    expect(await screen.findByText("No work threads yet")).toBeInTheDocument();
    expect(screen.queryByText(/Last worked on/)).not.toBeInTheDocument();
  });

  it("restores a stored thread selection that still exists", async () => {
    localStorage.setItem("knov.selected-thread", "product-planning");
    await renderRoute("#/dashboard");

    expect(await screen.findByRole("heading", { level: 2, name: "Product planning" })).toBeInTheDocument();
    expect(localStorage.getItem("knov.selected-thread")).toBe("product-planning");
  });

  it("falls back to the first thread and clears a stale stored selection", async () => {
    localStorage.setItem("knov.selected-thread", "finder");
    await renderRoute("#/dashboard");

    expect(await screen.findByRole("heading", { level: 2, name: "Knov implementation" })).toBeInTheDocument();
    await waitFor(() => expect(localStorage.getItem("knov.selected-thread")).toBeNull());
  });

  it("shows each thread's own suggested next move", async () => {
    await renderRoute("#/dashboard");

    expect(await screen.findByText("Continue the native collector", { selector: ".next-move strong" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Product planning/ }));
    expect(screen.getByText("Return to Knov launch notes.", { selector: ".next-move strong" })).toBeInTheDocument();
  });

  it("shows cross-app Snowflake activity as one subject thread", async () => {
    const startedAt = new Date().toISOString();
    const snowflakeActivity: ActivityEvent[] = [
      { id: "snow-1", appName: "Google Chrome", pageTitle: "Snowflake tutorial — YouTube", url: "https://youtube.com/watch?v=snow", startedAt, durationSeconds: 600, topic: "Snowflake", source: "history" },
      { id: "snow-2", appName: "Google Chrome", pageTitle: "snowflake architecture — Google Search", searchQuery: "snowflake architecture", url: "https://google.com/search?q=snowflake", startedAt, durationSeconds: 0, topic: "Snowflake", source: "history" },
      { id: "snow-3", appName: "Google Chrome", pageTitle: "Snowsight", url: "https://app.snowflake.com/example", startedAt, durationSeconds: 300, topic: "Snowflake", source: "chrome" },
      { id: "snow-4", appName: "Preview", pageTitle: "Snowflake migration notes.pdf", startedAt, durationSeconds: 180, topic: "Snowflake", source: "collector" },
      { id: "snow-5", appName: "Cursor", pageTitle: "src/snowflake_client.rs", startedAt, durationSeconds: 0, topic: "Snowflake", source: "editor" },
    ];
    vi.mocked(api.dashboard).mockResolvedValue({
      ...clone(mockDashboard),
      activeTopics: [{ name: "Snowflake", count: 5 }],
      recentActivity: snowflakeActivity,
      threads: [mockThread("Snowflake", snowflakeActivity)],
      recommendations: [],
    });

    await renderRoute("#/dashboard");

    expect(await screen.findByRole("heading", { name: "Snowflake" })).toBeInTheDocument();
    expect(screen.getByText("5 signals")).toBeInTheDocument();
    expect(screen.getAllByText(/across Google Chrome, Preview, Cursor/).length).toBeGreaterThan(0);
    expect(screen.queryByRole("button", { name: /Video research/ })).not.toBeInTheDocument();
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

  it("labels suggestions as inferences and attention as not a productivity score", async () => {
    await renderRoute("#/dashboard");
    expect(await screen.findByText(/Cautious inferences, not conclusions/)).toBeInTheDocument();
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
    const toggle = await screen.findByRole("button", { name: "Show capture options" });
    expect(screen.getByRole("status", { name: "Capture status" })).toBeInTheDocument();
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("group", { name: "Pause capture" })).not.toBeInTheDocument();

    fireEvent.click(toggle);

    expect(screen.getByRole("button", { name: "Hide capture options" })).toHaveAttribute("aria-expanded", "true");
    expect(localStorage.getItem("knov.sidebar.capture-expanded")).toBe("true");
    expect(document.querySelector(".capture-options")).toBeInTheDocument();
  });

  it("uses local app placeholders without requesting remote favicons", async () => {
    await renderRoute("#/activity");

    await screen.findByRole("heading", { name: "Your local timeline" });
    await waitFor(() => expect(document.querySelector(".activity-row")).toBeInTheDocument());
    expect(document.querySelector(".activity-row .app-token img")).not.toBeInTheDocument();
    expect(document.querySelector(".activity-row .app-token")?.textContent).toMatch(/[A-Z]/);
  });

  it("keeps Now fixed to today without a range picker", async () => {
    await renderRoute("#/dashboard");

    await screen.findByText("Last active 12 minutes ago");
    expect(api.dashboard).toHaveBeenCalledWith("today");
    expect(screen.queryByRole("radio", { name: "7 days" })).not.toBeInTheDocument();
  });

  it("requests a new attention summary when the Activity range changes", async () => {
    const dashboardSpy = vi.mocked(api.dashboard);
    await renderRoute("#/activity");

    fireEvent.click(await screen.findByRole("radio", { name: "7 days" }));

    await waitFor(() => expect(dashboardSpy).toHaveBeenCalledWith("7d"));
  });

  it("shows modified-file context beside the editor app in Now evidence", async () => {
    await renderRoute("#/dashboard");

    expect(await screen.findAllByText(/Visual Studio Code · Modified App\.tsx ·/)).not.toHaveLength(0);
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

    const predictionHeading = await screen.findByRole("heading", { name: "Continue validating the Knov permission bridge" });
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
    await screen.findByRole("heading", { name: "Pick up where you left off." });

    await waitFor(() => expect(screen.queryByRole("region", { name: "Likely next" })).not.toBeInTheDocument());
    expect(screen.queryByText("Continue validating the Knov permission bridge")).not.toBeInTheDocument();
  });

  it("records explicit prediction feedback locally", async () => {
    vi.mocked(api.predictionsDashboard).mockResolvedValue({
      ...clone(mockPredictionDashboard),
      enabled: true,
    });

    await renderRoute("#/dashboard");
    const predictionHeading = await screen.findByRole("heading", { name: "Continue validating the Knov permission bridge" });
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
    expect(screen.getByRole("heading", { name: "Knov implementation" })).toBeInTheDocument();
  });

  it("shows a non-blocking error state", async () => {
    vi.mocked(api.predictionsDashboard).mockRejectedValue(new Error("prediction service unavailable"));

    await renderRoute("#/dashboard");

    expect(await screen.findByText(/Likely next is unavailable/)).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Knov implementation" })).toBeInTheDocument();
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
      windowTitle: "Knov — App.tsx",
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
    const events = editorActivity().map((event) => ({ ...event, topic: "Knov implementation" }));
    vi.mocked(api.dashboard).mockResolvedValue({
      ...clone(mockDashboard),
      activeTopics: [{ name: "Software development", count: events.length }],
      recentActivity: events,
      threads: [mockThread("Software development", events)],
      recommendations: [],
    });

    await renderRoute("#/threads");
    fireEvent.click(await screen.findByRole("button", { name: /Software development/i }));

    const summary = await screen.findByRole("region", { name: "Saved files" });
    expect(within(summary).getByText("2 files · 3 saves")).toBeInTheDocument();
    expect(within(summary).getByText("src/App.tsx")).toBeInTheDocument();
    expect(within(summary).getByText("src/App.css")).toBeInTheDocument();
  });
});

describe("memory projects", () => {
  beforeEach(stubApi);

  function projectsSection() {
    return screen.getByRole("heading", { name: "Active projects" }).closest("section")!;
  }

  it("shows renamed and user-added projects as the user's", async () => {
    await renderRoute("#/profile");
    await screen.findByRole("heading", { name: "Active projects" });

    const section = projectsSection();
    expect(within(section).getByText("Renamed from Chrome companion")).toBeInTheDocument();
    expect(within(section).getByRole("button", { name: "Edit Native capture" })).toBeInTheDocument();
    expect(within(section).getByRole("button", { name: "Remove correction for Beta launch" })).toBeInTheDocument();
    expect(within(section).getByRole("button", { name: "Hide Knov" })).toBeInTheDocument();
    expect(within(section).queryByRole("button", { name: "Edit Knov" })).not.toBeInTheDocument();
  });

  it("adds a project", async () => {
    const save = vi.spyOn(api, "saveProjectCorrection").mockResolvedValue(clone(mockProfile));
    await renderRoute("#/profile");
    await screen.findByRole("heading", { name: "Active projects" });

    fireEvent.click(within(projectsSection()).getByRole("button", { name: /Add project/ }));
    fireEvent.change(screen.getByRole("textbox", { name: "Project name" }), { target: { value: "Orion" } });
    fireEvent.click(screen.getByRole("button", { name: "Save project" }));

    await waitFor(() => expect(save).toHaveBeenCalledWith("project_add", "Orion"));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("says when adding a retired project restored it", async () => {
    vi.spyOn(api, "saveProjectCorrection").mockResolvedValue({ ...clone(mockProfile), restoredProject: "Payroll export" });
    await renderRoute("#/profile");
    await screen.findByRole("heading", { name: "Active projects" });

    fireEvent.click(within(projectsSection()).getByRole("button", { name: /Add project/ }));
    fireEvent.change(screen.getByRole("textbox", { name: "Project name" }), { target: { value: "Payroll export" } });
    fireEvent.click(screen.getByRole("button", { name: "Save project" }));

    expect(await within(projectsSection()).findByText("Payroll export was retired, so Knov restored it.")).toBeInTheDocument();
  });

  it("renames a project and edits an existing rename", async () => {
    const save = vi.spyOn(api, "saveProjectCorrection").mockResolvedValue(clone(mockProfile));
    await renderRoute("#/profile");
    await screen.findByRole("heading", { name: "Active projects" });

    fireEvent.click(within(projectsSection()).getByRole("button", { name: "Rename Knov" }));
    const input = screen.getByRole("textbox", { name: "Project name" });
    expect(input).toHaveValue("Knov");
    fireEvent.change(input, { target: { value: "Knov core" } });
    fireEvent.click(screen.getByRole("button", { name: "Save project" }));
    await waitFor(() => expect(save).toHaveBeenCalledWith("project_rename", "Knov core", "Knov"));

    fireEvent.click(within(projectsSection()).getByRole("button", { name: "Edit Native capture" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Project name" }), { target: { value: "Capture" } });
    fireEvent.click(screen.getByRole("button", { name: "Save project" }));
    await waitFor(() => expect(save).toHaveBeenCalledWith("project_rename", "Capture", "Chrome companion", "rename-capture"));
  });

  it("shows a rename error without closing the form", async () => {
    vi.spyOn(api, "saveProjectCorrection").mockRejectedValue(new Error("Choose a different name to rename the project."));
    await renderRoute("#/profile");
    await screen.findByRole("heading", { name: "Active projects" });

    fireEvent.click(within(projectsSection()).getByRole("button", { name: "Rename Knov" }));
    fireEvent.click(screen.getByRole("button", { name: "Save project" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("Choose a different name");
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("retires a project with undo, and restores retired projects", async () => {
    const retired = clone(mockProfile);
    const projects = retired.sections.find((section) => section.id === "projects")!;
    projects.items = projects.items.filter((item) => item.label !== "Knov");
    projects.retired = [...(projects.retired ?? []), { id: "retire-knov", label: "Knov", provenance: "user", correctionId: "retire-knov", correctionKind: "project_retire" }];
    const save = vi.spyOn(api, "saveProjectCorrection").mockResolvedValue({ ...retired, savedCorrectionId: "retire-knov" });
    const remove = vi.spyOn(api, "removeCorrection").mockResolvedValue(clone(mockProfile));
    await renderRoute("#/profile");
    await screen.findByRole("heading", { name: "Active projects" });

    fireEvent.click(within(projectsSection()).getByRole("button", { name: "Retire Knov" }));
    await waitFor(() => expect(save).toHaveBeenCalledWith("project_retire", "Knov"));
    expect(await within(projectsSection()).findByText("Retired Knov.")).toBeInTheDocument();
    expect(within(projectsSection()).getByText("Retired (2)")).toBeInTheDocument();

    fireEvent.click(within(projectsSection()).getByRole("button", { name: "Undo" }));
    await waitFor(() => expect(remove).toHaveBeenCalledWith("retire-knov"));
    expect(await within(projectsSection()).findByText("Restored.")).toBeInTheDocument();
    expect(within(projectsSection()).getByText("Retired (1)")).toBeInTheDocument();

    fireEvent.click(within(projectsSection()).getByText("Retired (1)"));
    fireEvent.click(within(projectsSection()).getByRole("button", { name: "Restore Payroll export" }));
    await waitFor(() => expect(remove).toHaveBeenCalledWith("retire-payroll"));
  });
});

describe("dashboard activity preview", () => {
  beforeEach(stubApi);

  it("requests a preview for the latest URL in the selected thread", async () => {
    const newestUrl = "https://www.youtube.com/watch?v=moonlight";
    dashboardWithPreviewEvents([
      previewEvent("latest-no-url", "2026-08-07T18:00:00.000Z"),
      previewEvent("latest-url", "2026-08-07T17:00:00.000Z", newestUrl, "Moonlight Sonata"),
      previewEvent("older-url", "2026-08-07T16:00:00.000Z", "https://example.com/classical"),
    ]);
    const activityPreview = vi.spyOn(api, "activityPreview").mockResolvedValue({
      kind: "youtube",
      title: "Moonlight Sonata",
      url: newestUrl,
    });

    await renderRoute("#/dashboard");

    await waitFor(() => expect(activityPreview).toHaveBeenCalledWith(newestUrl));
    expect(activityPreview).toHaveBeenCalledTimes(1);
  });

  it("keeps YouTube activity link-only without contacting the recorded site", async () => {
    const url = "https://www.youtube.com/watch?v=moonlight";
    dashboardWithPreviewEvents([
      previewEvent("youtube", "2026-08-07T17:00:00.000Z", url, "YouTube page title"),
    ]);
    vi.spyOn(api, "activityPreview").mockResolvedValue({
      kind: "youtube",
      title: "Beethoven — Moonlight Sonata",
      url,
    });

    await renderRoute("#/dashboard");

    expect(await screen.findByRole("heading", { name: "Beethoven — Moonlight Sonata" })).toBeInTheDocument();
    expect(screen.getByText(/does not contact the recorded site unless you open it/i)).toBeInTheDocument();
    expect(screen.queryByTitle("Beethoven — Moonlight Sonata")).not.toBeInTheDocument();
  });

  it("keeps generic site previews non-embedded and openable", async () => {
    const url = "https://example.com/classical-music";
    dashboardWithPreviewEvents([
      previewEvent("website", "2026-08-07T17:00:00.000Z", url, "A guide to classical music"),
    ]);
    vi.spyOn(api, "activityPreview").mockResolvedValue({
      kind: "link",
      title: "A guide to classical music",
      url,
    });

    await renderRoute("#/dashboard");

    const openResource = await screen.findByRole("link", { name: "Open resource" });
    expect(openResource).toHaveAttribute("href", url);
    expect(openResource).toHaveAttribute("target", "_blank");
    expect(document.querySelector("iframe")).not.toBeInTheDocument();
  });

  it("preserves an openable resource when preview loading fails", async () => {
    const url = "https://example.com/classical-music";
    dashboardWithPreviewEvents([
      previewEvent("website", "2026-08-07T17:00:00.000Z", url, "A guide to classical music"),
    ]);
    vi.spyOn(api, "activityPreview").mockRejectedValue(new Error("preview unavailable"));

    await renderRoute("#/dashboard");

    expect(await screen.findByText(/Preview unavailable/)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open resource" })).toHaveAttribute("href", url);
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

    fireEvent.click(screen.getByRole("button", { name: "Add correction" }));
    const dialog = screen.getByRole("dialog", { name: "Add authoritative correction" });
    fireEvent.change(within(dialog).getByLabelText("What should Knov know?"), {
      target: { value: "Project Atlas is complete" },
    });
    fireEvent.change(within(dialog).getByLabelText("Optional context"), {
      target: { value: "Do not infer that it is active." },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save as truth" }));

    await waitFor(() =>
      expect(saveCorrection).toHaveBeenCalledWith(
        "Project Atlas is complete",
        "Do not infer that it is active.",
      ),
    );
    expect(await screen.findByText("Project Atlas is complete")).toBeInTheDocument();
    expect(screen.getAllByText("user").length).toBeGreaterThan(0);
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
    await screen.findByText("Knov is local-first");

    fireEvent.click(screen.getByRole("button", { name: "Remove correction" }));

    await waitFor(() => expect(removeCorrection).toHaveBeenCalledWith("truth-local"));
    await waitFor(() => expect(screen.queryByText("Knov is local-first")).not.toBeInTheDocument());
  });
});

describe("settings privacy disclosures", () => {
  beforeEach(stubApi);

  it("shows the local model status instead of any API key setup", async () => {
    await renderRoute("#/settings");

    expect(await screen.findByText("Profiles, chat, and workflow interviews run on this Mac.")).toBeInTheDocument();
    expect(await screen.findByText("Status: Not installed")).toBeInTheDocument();
    expect(screen.queryByLabelText("API key")).not.toBeInTheDocument();
    expect(screen.queryByText(/OpenAI|Anthropic|Bedrock/)).not.toBeInTheDocument();
  });

  it("states which metadata collection includes", async () => {
    await renderRoute("#/settings");

    expect(
      await screen.findByText(
        "Foreground app, window title, selected browser history, and editor workspace-change metadata.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByText(/Git working-tree paths/i)).toBeInTheDocument();
    expect(
      screen.getByText(/never opens saved code snapshots or source contents/i),
    ).toBeInTheDocument();
  });

  it("keeps extension pairing out of the baseline settings flow", async () => {
    await renderRoute("#/settings");

    expect(
      await screen.findByText("Select local Chrome, Brave, Edge, Arc, Vivaldi, Chromium, Firefox or Safari profiles for history import and continuous backfill."),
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

  it("groups browser profiles by browser, collapses them and selects a whole browser", async () => {
    const save = vi.mocked(api.setBrowserProfiles);
    await renderRoute("#/settings");

    const chrome = await screen.findByRole("button", { name: /Google Chrome\s*2 of 2 selected/ });
    const brave = screen.getByRole("button", { name: /Brave Browser\s*0 of 1 selected/ });
    // Browsers with a selection start open; the rest start collapsed.
    expect(chrome).toHaveAttribute("aria-expanded", "true");
    expect(brave).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("checkbox", { name: /Personal/ })).not.toBeInTheDocument();

    fireEvent.click(brave);
    expect(brave).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("checkbox", { name: /Personal/ })).not.toBeChecked();

    fireEvent.click(screen.getByRole("checkbox", { name: "Select all Brave Browser profiles" }));
    await waitFor(() => expect(save).toHaveBeenCalledWith(["chrome-default", "chrome-profile-1", "brave:Default"]));
    expect(await screen.findByText(/Added 1 Brave Browser profile\./)).toBeInTheDocument();

    fireEvent.click(chrome);
    expect(chrome).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(screen.getByRole("checkbox", { name: "Select all Google Chrome profiles" }));
    await waitFor(() => expect(save).toHaveBeenLastCalledWith(["brave:Default"]));
  });

  it("explains why a browser profile cannot be imported yet", async () => {
    await renderRoute("#/settings");

    const safari = await screen.findByRole("button", { name: /Safari\s*0 of 0 selected/ });
    fireEvent.click(safari);
    const profile = screen.getByRole("checkbox", { name: /^Safari/ });
    expect(profile).toBeDisabled();
    expect(screen.getByText(/Full Disk Access, then reopen Knov/)).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Select all Safari profiles" })).toBeDisabled();
  });

  it("discloses the full scope of permanent deletion", async () => {
    await renderRoute("#/settings");

    expect(
      await screen.findByText(
        "Permanently removes local activity, profiles, corrections, recommendations, telemetry, settings, and any API keys earlier versions stored in Keychain.",
      ),
    ).toBeInTheDocument();
  });
});

describe("assistant chat", () => {
  beforeEach(stubApi);

  it("sends the full visible conversation and renders the assistant response", async () => {
    const response: ChatMessage = {
      id: "assistant-response",
      role: "assistant",
      content: "Continue validating the macOS permission bridge.",
      createdAt: "2026-07-27T17:05:00.000Z",
    };
    const chat = vi.spyOn(api, "chat").mockResolvedValue(chatRun(response));
    await renderRoute("#/assistant");

    fireEvent.change(screen.getByRole("textbox", { name: "Question about your context" }), {
      target: { value: "What should I work on?" },
    });
    fireEvent.click(screen.getByRole("button", { name: /Send/ }));

    await waitFor(() => expect(chat).toHaveBeenCalledTimes(1));
    expect(chat.mock.calls[0][1]).toBe("optimized");
    const sentMessages = chat.mock.calls[0][0];
    expect(sentMessages.map(({ role, content }) => ({ role, content }))).toEqual([
      { role: "user", content: "What should I work on?" },
    ]);
    expect(await screen.findByText(response.content)).toBeInTheDocument();
    expect(screen.getAllByText("Privacy is more important than feature count.").length).toBeGreaterThan(0);
    expect(screen.queryByText(/fewer input tokens|Context Economics/)).not.toBeInTheDocument();
  });

  it("uses one query-complete answer path without a token comparison", async () => {
    const response: ChatMessage = {
      id: "baseline-response",
      role: "assistant",
      content: "Baseline answer.",
      createdAt: "2026-07-27T17:05:00.000Z",
    };
    const chat = vi.spyOn(api, "chat").mockResolvedValue(chatRun(response));
    await renderRoute("#/assistant");

    fireEvent.change(screen.getByRole("textbox", { name: "Question about your context" }), {
      target: { value: "Compare this." },
    });
    fireEvent.click(screen.getByRole("button", { name: /Send/ }));

    await waitFor(() => expect(chat).toHaveBeenCalled());
    expect(chat.mock.calls[0][1]).toBe("optimized");
    expect(screen.queryByRole("button", { name: "Full Context" })).not.toBeInTheDocument();
    expect(await screen.findByText("Baseline answer.")).toBeInTheDocument();
    expect(screen.queryByText("Compare context payloads")).not.toBeInTheDocument();
  });

  it("reports the oldest thread evidence even when the event list is capped", async () => {
    const chat = vi.spyOn(api, "chat").mockResolvedValue(chatRun({
      id: "oldest-response",
      role: "assistant",
      content: "Used the full range.",
      createdAt: "2026-07-27T17:05:00.000Z",
    }));
    const dashboard = clone(mockDashboard);
    dashboard.threads[0] = { ...dashboard.threads[0], firstActiveAt: "2026-07-20T09:00:00.000Z" };
    vi.mocked(api.dashboard).mockResolvedValue(dashboard);
    await renderRoute("#/dashboard");

    fireEvent.click(await screen.findByRole("link", { name: /Ask with context/ }));
    fireEvent.change(await screen.findByRole("textbox", { name: "Question about your context" }), { target: { value: "Since when?" } });
    fireEvent.click(screen.getByRole("button", { name: /Send/ }));

    await waitFor(() => expect(chat).toHaveBeenCalledOnce());
    expect(chat.mock.calls[0][2]?.observedFrom).toBe("2026-07-20T09:00:00.000Z");
  });

  it("passes the selected thread as inspectable local candidate evidence", async () => {
    const response: ChatMessage = {
      id: "context-response",
      role: "assistant",
      content: "I used the selected thread.",
      createdAt: "2026-07-27T17:05:00.000Z",
    };
    const chat = vi.spyOn(api, "chat").mockResolvedValue(chatRun(response));
    await renderRoute("#/dashboard");

    fireEvent.click(await screen.findByRole("link", { name: /Ask with context/ }));
    expect(await screen.findByText("Review local candidate evidence")).toBeInTheDocument();
    fireEvent.change(screen.getByRole("textbox", { name: "Question about your context" }), { target: { value: "What next?" } });
    fireEvent.click(screen.getByRole("button", { name: /Send/ }));

    await waitFor(() => expect(chat).toHaveBeenCalledOnce());
    const sentMessages = chat.mock.calls[0][0];
    expect(sentMessages[sentMessages.length - 1]?.content).toBe("What next?");
    expect(chat.mock.calls[0][2]).toMatchObject({
      version: 1,
      subject: "Knov implementation",
      signalCount: expect.any(Number),
      modifiedFiles: ["apps/desktop/src/App.tsx"],
    });
    expect(screen.getByText(/Recent modified files \(newest first\): apps\/desktop\/src\/App\.tsx/)).toBeInTheDocument();
    expect(chat.mock.calls[0][2]?.events[0]).toMatchObject({
      appName: expect.any(String),
      source: expect.any(String),
    });
    expect(chat.mock.calls[0][2]?.events.some((event) => event.title === "Tauri 2 — Security Capabilities")).toBe(true);
    expect(chat.mock.calls[0][2]?.events.some((event) => event.resource === "v2.tauri.app/security/capabilities/")).toBe(true);
    expect(chat.mock.calls[0][2]?.events.every((event) => !event.resource?.includes("?"))).toBe(true);
  });

  it("sends a message when Enter is pressed", async () => {
    const response: ChatMessage = {
      id: "assistant-response",
      role: "assistant",
      content: "Sent from the keyboard.",
      createdAt: "2026-07-27T17:05:00.000Z",
    };
    const chat = vi.spyOn(api, "chat").mockResolvedValue(chatRun(response));
    await renderRoute("#/assistant");

    const composer = screen.getByRole("textbox", { name: "Question about your context" });
    fireEvent.change(composer, { target: { value: "Send this with Enter" } });
    fireEvent.keyDown(composer, { key: "Enter", code: "Enter" });

    await waitFor(() => expect(chat).toHaveBeenCalledTimes(1));
    const sentMessages = chat.mock.calls[0][0];
    expect(sentMessages[sentMessages.length - 1]?.content).toBe("Send this with Enter");
    expect(await screen.findByText(response.content)).toBeInTheDocument();
  });

  it("inserts a newline with Shift+Enter instead of sending", async () => {
    const chat = vi.spyOn(api, "chat");
    await renderRoute("#/assistant");

    const composer = screen.getByRole("textbox", { name: "Question about your context" });
    fireEvent.change(composer, { target: { value: "First line" } });
    fireEvent.keyDown(composer, { key: "Enter", code: "Enter", shiftKey: true });

    expect(chat).not.toHaveBeenCalled();
  });

  it("does not send whitespace-only messages", async () => {
    const chat = vi.spyOn(api, "chat");
    await renderRoute("#/assistant");

    fireEvent.change(screen.getByRole("textbox", { name: "Question about your context" }), {
      target: { value: "   " },
    });

    expect(screen.getByRole("button", { name: /Send/ })).toBeDisabled();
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
    await renderRoute("#/assistant");

    fireEvent.change(screen.getByRole("textbox", { name: "Question about your context" }), {
      target: { value: "What should I work on?" },
    });
    fireEvent.click(screen.getByRole("button", { name: /Send/ }));

    expect(await screen.findByRole("heading", { name: "Immediate" })).toBeInTheDocument();
    expect(screen.getByText("next steps").tagName).toBe("STRONG");

    const answer = screen.getByRole("heading", { name: "Immediate" }).closest("article")!;
    const lists = within(answer).getAllByRole("list");
    expect(lists).toHaveLength(2);
    expect(within(lists[0]).getAllByRole("listitem")).toHaveLength(2);
    expect(within(lists[1]).getAllByRole("listitem")).toHaveLength(2);
  });
});
