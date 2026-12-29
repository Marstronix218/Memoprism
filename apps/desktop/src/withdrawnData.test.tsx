import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { ProjectDiscoveries } from "./components/projects/ProjectDiscoveries";
import { ProjectHistoryTab } from "./components/projects/ProjectHistoryTab";
import { ProjectAgentsTab } from "./components/projects/ProjectLinkedTabs";
import { ImportedLists, ProjectProgress } from "./components/projects/ProjectProgress";
import { ProjectResources } from "./components/projects/ProjectResources";
import { ProjectSources } from "./components/projects/ProjectSources";
import { ProjectMemorySection, ThreadRecapLine } from "./components/ProjectMemory";
import { resetProjectsView, useProjectProgress, useProjectsView } from "./hooks/useProjectProgress";
import { api } from "./lib/api";
import { mockProjectMemory, mockProjectUnderstanding, previewGetProject, previewListProjects } from "./lib/mockData";
import { previewProjectProgress } from "./lib/progressPreview";
import type { ProjectHistoryEntry, ProjectMemory, ProjectProgressDetail, ProjectRecord, ProjectResourceRecord, ProjectUnderstanding, WorkThread } from "./types";
import { AppStatusProvider, useAppStatus } from "./state/AppStatus";

const PRIVATE = /Write image captions/;
const PORTFOLIO = "prj_portfolio";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (cause: Error) => void;
  const promise = new Promise<T>((onResolve, onReject) => { resolve = onResolve; reject = onReject; });
  return { promise, resolve, reject };
}

/** Runs the real client as in the app, where a command takes time and can fail. A command without a handler never answers. */
function native(handlers: Record<string, (args: Record<string, unknown>) => unknown>) {
  const invoke = vi.fn(async (command: string, args: Record<string, unknown> = {}) => handlers[command]?.(args) ?? new Promise(() => undefined));
  Object.assign(window, { __TAURI_INTERNALS__: { invoke, transformCallback: () => 0 } });
  return invoke;
}

/** Nothing private is left to read, or to hear: names and descriptions are attributes. */
function expectGone(pattern: RegExp) {
  expect(document.body).not.toHaveTextContent(pattern);
  const named = [...document.querySelectorAll("*")].flatMap((element) => ["aria-label", "title", "alt", "aria-description", "value"].map((name) => element.getAttribute(name) ?? ""));
  expect(named.filter((name) => pattern.test(name))).toEqual([]);
}

const withoutLists = (detail: ProjectProgressDetail): ProjectProgressDetail => ({ ...detail, taskLists: [], reviews: [], open: [], outcomes: [] });

function Progress({ id = PORTFOLIO, onChanged = async () => {} }: { id?: string; onChanged?: () => Promise<void> }) {
  const progress = useProjectProgress(id, useProjectsView().range);
  return <><ProjectProgress project={previewGetProject(id)} progress={progress} onChanged={onChanged} /><ImportedLists projectId={id} detail={progress.data} outdated={Boolean(progress.failure)} onChanged={onChanged} /></>;
}

// By its own element: a search by role reads the whole page, which a busy machine turns into timeouts.
const importedList = () => screen.findByText("Launch plan", { selector: ".imported-list summary" }, { timeout: 5_000 });

/** The figures are back, so an empty page is not merely a loading one. */
const loadedAgain = () => screen.findByText(/recorded · /, {}, { timeout: 5_000 });

async function askToRemove() {
  const summary = await importedList();
  const tasks = within(summary.closest("details")!);
  fireEvent.click(summary);
  expect(tasks.getByText(PRIVATE)).toBeVisible();
  fireEvent.click(tasks.getByRole("button", { name: "Remove list" }));
  fireEvent.click(tasks.getByRole("button", { name: "Remove" }));
}

beforeEach(() => { resetProjectsView(); });

