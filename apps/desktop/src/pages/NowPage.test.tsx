import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import { requestAskFocus } from "./NowPage";
import App from "../App";
import { licenseApi } from "../components/AccountAccess";
import { clearResourceCache } from "../hooks/useResource";
import { api } from "../lib/api";
import { mockAgentReports, mockBrowsers, mockContextOverview, mockDashboard, mockPredictionDashboard, mockProfile, mockSettings } from "../lib/mockData";
import { FORGET_FACT_EVENT } from "../lib/privacyEvents";
import type { AgentProjectReport, CaptureState, ChatRunResult, McpClient, McpOverview, ProjectMemory, ProjectMemoryItem, ProjectRecord, ProjectsProgress, WorkSearchResult } from "../types";

const clone = <T,>(value: T): T => structuredClone(value);

function chatResult(content: string): ChatRunResult {
  return { message: { id: `answer-${content.length}`, role: "assistant", content, createdAt: new Date().toISOString() }, retrievedMemories: [] };
}

function searchResult(overrides: Partial<WorkSearchResult> = {}): WorkSearchResult {
  return {
    query: "tauri",
    rangeLabel: "the last 7 days",
    terms: ["tauri"],
    hits: [{
      kind: "activity",
      title: "Tauri permissions guide",
      url: "https://example.com/tauri-permissions",
      appName: "Google Chrome",
      lastSeenAt: new Date(Date.now() - 5 * 60_000).toISOString(),
      occurrences: 3,
    }],
    ...overrides,
  };
}

function client(overrides: Partial<McpClient> = {}): McpClient {
  return { id: "client-1", label: "Claude Code", kind: "claude_code", status: "approved", grants: [], ...overrides };
}

function mcp(overrides: Partial<McpOverview> = {}): McpOverview {
  return { clients: [], pending: [], sharingPaused: false, serverRunning: true, ...overrides };
}

function stubApi() {
  sessionStorage.clear();
  vi.spyOn(api, "settings").mockResolvedValue(clone(mockSettings));
  vi.spyOn(api, "dashboard").mockResolvedValue(clone(mockDashboard));
  vi.spyOn(api, "activity").mockResolvedValue(clone(mockDashboard.recentActivity));
  vi.spyOn(api, "screenContext").mockResolvedValue({ enabled: false, accessibilityTrusted: false, modelReady: false, pendingSnapshots: 0, nextSummaryAt: null, segments: [] });
  vi.spyOn(api, "profile").mockResolvedValue(clone(mockProfile));
  vi.spyOn(api, "browserProfiles").mockResolvedValue(clone(mockBrowsers));
  vi.spyOn(api, "mcpOverview").mockResolvedValue(mcp());
  // The goal and open items belong to the thread Memoprism says is active.
  vi.spyOn(api, "contextOverview").mockResolvedValue({ ...clone(mockContextOverview), state: { ...clone(mockContextOverview.state), activeThread: "Memoprism implementation" } });
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "notInstalled" });
  vi.spyOn(api, "predictionsDashboard").mockResolvedValue(clone(mockPredictionDashboard));
  vi.spyOn(api, "openResource").mockResolvedValue(undefined);
  vi.spyOn(api, "recordProductEvent").mockResolvedValue(undefined);
  vi.spyOn(api, "searchWork").mockImplementation(async (query, project) => searchResult({ query, ...(project ? { project: "Memoprism implementation" } : {}) }));
  vi.spyOn(api, "chat").mockResolvedValue(chatResult("You were validating the permission bridge."));
  vi.spyOn(api, "projectBrief").mockResolvedValue(null);
}

const SECONDS_PER_DAY = 86_400;
const nowSeconds = () => Math.floor(Date.now() / 1000);

function yesterdayActivity() {
  const at = new Date();
  at.setDate(at.getDate() - 1);
  at.setHours(12, 0, 0, 0);
  return { lastRecordedAt: Math.floor(at.getTime() / 1000), recent: [] };
}

function project(id: string, name: string, overrides: Partial<ProjectRecord> = {}): ProjectRecord {
  return {
    id, name, description: "", status: "active", origin: "user", pinned: false, aliases: [],
    createdAt: nowSeconds() - 30 * SECONDS_PER_DAY, updatedAt: nowSeconds() - SECONDS_PER_DAY, ...overrides,
  };
}

function memoryItem(overrides: Partial<ProjectMemoryItem>): ProjectMemoryItem {
  return {
    id: "mem", projectKey: "atlas", kind: "decision", text: "A decision", provenance: "inferred", status: "current", certainty: "medium",
    reasoning: null, sourceAgent: null, sourceAgentName: null, supersededBy: null, resolvedBy: null, conflictsWith: null,
    createdAt: nowSeconds() - 3600, lastSupportedAt: nowSeconds() - 3600, updatedAt: nowSeconds() - 3600, userEdited: false, evidence: [], ...overrides,
  };
}

function memoryFor(name: string, items: ProjectMemoryItem[]): ProjectMemory {
  return { project: { id: name.toLowerCase(), key: name.toLowerCase(), name, aliases: [] }, items };
}

function report(overrides: Partial<AgentProjectReport>): AgentProjectReport {
  return { ...clone(mockAgentReports[0]), ...overrides };
}

async function renderNow() {
  window.location.hash = "#/dashboard";
  const view = render(<App />);
  await screen.findByRole("heading", { level: 2, name: "Continue working" });
  return view;
}

function section(name: string) {
  return screen.getByRole("heading", { level: 2, name }).closest("section") as HTMLElement;
}

async function ask(question: string) {
  fireEvent.change(await screen.findByRole("textbox", { name: "Ask about your work" }), { target: { value: question } });
  fireEvent.click(screen.getByRole("button", { name: "Ask" }));
}

function hitsRegion() {
  return screen.getByRole("heading", { name: /^Found in/ }).closest(".now-hits") as HTMLElement;
}

describe("Now status line", () => {
  beforeEach(stubApi);

  it("says capture is on and when it last recorded", async () => {
    await renderNow();

    const status = screen.getByLabelText("Memoprism status");
    expect(within(status).getByText(/Capturing on this Mac/)).toBeInTheDocument();
    expect(await within(status).findByText("Last recorded 12 minutes ago")).toBeInTheDocument();
  });

  it("uses the newest event, not the last project session", async () => {
    vi.spyOn(api, "nowActivity").mockResolvedValue({ lastRecordedAt: nowSeconds() - 120, recent: [] });
    vi.spyOn(api, "listProjects").mockResolvedValue([project("p", "Atlas", { lastActiveAt: nowSeconds() - 3 * 3600 })]);
    await renderNow();

    expect(await within(screen.getByLabelText("Memoprism status")).findByText("Last recorded 2 minutes ago")).toBeInTheDocument();
  });

  it("says no AI apps are connected and links to connect one", async () => {
    await renderNow();

    const status = screen.getByLabelText("Memoprism status");
    expect(within(status).getByText(/No AI apps connected/)).toBeInTheDocument();
    expect(within(status).getByRole("link", { name: "Connect one" })).toHaveAttribute("href", "#/agents");
    expect(within(status).queryByText(/can use your context/)).not.toBeInTheDocument();
  });

  it("names an approved AI app and links to review its access", async () => {
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client()] }));
    await renderNow();

    const status = screen.getByLabelText("Memoprism status");
    expect(await within(status).findByText(/Claude Code can use your context/)).toBeInTheDocument();
    expect(within(status).getByRole("link", { name: "Review access" })).toHaveAttribute("href", "#/agents");
    expect(within(status).queryByText(/No AI apps connected/)).not.toBeInTheDocument();
  });

  it("names an AI app as the user knows it, not by its raw reported name", async () => {
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client({ label: "Claude Code (setup)", reportedName: "claude-code" })] }));
    await renderNow();

    expect(await within(screen.getByLabelText("Memoprism status")).findByText(/Claude Code \(setup\) can use your context/)).toBeInTheDocument();
  });

  it("does not count pending or revoked AI apps as connected", async () => {
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client({ status: "pending" }), client({ id: "client-2", status: "revoked" })] }));
    await renderNow();

    const status = screen.getByLabelText("Memoprism status");
    expect(await within(status).findByText(/No AI apps connected/)).toBeInTheDocument();
  });

  it("summarises more than two AI apps", async () => {
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [
      client({ id: "a", label: "Claude Code" }),
      client({ id: "b", label: "Cursor", kind: "cursor" }),
      client({ id: "c", label: "Codex", kind: "codex" }),
    ] }));
    await renderNow();

    expect(await within(screen.getByLabelText("Memoprism status")).findByText(/Claude Code, Cursor and 1 more can use your context/)).toBeInTheDocument();
  });

  it("says AI app sharing is paused", async () => {
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client()], sharingPaused: true }));
    await renderNow();

    expect(await within(screen.getByLabelText("Memoprism status")).findByText(/Sharing with AI apps paused/)).toBeInTheDocument();
  });

  it("offers to resume a paused capture from the status line", async () => {
    const paused: CaptureState = { state: "paused", inExcludedWindow: false, label: "Paused for 1 hour" };
    vi.spyOn(api, "captureState").mockResolvedValue(paused);
    vi.spyOn(api, "setCapturePause").mockResolvedValue({ state: "capturing", inExcludedWindow: false, label: "Capturing" });
    await renderNow();

    const status = screen.getByLabelText("Memoprism status");
    expect(await within(status).findByText("Paused for 1 hour")).toBeInTheDocument();
    fireEvent.click(within(status).getByRole("button", { name: "Resume" }));

    await waitFor(() => expect(api.setCapturePause).toHaveBeenCalledWith("resume"));
  });
});

