import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { requestAskFocus } from "./NowPage";
import App from "../App";
import { clearResourceCache } from "../hooks/useResource";
import { api } from "../lib/api";
import { mockBrowsers, mockContextOverview, mockDashboard, mockPredictionDashboard, mockProfile, mockProjectBrief, mockProjectUnderstanding, mockSettings, mockThread } from "../lib/mockData";
import type { ActivityEvent, CaptureState, ChatRunResult, McpClient, McpOverview, ProjectUnderstanding, UnderstandingItem, WorkSearchResult } from "../types";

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
  // Most tests cover the local recap, which Now shows when Memoprism has no project understanding.
  vi.spyOn(api, "projectUnderstanding").mockResolvedValue(null);
  vi.spyOn(api, "projectBrief").mockResolvedValue(null);
}

async function renderNow() {
  window.location.hash = "#/dashboard";
  render(<App />);
  await screen.findByRole("heading", { level: 2, name: "Memoprism implementation" });
}

async function ask(question: string) {
  fireEvent.change(await screen.findByRole("textbox", { name: "Ask about your work" }), { target: { value: question } });
  fireEvent.click(screen.getByRole("button", { name: "Ask" }));
}

function scopeButton(name: string) {
  return within(screen.getByRole("group", { name: "Answer context" })).getByRole("button", { name });
}

function hitsRegion() {
  return screen.getByRole("heading", { name: /^Found in/ }).closest(".now-hits") as HTMLElement;
}

describe("Now status line", () => {
  beforeEach(stubApi);

  it("says capture is on and how fresh the context is", async () => {
    await renderNow();

    const status = screen.getByLabelText("Memoprism status");
    expect(within(status).getByText(/Capturing on this Mac/)).toBeInTheDocument();
    expect(within(status).getByText("Context from 12 minutes ago")).toBeInTheDocument();
  });

  it("says no agents are connected and links to connect one", async () => {
    await renderNow();

    const status = screen.getByLabelText("Memoprism status");
    expect(within(status).getByText(/No agents connected/)).toBeInTheDocument();
    expect(within(status).getByRole("link", { name: "Connect one" })).toHaveAttribute("href", "#/agents");
    expect(within(status).queryByText(/can use your context/)).not.toBeInTheDocument();
  });

  it("names an approved agent and links to review its access", async () => {
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client()] }));
    await renderNow();

    const status = screen.getByLabelText("Memoprism status");
    expect(await within(status).findByText(/Claude Code can use your context/)).toBeInTheDocument();
    expect(within(status).getByRole("link", { name: "Review access" })).toHaveAttribute("href", "#/agents");
    expect(within(status).queryByText(/No agents connected/)).not.toBeInTheDocument();
  });

  it("prefers the name an agent reports about itself", async () => {
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client({ label: "Claude Code (setup)", reportedName: "claude-code" })] }));
    await renderNow();

    expect(await within(screen.getByLabelText("Memoprism status")).findByText(/claude-code can use your context/)).toBeInTheDocument();
  });

  it("does not count pending or revoked agents as connected", async () => {
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client({ status: "pending" }), client({ id: "client-2", status: "revoked" })] }));
    await renderNow();

    const status = screen.getByLabelText("Memoprism status");
    expect(await within(status).findByText(/No agents connected/)).toBeInTheDocument();
  });

  it("summarises more than two agents", async () => {
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [
      client({ id: "a", label: "Claude Code" }),
      client({ id: "b", label: "Cursor", kind: "cursor" }),
      client({ id: "c", label: "Codex", kind: "codex" }),
    ] }));
    await renderNow();

    expect(await within(screen.getByLabelText("Memoprism status")).findByText(/Claude Code, Cursor and 1 more can use your context/)).toBeInTheDocument();
  });

  it("says agent sharing is paused", async () => {
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client()], sharingPaused: true }));
    await renderNow();

    expect(await within(screen.getByLabelText("Memoprism status")).findByText(/Agent sharing paused/)).toBeInTheDocument();
  });

  it("links to agents when requests are waiting", async () => {
    const request = { id: "request-1", clientId: "client-1", kind: "connect" as const, status: "pending", createdAt: 1, expiresAt: 2 };
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client()], pending: [request, { ...request, id: "request-2" }] }));
    await renderNow();

    const waiting = await within(screen.getByLabelText("Memoprism status")).findByRole("link", { name: "2 agent requests waiting" });
    expect(waiting).toHaveAttribute("href", "#/agents");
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

  it("has a visible Now heading and orders ask, where you left off, then the brief", async () => {
    await renderNow();

    const ask = screen.getByRole("region", { name: "Ask about your work" });
    const leftOff = screen.getByRole("heading", { level: 2, name: "Memoprism implementation" }).closest("section")!;
    const brief = screen.getByRole("heading", { level: 2, name: "Context for your AI" }).closest("section")!;
    const follows = (a: Node, b: Node) => Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
    expect(screen.getByRole("heading", { level: 1, name: "Now" })).not.toHaveClass("sr-only");
    expect(follows(ask, leftOff)).toBe(true);
    expect(follows(leftOff, brief)).toBe(true);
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

describe("asking from Now", () => {
  beforeEach(stubApi);

  it("searches activity and asks the model with the same question", async () => {
    await renderNow();

    await ask("What was I reading about Tauri?");

    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    expect(api.searchWork).toHaveBeenCalledWith("What was I reading about Tauri?", undefined);
    expect(vi.mocked(api.chat).mock.calls[0][0].at(-1)).toMatchObject({ role: "user", content: "What was I reading about Tauri?" });
    expect(vi.mocked(api.chat).mock.calls[0][1]).toBe("optimized");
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
    expect(screen.getByText("Inferred by Memoprism")).toBeInTheDocument();
  });

  it("says when nothing matched and what Memoprism searches", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel: "the last 30 days", terms: ["zebra", "crossing"], hits: [] }));
    await renderNow();

    await ask("zebra crossing");

    expect(await screen.findByText(/Nothing from the last 30 days matched “zebra crossing”/)).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: /^Found in/ })).not.toBeInTheDocument();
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

  it("passes no thread context when the scope is All my work", async () => {
    await renderNow();

    expect(scopeButton("All my work")).toHaveAttribute("aria-pressed", "true");
    expect(scopeButton("Memoprism implementation")).toHaveAttribute("aria-pressed", "false");
    await ask("anything");

    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    expect(vi.mocked(api.chat).mock.calls[0][2]).toBeUndefined();
  });

  it("passes the selected thread as context when the scope is that thread", async () => {
    await renderNow();

    fireEvent.click(scopeButton("Memoprism implementation"));
    expect(scopeButton("Memoprism implementation")).toHaveAttribute("aria-pressed", "true");
    expect(scopeButton("All my work")).toHaveAttribute("aria-pressed", "false");
    await ask("where did I leave off?");

    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    expect(vi.mocked(api.chat).mock.calls[0][2]).toMatchObject({ version: 1, subject: "Memoprism implementation" });
    expect(await screen.findByText("about Memoprism implementation")).toBeInTheDocument();
  });

  it("scopes search and the answer to a named project when that is the scope", async () => {
    await renderNow();

    fireEvent.click(scopeButton("Memoprism implementation"));
    await ask("tauri");

    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("tauri", "memoprism-implementation"));
    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    expect(vi.mocked(api.chat).mock.calls[0][3]).toBe("memoprism-implementation");
    expect(await screen.findByRole("heading", { name: /^Found in/ })).toBeInTheDocument();
    expect(screen.queryByText("Search results include all projects.")).not.toBeInTheDocument();
  });

  it("says search covers all projects when the scope is a topic rather than a named project", async () => {
    await renderNow();

    fireEvent.click(screen.getByRole("button", { name: /^Product planning/ }));
    fireEvent.click(await within(screen.getByRole("group", { name: "Answer context" })).findByRole("button", { name: "Product planning" }));
    await ask("tauri");

    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("tauri", undefined));
    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    expect(vi.mocked(api.chat).mock.calls[0][2]).toMatchObject({ subject: "Product planning" });
    expect(vi.mocked(api.chat).mock.calls[0][3]).toBeUndefined();
    expect(await screen.findByText("Search results include all projects.")).toBeVisible();
  });

  it("offers example questions that ask on click, then hides them", async () => {
    await renderNow();

    const examples = screen.getByLabelText("Example questions");
    fireEvent.click(within(examples).getByRole("button", { name: "Where I left off" }));

    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    expect(screen.queryByLabelText("Example questions")).not.toBeInTheDocument();
  });

  it("turns a quick prompt into a chat exchange: the question, a loading reply, then the answer", async () => {
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValue(new Promise((done) => { resolve = done; }));
    vi.mocked(api.searchWork).mockReturnValue(new Promise(() => undefined));
    await renderNow();

    fireEvent.click(within(screen.getByLabelText("Example questions")).getByRole("button", { name: "Where I left off" }));

    const transcript = await screen.findByRole("region", { name: "Conversation" });
    const exchange = within(transcript).getByRole("article", { name: "Where did I leave off with Memoprism implementation?" });
    expect(within(exchange).getByText("Where did I leave off with Memoprism implementation?")).toHaveClass("now-question");
    expect(within(exchange).getByText("Looking through your activity…")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Ask about your work" })).toHaveFocus();
    expect(screen.getByRole("textbox", { name: "Ask about your work" })).toHaveAttribute("placeholder", "Ask a follow-up…");

    await act(async () => { resolve(chatResult("You were **validating** the permission bridge.")); });

    expect(within(exchange).getByText("validating").tagName).toBe("STRONG");
    expect(within(exchange).queryByText("Looking through your activity…")).not.toBeInTheDocument();
  });

  it("folds the project summary away while chatting and shows it on request", async () => {
    await renderNow();

    await ask("tauri");
    await screen.findByText("You were validating the permission bridge.");

    const toggle = screen.getByRole("button", { name: /Show where you left off/ });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("heading", { level: 2, name: "Memoprism implementation" })).not.toBeInTheDocument();

    fireEvent.click(toggle);

    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("heading", { level: 2, name: "Memoprism implementation" })).toBeVisible();

    fireEvent.click(screen.getByRole("button", { name: "New chat" }));

    expect(screen.queryByRole("button", { name: /where you left off/ })).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 2, name: "Memoprism implementation" })).toBeVisible();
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
    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("tauri", undefined));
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
    await renderNow();
    const input = screen.getByRole("textbox", { name: "Ask about your work" });
    fireEvent.change(input, { target: { value: "half-written question" } });

    fireEvent.click(within(screen.getByLabelText("Example questions")).getByRole("button", { name: "This week’s research" }));

    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("What have I been researching this week?", undefined));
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

  it.each(["save_settings", "purge_excluded_data", "delete_all_data", "set_browser_profiles", "reimport_chrome_history", "dismiss_profile_inference", "delete_agent_report", "forget_project_memory"])(
    "forgets the conversation after %s",
    async (command) => {
      await renderNow();
      await ask("tauri");
      await screen.findByText("You were validating the permission bridge.");

      act(() => clearResourceCache(command));

      expect(screen.queryByText("You were validating the permission bridge.")).not.toBeInTheDocument();
    },
  );

  it.each(["review_goal", "set_capture_pause", "remove_mcp_client", "dismiss_recommendation", "save_project_correction", "set_mcp_grant"])("keeps the conversation after %s", async (command) => {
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
});

