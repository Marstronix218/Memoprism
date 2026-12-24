import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { api } from "./lib/api";
import { mockProfile } from "./lib/mockData";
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
  fireEvent.change(screen.getByRole("textbox", { name: "Search your work" }), { target: { value: text } });
}

beforeEach(() => {
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "ready" });
  vi.spyOn(api, "searchWork").mockImplementation(async (query) => searchResult({ query }));
  vi.spyOn(api, "chat").mockResolvedValue(chatResult("Here is what you did."));
});

describe("Search", () => {
  it("searches all work by default and groups projects, memory and activity", async () => {
    await renderAt("#/search", "Search");
    expect(screen.getByRole("combobox", { name: "Search in" })).toHaveTextContent("All work");
    expect(screen.getByText("Searching all your work.")).toBeInTheDocument();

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
    expect(within(remembered).getByText("Memory")).toBeInTheDocument();
    expect(within(remembered).getByText("You wrote this")).toBeInTheDocument();
  });

  it("runs the query it was opened with", async () => {
    await renderAt("#/search?q=tauri", "Search");

    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("tauri", undefined));
    expect(screen.getByRole("textbox", { name: "Search your work" })).toHaveValue("tauri");
  });

  it("opens scoped to a project, says so, and never widens on its own", async () => {
    vi.mocked(api.searchWork).mockResolvedValue(searchResult({ hits: [] }));
    await renderAt("#/search?project=prj_research_copilot&q=copilot", "Search");

    await waitFor(() => expect(api.searchWork).toHaveBeenCalledWith("copilot", "prj_research_copilot"));
    expect(await screen.findByRole("combobox", { name: "Search in" })).toHaveTextContent("Research Copilot");
    expect(await screen.findByText(/Searching only/)).toHaveTextContent("Searching only Research Copilot. Other projects are left out.");
    // A project name matches the query, but project matches belong to All work only.
    expect(await screen.findByText(/Nothing in Research Copilot matched “copilot”/)).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Projects" })).not.toBeInTheDocument();
    expect(vi.mocked(api.searchWork).mock.calls.every(([, scope]) => scope === "prj_research_copilot")).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: "Search all work instead" }));
    await waitFor(() => expect(api.searchWork).toHaveBeenLastCalledWith("copilot", undefined));
    expect(screen.getByText("Searching all your work.")).toBeInTheDocument();
  });

  it("asks within the chosen project and starts a new conversation", async () => {
    await renderAt("#/search?project=prj_memoprism", "Search");
    searchFor("what did I decide?");

    fireEvent.click(screen.getByRole("button", { name: "Ask" }));

    expect(await screen.findByText("Here is what you did.")).toBeInTheDocument();
    expect(vi.mocked(api.chat).mock.calls[0][3]).toBe("prj_memoprism");
    expect(api.searchWork).toHaveBeenCalledWith("what did I decide?", "prj_memoprism");

    fireEvent.click(screen.getByRole("button", { name: "New conversation" }));
    expect(screen.queryByText("Here is what you did.")).not.toBeInTheDocument();
  });

  it("resets the conversation when the scope changes and drops an answer still on its way", async () => {
    let resolve!: (value: ChatRunResult) => void;
    vi.mocked(api.chat).mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    await renderAt("#/search?project=prj_memoprism", "Search");
    searchFor("where was I?");
    fireEvent.click(screen.getByRole("button", { name: "Ask" }));
    expect(await screen.findByRole("article", { name: "where was I?" })).toBeInTheDocument();

    await chooseOption(screen.getByRole("combobox", { name: "Search in" }), "Research Copilot");

    expect(screen.queryByRole("article", { name: "where was I?" })).not.toBeInTheDocument();
    expect(screen.getByText(/Searching only/)).toHaveTextContent("Research Copilot");
    await act(async () => { resolve(chatResult("Memoprism's private answer.")); });
    expect(screen.queryByText("Memoprism's private answer.")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Ask" }));
    expect(await screen.findByText("Here is what you did.")).toBeInTheDocument();
    expect(vi.mocked(api.chat).mock.calls[1][3]).toBe("prj_research_copilot");
    expect(vi.mocked(api.chat).mock.calls[1][0]).toHaveLength(1);
  });

  it("is linked from a project's Overview with that project as the scope", async () => {
    await renderAt("#/projects/prj_memoprism", "Memoprism");

    expect(await screen.findByRole("link", { name: /Search this project/ })).toHaveAttribute("href", "#/search?project=prj_memoprism");
  });
});

