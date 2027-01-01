import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { clearResourceCache } from "./hooks/useResource";
import { api } from "./lib/api";
import { mockProfile, mockSettings } from "./lib/mockData";
import { chooseOption } from "./test/select";
import type { ChatRunResult, WorkSearchResult } from "./types";

const clone = <T,>(value: T): T => structuredClone(value);

function chatResult(content: string): ChatRunResult {
  return { message: { id: `answer-${content.length}`, role: "assistant", content, createdAt: new Date().toISOString() }, retrievedMemories: [] };
}

function searchResult(overrides: Partial<WorkSearchResult> = {}): WorkSearchResult {
  return {
    query: "tauri",
    rangeLabel: "the last 30 days",
    terms: ["tauri"],
    hits: [
      { kind: "activity", title: "Tauri permissions guide", url: "https://example.com/tauri", appName: "Google Chrome", lastSeenAt: new Date().toISOString(), occurrences: 2 },
      { kind: "memory", title: "Use Tauri capabilities", userConfirmed: false },
    ],
    ...overrides,
  };
}

async function renderAt(hash: string, heading: string) {
  window.location.hash = hash;
  render(<App />);
  return screen.findByRole("heading", { level: 1, name: heading });
}

function searchFor(text: string) {
  fireEvent.change(screen.getByRole("textbox", { name: "Search or ask about your work" }), { target: { value: text } });
}

beforeEach(() => {
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "ready" });
  vi.spyOn(api, "searchWork").mockImplementation(async (query) => searchResult({ query }));
  vi.spyOn(api, "chat").mockResolvedValue(chatResult("Here is what you did."));
});

/** What was recorded about searching and asking, with every argument. */
function recorded(record: { mock: { calls: unknown[][] } }) {
  return record.mock.calls.filter(([event]) => event !== "app_opened");
}