describe("preparing a brief by asking", () => {
  beforeEach(stubApi);

  it("opens the brief and does not call the model or search", async () => {
    await renderNow();

    await ask("Prepare context for a new Claude Code session");

    const transcript = await screen.findByRole("region", { name: "Conversation" });
    expect(within(transcript).getByRole("textbox", { name: "Context brief" })).toBeInTheDocument();
    expect(within(transcript).getByText(/Here is the brief for/, { selector: ".now-answer-text" })).toHaveTextContent("Here is the brief for Memoprism implementation.");
    expect(api.chat).not.toHaveBeenCalled();
    expect(api.searchWork).not.toHaveBeenCalled();
  });

  it.each([
    "Make a brief for this",
    "Draft context for Cursor",
    "please build me the context brief",
    "Copy my context",
    "Get some context",
  ])("treats \"%s\" as a request for the brief", async (question) => {
    await renderNow();

    await ask(question);

    expect(await screen.findByRole("textbox", { name: "Context brief" })).toBeInTheDocument();
    expect(api.chat).not.toHaveBeenCalled();
  });

  it("opens the brief from the example question", async () => {
    await renderNow();

    fireEvent.click(screen.getByRole("button", { name: "Prepare AI brief" }));

    const transcript = await screen.findByRole("region", { name: "Conversation" });
    expect(within(transcript).getByText("Prepare a brief for this project")).toHaveClass("now-question");
    const brief = within(transcript).getByRole("textbox", { name: "Context brief" }) as HTMLTextAreaElement;
    expect(brief.value).toContain("# Context: Memoprism implementation");
    expect(brief).not.toHaveFocus();
    expect(screen.getByRole("textbox", { name: "Ask about your work" })).toHaveFocus();
    expect(api.chat).not.toHaveBeenCalled();
  });

  it("shows only the newest brief in the chat, and says which project an earlier one was for", async () => {
    await renderNow();
    await ask("Prepare context for a new session");
    await screen.findByRole("textbox", { name: "Context brief" });

    await ask("Make a brief for this");

    const transcript = screen.getByRole("region", { name: "Conversation" });
    expect(within(transcript).getAllByRole("textbox", { name: "Context brief" })).toHaveLength(1);
    expect(within(transcript).getByText(/Prepared a brief for/)).toHaveTextContent("Prepared a brief for Memoprism implementation. A newer brief is further down.");
  });

  it("keeps edits to the chat's brief after switching project and back", async () => {
    await renderNow();
    await ask("Prepare context for a new session");
    const brief = await within(screen.getByRole("region", { name: "Conversation" })).findByRole("textbox", { name: "Context brief" });
    fireEvent.change(brief, { target: { value: "Edited in the chat" } });
    const switcher = screen.getByRole("navigation", { name: "Recent work" });

    fireEvent.click(within(switcher).getByRole("button", { name: "Product planning" }));
    const transcript = screen.getByRole("region", { name: "Conversation" });
    expect(within(transcript).queryByRole("textbox", { name: "Context brief" })).not.toBeInTheDocument();
    expect(within(transcript).getByText(/Prepared a brief for/)).toHaveTextContent("Select Memoprism implementation in Recent work to see it again.");

    fireEvent.click(within(switcher).getByRole("button", { name: "Memoprism implementation" }));
    expect(within(screen.getByRole("region", { name: "Conversation" })).getByRole("textbox", { name: "Context brief" })).toHaveValue("Edited in the chat");
    expect(screen.getByRole("button", { name: "Undo edits" })).toBeInTheDocument();
  });

  it.each([
    "What context did I lose yesterday?",
    "Can you give me more context on tauri?",
    "I need a brief summary of yesterday",
    "Why did the context window fill up?",
  ])("treats \"%s\" as an ordinary question", async (question) => {
    await renderNow();

    await ask(question);

    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    expect(screen.queryByRole("textbox", { name: "Context brief" })).not.toBeInTheDocument();
  });

  it("announces that the brief opened", async () => {
    await renderNow();

    await ask("Prepare context for a new session");

    expect(await screen.findByText("Opened the brief for Memoprism implementation.")).toHaveClass("sr-only");
  });
});