describe("removing an imported list in a visible project", () => {
  it.each(["arrives", "fails"])("takes its text away at once, before the next answer %s", async (outcome) => {
    window.location.hash = `#/projects/${PORTFOLIO}`;
    render(<App />);
    await importedList();
    const progress = deferred<ProjectProgressDetail>();
    const understanding = deferred<ProjectUnderstanding | null>();
    vi.spyOn(api, "projectProgress").mockReturnValue(progress.promise);
    vi.spyOn(api, "projectUnderstanding").mockReturnValue(understanding.promise);
    await askToRemove();
    // Both are asked again, and neither has answered.
    await waitFor(() => expect(api.projectProgress).toHaveBeenCalled());
    await waitFor(() => expect(api.projectUnderstanding).toHaveBeenCalled());
    expect(document.hidden).toBe(false);
    expectGone(PRIVATE);
    expectGone(/Launch plan/);

    await act(async () => {
      if (outcome === "arrives") { progress.resolve(withoutLists(previewProjectProgress(PORTFOLIO, "7d"))); understanding.resolve(null); }
      else { progress.reject(new Error("Busy")); understanding.reject(new Error("Busy")); }
    });
    if (outcome === "arrives") expect(await loadedAgain()).toBeVisible();
    else expect(await screen.findByText(/Couldn't load recorded work/)).toBeVisible();
    expectGone(PRIVATE);
  });
});

describe("in the app, where a command takes time", () => {
  /** Progress as stored, which a removal that succeeds changes. */
  function app(command: string) {
    const running = deferred<unknown>();
    let detail = (id: string) => previewProjectProgress(id, "7d");
    const read = vi.fn(async (args: Record<string, unknown>) => detail(String(args.projectId)));
    native({ get_project_progress: read, [command]: () => running.promise });
    return { running, read, lists: (kept: boolean) => { detail = (id) => (kept ? previewProjectProgress(id, "7d") : withoutLists(previewProjectProgress(id, "7d"))); } };
  }

  it("clears before the removal has landed, and an answer from meanwhile brings nothing back", async () => {
    const { running, read, lists } = app("remove_project_tasks");
    render(<Progress />);
    await askToRemove();
    await act(async () => {});
    expectGone(PRIVATE);
    expect(screen.getByText(/Loading recorded work/)).toBeVisible();
    // The window regains focus: this read still finds the list.
    read.mockClear();
    act(() => void window.dispatchEvent(new Event("focus")));
    await waitFor(() => expect(read).toHaveBeenCalled());
    await act(async () => {});
    expectGone(PRIVATE);
    lists(false);
    await act(async () => running.resolve(null));
    expect(await loadedAgain()).toBeVisible();
    expectGone(PRIVATE);
  });

  it("loads the list again, and says why, when the removal fails", async () => {
    const { running } = app("remove_project_tasks");
    render(<Progress />);
    await askToRemove();
    await act(async () => {});
    expectGone(PRIVATE);
    await act(async () => running.reject(new Error("The list is still in use")));
    expect(await importedList()).toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent("The list is still in use");
  });

  it("offers Try again when the next request fails, and then shows what is left", async () => {
    const { running, read, lists } = app("remove_project_tasks");
    render(<Progress />);
    await askToRemove();
    read.mockRejectedValueOnce(new Error("Busy"));
    lists(false);
    await act(async () => running.resolve(null));
    const retry = await screen.findByRole("button", { name: "Try again" });
    expectGone(PRIVATE);
    fireEvent.click(retry);
    expect(await loadedAgain()).toBeVisible();
    expectGone(PRIVATE);
  });

  it.each<[string, string, () => Promise<unknown>]>([
    ["a site is excluded", "save_settings", () => api.saveSettings({ excludedDomains: ["example.com"] })],
    ["activity is purged", "purge_excluded_data", () => api.purgeExcludedData()],
    ["a list is imported again", "import_project_tasks", () => api.importProjectTasks(PORTFOLIO, "Launch plan", [])],
  ])("clears at once when %s", async (_when, command, change) => {
    const { running } = app(command);
    render(<Progress />);
    fireEvent.click(await importedList());
    await act(async () => { void change(); });
    expectGone(PRIVATE);
    await act(async () => running.resolve(null));
    expect(await importedList()).toBeInTheDocument();
  });

  it("shows nothing old after a switch of project, or on another visit", async () => {
    const { running, lists } = app("remove_project_tasks");
    const view = render(<Progress />);
    await askToRemove();
    view.rerender(<Progress id="prj_memoprism" />);
    await act(async () => {});
    view.rerender(<Progress />);
    await act(async () => {});
    expectGone(PRIVATE);
    view.unmount();
    lists(false);
    await act(async () => running.resolve(null));
    render(<Progress />);
    expectGone(PRIVATE);
    expect(await loadedAgain()).toBeVisible();
    expectGone(PRIVATE);
  });
});

describe("a project's understanding", () => {
  const thread = { id: PORTFOLIO, origin: "project", summary: "Two sessions" } as WorkThread;
  const understanding = (text: string): ProjectUnderstanding => {
    const base = mockProjectUnderstanding("Memoprism implementation")!;
    return { ...base, project: { ...base.project, id: PORTFOLIO }, recap: { ...base.recap!, text } };
  };

  it.each(["resolves", "rejects"])("leaves at once, and an older answer changes nothing when the next one %s", async (outcome) => {
    const [old, next] = [deferred<ProjectUnderstanding | null>(), deferred<ProjectUnderstanding | null>()];
    const read = vi.spyOn(api, "projectUnderstanding").mockResolvedValueOnce(understanding("Read the merger memo"));
    const view = render(<ThreadRecapLine thread={thread} />);
    await screen.findByText("Read the merger memo");
    view.unmount();
    vi.spyOn(Date, "now").mockReturnValue(Date.now() + 60_000);
    read.mockReturnValueOnce(old.promise).mockReturnValueOnce(next.promise);
    render(<ThreadRecapLine thread={thread} />);
    expect(screen.getByText("Read the merger memo")).toBeInTheDocument();
    await act(async () => { await api.purgeExcludedData(); });
    expectGone(/merger/);
    await act(async () => old.resolve(understanding("Read the merger memo")));
    expectGone(/merger/);
    await act(async () => (outcome === "resolves" ? next.resolve(understanding("Edited the site")) : next.reject(new Error("Busy"))));
    expect(screen.getByText(outcome === "resolves" ? "Edited the site" : "Two sessions")).toBeInTheDocument();
    expectGone(/merger/);
  });
});

describe("removing a document", () => {
  const memo: ProjectResourceRecord = {
    id: "memo", projectId: PORTFOLIO, kind: "text", label: "Merger memo", mode: "imported", status: "ready", preview: "Decision: sell the studio",
    content: "Decision: sell the studio", pinned: false, sharedWithAgents: false, createdAt: 1, updatedAt: 1,
  } as ProjectResourceRecord;

  it("takes its text and suggestions away, and says it is reading rather than that there is nothing", async () => {
    const running = deferred<unknown>();
    let stored = [memo];
    native({ list_project_resources: () => Promise.resolve(stored), get_project_resource: () => Promise.resolve(memo), remove_project_resource: () => running.promise });
    render(<><ProjectResources projectId={PORTFOLIO} /><ProjectSources projectId={PORTFOLIO} onChanged={async () => {}} /></>);
    await screen.findByText("Decision: sell the studio", { selector: ".project-sources p" });
    fireEvent.click(await screen.findByRole("button", { name: "Remove Merger memo" }));
    fireEvent.click(await screen.findByRole("button", { name: "Remove" }));
    await act(async () => {});
    expectGone(/merger|sell the studio/i);
    expect(screen.getByText("Reading your sources…")).toBeInTheDocument();
    expect(screen.queryByText(/Nothing attached yet/)).not.toBeInTheDocument();
    stored = [];
    await act(async () => running.resolve(null));
    expect(await screen.findByText(/Nothing attached yet/)).toBeInTheDocument();
    expectGone(/merger|sell the studio/i);
  });

  it("says on the document's returned row why a refresh failed", async () => {
    const file: ProjectResourceRecord = { ...memo, kind: "file", location: "~/memo.md" };
    native({ list_project_resources: () => Promise.resolve([file]), refresh_project_resource: () => Promise.reject(new Error("The file is locked")) });
    render(<ProjectResources projectId={PORTFOLIO} />);
    fireEvent.click(await screen.findByRole("button", { name: "Refresh Merger memo" }));
    expect(await screen.findByText("The file is locked")).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Refresh Merger memo" })).toBeInTheDocument();
  });
});

describe("project memory", () => {
  const items = mockProjectMemory[0].items;
  const decision = items.find((item) => item.kind === "decision" && item.status === "current")!;
  const blocker = { ...items.find((item) => item.kind === "blocker")!, status: "open" as const, provenance: "user_confirmed" as const, retired: false };
  const project = { id: PORTFOLIO, name: "Portfolio Website", names: ["Portfolio Website"] };
  const correct = async (text: string) => {
    const row = within((await screen.findByText(text)).closest("li")!);
    fireEvent.click(row.getByRole("button", { name: /^Correct/ }));
    return row;
  };

  function memory(extra: Partial<ProjectMemory["items"][number]>[] = []) {
    const action = deferred<unknown>();
    const list = vi.fn(() => Promise.resolve([{ project: { ...mockProjectMemory[0].project, name: project.name }, items: [decision, blocker, ...extra.map((item) => ({ ...blocker, ...item }))] }]));
    native({ list_project_memory: list, list_agent_reports: () => Promise.resolve([]), project_memory_action: () => action.promise });
    render(<ProjectMemorySection project={project} />);
    return { action, list };
  }

  it("keeps what is typed elsewhere, and shows why forgetting failed", async () => {
    const { action } = memory();
    const editing = await correct(decision.text);
    fireEvent.click(editing.getByRole("button", { name: "Edit" }));
    fireEvent.change(editing.getByRole("textbox", { name: "Correct the wording" }), { target: { value: "My half-typed words" } });
    fireEvent.click(screen.getByRole("button", { name: "Add to Portfolio Website" }));
    fireEvent.change(screen.getByRole("textbox", { name: "What should Memoprism keep?" }), { target: { value: "Something new" } });
    fireEvent.click((await correct(blocker.text)).getByRole("button", { name: "Forget" }));
    await act(async () => {});
    expect(screen.queryByText(blocker.text)).not.toBeInTheDocument();
    expect(screen.queryByText(/Nothing kept/)).not.toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "What should Memoprism keep?" })).toHaveValue("Something new");
    await act(async () => action.reject(new Error("This item is still in use")));
    const row = within((await screen.findByText(blocker.text)).closest("li")!);
    expect(await row.findByRole("alert")).toHaveTextContent("This item is still in use");
    expect(screen.getByRole("textbox", { name: "Correct the wording" })).toHaveValue("My half-typed words");
  });

  it("keeps everything in place for a confirmation", async () => {
    const { action } = memory();
    const editing = await correct(decision.text);
    fireEvent.click(editing.getByRole("button", { name: "Changed my mind" }));
    const field = editing.getByRole("textbox", { name: "What did you decide instead?" });
    fireEvent.change(field, { target: { value: "My half-typed words" } });
    fireEvent.click((await correct(blocker.text)).getByRole("button", { name: "Mark resolved" }));
    expect(screen.getByText(blocker.text)).toBeInTheDocument();
    await act(async () => action.resolve(blocker));
    expect(field).toBeInTheDocument();
    expect(field).toHaveValue("My half-typed words");
  });

  it("folds earlier guesses away, where they can only be forgotten", async () => {
    memory([{ id: "guess", text: "What does Untitled contain?", kind: "open_question", retired: true }, { id: "torn", text: "Another", conflictsWith: "guess" }]);
    const guess = await screen.findByText("What does Untitled contain?");
    const group = guess.closest("details")!;
    expect(group).not.toHaveAttribute("open");
    expect(within(group).getByText("Earlier guesses (1)")).toBeInTheDocument();
    expect(screen.queryByText(/Conflicts with/)).not.toBeInTheDocument();
    fireEvent.click(group.querySelector("summary")!);
    const row = await correct("What does Untitled contain?");
    expect(within(row.getByRole("group")).getAllByRole("button").map((button) => button.textContent)).toEqual(["Forget"]);
  });
});