describe("Search", () => {
  it("counts a submitted search once, not its keystrokes, and never its words", async () => {
    const record = vi.spyOn(api, "recordProductEvent").mockResolvedValue(undefined);
    await renderAt("#/search", "Search");
    for (const text of ["c", "co", "copilot"]) searchFor(text);
    expect(recorded(record)).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Search" }));
    await waitFor(() => expect(api.searchWork).toHaveBeenCalledOnce());
    expect(recorded(record)).toEqual([["search_run"]]);
  });

  it("counts a search opened from a link once, and not when its scope changes", async () => {
    const record = vi.spyOn(api, "recordProductEvent").mockResolvedValue(undefined);
    await renderAt("#/search?q=copilot&project=prj_research_copilot", "Search");
    await waitFor(() => expect(api.searchWork).toHaveBeenCalledOnce());
    fireEvent.click(await screen.findByRole("button", { name: "Search all work instead" }));
    await waitFor(() => expect(api.searchWork).toHaveBeenCalledTimes(2));
    expect(recorded(record)).toEqual([["search_run"]]);
  });

  it("searches all work by default and groups projects, memory and activity", async () => {
    await renderAt("#/search", "Search");
    expect(screen.getByRole("combobox", { name: "Search in" })).toHaveTextContent("All work");
    expect(screen.getByText("Search covers all your work.")).toBeInTheDocument();

    searchFor("memoprism");
    fireEvent.click(screen.getByRole("button", { name: "Search" }));

    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("memoprism", undefined));
    const projects = (await screen.findByRole("heading", { level: 2, name: "Projects" })).closest("section")!;
    expect(within(projects).getByRole("link", { name: /^Memoprism/ })).toHaveAttribute("href", "#/projects/prj_memoprism");
    expect(within(screen.getByRole("region", { name: "Memory and project knowledge" })).getByText("Use Tauri capabilities")).toBeInTheDocument();
    expect(within(screen.getByRole("region", { name: "Work sessions and activity" })).getByText("Tauri permissions guide")).toBeInTheDocument();
  });

  it("labels attached resources as attached knowledge", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({
      hits: [
        { kind: "memory", source: "resource", title: "Release checklist", detail: "Sign, notarize, staple.", userConfirmed: true },
        { kind: "memory", source: "memory", title: "Use Tauri capabilities", userConfirmed: true },
      ],
    }));
    await renderAt("#/search?q=release", "Search");
    const memory = await screen.findByRole("region", { name: "Memory and project knowledge" });
    const attached = (await within(memory).findByText("Release checklist")).closest("li")!;
    expect(within(attached).getByText("Attached knowledge")).toBeInTheDocument();
    expect(within(attached).getByText("You attached this")).toBeInTheDocument();
    const remembered = within(memory).getByText("Use Tauri capabilities").closest("li")!;
    expect(within(remembered).getByText("Remembered")).toBeInTheDocument();
    expect(within(remembered).getByText("You wrote this")).toBeInTheDocument();
  });

  it("shows a decision's sides, and calls only what the user confirmed chosen", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({
      hits: [
        { kind: "memory", source: "decision", title: "Use Tauri", detail: "Reason: smaller download; ruled out: Electron", userConfirmed: true },
        { kind: "memory", source: "memory", title: "Use capabilities", detail: "decision · current · reported by Claude Code · because the runtime enforces them", userConfirmed: false },
        { kind: "memory", source: "memory", title: "Write a bridge", detail: "decision · superseded · confirmed", userConfirmed: true },
        { kind: "memory", source: "decision", title: "Odd words", detail: "Reason: a; ruled out: b; ruled out: c", userConfirmed: true },
      ],
    }));
    await renderAt("#/search?q=tauri", "Search");
    const row = async (title: string) => (await screen.findByText(title)).closest("li")!;
    const mine = await row("Use Tauri");
    expect(mine).toHaveTextContent("Chosen Use Tauri");
    expect(mine).toHaveTextContent("Ruled out: Electron");
    expect(mine).toHaveTextContent("Why: smaller download");
    const reported = await row("Use capabilities");
    expect(reported).toHaveTextContent("Reported choice");
    expect(reported).toHaveTextContent("Why: the runtime enforces them");
    expect(reported).toHaveTextContent("Reported by Claude Code");
    expect(reported).not.toHaveTextContent("Chosen");
    expect(await row("Write a bridge")).toHaveTextContent("Chosen before");
    // Words that can't be told apart are shown as they are.
    expect(await row("Odd words")).toHaveTextContent("Reason: a; ruled out: b; ruled out: c");
  });

  it("says before a search what a project search covers and how far back", async () => {
    await renderAt("#/search?project=prj_research_copilot", "Search");
    const sources = await screen.findByRole("region", { name: "What Search looks through" });
    expect(sources).toHaveTextContent("Project memory");
    expect(sources).not.toHaveTextContent("About you");
    expect(sources).toHaveTextContent("project memory has no time limit. Pages, files and on-screen summaries are kept for 30 days");
    const examples = screen.getByRole("group", { name: "Example questions" });
    fireEvent.click(within(examples).getByRole("button", { name: "This week’s work" }));
    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("What did I work on this week?", "prj_research_copilot"));
  });

  it("says a search that named a time left out facts and notes", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [], rangeLabel: "yesterday" }));
    await renderAt("#/search?q=tauri%20yesterday", "Search");
    expect(await screen.findByText(/^Nothing in all your work matched/)).toHaveTextContent("on-screen summaries from yesterday. To include the facts, decisions and notes you gave it, search without naming a time.");
  });

  it("says when activity from the time searched has been deleted", async () => {
    const note = "Memoprism keeps activity for 30 days, so any activity from September has been deleted.";
    const deleted = { all: true, note };
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [], terms: ["tauri"], rangeLabel: "September", deleted }));
    await renderAt("#/search?q=tauri%20in%20september", "Search");
    expect(await screen.findByText(note)).toBeInTheDocument();
    expect(screen.queryByText(/without naming a time/)).not.toBeInTheDocument();
  });

  it("says what an empty search for the previous app checked", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [], terms: [], rangeLabel: "the last 24 hours" }));
    await renderAt("#/search?q=which%20app%20was%20I%20in%20before%20this", "Search");
    expect(await screen.findByText("Memoprism found no other app in front in the last 24 hours.")).toBeInTheDocument();
    expect(screen.queryByText(/without naming a time/)).not.toBeInTheDocument();
  });

  it("doesn't say an empty project search looked at facts about you", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [], project: "Research Copilot", rangeLabel: "Research Copilot, yesterday, 15:00" }));
    await renderAt("#/search?project=prj_research_copilot&q=tauri%20at%203pm", "Search");
    const empty = await screen.findByText(/^Nothing in Research Copilot matched/);
    expect(empty).toHaveTextContent("a clock time covers only the project's activity then");
    expect(empty).not.toHaveTextContent("facts");
  });

  it("shows a long list of matches in full only when asked", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: Array.from({ length: 30 }, (_, index) => ({ kind: "activity" as const, title: `Tauri page ${index + 1}`, appName: "Google Chrome", lastSeenAt: new Date().toISOString() })) }));
    await renderAt("#/search?q=tauri", "Search");
    const list = await screen.findByRole("region", { name: "Work sessions and activity" });
    expect(within(list).queryByText("Tauri page 30")).not.toBeInTheDocument();
    fireEvent.click(within(list).getByRole("button", { name: /^Show \d+ more/ }));
    expect(within(list).getByText("Tauri page 30")).toBeInTheDocument();
  });

  it("runs the query it was opened with", async () => {
    await renderAt("#/search?q=tauri", "Search");

    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("tauri", undefined));
    expect(screen.getByRole("textbox", { name: "Search or ask about your work" })).toHaveValue("tauri");
  });

  it("opens scoped to a project, says so, and never widens on its own", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [] }));
    await renderAt("#/search?project=prj_research_copilot&q=copilot", "Search");

    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("copilot", "prj_research_copilot"));
    expect(await screen.findByRole("combobox", { name: "Search in" })).toHaveTextContent("Research Copilot");
    expect(await screen.findByText(/Search covers only/)).toHaveTextContent("Search covers only Research Copilot. Other projects are left out.");
    // A project name matches the query, but project matches belong to All work only.
    expect(await screen.findByText(/Nothing in Research Copilot matched “copilot”/)).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Projects" })).not.toBeInTheDocument();
    expect(vi.mocked(api.searchWork).mock.calls.every(([, scope]) => scope === "prj_research_copilot")).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: "Search all work instead" }));
    await waitFor(() => expect(api.searchWork).toHaveBeenLastCalledWith("copilot", undefined));
    expect(screen.getByText("Search covers all your work.")).toBeInTheDocument();
  });

  it("only searches while the local model isn't ready", async () => {
    vi.mocked(api.modelStatus).mockResolvedValue({ state: "notInstalled" });
    // Only the desktop app has a local model to wait for.
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    const { SearchPage } = await import("./pages/SearchPage");
    const { AppStatusProvider } = await import("./state/AppStatus");
    vi.spyOn(api, "listProjects").mockResolvedValue([]);
    vi.spyOn(api, "settings").mockResolvedValue(clone(mockSettings));
    vi.spyOn(api, "captureState").mockResolvedValue({ state: "capturing", inExcludedWindow: false, label: "Capturing" });
    vi.spyOn(api, "mcpOverview").mockResolvedValue({ clients: [], pending: [], sharingPaused: false, serverRunning: true } as never);
    try {
      render(<AppStatusProvider><SearchPage /></AppStatusProvider>);
      expect(await screen.findByText(/Answers need the on-device model/)).toBeInTheDocument();
      searchFor("tauri");
      const record = vi.spyOn(api, "recordProductEvent").mockResolvedValue(undefined);
      const button = screen.getByRole("button", { name: "Search" });
      fireEvent.click(button);
      fireEvent.click(button); // A double click searches, and counts, once.
      expect(await screen.findByText("Tauri permissions guide")).toBeInTheDocument();
      expect(api.chat).not.toHaveBeenCalled();
      expect(api.searchWork).toHaveBeenCalledOnce();
      expect(recorded(record)).toEqual([["search_run"]]);
    } finally {
      delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
    }
  });

  it("asks within the chosen project and starts a new conversation", async () => {
    await renderAt("#/search?project=prj_memoprism", "Search");
    searchFor("what did I decide?");

    fireEvent.click(screen.getByRole("button", { name: "Search" }));

    expect(await screen.findByText("Here is what you did.")).toBeInTheDocument();
    expect(vi.mocked(api.chat).mock.calls[0][3]).toBe("prj_memoprism");
    expect(api.searchWork).toHaveBeenCalledWith("what did I decide?", "prj_memoprism");

    fireEvent.click(screen.getByRole("button", { name: "New conversation" }));
    expect(screen.queryByText("Here is what you did.")).not.toBeInTheDocument();
  });

  function submit(text: string) {
    searchFor(text);
    fireEvent.click(screen.getByRole("button", { name: "Search" }));
  }

  it("says which query the results belong to once the words are edited", async () => {
    await renderAt("#/search", "Search");
    submit("tauri");
    const label = await screen.findByText(/^Results for “tauri”/);
    expect(label).not.toHaveTextContent("You changed the words");

    searchFor("tauri icons");

    expect(label).toHaveTextContent("Results for “tauri”. You changed the words since; press Search to update.");
    expect(api.searchWork).toHaveBeenCalledOnce();
  });

  it("keeps the query, scope, results and answer after leaving and returning", async () => {
    await renderAt("#/search?project=prj_memoprism", "Search");
    submit("what did I decide?");
    await screen.findByText("Here is what you did.");

    fireEvent.click(screen.getByRole("link", { name: "Activity" }));
    await waitFor(() => expect(screen.queryByRole("heading", { level: 1, name: "Search" })).not.toBeInTheDocument());
    fireEvent.click(screen.getByRole("link", { name: "Search" }));

    expect(await screen.findByText("Here is what you did.")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Search or ask about your work" })).toHaveValue("what did I decide?");
    expect(screen.getByText(/Search covers only/)).toHaveTextContent("Memoprism");
    expect(screen.getByText("Tauri permissions guide")).toBeInTheDocument();
    expect(api.searchWork).toHaveBeenCalledOnce();
    expect(JSON.stringify({ ...localStorage, ...sessionStorage })).not.toContain("what did I decide?");
  });

  it.each(["delete_all_data", "save_settings", "purge_excluded_data", "forget_personal_fact", "forget_project_memory", "delete_project", "ignore_project_suggestion", "remove_project_resource", "refresh_project_resource", "undo_change"])("forgets everything after %s, and stops an answer on its way", async (command) => {
    const cancel = vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    await renderAt("#/search", "Search");
    submit("what did I decide?");
    await screen.findByText("Tauri permissions guide");

    act(() => clearResourceCache(command));
    await act(async () => { resolve(chatResult("Too late.")); });

    expect(cancel).toHaveBeenCalledWith(vi.mocked(api.chat).mock.calls[0][4]);
    expect(screen.getByRole("textbox", { name: "Search or ask about your work" })).toHaveValue("");
    expect(screen.queryByText("Tauri permissions guide")).not.toBeInTheDocument();
    expect(screen.queryByText("Too late.")).not.toBeInTheDocument();
  });

  it("shows an answer while it is written, and keeps what was written when stopped", async () => {
    vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    vi.mocked(api.chat).mockReturnValueOnce(new Promise(() => undefined));
    await renderAt("#/search", "Search");
    submit("what did I decide?");
    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    act(() => vi.mocked(api.chat).mock.calls[0][5]!("You chose Postgres"));

    expect(screen.getByText("You chose Postgres")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Stop answering" }));
    expect(screen.getByText("You chose Postgres")).toBeInTheDocument();
    expect(screen.getByText("You stopped this answer.")).toBeInTheDocument();
  });

  it("doesn't ask the model about words that match nothing, unless told to", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ terms: ["zebra"], hits: [] }));
    await renderAt("#/search", "Search");
    submit("zebra crossing");

    expect(await screen.findByText(/No answer was written/)).toBeInTheDocument();
    expect(api.chat).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Answer anyway" }));
    expect(await screen.findByText("Here is what you did.")).toBeInTheDocument();
  });

  it("forgets what it shows when a project or its text is deleted through the API", async () => {
    const note = await api.addProjectResource("prj_research_copilot", { kind: "note", label: "Plan", content: "Old text" });
    const steps: (() => Promise<unknown>)[] = [
      () => api.updateProjectResource(note.id, { content: "New text" }),
      () => api.removeProjectResource(note.id),
      () => api.deleteProject("prj_research_copilot", true),
    ];
    await renderAt("#/search", "Search");
    for (const step of steps) {
      submit("tauri");
      await screen.findByText("Tauri permissions guide");
      await act(async () => { await step(); });
      expect(screen.queryByText("Tauri permissions guide")).not.toBeInTheDocument();
    }
  });

  it("answers anyway right after an empty period was skipped, as a new request with the keyboard kept", async () => {
    const cancel = vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    let late!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValueOnce(new Promise((done) => { late = done; }));
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ rangeLabel: "yesterday", terms: [], hits: [], wholePeriod: true }));
    await renderAt("#/search", "Search");
    submit("What was I working on yesterday?");
    expect(await screen.findByText(/no activity to show from yesterday\. What it remembers about you wasn't checked/)).toBeInTheDocument();
    expect(screen.getByText("No answer written.")).toHaveClass("sr-only");

    fireEvent.click(screen.getByRole("button", { name: "Answer anyway" }));
    await act(async () => { late(chatResult("From the stopped request.")); });

    expect(await screen.findByText("Here is what you did.")).toBeInTheDocument();
    expect(screen.queryByText("From the stopped request.")).not.toBeInTheDocument();
    const [first, second] = vi.mocked(api.chat).mock.calls.map((call) => call[4]);
    expect(second).not.toBe(first);
    expect(cancel).toHaveBeenCalledExactlyOnceWith(first);
    expect(screen.getByRole("textbox", { name: "Search or ask about your work" })).toHaveFocus();
  });

  it("keeps newer results when going back to an older search link", async () => {
    await renderAt("#/search?q=tauri", "Search");
    await screen.findByText(/^Results for “tauri”/);
    act(() => { window.location.hash = "#/activity"; });
    await waitFor(() => expect(screen.queryByRole("heading", { level: 1, name: "Search" })).not.toBeInTheDocument());
    act(() => { window.location.hash = "#/search"; });
    await screen.findByRole("heading", { level: 1, name: "Search" });
    submit("rust");
    await screen.findByText(/^Results for “rust”/);

    act(() => window.history.go(-2));
    await waitFor(() => expect(window.location.hash).toBe("#/search?q=tauri"));
    await act(async () => undefined);

    expect(screen.getByText(/^Results for “rust”/)).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Search or ask about your work" })).toHaveValue("rust");
    expect(api.searchWork).toHaveBeenCalledTimes(2);

    // A new link still starts over.
    act(() => { window.location.hash = "#/search?q=icons"; });
    expect(await screen.findByText(/^Results for “icons”/)).toBeInTheDocument();
  });

  it("asks once on a double click, and announces the answer", async () => {
    const cancel = vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    await renderAt("#/search", "Search");
    submit("what is tauri?");
    fireEvent.click(screen.getByRole("button", { name: "Search" }));

    expect(screen.getAllByRole("article", { name: "what is tauri?" })).toHaveLength(1);
    expect(screen.getByText("Writing an answer…")).toHaveAttribute("aria-live", "polite");
    await act(async () => { resolve(chatResult("A framework.")); });
    expect(await screen.findByText("Answer ready.")).toHaveClass("sr-only");
    expect(api.chat).toHaveBeenCalledOnce();
    expect(cancel).not.toHaveBeenCalled();
  });

  it("still asks within a project when search finds nothing", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ terms: ["zebra"], hits: [] }));
    await renderAt("#/search?project=prj_memoprism", "Search");
    submit("zebra crossing");

    expect(await screen.findByText("Here is what you did.")).toBeInTheDocument();
  });

  it("stops the answer still on its way when a new question is asked, and keeps the first one marked", async () => {
    const cancel = vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    vi.mocked(api.chat).mockReturnValueOnce(new Promise(() => undefined));
    await renderAt("#/search", "Search");
    submit("what is tauri?");
    await screen.findByRole("button", { name: "Stop answering" });
    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());

    submit("what is rust?");

    expect(await screen.findByText("Here is what you did.")).toBeInTheDocument();
    expect(within(screen.getByRole("article", { name: "what is tauri?" })).getByText("You stopped this answer.")).toBeInTheDocument();
    expect(cancel).toHaveBeenCalledWith(vi.mocked(api.chat).mock.calls[0][4]);
  });

  it("resets the conversation when the scope changes and drops an answer still on its way", async () => {
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    await renderAt("#/search?project=prj_memoprism", "Search");
    searchFor("where was I?");
    fireEvent.click(screen.getByRole("button", { name: "Search" }));
    expect(await screen.findByRole("article", { name: "where was I?" })).toBeInTheDocument();

    await chooseOption(screen.getByRole("combobox", { name: "Search in" }), "Research Copilot");

    expect(screen.queryByRole("article", { name: "where was I?" })).not.toBeInTheDocument();
    expect(screen.getByText(/Search covers only/)).toHaveTextContent("Research Copilot");
    await act(async () => { resolve(chatResult("Memoprism's private answer.")); });
    expect(screen.queryByText("Memoprism's private answer.")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Search" }));
    expect(await screen.findByText("Here is what you did.")).toBeInTheDocument();
    expect(vi.mocked(api.chat).mock.calls[1][3]).toBe("prj_research_copilot");
    expect(vi.mocked(api.chat).mock.calls[1][0]).toHaveLength(1);
  });

  it("is linked from a project's Overview with that project as the scope", async () => {
    await renderAt("#/projects/prj_memoprism", "Memoprism");

    expect(await screen.findByRole("link", { name: /Search this project/ })).toHaveAttribute("href", "#/search?project=prj_memoprism");
  });
});