describe("Now layout", () => {
  beforeEach(stubApi);

  it("puts ask, recent work and projects before fact review, then attention and recently remembered", async () => {
    await renderNow();

    const ask = screen.getByRole("region", { name: "Ask about your work" });
    const continuing = section("Continue working");
    const attention = (await screen.findByRole("heading", { level: 2, name: "Needs your attention" })).closest("section")!;
    const remembered = (await screen.findByRole("heading", { level: 2, name: "Recently remembered" })).closest("section")!;
    const follows = (a: Node, b: Node) => Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
    expect(screen.getByRole("heading", { level: 1, name: "Now" })).not.toHaveClass("sr-only");
    expect(follows(ask, continuing)).toBe(true);
    const facts = await screen.findByRole("region", { name: "Is this right about you?" });
    const recent = section("Recent work");
    expect(follows(ask, recent)).toBe(true);
    expect(follows(recent, continuing)).toBe(true);
    expect(follows(continuing, facts)).toBe(true);
    expect(follows(facts, attention)).toBe(true);
    expect(follows(continuing, attention)).toBe(true);
    expect(follows(attention, remembered)).toBe(true);
  });

  it("keeps one project's detail off Now: no where-you-left-off, objective, decisions or brief block", async () => {
    await renderNow();

    expect(screen.queryByText("Where you left off")).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Context for your AI" })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: /Recent decisions|Pending work|Current objective/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "Recent work" })).not.toBeInTheDocument();
    expect(api.dashboard).not.toHaveBeenCalled();
  });

  it("does not take focus when Now opens", async () => {
    await renderNow();

    expect(screen.getByRole("textbox", { name: "Ask about your work" })).not.toHaveFocus();
  });

  it("focuses the question box on mount when focus was requested before Now opened", async () => {
    requestAskFocus();
    window.location.hash = "#/dashboard";
    render(<App />);

    await waitFor(() => expect(screen.getByRole("textbox", { name: "Ask about your work" })).toHaveFocus());
  });

  it("focuses the question box straight away when focus is requested while Now is open", async () => {
    await renderNow();

    act(() => requestAskFocus());

    expect(screen.getByRole("textbox", { name: "Ask about your work" })).toHaveFocus();
  });

  it("removes the old Now furniture", async () => {
    await renderNow();

    for (const gone of [/Pick up where you left off/, /Resume thread/, /Switch thread/, /Give feedback/, /Recent threads/, /Current context status/, /Refresh profile/]) {
      expect(screen.queryByText(gone)).not.toBeInTheDocument();
    }
  });
});

describe("Now: recent work", () => {
  beforeEach(stubApi);

  const visit = {
    title: "Keyboard shortcuts", appName: "Safari", url: "https://guide.example/keys",
    startedAt: new Date().toISOString(), source: "chrome_history" as const,
  };

  it("shows evidence before a project exists and opens the page only on request", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([]);
    vi.spyOn(api, "nowActivity").mockResolvedValue({ lastRecordedAt: nowSeconds(), recent: [visit] });
    await renderNow();
    const recent = within(await screen.findByRole("region", { name: "Recent work" }));
    expect(recent.getByRole("link", { name: "See Keyboard shortcuts in Activity" }))
      .toHaveAttribute("href", `#/activity?at=${encodeURIComponent(visit.startedAt)}`);
    expect(recent.getByText(/guide\.example/)).toBeInTheDocument();
    expect(api.chat).not.toHaveBeenCalled();
    expect(api.openResource).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Today’s work" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Yesterday’s work" })).not.toBeInTheDocument();
    fireEvent.click(recent.getByRole("button", { name: /Open Keyboard shortcuts in your browser/ }));
    expect(api.openResource).toHaveBeenCalledWith(visit.url);
  });

  it("remembers Hide without storing activity or requesting titles while hidden", async () => {
    const load = vi.spyOn(api, "nowActivity").mockImplementation(async (include) => ({
      lastRecordedAt: nowSeconds(), recent: include ? [visit] : [],
    }));
    await renderNow();
    fireEvent.click(await screen.findByRole("button", { name: "Hide recent work" }));
    expect(screen.queryByText(visit.title)).not.toBeInTheDocument();
    expect(load).toHaveBeenLastCalledWith(false);
    expect(localStorage.getItem("memoprism.hide-recent-work")).toBe("true");
    expect(JSON.stringify({ ...localStorage, ...sessionStorage })).not.toContain(visit.title);
    const show = screen.getByRole("button", { name: "Show recent work" });
    show.focus();
    fireEvent.click(show);
    expect(await screen.findByText(visit.title)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Hide recent work" })).toHaveFocus();
    expect(load).toHaveBeenLastCalledWith(true);
  });

  it("drops visible rows and pending results when exclusions change", async () => {
    const empty = { lastRecordedAt: null, recent: [] };
    let finish!: (value: { lastRecordedAt: number; recent: typeof visit[] }) => void;
    const load = vi.spyOn(api, "nowActivity").mockResolvedValue(empty)
      .mockResolvedValueOnce({ lastRecordedAt: nowSeconds(), recent: [visit] })
      .mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
    await renderNow();
    await screen.findByText(visit.title);
    fireEvent.focus(window);
    expect(load).toHaveBeenCalledTimes(2);
    act(() => clearResourceCache("save_settings"));
    expect(screen.queryByText(visit.title)).not.toBeInTheDocument();
    await act(async () => finish({ lastRecordedAt: nowSeconds(), recent: [visit] }));
    expect(screen.queryByText(visit.title)).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Example questions")).not.toBeInTheDocument();
    expect(screen.getByText(/No activity yet. You can search/)).toBeInTheDocument();
  });

  it("offers a way back to Activity when no safe link is available", async () => {
    vi.spyOn(api, "nowActivity").mockResolvedValue({ lastRecordedAt: nowSeconds(), recent: [{ ...visit, url: "file:///private" }] });
    await renderNow();
    const recent = within(await screen.findByRole("region", { name: "Recent work" }));
    expect(recent.queryByRole("button", { name: /Open/ })).not.toBeInTheDocument();
    expect(within(recent.getByRole("listitem")).getByRole("link")).toHaveTextContent("View in Activity");
    expect(recent.getByRole("link", { name: "See Keyboard shortcuts in Activity" })).toHaveAttribute("href", `#/activity?at=${encodeURIComponent(visit.startedAt)}`);
  });
});