describe("text read outside a shared resource", () => {
  const entry = (title: string): ProjectHistoryEntry => ({ id: title, at: 1_700_000_000, kind: "decision", title });

  it("leaves History at once, and an older page can't return", async () => {
    const [old, next] = [deferred<ProjectHistoryEntry[]>(), deferred<ProjectHistoryEntry[]>()];
    vi.spyOn(api, "projectHistory")
      .mockResolvedValueOnce(Array.from({ length: 40 }, (_, index) => entry(`Merger ${index}`)))
      .mockReturnValueOnce(old.promise).mockReturnValueOnce(next.promise);
    render(<ProjectHistoryTab project={previewGetProject(PORTFOLIO)} />);
    fireEvent.click(await screen.findByRole("button", { name: "Show earlier" }));
    await act(async () => { await api.purgeExcludedData(); });
    expectGone(/Merger/);
    expect(screen.getByText("Loading history…")).toBeInTheDocument();
    await act(async () => old.resolve([entry("Merger old")]));
    expectGone(/Merger/);
    await act(async () => next.resolve([entry("Ship the site")]));
    expect(screen.getByText("Ship the site")).toBeInTheDocument();
  });

  it("leaves the project records, which stay, and the context, also when it was being refreshed", async () => {
    const refresh = deferred<Awaited<ReturnType<typeof api.contextOverview>>>();
    const overview = await api.contextOverview();
    const next = deferred<ProjectRecord[]>();
    vi.spyOn(api, "listProjects").mockResolvedValueOnce(previewListProjects(true)).mockReturnValue(next.promise);
    const read = vi.spyOn(api, "contextOverview").mockResolvedValueOnce(overview);
    function Shown() {
      const { projects, context, refreshContext } = useAppStatus();
      return <><button onClick={() => void refreshContext()}>Refresh</button><p>{context.data ? "Context" : "No context"}</p>
        <ul>{projects.data?.map((project) => <li key={project.id}>{project.name}: {project.latestHeadline}</li>)}</ul></>;
    }
    render(<AppStatusProvider><Shown /></AppStatusProvider>);
    await screen.findByText(/Updated the case study layout/);
    await screen.findByText("Context");
    read.mockReturnValueOnce(refresh.promise).mockReturnValue(new Promise(() => {}));
    fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    await act(async () => { await api.purgeExcludedData(); });
    expectGone(/Updated the case study layout/);
    expect(screen.getByText(/^Portfolio Website:/)).toBeInTheDocument();
    await act(async () => refresh.resolve(overview));
    expect(screen.getByText("No context")).toBeInTheDocument();
  });
});