describe("Memory", () => {
  beforeEach(() => {
    vi.spyOn(api, "profile").mockResolvedValue(clone(mockProfile));
  });

  function memorySection(name: string) {
    return screen.getByRole("heading", { level: 2, name }).closest("section") as HTMLElement;
  }

  it("is about the person: about you, what you told it, what it learned, and links to each project's memory", async () => {
    await renderAt("#/profile", "What Memoprism remembers about you");
    await screen.findByText(mockProfile.summary);

    expect(memorySection("About you")).toHaveTextContent(mockProfile.summary);
    const told = memorySection("Things you've told Memoprism");
    expect(within(told).getByText("Memoprism is local-first")).toBeInTheDocument();
    expect(within(told).getByRole("button", { name: "Remove correction for Beta launch" })).toBeInTheDocument();
    expect(within(told).getAllByText(/Rename, archive or merge it in/)).toHaveLength(2);
    const learned = memorySection("What Memoprism has learned");
    expect(within(learned).getByRole("heading", { level: 3, name: "Skills and tools" })).toBeInTheDocument();
    expect(within(learned).getByText("TypeScript & React")).toBeInTheDocument();
    expect(within(learned).queryByText("Memoprism is local-first")).not.toBeInTheDocument();
    const links = memorySection("Project memory");
    expect(await within(links).findByRole("link", { name: "Memoprism" })).toHaveAttribute("href", "#/projects/prj_memoprism/context");
    // Projects are managed in Projects now.
    expect(screen.queryByRole("heading", { name: "Active projects" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Add project/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Retire / })).not.toBeInTheDocument();
  });

  it("confirms an inference into Facts about you, never as a note, and hides one", async () => {
    const save = vi.spyOn(api, "saveCorrection");
    const confirm = vi.spyOn(api, "confirmProfileItem");
    const dismiss = vi.spyOn(api, "dismissInference").mockResolvedValue(clone(mockProfile));
    await renderAt("#/profile", "What Memoprism remembers about you");
    const facts = memorySection("Facts about you");
    const learned = memorySection.bind(null, "What Memoprism has learned");

    fireEvent.click(await screen.findByRole("button", { name: "Confirm TypeScript & React" }));

    expect(await within(facts).findByText("TypeScript & React")).toBeInTheDocument();
    expect(confirm).toHaveBeenCalledWith("skill-ts");
    expect(save).not.toHaveBeenCalled();
    expect(dismiss).not.toHaveBeenCalled();
    await waitFor(() => expect(within(learned()).queryByText("TypeScript & React")).not.toBeInTheDocument());
    expect(learned()).toHaveTextContent("Not shared with agents.");

    fireEvent.click(within(learned()).getAllByRole("button", { name: "Hide inference" })[0]);
    await waitFor(() => expect(dismiss).toHaveBeenCalledTimes(1));
  });

  it("shows an error when an inference cannot be confirmed", async () => {
    vi.spyOn(api, "confirmProfileItem").mockRejectedValue(new Error("Could not confirm this."));
    await renderAt("#/profile", "What Memoprism remembers about you");

    fireEvent.click(await screen.findByRole("button", { name: "Confirm TypeScript & React" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("Could not confirm this.");
    expect(within(memorySection("What Memoprism has learned")).getByText("TypeScript & React")).toBeInTheDocument();
  });

  it("offers Confirm only for interests, skills and patterns", async () => {
    vi.spyOn(api, "profile").mockResolvedValue({
      summary: "", sections: [
        { id: "patterns", title: "Patterns", items: [{ id: "p1", label: "Writes in the morning", provenance: "inferred" }] },
        { id: "other", title: "Other", items: [{ id: "o1", label: "Something else", provenance: "inferred" }] },
      ],
    });
    await renderAt("#/profile", "What Memoprism remembers about you");

    expect(await screen.findByRole("button", { name: "Confirm Writes in the morning" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Confirm Something else" })).not.toBeInTheDocument();
  });

  it("keeps refresh, add, edit and remove for corrections, and the summary editor", async () => {
    const refresh = vi.spyOn(api, "refreshProfile").mockResolvedValue(clone(mockProfile));
    const remove = vi.spyOn(api, "removeCorrection").mockResolvedValue(clone(mockProfile));
    await renderAt("#/profile", "What Memoprism remembers about you");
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
    await renderAt("#/profile", "What Memoprism remembers about you");
    await screen.findByText(mockProfile.summary);
    const bar = screen.getByRole("status", { name: "Undo" });

    fireEvent.click(screen.getByRole("button", { name: "Remove note: Memoprism is local-first" }));
    expect(await within(bar).findByText("Removed “Memoprism is local-first”.")).toBeInTheDocument();
    fireEvent.click(screen.getAllByRole("button", { name: "Hide inference" })[0]);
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
    await renderAt("#/profile", "What Memoprism remembers about you");

    const links = memorySection("Project memory");
    const row = (await within(links).findByRole("link", { name: "Memoprism" })).closest("li")!;
    expect(await within(row).findByText("1 to review")).toBeInTheDocument();
  });
});