describe("Now brief", () => {
  beforeEach(stubApi);

  async function openBrief() {
    fireEvent.click(await screen.findByRole("button", { name: "Review and copy brief" }));
    return (await screen.findByRole("textbox", { name: "Context brief" })) as HTMLTextAreaElement;
  }

  function withClipboard(writeText: ReturnType<typeof vi.fn>) {
    const previous = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    return () => {
      if (previous) Object.defineProperty(navigator, "clipboard", previous);
      else Reflect.deleteProperty(navigator, "clipboard");
    };
  }

  it("starts closed and builds the brief from the thread", async () => {
    await renderNow();
    expect(screen.queryByRole("textbox", { name: "Context brief" })).not.toBeInTheDocument();

    const brief = await openBrief();

    expect(brief.value).toContain("# Context: Memoprism implementation");
    expect(brief.value).toContain("Edited apps/desktop/src/App.tsx");
    expect(brief.value).toContain('Read "Tauri 2 — Security Capabilities" (v2.tauri.app/security/capabilities/)');
  });

  it("lists only the sections that have content as checkboxes", async () => {
    await renderNow();
    await openBrief();

    const include = screen.getByRole("group", { name: "Include" });
    expect(within(include).getAllByRole("checkbox").map((box) => (box as HTMLInputElement).labels?.[0]?.textContent)).toEqual(
      expect.arrayContaining(["Goal", "Files", "Pages", "Still open"]),
    );
    expect(within(include).queryByRole("checkbox", { name: "Searches" })).not.toBeInTheDocument();
    expect(within(include).queryByRole("checkbox", { name: "On-screen summaries" })).not.toBeInTheDocument();
  });

  it("removes a section from the text when its checkbox is cleared, and restores it when checked", async () => {
    await renderNow();
    const brief = await openBrief();
    expect(brief.value).toContain("Edited apps/desktop/src/App.tsx");

    fireEvent.click(screen.getByRole("checkbox", { name: "Files" }));

    expect(brief.value).not.toContain("App.tsx");
    expect(brief.value).toContain("Tauri 2 — Security Capabilities");

    fireEvent.click(screen.getByRole("checkbox", { name: "Files" }));

    expect(brief.value).toContain("Edited apps/desktop/src/App.tsx");
  });

  it("labels the goal Memoprism guessed as inferred", async () => {
    await renderNow();
    const brief = await openBrief();

    expect(brief.value).toContain("- [inferred] Ship the Memoprism desktop alpha");
  });

  it("copies the text, confirms it, and records that a brief was copied for this thread", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    const restore = withClipboard(writeText);
    try {
      await renderNow();
      const brief = await openBrief();

      fireEvent.click(screen.getByRole("button", { name: "Copy brief" }));

      expect(await screen.findByText("On your clipboard. Nothing was sent anywhere.")).toBeInTheDocument();
      expect(writeText).toHaveBeenCalledWith(brief.value);
      expect(api.recordProductEvent).toHaveBeenCalledWith("thread_brief_copied", "memoprism-implementation");
      expect(screen.getByRole("button", { name: "Copied" })).toBeInTheDocument();
    } finally {
      restore();
    }
  });

  it("explains a failed copy, keeps the text and does not record an event", async () => {
    const restore = withClipboard(vi.fn().mockRejectedValue(new Error("denied")));
    try {
      await renderNow();
      const brief = await openBrief();
      const before = brief.value;

      fireEvent.click(screen.getByRole("button", { name: "Copy brief" }));

      expect(await screen.findByText("Couldn't copy automatically. Select the text and press ⌘C.")).toBeInTheDocument();
      expect(brief.value).toBe(before);
      expect(api.recordProductEvent).not.toHaveBeenCalled();
    } finally {
      restore();
    }
  });

  it("still reports success when recording the copy event fails", async () => {
    vi.mocked(api.recordProductEvent).mockRejectedValue(new Error("metrics unavailable"));
    const restore = withClipboard(vi.fn().mockResolvedValue(undefined));
    try {
      await renderNow();
      await openBrief();

      fireEvent.click(screen.getByRole("button", { name: "Copy brief" }));

      expect(await screen.findByText(/On your clipboard/)).toBeInTheDocument();
    } finally {
      restore();
    }
  });

  it("undoes edits back to the generated text", async () => {
    await renderNow();
    const brief = await openBrief();
    const generated = brief.value;

    fireEvent.change(brief, { target: { value: "Edited by hand" } });
    expect(screen.getByRole("button", { name: "Copy brief" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Undo edits" }));

    expect(brief.value).toBe(generated);
    expect(screen.queryByRole("button", { name: "Undo edits" })).not.toBeInTheDocument();
  });

  it("disables copying when the text is empty", async () => {
    await renderNow();
    const brief = await openBrief();

    fireEvent.change(brief, { target: { value: "   " } });

    expect(screen.getByRole("button", { name: "Copy brief" })).toBeDisabled();
  });

  it("closes the editor", async () => {
    await renderNow();
    await openBrief();

    fireEvent.click(screen.getByRole("button", { name: "Close" }));

    expect(screen.queryByRole("textbox", { name: "Context brief" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Review and copy brief" })).toBeInTheDocument();
  });

  it("invites connecting an agent when none is connected", async () => {
    await renderNow();
    await openBrief();
    expect(screen.getByRole("link", { name: "Connect an agent" })).toHaveAttribute("href", "#/agents");
  });

  it("says a connected agent can ask for it directly", async () => {
    vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client()] }));
    await renderNow();

    await openBrief();
    expect(await screen.findByText(/Claude Code can request context within the access you approved/)).toBeInTheDocument();
  });

  it("focuses the brief text when opened, but leaves focus on the switcher after a project switch", async () => {
    await renderNow();
    const brief = await openBrief();
    expect(brief).toHaveFocus();
    const planning = within(screen.getByRole("navigation", { name: "Recent work" })).getByRole("button", { name: "Product planning" });
    planning.focus();

    fireEvent.click(planning);

    await waitFor(() => expect((screen.getByRole("textbox", { name: "Context brief" }) as HTMLTextAreaElement).value).toContain("# Context: Product planning"));
    expect(planning).toHaveFocus();
  });

  it("keeps brief edits and expanded state while a chat folds the page away", async () => {
    await renderNow();
    const brief = await openBrief();
    fireEvent.change(brief, { target: { value: "Edited by hand" } });

    await ask("tauri");
    await screen.findByText("You were validating the permission bridge.");
    fireEvent.click(screen.getByRole("button", { name: "New chat" }));

    expect(screen.getByRole("textbox", { name: "Context brief" })).toBe(brief);
    expect(brief).toHaveValue("Edited by hand");
  });

  it("starts from the generated text again after switching thread", async () => {
    await renderNow();
    const brief = await openBrief();
    fireEvent.change(brief, { target: { value: "Edited by hand" } });

    fireEvent.click(within(screen.getByRole("navigation", { name: "Recent work" })).getByRole("button", { name: "Product planning" }));

    await waitFor(() => expect((screen.getByRole("textbox", { name: "Context brief" }) as HTMLTextAreaElement).value).toContain("# Context: Product planning"));
  });
});

describe("Now thread selection", () => {
  beforeEach(stubApi);

  it("shows the most recent thread first", async () => {
    await renderNow();

    expect(screen.getByRole("heading", { level: 2, name: "Memoprism implementation" })).toBeInTheDocument();
    expect(localStorage.getItem("memoprism.selected-thread")).toBeNull();
  });

  it("switches the heading and remembers the choice", async () => {
    await renderNow();

    fireEvent.click(within(screen.getByRole("navigation", { name: "Recent work" })).getByRole("button", { name: "Product planning" }));

    expect(await screen.findByRole("heading", { level: 2, name: "Product planning" })).toBeInTheDocument();
    expect(localStorage.getItem("memoprism.selected-thread")).toBe("product-planning");
  });

  it("puts recent projects at the top of Now, before the question box, with their recency", async () => {
    await renderNow();

    const switcher = screen.getByRole("navigation", { name: "Recent work" });
    const askRegion = screen.getByRole("region", { name: "Ask about your work" });
    expect(Boolean(switcher.compareDocumentPosition(askRegion) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
    const current = within(switcher).getByRole("button", { name: "Memoprism implementation" });
    expect(current).toHaveAttribute("aria-current", "true");
    // Mock times are fixed when mockData loads, so a slow run can tip 12m into 13m.
    expect(current.textContent).toMatch(/1[2-4]m$/);
    expect(current.getAttribute("title")).toMatch(/^Memoprism implementation · last active 1[2-4] minutes ago$/);
    expect(within(switcher).getByRole("button", { name: "Product planning" })).not.toHaveAttribute("aria-current");
    expect(within(switcher).getByRole("link", { name: /All threads/ })).toHaveAttribute("href", "#/threads");
  });

  it("marks the chosen project as current and keeps focus in the switcher", async () => {
    await renderNow();

    const switcher = screen.getByRole("navigation", { name: "Recent work" });
    const planning = within(switcher).getByRole("button", { name: "Product planning" });
    planning.focus();
    fireEvent.click(planning);

    await screen.findByRole("heading", { level: 2, name: "Product planning" });
    expect(planning).toHaveAttribute("aria-current", "true");
    expect(planning).toHaveFocus();
    expect(within(switcher).getByRole("button", { name: "Memoprism implementation" })).not.toHaveAttribute("aria-current");
    expect(within(switcher).getByText("Showing Product planning")).toHaveClass("sr-only");
  });

  it("switches project while an answer is still on its way, and the answer lands in the same chat", async () => {
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValue(new Promise((done) => { resolve = done; }));
    await renderNow();
    await ask("tauri");
    await waitFor(() => expect(api.chat).toHaveBeenCalled());

    fireEvent.click(within(screen.getByRole("navigation", { name: "Recent work" })).getByRole("button", { name: "Product planning" }));
    expect(await screen.findByRole("button", { name: /Show where you left off Product planning/ })).toBeInTheDocument();
    await act(async () => { resolve(chatResult("Answered after the switch.")); });

    const transcript = screen.getByRole("region", { name: "Conversation" });
    expect(within(transcript).getByText("Answered after the switch.")).toBeInTheDocument();
    expect(within(transcript).queryByText("Looking through your activity…")).not.toBeInTheDocument();
    expect(vi.mocked(api.chat).mock.calls[0][2]).toBeUndefined();
  });

  it("switches project from the top while a conversation is open", async () => {
    await renderNow();
    await ask("tauri");
    await screen.findByText("You were validating the permission bridge.");

    fireEvent.click(within(screen.getByRole("navigation", { name: "Recent work" })).getByRole("button", { name: "Product planning" }));

    expect(await screen.findByRole("button", { name: /Show where you left off Product planning/ })).toBeInTheDocument();
    expect(within(screen.getByRole("group", { name: "Answer context" })).getByRole("button", { name: "Product planning" })).toBeInTheDocument();
    expect(screen.getByText("You were validating the permission bridge.")).toBeInTheDocument();
  });

  it("scopes a question to the newly selected thread", async () => {
    await renderNow();

    fireEvent.click(within(screen.getByRole("navigation", { name: "Recent work" })).getByRole("button", { name: "Product planning" }));
    fireEvent.click(within(await screen.findByRole("group", { name: "Answer context" })).getByRole("button", { name: "Product planning" }));
    await ask("what next?");

    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    expect(vi.mocked(api.chat).mock.calls[0][2]).toMatchObject({ subject: "Product planning" });
  });

  it("restores a stored thread selection that still exists", async () => {
    localStorage.setItem("memoprism.selected-thread", "product-planning");
    window.location.hash = "#/dashboard";
    render(<App />);

    expect(await screen.findByRole("heading", { level: 2, name: "Product planning" })).toBeInTheDocument();
  });

  it("falls back to the newest thread and forgets a stored id that no longer exists", async () => {
    localStorage.setItem("memoprism.selected-thread", "deleted-thread");
    window.location.hash = "#/dashboard";
    render(<App />);

    expect(await screen.findByRole("heading", { level: 2, name: "Memoprism implementation" })).toBeInTheDocument();
    await waitFor(() => expect(localStorage.getItem("memoprism.selected-thread")).toBeNull());
  });

  it("selects the thread chosen on the Threads page", async () => {
    window.location.hash = "#/threads";
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: /Product planning/ }));

    fireEvent.click(screen.getByRole("link", { name: /Continue in Now/ }));

    expect(await screen.findByRole("heading", { level: 2, name: "Product planning" })).toBeInTheDocument();
  });
});