describe("what the user is in the middle of", () => {
  it("keeps the review of matches open, without the matches, until they are loaded again", async () => {
    vi.spyOn(api, "listProjectResources").mockResolvedValue([]);
    const data = mockProjectUnderstanding("Memoprism implementation")!;
    const view = (value?: ProjectUnderstanding) => <ProjectDiscoveries project={previewGetProject("prj_memoprism")} data={value} refreshing={!value} onRefresh={async () => {}} onChanged={async () => {}} />;
    const { rerender } = render(view(data));
    fireEvent.click(screen.getByRole("button", { name: "Review matches" }));
    fireEvent.click(await screen.findByRole("checkbox", { name: "Capabilities | Tauri" }));
    rerender(view());
    expect(screen.getByRole("dialog", { name: "Review matches" })).toBeInTheDocument();
    expect(screen.getByText("Loading sessions…")).toBeInTheDocument();
    expectGone(/Capabilities/);
    expect(screen.queryByText(/No matches yet|No recent sessions/)).not.toBeInTheDocument();
    rerender(view(data));
    expect(screen.getByRole("checkbox", { name: "Capabilities | Tauri" })).toBeChecked();
  });

  it("drops an AI app's preview, also one being prepared, and keeps the task that was typed", async () => {
    const late = deferred<Awaited<ReturnType<typeof api.previewAgentProjectContext>>>();
    const ready = await api.previewAgentProjectContext("prj_memoprism", (await api.projectAgentAccess("prj_memoprism"))[0].clientId);
    vi.spyOn(api, "previewAgentProjectContext").mockResolvedValueOnce(ready).mockReturnValueOnce(late.promise);
    render(<AppStatusProvider><ProjectAgentsTab project={previewGetProject("prj_memoprism")} /></AppStatusProvider>);
    const task = await screen.findByRole("textbox", { name: /Task/ });
    fireEvent.change(task, { target: { value: "My task" } });
    fireEvent.click(screen.getByRole("button", { name: "Preview" }));
    await screen.findByText(/Nothing was sent/);
    await act(async () => { await api.purgeExcludedData(); });
    expect(screen.queryByText(/Nothing was sent/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Preview" }));
    await act(async () => { await api.purgeExcludedData(); });
    await act(async () => late.resolve(ready));
    expect(screen.queryByText(/Nothing was sent/)).not.toBeInTheDocument();
    expect(screen.getByText(/Preview it again/)).toBeInTheDocument();
    expect(task).toHaveValue("My task");
  });

  it("keeps an excerpt being edited, with a warning", async () => {
    await api.addProjectResource(PORTFOLIO, { kind: "text", label: "Memo", content: "Decision: sell the studio" });
    render(<ProjectSources projectId={PORTFOLIO} onChanged={async () => {}} />);
    fireEvent.click(await screen.findByRole("button", { name: "Add decision" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Review the text" }), { target: { value: "My wording" } });
    await act(async () => { await api.purgeExcludedData(); });
    expect(screen.getByRole("textbox", { name: "Review the text" })).toHaveValue("My wording");
    expect(screen.getByText(/Something changed since you opened this/)).toBeInTheDocument();
  });
});