describe("Now: continue working", () => {
  beforeEach(stubApi);

  it("lists up to four active projects by last activity, not pinning, each linking to its Overview", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([
      project("p-old-pinned", "Old pinned", { pinned: true, lastActiveAt: nowSeconds() - 9 * SECONDS_PER_DAY }),
      project("p-1", "Newest", { lastActiveAt: nowSeconds() - 300, latestHeadline: "Drafted the migration plan." }),
      project("p-2", "Second", { lastActiveAt: nowSeconds() - 3 * 3600 }),
      project("p-3", "Third", { lastActiveAt: nowSeconds() - 2 * SECONDS_PER_DAY }),
      project("p-4", "Fourth", { lastActiveAt: nowSeconds() - 4 * SECONDS_PER_DAY }),
      project("p-archived", "Archived", { status: "archived", lastActiveAt: nowSeconds() - 60 }),
      project("p-suggested", "Suggested", { status: "suggested", lastActiveAt: nowSeconds() - 60 }),
    ]);
    await renderNow();

    const continuing = section("Continue working");
    const links = await within(continuing).findAllByRole("link", { name: /Newest|Second|Third|Fourth|Old pinned|Archived|Suggested/ });
    expect(links.map((link) => link.textContent)).toEqual(["Newest", "Second", "Third", "Fourth"]);
    expect(links[0]).toHaveAttribute("href", "#/projects/p-1");
    expect(within(continuing).getByText("Drafted the migration plan.")).toBeInTheDocument();
    expect(within(continuing).getByText("5 minutes ago")).toBeInTheDocument();
    expect(within(continuing).getByRole("link", { name: /All projects/ })).toHaveAttribute("href", "#/projects");
  });

  it("prepares AI context for one project with the existing brief, scoped to that project", async () => {
    await renderNow();

    fireEvent.click(await within(section("Continue working")).findByRole("button", { name: "Prepare an AI brief for Research Copilot" }));

    expect(await screen.findByRole("textbox", { name: "Brief for your AI" })).toBeInTheDocument();
    expect(api.projectBrief).toHaveBeenCalledWith("prj_research_copilot", undefined, 3000, undefined);
    expect(screen.getByRole("button", { name: "Prepare an AI brief for Research Copilot" })).toHaveAttribute("aria-expanded", "true");

    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByRole("textbox", { name: "Brief for your AI" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Prepare an AI brief for Research Copilot" })).toHaveFocus();
  });

  it("offers to create a project, or review suggestions, when there are no projects", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([project("p-s", "Thesis", { status: "suggested" })]);
    await renderNow();

    const continuing = section("Continue working");
    expect(await within(continuing).findByText(/No projects yet/)).toBeInTheDocument();
    expect(within(continuing).getByRole("link", { name: "Review 1 suggested project" })).toHaveAttribute("href", "#/projects");
    fireEvent.click(within(continuing).getByRole("button", { name: "Create project" }));
    expect(await screen.findByRole("dialog", { name: "Create project" })).toBeInTheDocument();
  });

  it("says when projects have no activity yet, and points to what's been recorded", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([project("p-new", "Fresh start")]);
    vi.spyOn(api, "nowActivity").mockResolvedValue({ lastRecordedAt: null, recent: [] });
    await renderNow();

    const continuing = section("Continue working");
    expect(await within(continuing).findByText("No activity linked yet")).toBeInTheDocument();
    expect(within(continuing).getByText(/No activity on your projects yet/)).toBeInTheDocument();
    expect(within(continuing).getByRole("link", { name: "See what's been recorded" })).toHaveAttribute("href", "#/activity");
  });

  it("does not repeat the activity empty state when recent work is already visible", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([project("p-new", "Fresh start")]);
    await renderNow();
    await screen.findByRole("region", { name: "Recent work" });
    expect(within(section("Continue working")).getByText("No activity linked yet")).toBeInTheDocument();
    expect(within(section("Continue working")).queryByText(/No activity on your projects yet/)).not.toBeInTheDocument();
  });

  it("explains paused capture when there is nothing to pick up, and offers to resume", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([]);
    vi.spyOn(api, "captureState").mockResolvedValue({ state: "paused", inExcludedWindow: false, label: "Paused for 1 hour" });
    vi.spyOn(api, "setCapturePause").mockResolvedValue({ state: "capturing", inExcludedWindow: false, label: "Capturing" });
    await renderNow();

    const continuing = section("Continue working");
    expect(await within(continuing).findByText(/Paused for 1 hour\. Nothing is recorded until capture resumes\./)).toBeInTheDocument();
    fireEvent.click(within(continuing).getByRole("button", { name: /Resume/ }));
    await waitFor(() => expect(api.setCapturePause).toHaveBeenCalledWith("resume"));
  });

  it("offers to turn capture on when it is off, without turning it on by itself", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([]);
    vi.mocked(api.settings).mockResolvedValue({ ...clone(mockSettings), collectionStatus: { ...mockSettings.collectionStatus, enabled: false } });
    vi.spyOn(api, "setCollectionEnabled").mockResolvedValue(clone(mockSettings));
    await renderNow();

    const start = await within(section("Continue working")).findByRole("button", { name: "Turn capture on" });
    expect(api.setCollectionEnabled).not.toHaveBeenCalled();
    fireEvent.click(start);
    expect(api.setCollectionEnabled).toHaveBeenCalledWith(true);
    expect(await screen.findByRole("link", { name: "See what's been recorded" })).toBeInTheDocument();
  });
});

describe("Now: needs your attention", () => {
  beforeEach(() => {
    stubApi();
    vi.spyOn(api, "listProjects").mockResolvedValue([
      project("prj_atlas", "Atlas", { aliases: ["Atlas v1"], lastActiveAt: nowSeconds() - 600 }),
      project("prj_quiet", "Quiet", { lastActiveAt: nowSeconds() - 3600 }),
    ]);
    vi.spyOn(api, "agentReports").mockResolvedValue([]);
    vi.spyOn(api, "projectMemory").mockResolvedValue([]);
  });

  it("is hidden when nothing needs the user", async () => {
    await renderNow();
    await waitFor(() => expect(api.projectMemory).toHaveBeenCalled());

    expect(screen.queryByRole("heading", { name: "Needs your attention" })).not.toBeInTheDocument();
  });

  it("asks only the question on offer, by name, and none about a project that left the list", async () => {
    const [review] = (await api.projectsProgress("7d")).reviews;
    const progress = async (...projectIds: string[]) => ({ ...(await previewProgress), reviews: projectIds.map((projectId, index) => ({ ...review, id: `r${index}`, projectId })) });
    const previewProgress = api.projectsProgress("7d");
    const load = vi.spyOn(api, "projectsProgress").mockResolvedValue(await progress("prj_atlas", "prj_gone"));
    const offer = vi.spyOn(api, "offerProgressReview").mockResolvedValue({ reviewId: "r0" });
    const first = await renderNow();
    const link = await screen.findByRole("link", { name: "Review: Atlas: Is the case study draft finished?" });
    expect(link).toHaveAttribute("href", "#/projects/prj_atlas");
    first.unmount();
    clearResourceCache();
    load.mockResolvedValue(await progress("prj_atlas", "prj_quiet"));
    offer.mockResolvedValue({ reviewId: "r1" });
    const second = await renderNow();
    expect(await screen.findByRole("link", { name: "Review: Quiet: Is the case study draft finished?" })).toHaveAttribute("href", "#/projects/prj_quiet");
    expect(screen.getAllByRole("link", { name: /^Review: .+\?$/ })).toHaveLength(1);
    second.unmount();
    clearResourceCache();
    load.mockResolvedValue(await progress("prj_atlas", "prj_gone"));
    await renderNow();
    await waitFor(() => expect(offer).toHaveBeenCalledTimes(3));
    await act(async () => {});
    expect(screen.queryByRole("link", { name: /^Review: .+\?$/ })).not.toBeInTheDocument();
  });

  it("shows a project's pending item, and keeps the projects when progress can't load", async () => {
    vi.mocked(api.listProjects).mockResolvedValue([project("prj_portfolio", "Portfolio Website", { lastActiveAt: nowSeconds() - 600 })]);
    const first = await renderNow();
    expect(await within(section("Continue working")).findByText("Client approval of the case study")).toBeVisible();
    first.unmount();
    clearResourceCache();
    vi.spyOn(api, "projectsProgress").mockRejectedValue(new Error("Busy"));
    await renderNow();
    expect(await within(section("Continue working")).findByText("Portfolio Website")).toBeVisible();
    expect(await within(section("Continue working")).findByRole("alert")).toHaveTextContent("Couldn't check for pending work and updates to review: Busy");
    expect(screen.queryByText("Pending:")).not.toBeInTheDocument();
  });

  it("lists AI app requests, suggested projects, memory conflicts and last week's AI app updates, each linking to where to act", async () => {
    const request = { id: "request-1", clientId: "client-1", kind: "connect" as const, status: "pending", createdAt: 1, expiresAt: 2 };
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client()], pending: [request, { ...request, id: "request-2" }] }));
    vi.mocked(api.listProjects).mockResolvedValue([
      project("prj_atlas", "Atlas", { aliases: ["Atlas v1"], lastActiveAt: nowSeconds() - 600 }),
      project("prj_new", "Garden", { status: "suggested" }),
    ]);
    vi.mocked(api.projectMemory).mockResolvedValue([memoryFor("Atlas v1", [memoryItem({ id: "c1", conflictsWith: "c2" }), memoryItem({ id: "c3", conflictsWith: "c4", status: "superseded" })])]);
    vi.mocked(api.agentReports).mockResolvedValue([
      report({ id: "r1", projectKey: "atlas", projectName: "Atlas", receivedAt: nowSeconds() - 3600 }),
      report({ id: "r2", projectKey: "atlas v1", projectName: undefined, receivedAt: nowSeconds() - 2 * SECONDS_PER_DAY }),
      report({ id: "r-old", projectKey: "atlas", projectName: "Atlas", receivedAt: nowSeconds() - 9 * SECONDS_PER_DAY }),
      report({ id: "r-unknown", projectKey: "nobody", projectName: "Nobody", receivedAt: nowSeconds() - 60 }),
    ]);
    await renderNow();

    const attention = (await screen.findByRole("heading", { level: 2, name: "Needs your attention" })).closest("section")!;
    await within(attention).findByText("2 new updates from your AI apps on Atlas in the last 7 days");
    const rows = within(attention).getAllByRole("listitem").map((row) => row.firstChild?.textContent);
    expect(rows).toEqual([
      "2 AI app requests waiting for your approval",
      "Memoprism noticed 1 possible project",
      "1 memory item in Atlas conflicts with another",
      "2 new updates from your AI apps on Atlas in the last 7 days",
    ]);
    const links = within(attention).getAllByRole("link").map((link) => link.getAttribute("href"));
    expect(links).toEqual(["#/agents", "#/projects", "#/projects/prj_atlas/context", "#/projects/prj_atlas/context"]);
  });

  it("does not list AI app requests in the status line as well", async () => {
    const request = { id: "request-1", clientId: "client-1", kind: "connect" as const, status: "pending", createdAt: 1, expiresAt: 2 };
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ pending: [request] }));
    await renderNow();

    expect(await screen.findByText("1 AI app request waiting for your approval")).toBeInTheDocument();
    expect(within(screen.getByLabelText("Memoprism status")).queryByText(/waiting/)).not.toBeInTheDocument();
  });
});