describe("Now away state", () => {
  beforeEach(stubApi);

  /** Last active on a given local calendar day, at a given hour. */
  function dashboardLastActive(daysBack: number, hour: number) {
    const when = new Date();
    when.setDate(when.getDate() - daysBack);
    when.setHours(hour, 0, 0, 0);
    const events: ActivityEvent[] = [{
      id: "away-1",
      appName: "Visual Studio Code",
      pageTitle: "src/App.tsx",
      windowTitle: "Memoprism — src/App.tsx",
      startedAt: when.toISOString(),
      durationSeconds: 0,
      source: "editor",
    }];
    vi.mocked(api.dashboard).mockResolvedValue({
      ...clone(mockDashboard),
      recentActivity: events,
      threads: [mockThread("Memoprism implementation", events, { origin: "project" })],
    });
  }

  it("welcomes the user back after a few days away", async () => {
    dashboardLastActive(3, 12);
    await renderNow();

    expect(screen.getByText("Welcome back")).toBeInTheDocument();
    expect(screen.getByText(/Last active 3 days ago/)).toBeInTheDocument();
    expect(screen.queryByText("Where you left off")).not.toBeInTheDocument();
  });

  it("says yesterday for any time on the previous day", async () => {
    dashboardLastActive(1, 23);
    await renderNow();

    expect(screen.getByText("Welcome back")).toBeInTheDocument();
    expect(screen.getByText(/Last active yesterday/)).toBeInTheDocument();
  });

  it("does not welcome the user back on the same day", async () => {
    dashboardLastActive(0, 0);
    await renderNow();

    expect(screen.getByText("Where you left off")).toBeInTheDocument();
    expect(screen.queryByText("Welcome back")).not.toBeInTheDocument();
    expect(screen.queryByText(/You were last here/)).not.toBeInTheDocument();
  });
});