describe("About you", () => {
  beforeEach(() => {
    vi.spyOn(api, "profile").mockResolvedValue(clone(mockProfile));
  });

  function memorySection(name: string) {
    return screen.getByRole("region", { name });
  }

  it("is about the person: about you, what you told it, what it learned, and links to each project's memory", async () => {
    await renderAt("#/profile", "About you");
    await screen.findByText(mockProfile.summary);

    expect(memorySection("Only on this Mac")).toHaveTextContent(mockProfile.summary);
    const told = memorySection("Shared with your AI apps");
    expect(within(told).getByText("Memoprism is local-first")).toBeInTheDocument();
    const links = screen.getByText("Memory in your projects").closest("details")!;
    // Project names the user set belong with the projects, not the profile.
    expect(within(links).getByRole("button", { name: "Remove correction for Beta launch", hidden: true })).toBeInTheDocument();
    expect(within(links).getAllByText(/Rename, archive or merge it in/)).toHaveLength(2);
    const learned = memorySection("Only on this Mac");
    expect(within(learned).getByRole("heading", { level: 4, name: "Skills and tools" })).toBeInTheDocument();
    expect(within(learned).getByText("TypeScript & React")).toBeInTheDocument();
    expect(within(learned).queryByText("Memoprism is local-first")).not.toBeInTheDocument();
    expect(await within(links).findByRole("link", { name: "Memoprism", hidden: true })).toHaveAttribute("href", "#/projects/prj_memoprism/context");
    // Projects are managed in Projects now.
    expect(screen.queryByRole("heading", { name: "Active projects" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Add project/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Retire / })).not.toBeInTheDocument();
  });

  it("confirms an inference into Facts about you, never as a note, and hides one", async () => {
    const save = vi.spyOn(api, "saveCorrection");
    const confirm = vi.spyOn(api, "confirmProfileItem");
    const dismiss = vi.spyOn(api, "dismissInference").mockResolvedValue(clone(mockProfile));
    await renderAt("#/profile", "About you");
    const facts = memorySection("Shared with your AI apps");
    const learned = memorySection.bind(null, "Only on this Mac");

    fireEvent.click(await screen.findByRole("button", { name: "Confirm TypeScript & React" }));

    expect(await within(facts).findByText("TypeScript & React")).toBeInTheDocument();
    expect(confirm).toHaveBeenCalledWith("skill-ts");
    expect(save).not.toHaveBeenCalled();
    expect(dismiss).not.toHaveBeenCalled();
    await waitFor(() => expect(within(learned()).queryByText("TypeScript & React")).not.toBeInTheDocument());
    expect(learned()).toHaveTextContent("AI apps never get these.");

    fireEvent.click(within(learned()).getAllByRole("button", { name: /^Hide / })[0]);
    await waitFor(() => expect(dismiss).toHaveBeenCalledTimes(1));
  });

  it("shows exactly what an app would get for a topic, and why one would get nothing", async () => {
    vi.spyOn(api, "mcpOverview").mockResolvedValue({
      clients: [{ id: "c1", kind: "claude_code", label: "My editor", status: "approved", createdAt: 1, grants: [] }],
      pending: [], sharingPaused: false, serverRunning: true,
    } as never);
    const preview = vi.spyOn(api, "previewAgentProfile").mockResolvedValueOnce({ clientId: "c1", allowed: true, text: "{ \"facts\": [\"Tokyo\"] }" })
      .mockResolvedValueOnce({ clientId: "c1", allowed: false, reason: "not_granted", text: "" });
    await renderAt("#/profile", "About you");
    fireEvent.click(await screen.findByRole("button", { name: "See what an app gets" }));
    const dialog = await screen.findByRole("dialog", { name: "What an app gets about you" });
    fireEvent.change(within(dialog).getByRole("textbox", { name: /Topic/ }), { target: { value: "Tokyo hotels" } });
    expect(preview).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Preview" }));

    expect(await within(dialog).findByLabelText("Exact text the app would get")).toHaveTextContent("Tokyo");
    expect(preview).toHaveBeenCalledWith("c1", "Tokyo hotels");
    expect(within(dialog).getByText(/Nothing was sent/)).toBeInTheDocument();

    fireEvent.click(within(dialog).getByRole("button", { name: "Preview" }));
    expect(await within(dialog).findByText(/My editor would get nothing: you haven't let it read facts about you/)).toBeInTheDocument();
    expect(within(dialog).queryByLabelText("Exact text the app would get")).not.toBeInTheDocument();
  });

  it("shows an error when an inference cannot be confirmed", async () => {
    vi.spyOn(api, "confirmProfileItem").mockRejectedValue(new Error("Could not confirm this."));
    await renderAt("#/profile", "About you");

    fireEvent.click(await screen.findByRole("button", { name: "Confirm TypeScript & React" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("Could not confirm this.");
    expect(within(memorySection("Only on this Mac")).getByText("TypeScript & React")).toBeInTheDocument();
  });

  it("offers Confirm only for interests, skills and patterns", async () => {
    vi.spyOn(api, "profile").mockResolvedValue({
      summary: "", sections: [
        { id: "patterns", title: "Patterns", items: [{ id: "p1", label: "Writes in the morning", provenance: "inferred" }] },
        { id: "other", title: "Other", items: [{ id: "o1", label: "Something else", provenance: "inferred" }] },
      ],
    });
    await renderAt("#/profile", "About you");

    expect(await screen.findByRole("button", { name: "Confirm Writes in the morning" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Confirm Something else" })).not.toBeInTheDocument();
  });

  it("keeps refresh, add, edit and remove for corrections, and the summary editor", async () => {
    const refresh = vi.spyOn(api, "refreshProfile").mockResolvedValue(clone(mockProfile));
    const remove = vi.spyOn(api, "removeCorrection").mockResolvedValue(clone(mockProfile));
    await renderAt("#/profile", "About you");
    await screen.findByText(mockProfile.summary);

    fireEvent.click(screen.getByRole("button", { name: "Refresh understanding" }));
    await waitFor(() => expect(refresh).toHaveBeenCalled());

    fireEvent.click(screen.getByRole("button", { name: "Edit note: Memoprism is local-first" }));
    expect(screen.getByRole("dialog", { name: "Edit your note" })).toBeInTheDocument();
    expect(screen.getByLabelText("What should Memoprism know?")).toHaveValue("Memoprism is local-first");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));

    fireEvent.click(screen.getByRole("button", { name: "Remove correction for Native capture" }));
    await waitFor(() => expect(remove).toHaveBeenCalledWith("rename-capture"));

    fireEvent.click(screen.getByRole("button", { name: "Edit summary" }));
    expect(screen.getByRole("dialog", { name: "Edit profile summary" })).toBeInTheDocument();
  });

  it("offers Undo after removing a note, clearing the summary and hiding a guess", async () => {
    const undone = vi.spyOn(api, "undoChange").mockResolvedValue(undefined);
    const reads = vi.spyOn(api, "profile").mockResolvedValue(clone(mockProfile));
    vi.spyOn(api, "removeCorrection").mockResolvedValue({ ...clone(mockProfile), undoId: "note" });
    vi.spyOn(api, "saveProfileSummary").mockResolvedValue({ ...clone(mockProfile), summary: "", undoId: "summary" });
    vi.spyOn(api, "dismissInference").mockResolvedValue({ ...clone(mockProfile), undoId: "guess" });
    await renderAt("#/profile", "About you");
    await screen.findByText(mockProfile.summary);
    const bar = screen.getByRole("status", { name: "Undo" });

    fireEvent.click(screen.getByRole("button", { name: "Remove note: Memoprism is local-first" }));
    expect(await within(bar).findByText("Removed “Memoprism is local-first”.")).toBeInTheDocument();
    fireEvent.click(screen.getAllByRole("button", { name: /^Hide / })[0]);
    expect(await within(bar).findByRole("button", { name: /^Undo: Hid/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Clear" }));
    await waitFor(() => expect(screen.queryByText(mockProfile.summary)).not.toBeInTheDocument());

    const before = reads.mock.calls.length;
    fireEvent.click(await within(bar).findByRole("button", { name: "Undo: Cleared your summary." }));
    expect(await screen.findByText(mockProfile.summary)).toBeInTheDocument();
    expect(undone.mock.calls).toEqual([["summary"]]);
    expect(reads.mock.calls.length).toBeGreaterThan(before);
    expect(within(bar).queryByText("Cleared your summary.")).not.toBeInTheDocument();
    expect(within(bar).getByText("Removed “Memoprism is local-first”.")).toBeInTheDocument();
  });

  it("says which projects have memory to review", async () => {
    vi.spyOn(api, "projectMemory").mockResolvedValue([{
      project: { id: "memoprism-implementation", key: "memoprism implementation", name: "Memoprism implementation", aliases: [] },
      items: [{
        id: "c1", projectKey: "memoprism implementation", kind: "decision", text: "Use SQLite", provenance: "inferred", status: "current", certainty: "low",
        reasoning: null, sourceAgent: null, sourceAgentName: null, supersededBy: null, resolvedBy: null, conflictsWith: "c2",
        createdAt: 1, lastSupportedAt: 1, updatedAt: 1, userEdited: false, evidence: [],
      }],
    }]);
    await renderAt("#/profile", "About you");

    const links = (await screen.findByText("Memory in your projects")).closest("details")!;
    const row = (await within(links).findByRole("link", { name: "Memoprism" })).closest("li")!;
    expect(await within(row).findByText("1 to review")).toBeInTheDocument();
  });
});