describe("Now: recently remembered", () => {
  beforeEach(stubApi);

  it("shows decisions and confirmed items across projects, newest first, linking to each project's Context", async () => {
    await renderNow();

    const remembered = (await screen.findByRole("heading", { level: 2, name: "Recently remembered" })).closest("section")!;
    const items = within(remembered).getAllByRole("listitem");
    expect(items[0]).toHaveTextContent("Ship the Memoprism desktop alpha with local-only collection");
    expect(items[0]).toHaveTextContent("You confirmed");
    expect(items[1]).toHaveTextContent("Use Tauri capabilities instead of a custom permission bridge");
    expect(items[1]).toHaveTextContent("Decision · Reported by Claude Code");
    expect(within(items[0]).getByRole("link", { name: "Memoprism" })).toHaveAttribute("href", "#/projects/prj_memoprism/context");
    expect(within(remembered).queryByText("Use Electron for the desktop shell")).not.toBeInTheDocument();
  });

  it("is hidden when nothing was remembered recently", async () => {
    vi.spyOn(api, "projectMemory").mockResolvedValue([memoryFor("Memoprism", [memoryItem({ provenance: "user_confirmed", updatedAt: nowSeconds() - 60 * SECONDS_PER_DAY })])]);
    await renderNow();
    await waitFor(() => expect(api.projectMemory).toHaveBeenCalled());

    expect(screen.queryByRole("heading", { name: "Recently remembered" })).not.toBeInTheDocument();
  });

  it("holds its place while it reloads, and gives it up once there is nothing to show", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([project("atlas", "Atlas")]);
    vi.spyOn(api, "agentReports").mockResolvedValue([]);
    const load = vi.spyOn(api, "projectMemory").mockResolvedValue([memoryFor("Atlas", [memoryItem({})])]);
    const { container } = await renderNow();
    await screen.findByRole("heading", { level: 2, name: "Recently remembered" });

    let finish!: (memory: ProjectMemory[]) => void;
    load.mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    act(() => clearResourceCache(FORGET_FACT_EVENT));

    expect(screen.queryByRole("heading", { level: 2, name: "Recently remembered" })).not.toBeInTheDocument();
    expect(container.querySelector(".home-pair")).toBeEmptyDOMElement();

    await act(async () => finish([]));
    await waitFor(() => expect(container.querySelector(".home-pair")).toBeNull());
  });
});