describe("Now first run", () => {
  beforeEach(stubApi);

  const noThreads = () => vi.mocked(api.dashboard).mockResolvedValue({ ...clone(mockDashboard), threads: [], recentActivity: [] });

  it("says there is nothing to pick up yet and hides the brief", async () => {
    noThreads();
    window.location.hash = "#/dashboard";
    render(<App />);

    expect(await screen.findByRole("heading", { level: 2, name: "Nothing to pick up yet" })).toBeInTheDocument();
    expect(screen.getByText(/Keep working as usual/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Review and copy brief" })).not.toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "Recent work" })).not.toBeInTheDocument();
  });

  it("still lets the user ask, with all-work examples and no thread scope", async () => {
    noThreads();
    window.location.hash = "#/dashboard";
    render(<App />);
    await screen.findByRole("heading", { level: 2, name: "Nothing to pick up yet" });

    expect(screen.queryByRole("group", { name: "Answer context" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Yesterday’s work" })).toBeInTheDocument();
    await ask("tauri");
    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
  });

  it("explains a paused capture and offers to resume it", async () => {
    noThreads();
    vi.spyOn(api, "captureState").mockResolvedValue({ state: "paused", inExcludedWindow: false, label: "Paused for 1 hour" });
    window.location.hash = "#/dashboard";
    render(<App />);

    const heading = await screen.findByRole("heading", { level: 2, name: "Nothing to pick up yet" });
    const section = heading.closest("section")!;
    expect(await within(section).findByText(/Paused for 1 hour\. Nothing is recorded until capture resumes\./)).toBeInTheDocument();
    expect(within(section).getByRole("button", { name: "Resume capture" })).toBeInTheDocument();
  });

  it("treats a dashboard with only projects awaiting review as having no threads", async () => {
    vi.mocked(api.dashboard).mockResolvedValue({ ...clone(mockDashboard), threads: [mockThread("Memoprism website", [], { origin: "project" })] });
    window.location.hash = "#/dashboard";
    render(<App />);

    expect(await screen.findByRole("heading", { level: 2, name: "Nothing to pick up yet" })).toBeInTheDocument();
  });
});

describe("Now looking further back", () => {
  beforeEach(stubApi);

  it("does not look further back when today has an active thread", async () => {
    await renderNow();

    expect(api.dashboard).toHaveBeenCalledWith("today");
    expect(api.dashboard).not.toHaveBeenCalledWith("30d");
  });

  it("falls back to 30 days when today has only projects awaiting review", async () => {
    vi.mocked(api.dashboard).mockImplementation(async (range) => (
      range === "30d"
        ? clone(mockDashboard)
        : { ...clone(mockDashboard), threads: [mockThread("Memoprism website", [], { origin: "project" })] }
    ));

    await renderNow();

    expect(api.dashboard).toHaveBeenCalledWith("30d");
    expect(screen.queryByText("Nothing to pick up yet")).not.toBeInTheDocument();
  });

  it("says when older work could not be loaded", async () => {
    vi.mocked(api.dashboard).mockImplementation((range) => (
      range === "30d"
        ? Promise.reject(new Error("history unavailable"))
        : Promise.resolve({ ...clone(mockDashboard), threads: [] })
    ));
    window.location.hash = "#/dashboard";
    render(<App />);

    expect(await screen.findByText("Couldn't load older work: history unavailable")).toBeInTheDocument();
    expect(screen.queryByText("Nothing to pick up yet")).not.toBeInTheDocument();
  });

  it("shows that it is looking further back while the 30 day view loads", async () => {
    vi.mocked(api.dashboard).mockImplementation((range) => (
      range === "30d"
        ? new Promise(() => undefined)
        : Promise.resolve({ ...clone(mockDashboard), threads: [] })
    ));
    window.location.hash = "#/dashboard";
    render(<App />);

    expect(await screen.findByText(/Looking further back/)).toBeInTheDocument();
    expect(screen.queryByText("Nothing to pick up yet")).not.toBeInTheDocument();
  });
});

describe("Now goal and context", () => {
  beforeEach(stubApi);

  it("shows the inferred goal with ways to confirm or dismiss it", async () => {
    await renderNow();

    const goal = screen.getByRole("group", { name: "Current goal" });
    expect(within(goal).getByText("Ship the Memoprism desktop alpha")).toBeInTheDocument();
    expect(within(goal).getByText("Memoprism's guess")).toBeInTheDocument();
    expect(within(goal).getByRole("button", { name: "That's right" })).toBeInTheDocument();
    expect(within(goal).getByRole("button", { name: "Not a goal" })).toBeInTheDocument();
  });

  it("confirms the goal through the review API", async () => {
    vi.spyOn(api, "reviewGoal").mockImplementation(async () => {
      const { mockContextOverview } = await import("../lib/mockData");
      return clone(mockContextOverview);
    });
    await renderNow();

    fireEvent.click(within(screen.getByRole("group", { name: "Current goal" })).getByRole("button", { name: "That's right" }));

    await waitFor(() => expect(api.reviewGoal).toHaveBeenCalledWith("goal-memoprism-desktop", "confirmed"));
  });

  it("dismisses the goal through the review API and shows the error when that fails", async () => {
    vi.spyOn(api, "reviewGoal").mockRejectedValue(new Error("storage unavailable"));
    await renderNow();

    fireEvent.click(within(screen.getByRole("group", { name: "Current goal" })).getByRole("button", { name: "Not a goal" }));

    await waitFor(() => expect(api.reviewGoal).toHaveBeenCalledWith("goal-memoprism-desktop", "dismissed"));
    expect(await screen.findByText("storage unavailable")).toBeInTheDocument();
  });

  it("shows no goal for a thread the goal does not belong to", async () => {
    await renderNow();

    fireEvent.click(within(screen.getByRole("navigation", { name: "Recent work" })).getByRole("button", { name: "Product planning" }));

    await screen.findByRole("heading", { level: 2, name: "Product planning" });
    expect(screen.queryByRole("group", { name: "Current goal" })).not.toBeInTheDocument();
    expect(screen.queryByText("Ship the Memoprism desktop alpha")).not.toBeInTheDocument();
  });

  it("shows no goal or open items when the active thread is a different one", async () => {
    vi.mocked(api.contextOverview).mockResolvedValue({ ...clone(mockContextOverview), state: { ...clone(mockContextOverview.state), activeThread: "Payroll" } });
    await renderNow();

    expect(screen.queryByRole("group", { name: "Current goal" })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Still open" })).not.toBeInTheDocument();
  });

  it("leaves unrelated goals and open items out of the brief", async () => {
    vi.mocked(api.contextOverview).mockResolvedValue({ ...clone(mockContextOverview), state: { ...clone(mockContextOverview.state), activeThread: "Payroll" } });
    await renderNow();

    fireEvent.click(await screen.findByRole("button", { name: "Review and copy brief" }));
    const brief = (await screen.findByRole("textbox", { name: "Context brief" })) as HTMLTextAreaElement;

    expect(brief.value).not.toContain("Ship the Memoprism desktop alpha");
    expect(brief.value).not.toContain("Unfinished: Build and test");
  });

  it("lists what is still open", async () => {
    await renderNow();

    expect(screen.getByRole("heading", { name: "Still open" })).toBeInTheDocument();
    expect(screen.getByText("Unfinished: Build and test · Memoprism desktop")).toBeInTheDocument();
  });

  it("shows on-screen summaries that overlap the thread, flagged as possibly imprecise", async () => {
    const around = Math.floor(Date.now() / 1000) - 20 * 60;
    vi.mocked(api.screenContext).mockResolvedValue({
      enabled: true,
      accessibilityTrusted: true,
      modelReady: true,
      pendingSnapshots: 0,
      nextSummaryAt: null,
      segments: [
        { id: 1, startedAt: around - 120, endedAt: around, apps: ["Visual Studio Code"], title: "Editing the Memoprism Now page", summary: "Wrote tests for the brief.", artifacts: [], actions: [] },
        { id: 2, startedAt: around - 86_400 * 3, endedAt: around - 86_400 * 3 + 60, apps: ["Slack"], title: "Unrelated chat", summary: "Talked about lunch.", artifacts: [], actions: [] },
      ],
    });
    await renderNow();

    expect(await screen.findByText("Wrote tests for the brief.")).toBeInTheDocument();
    expect(screen.getByText(/may be imprecise/)).toBeInTheDocument();
    expect(screen.queryByText("Talked about lunch.")).not.toBeInTheDocument();
  });

  it("lists many files as single-line rows, five at a time, and expands in place", async () => {
    const saves: ActivityEvent[] = Array.from({ length: 8 }, (_, index) => ({
      id: `save-${index}`,
      appName: "Visual Studio Code",
      pageTitle: `apps/desktop/src/components/File${index}.tsx`,
      windowTitle: `Memoprism — File${index}.tsx`,
      startedAt: new Date(Date.now() - (10 + index) * 60_000).toISOString(),
      durationSeconds: 0,
      source: "editor" as const,
      topic: "Memoprism implementation",
    }));
    vi.mocked(api.dashboard).mockResolvedValue({
      ...clone(mockDashboard),
      recentActivity: saves,
      threads: [mockThread("Memoprism implementation", saves, { origin: "project" }), ...clone(mockDashboard.threads.slice(1))],
    });
    await renderNow();

    const files = screen.getByRole("heading", { name: /^Files/ }).parentElement as HTMLElement;
    expect(within(files).getAllByRole("listitem")).toHaveLength(5);
    const row = within(files).getByText("File0.tsx", { selector: "code" }).closest("li")!;
    expect(row).toHaveAttribute("title", expect.stringContaining("apps/desktop/src/components/File0.tsx"));
    expect(row).toHaveClass("now-row");

    const more = within(files).getByRole("button", { name: "Show 3 more" });
    expect(more).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(more);

    expect(within(files).getAllByRole("listitem")).toHaveLength(8);
    expect(within(files).getByRole("button", { name: "Show fewer" })).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(within(files).getByRole("button", { name: "Show fewer" }));
    expect(within(files).getAllByRole("listitem")).toHaveLength(5);
  });

  it("shows no expander when a list fits", async () => {
    await renderNow();

    const files = screen.getByRole("heading", { name: "Files" }).parentElement as HTMLElement;
    expect(within(files).queryByRole("button", { name: /more/ })).not.toBeInTheDocument();
  });

  it("shows the latest on-screen summary and keeps earlier ones behind a toggle", async () => {
    const around = Math.floor(Date.now() / 1000) - 20 * 60;
    vi.mocked(api.screenContext).mockResolvedValue({
      enabled: true,
      accessibilityTrusted: true,
      modelReady: true,
      pendingSnapshots: 0,
      nextSummaryAt: null,
      segments: [
        { id: 1, startedAt: around - 120, endedAt: around, apps: ["Visual Studio Code"], title: "Editing the Memoprism Now page", summary: "Latest summary.", artifacts: [], actions: [] },
        { id: 2, startedAt: around - 600, endedAt: around - 300, apps: ["Visual Studio Code"], title: "Earlier editing of the Memoprism page", summary: "Earlier summary.", artifacts: [], actions: [] },
      ],
    });
    await renderNow();

    expect(await screen.findByText("Latest summary.")).toBeInTheDocument();
    expect(screen.queryByText("Earlier summary.")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Show 1 earlier on-screen summary" }));

    expect(screen.getByText("Earlier summary.")).toBeInTheDocument();
  });

  it("lists files, pages and searches from the thread's evidence", async () => {
    await renderNow();

    expect(screen.getByRole("heading", { name: "Files" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Pages" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Searches" })).not.toBeInTheDocument();
  });
});

describe("Now project understanding", () => {
  const understanding = (overrides: Partial<ProjectUnderstanding> = {}): ProjectUnderstanding =>
    ({ ...mockProjectUnderstanding("memoprism-implementation")!, ...overrides });
  const item = (overrides: Partial<UnderstandingItem>): UnderstandingItem => ({
    id: "item", kind: "decision", text: "A decision", provenance: "observed", status: "current", certainty: "medium",
    createdAt: 1, lastSupportedAt: Math.floor(Date.now() / 1000) - 30 * 86_400, updatedAt: 1, ...overrides,
  });

  beforeEach(() => {
    stubApi();
    vi.mocked(api.projectUnderstanding).mockResolvedValue(understanding());
    vi.mocked(api.projectBrief).mockImplementation(async (project, sections) => mockProjectBrief(project, sections));
    vi.spyOn(api, "projectMemoryAction").mockResolvedValue(null);
  });

  function leftOff() {
    return screen.getByRole("heading", { level: 2, name: "Memoprism implementation" }).closest("section") as HTMLElement;
  }

  /** The understanding replaces the local recap once it loads. */
  async function understood() {
    await screen.findByText(/^Edited collector.rs and permissions.rs/, { selector: ".now-lede" });
    return leftOff();
  }

  it("asks for the selected project's understanding by its thread id", async () => {
    await renderNow();
    await waitFor(() => expect(api.projectUnderstanding).toHaveBeenCalledWith("memoprism-implementation"));
  });

  it("shows what was done, Memoprism's labelled likely reading, the objective, decisions, open items and resources", async () => {
    await renderNow();

    const section = await understood();
    expect(within(section).getByText("Likely:").closest("p")).toHaveTextContent("Likely: Worked on the macOS permission bridge for the native collector.");
    const objective = within(section).getByRole("group", { name: "Objective" });
    expect(objective).toHaveTextContent("Ship the Memoprism desktop alpha with local-only collection");
    expect(objective).toHaveTextContent("Confirmed by you");
    const decisions = within(section).getByRole("heading", { name: "Recent decisions" }).parentElement!;
    expect(decisions).toHaveTextContent("Use Tauri capabilities instead of a custom permission bridge");
    expect(decisions).toHaveTextContent("reported by Claude Code");
    const open = within(section).getByRole("heading", { name: "Still open" }).parentElement!;
    expect(open).toHaveTextContent("Accessibility permission prompt fails after reinstall");
    expect(open).toHaveTextContent("Memoprism's guess");
    const resources = within(section).getByRole("group", { name: "Relevant resources" });
    expect(within(resources).getByText("collector.rs")).toBeInTheDocument();
    expect(within(resources).getAllByText("src-tauri/src")[0]).toHaveClass("now-path");
    fireEvent.click(within(resources).getByRole("button", { name: "Open Capabilities | Tauri in your browser" }));
    await waitFor(() => expect(api.openResource).toHaveBeenCalledWith("https://v2.tauri.app/security/capabilities/"));
    // No confidence numbers or raw counts in the summary itself.
    expect(section.querySelector(".now-leftoff > p")?.textContent ?? "").not.toMatch(/%|confidence/i);
  });

  it("renders only the parts that have data", async () => {
    vi.mocked(api.projectUnderstanding).mockResolvedValue(understanding({
      narrative: undefined, objective: undefined, decisions: [], open: [], stale: [], progress: [], resources: [],
    }));
    await renderNow();

    const section = await understood();
    expect(within(section).queryByText("Likely:")).not.toBeInTheDocument();
    expect(within(section).queryByRole("group", { name: "Objective" })).not.toBeInTheDocument();
    expect(within(section).queryByRole("heading", { name: "Recent decisions" })).not.toBeInTheDocument();
    expect(within(section).queryByRole("heading", { name: "Still open" })).not.toBeInTheDocument();
    expect(within(section).queryByRole("group", { name: "Relevant resources" })).not.toBeInTheDocument();
  });

  it("falls back to the local recap when Memoprism has no understanding of the project", async () => {
    vi.mocked(api.projectUnderstanding).mockResolvedValue(null);
    await renderNow();

    await waitFor(() => expect(api.projectUnderstanding).toHaveBeenCalled());
    const section = leftOff();
    expect(within(section).queryByRole("group", { name: "Relevant resources" })).not.toBeInTheDocument();
    expect(within(section).queryByText("Likely:")).not.toBeInTheDocument();
    expect(within(section).getByRole("heading", { name: /Pages/ })).toBeInTheDocument();
  });

  it("falls back to the local recap when the understanding has nothing to say yet", async () => {
    vi.mocked(api.projectUnderstanding).mockResolvedValue(understanding({
      recap: undefined, narrative: undefined, objective: undefined, decisions: [], open: [], stale: [], progress: [], resources: [],
    }));
    await renderNow();

    await waitFor(() => expect(api.projectUnderstanding).toHaveBeenCalled());
    expect(within(leftOff()).getByRole("heading", { name: /Pages/ })).toBeInTheDocument();
  });

  it("de-emphasises an open item Memoprism hasn't seen for weeks", async () => {
    vi.mocked(api.projectUnderstanding).mockResolvedValue(understanding({
      open: [], stale: [item({ id: "stale-1", kind: "open_question", text: "Should screenshots ever be stored?", status: "stale" })],
    }));
    await renderNow();

    const row = (await screen.findByText("Should screenshots ever be stored?")).closest("li")!;
    expect(row).toHaveClass("is-stale");
    expect(row).toHaveTextContent(/not seen since (about )?1 month ago|not seen since 30 days ago/);
  });

  it("offers to edit the note behind a note-derived item instead of correcting it", async () => {
    vi.mocked(api.projectUnderstanding).mockResolvedValue(understanding({
      open: [item({ id: "note:corr-1", kind: "blocker", text: "Notarization fails on the CI runner", provenance: "user_confirmed", status: "open" })],
    }));
    await renderNow();

    const row = (await screen.findByText("Notarization fails on the CI runner")).closest("li")!;
    expect(within(row).getByRole("link", { name: "Edit note" })).toHaveAttribute("href", "#/profile");
    expect(within(row).queryByRole("button", { name: /^Correct/ })).not.toBeInTheDocument();
  });

  it("disputes an item and refreshes the understanding", async () => {
    vi.mocked(api.projectUnderstanding)
      .mockResolvedValueOnce(understanding())
      .mockResolvedValue(understanding({ open: [] }));
    await renderNow();

    fireEvent.click(await screen.findByRole("button", { name: "Correct “Accessibility permission prompt fails after reinstall”" }));
    fireEvent.click(within(screen.getByRole("group", { name: /Corrections for/ })).getByRole("button", { name: "Not right" }));

    await waitFor(() => expect(api.projectMemoryAction).toHaveBeenCalledWith("mem-blocker", "dispute", undefined));
    await waitFor(() => expect(screen.queryByText("Accessibility permission prompt fails after reinstall")).not.toBeInTheDocument());
    expect(vi.mocked(api.projectUnderstanding).mock.calls.length).toBeGreaterThanOrEqual(2);
  });

  it("edits a decision in place", async () => {
    await renderNow();

    fireEvent.click(await screen.findByRole("button", { name: "Correct “Use Tauri capabilities instead of a custom permission bridge”" }));
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Correct the wording" }), { target: { value: "Use Tauri capabilities for every permission" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(api.projectMemoryAction).toHaveBeenCalledWith("mem-decision", "edit", "Use Tauri capabilities for every permission"));
  });

  it("resolves an open item and shows the error when a correction fails", async () => {
    vi.mocked(api.projectMemoryAction).mockRejectedValueOnce(new Error("Memory is locked"));
    await renderNow();

    fireEvent.click(await screen.findByRole("button", { name: "Correct “Accessibility permission prompt fails after reinstall”" }));
    fireEvent.click(screen.getByRole("button", { name: "Mark resolved" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("Memory is locked");
    expect(api.projectMemoryAction).toHaveBeenCalledWith("mem-blocker", "resolve", undefined);
  });

  it("confirms an inferred objective inline", async () => {
    vi.mocked(api.projectUnderstanding).mockResolvedValue(understanding({
      objective: item({ id: "objective-1", kind: "objective", text: "Ship the permission bridge", provenance: "inferred" }),
    }));
    await renderNow();

    const objective = await screen.findByRole("group", { name: "Objective" });
    expect(objective).toHaveTextContent("Memoprism's guess");
    fireEvent.click(within(objective).getByRole("button", { name: "That's right" }));

    await waitFor(() => expect(api.projectMemoryAction).toHaveBeenCalledWith("objective-1", "confirm"));
    await waitFor(() => expect(vi.mocked(api.projectUnderstanding).mock.calls.length).toBeGreaterThanOrEqual(2));
  });

  it("explains what the understanding is based on, including what's uncertain", async () => {
    await renderNow();

    const evidence = within(await understood()).getByText("What this is based on").closest("details")!;
    expect(evidence).toHaveTextContent("3 work sessions on this project, involving 5 files, 6 pages, 2 searches and 1 on-screen summary.");
    expect(evidence).toHaveTextContent("5 remembered items and 2 agent reports.");
    expect(evidence).toHaveTextContent("Not certain");
    expect(evidence).toHaveTextContent("is inferred from a failing terminal run");
  });

  describe("brief", () => {
    async function openBrief() {
      fireEvent.click(await screen.findByRole("button", { name: "Review and copy brief" }));
      const text = (await screen.findByRole("textbox", { name: "Context brief" })) as HTMLTextAreaElement;
      await waitFor(() => expect(text.value).toContain("# Project: Memoprism implementation"));
      return text;
    }

    it("uses Memoprism's project brief and its available sections", async () => {
      await renderNow();
      const text = await openBrief();

      expect(api.projectBrief).toHaveBeenCalledWith("memoprism-implementation", undefined);
      expect(text.value).toContain("## Decisions and constraints");
      const include = screen.getByRole("group", { name: "Include" });
      for (const label of ["Objective", "Where you left off", "Recent progress", "Decisions", "Still open", "Files and sources", "What's uncertain"]) {
        expect(within(include).getByRole("checkbox", { name: label })).toBeChecked();
      }
      expect(within(include).queryByRole("checkbox", { name: "Project" })).not.toBeInTheDocument();
    });

    it("asks for the brief again without a section the user leaves out", async () => {
      await renderNow();
      const text = await openBrief();

      fireEvent.click(screen.getByRole("checkbox", { name: "Decisions" }));

      await waitFor(() => expect(text.value).not.toContain("## Decisions and constraints"));
      const sections = vi.mocked(api.projectBrief).mock.calls.at(-1)![1]!;
      expect(sections).toContain("project");
      expect(sections).not.toContain("decisions");
      expect(screen.getByRole("checkbox", { name: "Decisions" })).not.toBeChecked();
    });

    it("copies the text as the user edited it, and nothing else", async () => {
      const writeText = vi.fn().mockResolvedValue(undefined);
      Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
      try {
        await renderNow();
        const text = await openBrief();

        const trimmed = text.value.replace(/## Files and sources[\s\S]*?(?=\n\n##|$)/, "").trim();
        fireEvent.change(text, { target: { value: trimmed } });
        fireEvent.click(screen.getByRole("button", { name: "Copy brief" }));

        await waitFor(() => expect(writeText).toHaveBeenCalledWith(trimmed));
        expect(trimmed).not.toContain("src-tauri/src/collector.rs");
        expect(await screen.findByText("On your clipboard. Nothing was sent anywhere.")).toBeInTheDocument();
      } finally {
        Reflect.deleteProperty(navigator, "clipboard");
      }
    });

    it("says connected agents with project access can fetch it with get_project_context", async () => {
      vi.mocked(api.mcpOverview).mockResolvedValue(mcp({ clients: [client()] }));
      await renderNow();
      await openBrief();

      const note = await screen.findByText(/can also fetch this with/);
      expect(note).toHaveTextContent("Claude Code can also fetch this with get_project_context if you've given it access to your projects.");
    });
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

  it("focuses the question box when 'Ask about your context' is chosen in the command menu", async () => {
    await renderNow();
    (document.activeElement as HTMLElement).blur();
    expect(screen.getByRole("textbox", { name: "Ask about your work" })).not.toHaveFocus();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const palette = await screen.findByRole("dialog", { name: "Command menu" });
    fireEvent.click(within(palette).getByRole("option", { name: /Ask about your context/ }));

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
      fireEvent.click(within(palette).getByRole("option", { name: /Ask about your context/ }));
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