describe("Now without the on-device model", () => {
  beforeEach(stubApi);

  it("shows only stored headlines, never a made-up summary, and still searches", async () => {
    (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {};
    vi.spyOn(licenseApi, "status").mockResolvedValue({ active: true, expiresAt: null, email: null });
    vi.spyOn(api, "captureState").mockResolvedValue({ state: "capturing", inExcludedWindow: false, label: "Capturing" });
    vi.spyOn(api, "listProjects").mockResolvedValue([
      project("p-1", "Atlas", { lastActiveAt: nowSeconds() - 120 }),
      project("p-2", "Beacon", { lastActiveAt: nowSeconds() - 7200, latestHeadline: "Reviewed the launch checklist." }),
    ]);
    vi.spyOn(api, "agentReports").mockResolvedValue([]);
    vi.spyOn(api, "projectMemory").mockResolvedValue([]);
    vi.spyOn(api, "nowActivity").mockResolvedValue({ lastRecordedAt: nowSeconds(), recent: [
      { title: "Proposal", appName: "Pages", startedAt: new Date().toISOString(), source: "app_focus" },
    ] });
    const open = vi.spyOn(api, "openApplication").mockRejectedValueOnce(new Error("Unavailable")).mockResolvedValue(undefined);
    await renderNow();

    const continuing = section("Continue working");
    const atlas = (await within(continuing).findByRole("link", { name: "Atlas" })).closest("li")!;
    expect(atlas.querySelector("p")).toBeNull();
    expect(within(continuing).getByText("Reviewed the launch checklist.")).toBeInTheDocument();
    expect(await screen.findByText(/On-device answers aren't ready yet\./)).toBeInTheDocument();
    expect(open).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole("button", { name: "Open Pages" }));
    fireEvent.click(await screen.findByRole("button", { name: "Retry opening Pages" }));
    expect(open).toHaveBeenCalledTimes(2);
    expect(open).toHaveBeenLastCalledWith("Pages");
    expect(api.openResource).not.toHaveBeenCalled();

    await ask("launch");

    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("launch"));
    expect(api.chat).not.toHaveBeenCalled();
  });
});

describe("asking from Now", () => {
  beforeEach(stubApi);

  it("searches activity and asks the model with the same question", async () => {
    await renderNow();

    await ask("What was I reading about Tauri?");

    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    expect(api.searchWork).toHaveBeenCalledWith("What was I reading about Tauri?");
    expect(vi.mocked(api.chat).mock.calls[0][2]).toBeUndefined();
    expect(vi.mocked(api.chat).mock.calls[0][3]).toBeUndefined();
    expect(vi.mocked(api.chat).mock.calls[0][0].at(-1)).toMatchObject({ role: "user", content: "What was I reading about Tauri?" });
    expect(vi.mocked(api.chat).mock.calls[0][1]).toBe("optimized");
    expect(vi.mocked(api.recordProductEvent).mock.calls.filter(([event]) => event !== "app_opened")).toEqual([["question_asked"]]);
  });

  it("renders the question and the markdown answer", async () => {
    vi.mocked(api.chat).mockResolvedValue(chatResult("You read **three pages** about capabilities."));
    await renderNow();

    await ask("What did I read?");

    expect(await screen.findByText("three pages")).toBeInTheDocument();
    expect(screen.getByText("three pages").tagName).toBe("STRONG");
    expect(screen.getByText("What did I read?")).toBeInTheDocument();
  });

  it("lists what Memoprism found, with when and how often", async () => {
    await renderNow();

    await ask("tauri");

    expect(await screen.findByRole("heading", { name: "Found in the last 7 days" })).toBeInTheDocument();
    const hits = within(hitsRegion());
    expect(hits.getByText("Tauri permissions guide")).toBeInTheDocument();
    expect(hits.getByText("Seen")).toBeInTheDocument();
    expect(hits.getByText(/example\.com · 5 minutes ago · seen 3 times/)).toBeInTheDocument();
  });

  it("opens a found page in the browser through the desktop API", async () => {
    await renderNow();
    await ask("tauri");

    await screen.findByRole("heading", { name: /^Found in/ });
    fireEvent.click(within(hitsRegion()).getByRole("button", { name: "Open Tauri permissions guide in your browser" }));

    await waitFor(() => expect(api.openResource).toHaveBeenCalledWith("https://example.com/tauri-permissions"));
  });

  it("does not offer to open a hit that has no web address", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [{ kind: "screen", title: "Editing App.tsx", detail: "Working on the Now page", lastSeenAt: new Date().toISOString() }] }));
    await renderNow();

    await ask("editing");

    expect(await screen.findByText("Editing App.tsx")).toBeInTheDocument();
    expect(within(hitsRegion()).getByText("On screen")).toBeInTheDocument();
    expect(within(hitsRegion()).queryByRole("button")).not.toBeInTheDocument();
  });

  it("marks memory hits as inferred or written by the user", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [
      { kind: "memory", title: "Prefers local-first tools", userConfirmed: true },
      { kind: "memory", title: "Interested in Rust", userConfirmed: false },
    ] }));
    await renderNow();

    await ask("preferences");

    expect(await screen.findByText("You wrote this")).toBeInTheDocument();
    expect(screen.getByText("Memoprism's guess")).toBeInTheDocument();
  });

  it("finds the facts and decisions the user approved, and labels them", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [
      { kind: "memory", title: "Building a coffee tracking app", source: "fact", userConfirmed: true },
      { kind: "memory", title: "Client sites run on one server", source: "decision", userConfirmed: true },
    ] }));
    await renderNow();
    ask("What app am I building?");

    const fact = (await screen.findByText("Building a coffee tracking app")).closest("li")!;
    expect(fact).toHaveTextContent("About you");
    expect(fact).toHaveTextContent("You approved this");
    expect(screen.getByText("Client sites run on one server").closest("li")).toHaveTextContent("Your decision");
  });

  it("says when nothing matched and what Memoprism searches", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel: "the last 30 days", terms: ["zebra", "crossing"], hits: [] }));
    await renderNow();

    await ask("zebra crossing");

    expect(await screen.findByText(/Nothing from the last 30 days matched “zebra crossing”/)).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: /^Found in/ })).not.toBeInTheDocument();
  });

  it("says a period was empty instead of suggesting other words", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel: "yesterday", terms: [], hits: [], wholePeriod: true }));
    await renderNow();

    await ask("What was I working on yesterday?");

    expect(await screen.findByText(/Memoprism has nothing to show from yesterday/)).toBeInTheDocument();
    expect(screen.queryByText(/try other words/)).not.toBeInTheDocument();
  });

  const deleted = { all: true, note: "Memoprism keeps activity for 30 days, so any activity from September has been deleted." };

  it("says activity from a deleted time is gone and lists what was saved then, without asking the model", async () => {
    const cancel = vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    vi.mocked(api.chat).mockReturnValueOnce(new Promise(() => undefined));
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({
      rangeLabel: "September", terms: [], wholePeriod: true, deleted,
      hits: [{ kind: "memory", title: "Use Postgres for the ledger", source: "decision", userConfirmed: true }],
    }));
    await renderNow();

    await ask("What did I do in September?");

    expect(await screen.findByText(deleted.note)).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "What you saved then" })).toBeInTheDocument();
    expect(screen.getByText("Use Postgres for the ledger")).toBeInTheDocument();
    expect(screen.getByText(/that activity is no longer on this Mac/)).toBeInTheDocument();
    expect(cancel).toHaveBeenCalledOnce();
  });

  it("says activity is gone when a deleted time is asked about by subject and nothing was saved", async () => {
    vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    vi.mocked(api.chat).mockReturnValueOnce(new Promise(() => undefined));
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel: "September", terms: ["kyoto"], hits: [], deleted }));
    await renderNow();

    await ask("What did I read about Kyoto in September?");

    expect(await screen.findByText(deleted.note)).toBeInTheDocument();
    expect(screen.queryByText(/matched/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Answer anyway" })).toBeInTheDocument();
  });

  it("still answers about a time that is only partly deleted, and says from when activity is kept", async () => {
    const note = "Memoprism keeps activity for 30 days, so any activity from before November 25 has been deleted.";
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel: "November", terms: [], wholePeriod: true, deleted: { all: false, note } }));
    await renderNow();

    await ask("What did I do in November?");

    expect(await screen.findByText(note)).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "What Memoprism saw in November" })).toBeInTheDocument();
    expect(await screen.findByText("You were validating the permission bridge.")).toBeInTheDocument();
  });

  it("says when every word was too short or common to search for", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel: "yesterday", terms: [], hits: [] }));
    await renderNow();

    await ask("X yesterday");

    expect(await screen.findByText(/too short or too common to search for/)).toBeInTheDocument();
  });

  it("titles a whole period by its time", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel: "yesterday", terms: [], wholePeriod: true }));
    await renderNow();

    await ask("What was I working on yesterday?");

    expect(await screen.findByRole("heading", { name: "What Memoprism saw yesterday" })).toBeInTheDocument();
  });

  it("reports a failed search and still shows the model's answer", async () => {
    vi.mocked(api.searchWork).mockRejectedValue(new Error("index locked"));
    await renderNow();

    await ask("tauri");

    expect(await screen.findByText("Couldn't search your activity: index locked")).toBeInTheDocument();
    expect(await screen.findByText("You were validating the permission bridge.")).toBeInTheDocument();
  });

  it("reports a failed answer and still shows search hits", async () => {
    vi.mocked(api.chat).mockRejectedValue(new Error("model crashed"));
    await renderNow();

    await ask("tauri");

    expect(await screen.findByText("Couldn't answer: model crashed")).toBeInTheDocument();
    expect(await screen.findByText("Tauri permissions guide")).toBeInTheDocument();
  });

  it("offers example questions that ask on click, then hides them", async () => {
    vi.spyOn(api, "nowActivity").mockResolvedValue(yesterdayActivity());
    await renderNow();

    const examples = await screen.findByLabelText("Example questions");
    fireEvent.click(within(examples).getByRole("button", { name: "Yesterday’s work" }));

    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    expect(screen.queryByLabelText("Example questions")).not.toBeInTheDocument();
  });

  it("turns a quick prompt into a chat exchange: the question, a loading reply, then the answer", async () => {
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValue(new Promise((done) => { resolve = done; }));
    vi.mocked(api.searchWork).mockReturnValue(new Promise(() => undefined));
    vi.spyOn(api, "nowActivity").mockResolvedValue(yesterdayActivity());
    await renderNow();

    fireEvent.click(within(await screen.findByLabelText("Example questions")).getByRole("button", { name: "Yesterday’s work" }));

    const transcript = await screen.findByRole("region", { name: "Conversation" });
    const exchange = within(transcript).getByRole("article", { name: "What was I working on yesterday?" });
    expect(within(exchange).getByText("What was I working on yesterday?")).toHaveClass("now-question");
    expect(within(exchange).getByText("Looking through your activity…")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Ask about your work" })).toHaveFocus();
    expect(screen.getByRole("textbox", { name: "Ask about your work" })).toHaveAttribute("placeholder", "Ask a follow-up…");

    await act(async () => { resolve(chatResult("You were **validating** the permission bridge.")); });

    expect(within(exchange).getByText("validating").tagName).toBe("STRONG");
    expect(within(exchange).queryByText("Looking through your activity…")).not.toBeInTheDocument();
  });

  it("keeps follow-ups in the same thread and sends earlier turns as history", async () => {
    await renderNow();
    await ask("tauri");
    await screen.findByText("You were validating the permission bridge.");

    await ask("and after that?");

    await waitFor(() => expect(api.chat).toHaveBeenCalledTimes(2));
    expect(vi.mocked(api.chat).mock.calls[1][0].map((message) => message.content)).toEqual([
      "tauri",
      "You were validating the permission bridge.",
      "and after that?",
    ]);
    expect(within(screen.getByRole("region", { name: "Conversation" })).getAllByRole("article")).toHaveLength(2);
  });

  it("sends with Enter, keeps Shift+Enter for a new line and clears the draft with Escape", async () => {
    await renderNow();
    const input = screen.getByRole("textbox", { name: "Ask about your work" });

    fireEvent.change(input, { target: { value: "draft" } });
    fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
    expect(api.searchWork).not.toHaveBeenCalled();

    fireEvent.keyDown(input, { key: "Escape" });
    expect(input).toHaveValue("");

    fireEvent.change(input, { target: { value: "tauri" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("tauri"));
    expect(input).toHaveValue("");
  });

  it("keeps focus in an empty composer when Escape is pressed", async () => {
    await renderNow();
    const input = screen.getByRole("textbox", { name: "Ask about your work" });
    input.focus();

    fireEvent.keyDown(input, { key: "Escape" });

    expect(input).toHaveFocus();
  });

  it("keeps a typed draft when a quick prompt is clicked", async () => {
    vi.spyOn(api, "nowActivity").mockResolvedValue({ lastRecordedAt: nowSeconds() - 3 * SECONDS_PER_DAY, recent: [] });
    await renderNow();
    const input = screen.getByRole("textbox", { name: "Ask about your work" });
    fireEvent.change(input, { target: { value: "half-written question" } });

    fireEvent.click(within(await screen.findByLabelText("Example questions")).getByRole("button", { name: "Last 7 days" }));

    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("What did I work on in the last 7 days?"));
    expect(input).toHaveValue("half-written question");
  });

  it("clears the conversation and keeps it out of web storage", async () => {
    await renderNow();
    await ask("tauri");
    await screen.findByText("You were validating the permission bridge.");
    expect(sessionStorage.getItem("memoprism.now-conversation")).toBeNull();
    expect(localStorage.getItem("memoprism.now-conversation")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "New chat" }));

    expect(screen.queryByText("You were validating the permission bridge.")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Example questions")).toBeInTheDocument();
  });

  it("lets New chat end a conversation whose answer never arrives", async () => {
    vi.mocked(api.chat).mockReturnValue(new Promise(() => undefined));
    await renderNow();
    await ask("tauri");
    expect(screen.getByRole("button", { name: "Ask" })).toBeDisabled();

    const newChat = await screen.findByRole("button", { name: "New chat" });
    expect(newChat).toBeEnabled();
    fireEvent.click(newChat);

    expect(screen.queryByRole("region", { name: "Conversation" })).not.toBeInTheDocument();
    expect(screen.getByLabelText("Example questions")).toBeInTheDocument();
    fireEvent.change(screen.getByRole("textbox", { name: "Ask about your work" }), { target: { value: "again" } });
    expect(screen.getByRole("button", { name: "Ask" })).toBeEnabled();
  });

  it("shows the time so far and stops the model on Stop; the late answer never appears", async () => {
    const cancel = vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    await renderNow();
    await ask("What is Tauri?");

    expect(await screen.findByText("Preparing an answer…")).toBeInTheDocument();
    expect(screen.getByRole("timer")).toHaveTextContent(/^\d+ s$/);
    expect(screen.getByText(/often take up to a minute, sometimes longer/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Stop answering" }));

    expect(cancel).toHaveBeenCalledExactlyOnceWith(vi.mocked(api.chat).mock.calls[0][4]);
    expect(screen.getByText("You stopped this answer.")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Ask about your work" })).toHaveFocus();
    await act(async () => { resolve(chatResult("Too late.")); });
    expect(screen.queryByText("Too late.")).not.toBeInTheDocument();
    expect(screen.queryByText(/Couldn't answer/)).not.toBeInTheDocument();

    // The stopped question is not history for the next one.
    await ask("What is Rust?");
    await waitFor(() => expect(api.chat).toHaveBeenCalledTimes(2));
    expect(vi.mocked(api.chat).mock.calls[1][0]).toHaveLength(1);
  });

  it("shows the answer while it is written, and the whole of it when it is done", async () => {
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    await renderNow();
    await ask("What is Tauri?");
    await screen.findByText("Preparing an answer…");
    const write = vi.mocked(api.chat).mock.calls[0][5]!;

    act(() => write("\n"));
    expect(screen.getByText("Preparing an answer…")).toBeInTheDocument();
    act(() => write("Tauri is a "));
    act(() => write("**toolkit**"));

    const shown = screen.getByText("toolkit").closest(".now-answer")!;
    expect(shown).toHaveTextContent("Tauri is a toolkit");
    expect(shown).toHaveAttribute("aria-live", "off");
    expect(screen.getByText("Writing the answer…")).toBeInTheDocument();
    expect(screen.queryByText(/often take up to a minute/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop answering" })).toBeInTheDocument();

    await act(async () => { resolve(chatResult("Tauri is a **toolkit** for apps.")); });
    expect(screen.getByText(/for apps\./)).toHaveTextContent("Tauri is a toolkit for apps.");
    expect(screen.queryByText("Writing the answer…")).not.toBeInTheDocument();
    act(() => write("late"));
    expect(screen.queryByText(/late/)).not.toBeInTheDocument();
  });

  it("keeps what was written when the user stops, but not for the next question", async () => {
    vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    vi.mocked(api.chat).mockReturnValueOnce(new Promise(() => undefined));
    await renderNow();
    await ask("What is Tauri?");
    await screen.findByText("Preparing an answer…");
    act(() => vi.mocked(api.chat).mock.calls[0][5]!("Tauri is"));
    fireEvent.click(screen.getByRole("button", { name: "Stop answering" }));

    expect(screen.getByText("Tauri is")).toBeInTheDocument();
    expect(screen.getByText("You stopped this answer.")).toBeInTheDocument();
    act(() => vi.mocked(api.chat).mock.calls[0][5]!(" a toolkit"));
    expect(screen.getByText("Tauri is")).toBeInTheDocument();

    await ask("What is Rust?");
    await waitFor(() => expect(api.chat).toHaveBeenCalledTimes(2));
    expect(vi.mocked(api.chat).mock.calls[1][0]).toHaveLength(1);
  });

  it("has the model get ready once per question, when the user starts typing", async () => {
    const prepare = vi.spyOn(api, "prepareChat").mockResolvedValue(undefined);
    await renderNow();
    // Whatever was typed before, a question that is asked uses it up.
    await ask("What is Tauri?");
    await screen.findByText("You were validating the permission bridge.");
    prepare.mockClear();

    const input = screen.getByRole("textbox", { name: "Ask about your work" });
    fireEvent.change(input, { target: { value: "W" } });
    fireEvent.change(input, { target: { value: "Wh" } });
    expect(prepare).toHaveBeenCalledOnce();
  });

  it("stops the model when a new chat drops its question", async () => {
    const cancel = vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    vi.mocked(api.chat).mockReturnValue(new Promise(() => undefined));
    await renderNow();
    await ask("What is Tauri?");
    await waitFor(() => expect(api.chat).toHaveBeenCalled());

    fireEvent.click(screen.getByRole("button", { name: "New chat" }));

    expect(cancel).toHaveBeenCalledWith(vi.mocked(api.chat).mock.calls[0][4]);
  });

  it("keeps a follow-up typed too early and says it wasn't sent", async () => {
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    await renderNow();
    await ask("What is Tauri?");
    const input = screen.getByRole("textbox", { name: "Ask about your work" });

    fireEvent.change(input, { target: { value: "and after that?" } });
    fireEvent.keyDown(input, { key: "Enter" });

    expect(await screen.findByText(/^Not sent yet/)).toBeInTheDocument();
    expect(input).toHaveValue("and after that?");
    expect(api.chat).toHaveBeenCalledOnce();

    await act(async () => { resolve(chatResult("A framework.")); });
    await waitFor(() => expect(screen.queryByText(/^Not sent yet/)).not.toBeInTheDocument());
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(api.chat).toHaveBeenCalledTimes(2));
  });

  it("skips the model for a lookup that found nothing, but not for a general question or a follow-up", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel: "the last 30 days", terms: ["zebra"], hits: [] }));
    await renderNow();

    await ask("When did I read about zebras?");
    expect(await screen.findByText(/No answer was written/)).toBeInTheDocument();
    expect(api.chat).not.toHaveBeenCalled();

    await ask("What is a zebra?");
    expect(await screen.findByText("You were validating the permission bridge.")).toBeInTheDocument();
    await ask("When did I read about it?");
    await waitFor(() => expect(api.chat).toHaveBeenCalledTimes(2));
  });

  it("stops the model when the period asked about is empty, and keeps its answer out", async () => {
    const cancel = vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel: "yesterday", terms: [], hits: [], wholePeriod: true }));
    await renderNow();

    await ask("What was I working on yesterday?");

    expect(await screen.findByText(/No answer was written/)).toBeInTheDocument();
    expect(cancel).toHaveBeenCalledExactlyOnceWith(vi.mocked(api.chat).mock.calls[0][4]);
    await act(async () => { resolve(chatResult("Nothing found.")); });
    expect(screen.queryByText("Nothing found.")).not.toBeInTheDocument();
  });

  it("answers anyway after an empty period even while the stopped request never reports back", async () => {
    vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    vi.mocked(api.chat).mockReturnValueOnce(new Promise(() => undefined));
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel: "yesterday", terms: [], hits: [], wholePeriod: true }));
    await renderNow();
    await ask("What was I working on yesterday?");

    fireEvent.click(await screen.findByRole("button", { name: "Answer anyway" }));

    expect(await screen.findByText("You were validating the permission bridge.")).toBeInTheDocument();
    const [first, second] = vi.mocked(api.chat).mock.calls.map((call) => call[4]);
    expect(second).not.toBe(first);
  });

  it.each([
    ["What am I busy with this week?", { rangeLabel: "this week", terms: [], wholePeriod: true }],
    ["When did I read about pricing yesterday?", { rangeLabel: "yesterday", terms: ["pricing"] }],
  ])("still asks the model when unsearched memory might answer: %s", async (question, found) => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [], ...found }));
    await renderNow();
    await ask(question);

    expect(await screen.findByText("You were validating the permission bridge.")).toBeInTheDocument();
    expect(screen.queryByText(/No answer was written/)).not.toBeInTheDocument();
  });

  it.each([["this week", "What Memoprism saw this week"], ["the last 7 days", "What Memoprism saw in the last 7 days"], ["December 3", "What Memoprism saw on December 3"], ["Friday, December 18", "What Memoprism saw on Friday, December 18"], ["December 3 to December 5", "What Memoprism saw from December 3 to December 5"]])("titles a whole period of %s", async (rangeLabel, title) => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel, terms: [], wholePeriod: true }));
    await renderNow();

    await ask("What have I been researching this week?");

    expect(await screen.findByRole("heading", { name: title })).toBeInTheDocument();
  });

  it("shows when something was seen, linked to that place in Activity, and says search hits may not be what the answer used", async () => {
    const at = "2026-12-20T09:30:00+00:00";
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [
      { kind: "activity", title: "Tauri guide", lastSeenAt: at },
      { kind: "memory", title: "Prefers Rust", source: "fact", lastSeenAt: at, userConfirmed: true },
    ] }));
    await renderNow();
    await ask("tauri");

    const links = await screen.findAllByRole("link", { name: /^See .* in Activity$/ });
    expect(links).toHaveLength(1);
    expect(links[0]).toHaveAttribute("href", "#/activity?at=2026-12-20T09%3A30%3A00%2B00%3A00");
    expect(links[0]).toHaveTextContent(new Intl.DateTimeFormat(undefined, { year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }).format(new Date(at)));
    expect(await screen.findByText(/the answer may not have used all of them/)).toBeInTheDocument();
  });

  it("folds a long detail at a word and expands it", async () => {
    const detail = `${"several words of evidence ".repeat(15)}ending`;
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [{ kind: "screen", title: "Editing", detail }] }));
    await renderNow();
    await ask("editing");

    const more = await screen.findByRole("button", { name: "Show all" });
    expect(more.closest("p")).toHaveTextContent(/ (several|words|of|evidence)… Show all$/);
    fireEvent.click(more);
    expect(more.closest("p")).toHaveTextContent(`${detail} Show less`);
  });

  it("keeps an answer that arrives after leaving Now", async () => {
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValue(new Promise((done) => { resolve = done; }));
    await renderNow();
    await ask("tauri");
    await waitFor(() => expect(api.chat).toHaveBeenCalled());

    fireEvent.click(screen.getByRole("link", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Your local timeline" });
    await act(async () => { resolve(chatResult("Arrived while you were away.")); });
    fireEvent.click(screen.getByRole("link", { name: "Now" }));

    expect(await screen.findByText("Arrived while you were away.")).toBeInTheDocument();
  });

  it("forgets the conversation when a privacy-relevant change clears caches", async () => {
    await renderNow();
    await ask("tauri");
    await screen.findByText("You were validating the permission bridge.");

    act(() => clearResourceCache("remove_profile_correction"));

    expect(screen.queryByText("You were validating the permission bridge.")).not.toBeInTheDocument();
  });

  it.each(["save_settings", "purge_excluded_data", "delete_all_data", "set_browser_profiles", "reimport_chrome_history", "dismiss_profile_inference", "delete_agent_report", "forget_project_memory", "forget_personal_fact"])(
    "forgets the conversation after %s",
    async (command) => {
      await renderNow();
      await ask("tauri");
      await screen.findByText("You were validating the permission bridge.");

      act(() => clearResourceCache(command));

      expect(screen.queryByText("You were validating the permission bridge.")).not.toBeInTheDocument();
    },
  );

  it.each(["review_goal", "set_capture_pause", "remove_mcp_client", "dismiss_recommendation", "save_project_correction", "set_mcp_grant", "personal_fact_action", "confirm_profile_item"])("keeps the conversation after %s", async (command) => {
    await renderNow();
    await ask("tauri");
    await screen.findByText("You were validating the permission bridge.");

    act(() => clearResourceCache(command));

    expect(screen.getByText("You were validating the permission bridge.")).toBeInTheDocument();
  });

  it("keeps the conversation when caches are cleared without a command", async () => {
    await renderNow();
    await ask("tauri");
    await screen.findByText("You were validating the permission bridge.");

    act(() => clearResourceCache());

    expect(screen.getByText("You were validating the permission bridge.")).toBeInTheDocument();
  });

  it("moves focus back to the composer when a privacy reset removes the chat it was in", async () => {
    await renderNow();
    await ask("tauri");
    await screen.findByText("You were validating the permission bridge.");
    screen.getByRole("button", { name: "New chat" }).focus();

    act(() => clearResourceCache("delete_all_data"));

    expect(screen.queryByRole("region", { name: "Conversation" })).not.toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Ask about your work" })).toHaveFocus();
  });

  it("announces the result to screen readers without reading the whole answer", async () => {
    await renderNow();

    await ask("tauri");

    expect(await screen.findByText("Answer ready. 1 result found.")).toHaveClass("sr-only");
  });

  it("sends at most 500 characters of the question to search", async () => {
    await renderNow();
    const long = `${"a".repeat(499)}bcdef`;

    await ask(long);

    await waitFor(() => expect(api.searchWork).toHaveBeenCalledOnce());
    expect(vi.mocked(api.searchWork).mock.calls[0][0]).toBe(long.slice(0, 500));
    expect(vi.mocked(api.searchWork).mock.calls[0][0]).toHaveLength(500);
  });

  it("restores the conversation after leaving and returning to Now", async () => {
    await renderNow();
    await ask("tauri");
    await screen.findByText("You were validating the permission bridge.");

    fireEvent.click(screen.getByRole("link", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Your local timeline" });
    fireEvent.click(screen.getByRole("link", { name: "Now" }));

    expect(await screen.findByText("You were validating the permission bridge.")).toBeInTheDocument();
  });
  it("never asks the user to pick a project, and routes to Search for full results", async () => {
    await renderNow();
    expect(screen.queryByRole("group", { name: "Answer context" })).not.toBeInTheDocument();
    expect(screen.getByText("All your work")).toBeInTheDocument();

    await ask("tauri capabilities");

    const link = await screen.findByRole("link", { name: "See all results in Search" });
    expect(link).toHaveAttribute("href", "#/search?q=tauri+capabilities");
  });
});

describe("Now routing and command menu", () => {
  beforeEach(stubApi);

  it.each(["#/ask", "#/assistant"])("redirects the removed %s route to Now", async (hash) => {
    window.location.hash = hash;
    render(<App />);

    expect(await screen.findByRole("heading", { level: 1, name: "Now" })).toBeInTheDocument();
    expect(window.location.hash).toBe("#/dashboard");
    expect(screen.queryByRole("textbox", { name: "Question about your context" })).not.toBeInTheDocument();
  });

  it("has no Ask entry in the sidebar", async () => {
    await renderNow();

    expect(within(screen.getByRole("navigation", { name: "Primary navigation" })).queryByRole("link", { name: "Ask" })).not.toBeInTheDocument();
  });

  it("focuses the question box when 'Ask about your work' is chosen in the command menu", async () => {
    await renderNow();
    (document.activeElement as HTMLElement).blur();
    expect(screen.getByRole("textbox", { name: "Ask about your work" })).not.toHaveFocus();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const palette = await screen.findByRole("dialog", { name: "Command menu" });
    fireEvent.click(within(palette).getByRole("option", { name: /Ask about your work/ }));

    await waitFor(() => expect(screen.getByRole("textbox", { name: "Ask about your work" })).toHaveFocus());
    expect(window.location.hash).toBe("#/dashboard");
  });

  it("brings the user to Now and focuses the question box when chosen from another page", async () => {
    window.location.hash = "#/settings";
    render(<App />);
    await screen.findByRole("heading", { level: 1 });

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const palette = await screen.findByRole("dialog", { name: "Command menu" });
    await act(async () => {
      fireEvent.click(within(palette).getByRole("option", { name: /Ask about your work/ }));
    });

    expect(await screen.findByRole("heading", { level: 1, name: "Now" })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Ask about your work" })).toHaveFocus());
  });
});

describe("Now labs prediction", () => {
  beforeEach(stubApi);

  it("keeps Likely next off Now when Labs is off", async () => {
    await renderNow();

    expect(api.predictionsDashboard).not.toHaveBeenCalled();
    expect(screen.queryByRole("region", { name: "Likely next" })).not.toBeInTheDocument();
  });

  it("asks for predictions when Labs is on", async () => {
    vi.mocked(api.settings).mockResolvedValue({ ...clone(mockSettings), labsEnabled: true });
    await renderNow();

    await waitFor(() => expect(api.predictionsDashboard).toHaveBeenCalled());
  });
});

describe("Now: keeping pending work and updates current", () => {
  const UNMATCHED = "Memoprism couldn't match your latest activity to your projects, so these figures may be out of date. Try again.";
  const REVIEW = "Review: Atlas: Is the case study draft finished?";
  let base: ProjectsProgress;
  let load: MockInstance<typeof api.projectsProgress>;
  /** One question and one next step about Atlas. */
  const busy = (step: string): ProjectsProgress => ({
    ...base,
    reviews: [{ ...base.reviews[0], projectId: "prj_atlas" }],
    projects: [{ ...base.projects[0], projectId: "prj_atlas", next: { id: "task:1", text: step, kind: "task", source: "task_list", sourceLabel: "Task list · Plan", at: 1, dueOn: null, overdue: false, also: [] } }],
  });
  const quiet = () => ({ ...base, reviews: [], projects: [] });

  beforeEach(async () => {
    stubApi();
    vi.spyOn(api, "listProjects").mockResolvedValue([project("prj_atlas", "Atlas", { lastActiveAt: nowSeconds() - 600 })]);
    base = await api.projectsProgress("7d");
    load = vi.spyOn(api, "projectsProgress").mockResolvedValue(quiet());
    vi.spyOn(api, "offerProgressReview").mockResolvedValue({ reviewId: base.reviews[0].id });
  });
  const loaded = async () => {
    await renderNow();
    await within(section("Continue working")).findByText("Atlas");
    await waitFor(() => expect(load).toHaveBeenCalledTimes(1));
    // Lets the first answer in, so what follows is a new request.
    await act(async () => {});
  };

  it("shows a new question and next step when the window is focused again", async () => {
    await loaded();
    expect(screen.queryByRole("link", { name: REVIEW })).not.toBeInTheDocument();
    load.mockResolvedValue(busy("Send the invoice"));
    fireEvent(document, new Event("visibilitychange"));
    fireEvent.focus(window);
    expect(await screen.findByRole("link", { name: REVIEW })).toBeInTheDocument();
    expect(within(section("Continue working")).getByText("Send the invoice")).toBeVisible();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("follows a change elsewhere in the app without a remount", async () => {
    await loaded();
    load.mockResolvedValue(busy("Send the invoice"));
    act(() => clearResourceCache("import_project_tasks"));
    expect(await screen.findByText("Send the invoice")).toBeVisible();
    load.mockResolvedValue(quiet());
    act(() => clearResourceCache("answer_progress_review"));
    await waitFor(() => expect(screen.queryByRole("link", { name: REVIEW })).not.toBeInTheDocument());
    expect(screen.queryByText("Send the invoice")).not.toBeInTheDocument();
  });

  it("asks nothing by itself in a hidden window, and once when it shows again", async () => {
    await loaded();
    load.mockResolvedValue(busy("Send the invoice"));
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    vi.useFakeTimers();
    try {
      fireEvent.focus(window);
      await act(() => vi.advanceTimersByTimeAsync(180_000));
      expect(load).toHaveBeenCalledTimes(1);
      hidden.mockRestore();
      fireEvent(document, new Event("visibilitychange"));
      fireEvent.focus(window);
      await act(() => vi.advanceTimersByTimeAsync(1_000));
      expect(load).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
    expect(screen.getByText("Send the invoice")).toBeVisible();
  });

  it("keeps the newest answer when an older one arrives last", async () => {
    await loaded();
    const answers: ((value: ProjectsProgress) => void)[] = [];
    load.mockImplementation(() => new Promise((resolve) => { answers.push(resolve); }));
    fireEvent.focus(window);
    await waitFor(() => expect(answers).toHaveLength(1));
    act(() => clearResourceCache("import_project_tasks"));
    await waitFor(() => expect(answers).toHaveLength(2));
    await act(async () => answers[1](busy("Newer step")));
    await act(async () => answers[0](busy("Older step")));
    expect(screen.getByText("Newer step")).toBeVisible();
    expect(screen.queryByText("Older step")).not.toBeInTheDocument();
  });

  it("says when it couldn't check, shows no earlier step as current, and recovers", async () => {
    load.mockResolvedValue(busy("Send the invoice"));
    await loaded();
    expect(await screen.findByText("Send the invoice")).toBeVisible();
    load.mockRejectedValue(new Error(UNMATCHED));
    fireEvent.focus(window);
    const alert = await within(section("Continue working")).findByRole("alert");
    expect(alert).toHaveTextContent("Couldn't check for pending work and updates to review: Memoprism couldn't match your latest activity to your projects.");
    expect(screen.queryByText("Send the invoice")).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: REVIEW })).not.toBeInTheDocument();
    expect(within(section("Continue working")).getByText("Atlas")).toBeVisible();

    load.mockResolvedValue(busy("Send the invoice"));
    fireEvent.click(within(alert).getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("link", { name: REVIEW })).toBeInTheDocument();
    expect(screen.getAllByText("Send the invoice")).toHaveLength(1);
    expect(alert).not.toBeInTheDocument();
  });
});
