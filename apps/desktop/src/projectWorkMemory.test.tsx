import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { resetProjectsView } from "./hooks/useProjectProgress";
import { clearResourceCache } from "./hooks/useResource";
import { api } from "./lib/api";
import { mockActivity, mockProjectUnderstanding } from "./lib/mockData";
import { previewProjectProgress, previewProjectsProgress } from "./lib/progressPreview";
import type { LastArtifact, ProgressOpenItem, ProjectContext, ProjectProgressDetail, ProjectsProgress, ProjectUnderstanding, ReviewCandidate } from "./types";

const DAY = 86_400;
const now = () => Math.floor(Date.now() / 1000);
const QUESTION = "Is the case study draft finished?";
const LONG_TITLE = "二〇二六年度第三四半期事業計画書および顧客別提案資料の改訂版について関係部署との最終調整用下書き（社外秘ではない共有版）";

const last = (overrides: Partial<LastArtifact> = {}): LastArtifact => ({ label: "Homepage v2", app: "Figma", at: now() - 3_600, verb: "viewed", url: null, canOpenApp: true, ...overrides });
const bare = (overrides: Partial<ProjectUnderstanding> = {}): ProjectUnderstanding => ({
  ...structuredClone(mockProjectUnderstanding("Memoprism implementation")!),
  objective: undefined, narrative: undefined, recap: undefined, lastArtifact: null, decisions: [], open: [], stale: [], progress: [], resources: [], ...overrides,
});
const understandingItem = (id: string, text: string): ProjectUnderstanding["open"][number] => ({ ...structuredClone(mockProjectUnderstanding("Memoprism implementation")!.decisions[0]), id, text, kind: "open_question", status: "open" });
const listed = (id: string, text: string, also: string[] = []): ProgressOpenItem => ({ id, text, kind: "task", source: "task_list", sourceLabel: "Task list · Plan", at: now() - 2 * DAY, dueOn: null, overdue: false, also });
const context = (objective: string): ProjectContext => ({ projectId: "prj_memoprism", about: "", objective, instructions: "", updatedAt: now() });

/** Overview of Memoprism with this understanding and these figures. */
async function openOverview(understanding: ProjectUnderstanding, change: (detail: ProjectProgressDetail) => ProjectProgressDetail = (detail) => ({ ...detail, open: [], outcomes: [], reviews: [], taskLists: [], project: { ...detail.project, last: null } }), objective = "") {
  vi.spyOn(api, "projectUnderstanding").mockResolvedValue(understanding);
  vi.spyOn(api, "projectUserContext").mockResolvedValue(context(objective));
  vi.spyOn(api, "projectProgress").mockImplementation(async (id, range) => change(previewProjectProgress(id, range)));
  window.location.hash = "#/projects/prj_memoprism";
  render(<App />);
  const worked = await screen.findByRole("region", { name: "What you worked on" });
  await within(worked).findByRole("region", { name: "Recorded work" });
  await waitFor(() => expect(screen.queryByText(/Reading this project/)).not.toBeInTheDocument());
}
const overview = () => document.querySelector<HTMLElement>(".project-overview")!;
const leftOff = () => within(screen.getByRole("region", { name: "Where you left off" }));

/** The preview's progress with other reviews in it. */
const review = (id: string, projectId: string, question: string): ReviewCandidate => ({ ...previewProjectsProgress("7d").reviews[0], id, projectId, question, closes: [] });
function progressWith(change: (data: ProjectsProgress) => ProjectsProgress) {
  return vi.spyOn(api, "projectsProgress").mockImplementation(async (range) => change(previewProjectsProgress(range)));
}
const offer = (reviewId: string | null) => vi.spyOn(api, "offerProgressReview").mockResolvedValue({ reviewId });
async function openPage(hash: string, heading: string) {
  window.location.hash = hash;
  render(<App />);
  await screen.findByRole("heading", { level: 1, name: heading });
}
const compareRow = (name: string | RegExp) => screen.getByText(name, { selector: ".compare-name a" }).closest<HTMLElement>(".compare-row")!;

beforeEach(() => {
  resetProjectsView();
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "notInstalled" });
});

describe("a project's objective", () => {
  it("takes no room and asks for nothing while there is none", async () => {
    await openOverview(bare());
    expect(within(overview()).queryByText(/objective/i)).not.toBeInTheDocument();
    expect(within(overview()).queryByRole("button", { name: /objective/i })).not.toBeInTheDocument();
  });

  it("is one line when the user wrote it, edited in Project context", async () => {
    await openOverview(bare(), undefined, "Launch the pricing page\nBefore the trade fair");
    const line = leftOff().getByText(/Launch the pricing page/).closest("p")!;
    expect(line).toHaveTextContent(/^Objective: Launch the pricing page Before the trade fair/);
    expect(within(line).getByRole("link", { name: "Edit objective" })).toHaveAttribute("href", "#/projects/prj_memoprism/context");
  });

  it("shows one the user confirmed in memory, and can clear it", async () => {
    vi.spyOn(api, "projectUserContext").mockResolvedValue({ ...context(""), confirmedObjective: "Reach fifty pilots" });
    const save = vi.spyOn(api, "saveProjectUserContext").mockResolvedValue(context(""));
    window.location.hash = "#/projects/prj_memoprism/context";
    render(<App />);
    expect(await screen.findByText("Reach fifty pilots", { selector: ".context-field-body p" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Edit current objective" }));
    fireEvent.change(screen.getByRole("textbox", { name: /Current objective/ }), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("No objective set.")).toBeInTheDocument();
    expect(save).toHaveBeenCalledWith("prj_memoprism", { objective: "" }, expect.any(Number));
  });

  it("never shows one Memoprism inferred, also after the user cleared theirs", async () => {
    const guess = { ...understandingItem("goal", "Guessed goal"), kind: "objective" as const, provenance: "inferred" as const };
    await openOverview(bare({ objective: guess }));
    expect(screen.queryByText(/Guessed goal/)).not.toBeInTheDocument();
  });

  it("promises no guess where it is written", async () => {
    vi.spyOn(api, "projectUserContext").mockResolvedValue(context(""));
    window.location.hash = "#/projects/prj_memoprism/context";
    render(<App />);
    expect(await screen.findByText("No objective set.")).toBeInTheDocument();
    expect(screen.queryByText(/guess at the objective|its own guess/)).not.toBeInTheDocument();
  });
});

describe("an objective confirmed in memory", () => {
  const openEditor = async () => {
    const read = vi.spyOn(api, "projectUserContext").mockResolvedValue({ ...context(""), about: "Notes of mine", confirmedObjective: "Reach fifty pilots" });
    window.location.hash = "#/projects/prj_memoprism/context";
    render(<App />);
    await screen.findByText("Reach fifty pilots", { selector: ".context-field-body p" });
    return read;
  };
  const forget = async () => { await act(async () => { clearResourceCache("forget_project_memory", false); }); };

  it("goes at once when it is forgotten, and what the user wrote stays", async () => {
    await openEditor();
    await forget();
    expect(screen.queryByText("Reach fifty pilots")).not.toBeInTheDocument();
    expect(screen.getByText("Notes of mine")).toBeInTheDocument();
  });

  it("is not saved again from an editor nobody typed in, while typed text stays", async () => {
    await openEditor();
    fireEvent.click(screen.getByRole("button", { name: "Edit current objective" }));
    const field = () => screen.getByRole("textbox", { name: /Current objective/ });
    expect(field()).toHaveValue("Reach fifty pilots");
    // Typing something and taking it back is no change.
    fireEvent.change(field(), { target: { value: "Reach fifty pilots!" } });
    fireEvent.change(field(), { target: { value: "Reach fifty pilots" } });
    await forget();
    expect(field()).toHaveValue("");
    fireEvent.change(field(), { target: { value: "My own words" } });
    await forget();
    expect(field()).toHaveValue("My own words");
  });

  it("stays emptied while something else is taken out", async () => {
    await openEditor();
    fireEvent.click(screen.getByRole("button", { name: "Edit current objective" }));
    const field = () => screen.getByRole("textbox", { name: /Current objective/ });
    fireEvent.change(field(), { target: { value: "" } });
    await act(async () => { clearResourceCache("remove_project_tasks", false); });
    await act(async () => { clearResourceCache("remove_project_tasks"); });
    expect(field()).toHaveValue("");
  });

  it("is there after it is confirmed again", async () => {
    const read = await openEditor();
    read.mockResolvedValue({ ...context(""), confirmedObjective: "Reach sixty pilots" });
    await act(async () => { clearResourceCache("project_memory_action"); });
    expect(await screen.findByText("Reach sixty pilots", { selector: ".context-field-body p" })).toBeInTheDocument();
  });
});

describe("where you left off", () => {
  it("leads with what was last seen, and opens only a page that may be opened again", async () => {
    const open = vi.spyOn(api, "openResource").mockResolvedValue(undefined);
    await openOverview(bare({ lastArtifact: last({ label: "Pricing options", app: "Chrome", url: "https://docs.example/pricing", canOpenApp: true }) }));
    expect(leftOff().getByText("Pricing options").closest("p")).toHaveTextContent("Viewed Pricing options");
    expect(leftOff().queryByRole("button", { name: "Open Chrome" })).not.toBeInTheDocument();
    fireEvent.click(leftOff().getByRole("button", { name: "Open Pricing options" }));
    expect(open).toHaveBeenCalledWith("https://docs.example/pricing");
  });

  it("offers the app when only that can be opened, and says when it can't", async () => {
    const open = vi.spyOn(api, "openApplication").mockRejectedValue(new Error("not found"));
    await openOverview(bare({ lastArtifact: last({ verb: "edited" }) }));
    expect(leftOff().getByText("Homepage v2").closest("p")).toHaveTextContent("Edited Homepage v2");
    fireEvent.click(leftOff().getByRole("button", { name: "Open Figma" }));
    expect(open).toHaveBeenCalledWith("Figma");
    expect(await leftOff().findByRole("alert")).toHaveTextContent("Couldn't open Figma.");
  });

  it("links to Activity when nothing can be opened, also for an address that isn't a web page", async () => {
    const at = now() - 7_200;
    await openOverview(bare({ lastArtifact: last({ at, url: "file:///private/plan.key", canOpenApp: false }) }));
    expect(leftOff().queryByRole("button", { name: /^Open/ })).not.toBeInTheDocument();
    expect(leftOff().getByRole("link", { name: "See in Activity" })).toHaveAttribute("href", `#/activity?at=${encodeURIComponent(new Date(at * 1000).toISOString())}`);
  });

  it("keeps work from three weeks ago apart from the totals of these days", async () => {
    await openOverview(bare({ lastArtifact: last({ at: now() - 21 * DAY }) }));
    expect(leftOff().getByText(/Last seen 21 days ago/)).toHaveTextContent("before the dates below");
    expect(leftOff().getByText("Homepage v2")).toBeVisible();
  });

  it("says so quietly when nothing is left to go back to, and keeps the ways on", async () => {
    await openOverview(bare({ narrative: { text: "Probably wanted to win the client.", basis: "inferred" } }));
    expect(leftOff().getByText(/no window, page or file/)).toBeVisible();
    expect(leftOff().getByRole("button", { name: "Prepare an AI brief" })).toBeEnabled();
    expect(leftOff().getByRole("link", { name: "View history" })).toBeVisible();
    expect(screen.queryByText(/win the client|Memoprism's guess/)).not.toBeInTheDocument();
  });

  it("wraps a long Japanese title and names it whole", async () => {
    await openOverview(bare({ lastArtifact: last({ label: LONG_TITLE, url: "https://docs.example/plan" }) }));
    expect(leftOff().getByText(LONG_TITLE)).toBeVisible();
    expect(leftOff().getByRole("button", { name: `Open ${LONG_TITLE}` })).toHaveTextContent(/^Open$/);
  });
});

describe("the order of an Overview", () => {
  it("goes from asking to pending work, each part once", async () => {
    await openOverview(bare({ lastArtifact: last(), open: [understandingItem("ask", "Which plan is the default?")] }), (detail) => detail);
    const names = [...overview().querySelectorAll("h2:not(.sr-only)")].map((heading) => heading.textContent);
    expect(names).toEqual(["Where you left off", "What you worked on", "Recent work and resources", "Reported and recorded", "Pending work"]);
    expect(overview()).not.toHaveTextContent(/Still open|Nothing open|Time and progress/);
  });
});

describe("adding a decision", () => {
  const chosen = (text: string, reason?: string) => ({ ...understandingItem("mine", text), kind: "decision" as const, status: "current" as const, provenance: "user_confirmed" as const, sourceAgentName: undefined, reasoning: undefined, reason });
  const save = (text: string, reason?: string) => {
    fireEvent.click(screen.getByRole("button", { name: "Add decision" }));
    fireEvent.change(screen.getByRole("textbox", { name: /What did you decide/ }), { target: { value: text } });
    if (reason) fireEvent.change(screen.getByRole("textbox", { name: /Why/ }), { target: { value: reason } });
    fireEvent.click(screen.getByRole("button", { name: "Save decision" }));
  };

  it("is offered before there is one, and the first shows as Chosen with its reason", async () => {
    await openOverview(bare());
    expect(screen.queryByRole("heading", { name: "Recent decisions" })).not.toBeInTheDocument();
    const add = vi.spyOn(api, "addProjectMemory");
    vi.mocked(api.projectUnderstanding).mockResolvedValue(bare({ decisions: [chosen("Ship on Tuesday", "The client is away")] }));
    save("Ship on Tuesday", "The client is away");
    const decisions = within(await screen.findByRole("region", { name: "Recent decisions" }));
    expect(add).toHaveBeenCalledOnce();
    expect(add.mock.calls[0].slice(0, 3)).toEqual(["prj_memoprism", "decision", "Ship on Tuesday"]);
    expect(add.mock.calls[0][3]).toMatchObject({ reason: "The client is away" });
    expect(decisions.getByText("Chosen")).toBeVisible();
    expect(decisions.getByText("The client is away")).toBeVisible();
    await waitFor(() => expect(screen.getByRole("button", { name: "Add decision" })).toHaveFocus());
    expect(screen.queryByRole("button", { name: "Save decision" })).not.toBeInTheDocument();
  });

  it("leaves a choice an app reported as a Reported choice, with the app's name", async () => {
    const reported = structuredClone(mockProjectUnderstanding("Memoprism implementation")!.decisions[0]);
    await openOverview(bare({ decisions: [reported] }));
    vi.mocked(api.projectUnderstanding).mockResolvedValue(bare({ decisions: [chosen("Ship on Tuesday"), reported] }));
    save("Ship on Tuesday");
    const mine = (await screen.findByText("Ship on Tuesday", { selector: ".decision-text" })).closest("li")!;
    expect(mine).toHaveTextContent(/^Chosen/);
    const theirs = screen.getByText(reported.text, { selector: ".decision-text" }).closest("li")!;
    expect(theirs).toHaveTextContent(/^Reported choice/);
    expect(theirs).toHaveTextContent("Claude Code");
  });

  it("keeps what was typed when the button is pressed again", async () => {
    await openOverview(bare());
    fireEvent.click(screen.getByRole("button", { name: "Add decision" }));
    fireEvent.change(screen.getByRole("textbox", { name: /What did you decide/ }), { target: { value: "Ship on Tuesday" } });
    fireEvent.click(screen.getByRole("button", { name: "Add decision" }));
    expect(screen.getByRole("textbox", { name: /What did you decide/ })).toHaveValue("Ship on Tuesday");
  });

  it("is not offered for an archived project, whose memory takes no entries", async () => {
    await api.setProjectStatus("prj_memoprism", "archived");
    try {
      await openOverview(bare());
      expect(screen.getByRole("button", { name: "Prepare an AI brief" })).toBeVisible();
      expect(screen.queryByRole("button", { name: "Add decision" })).not.toBeInTheDocument();
    } finally {
      await api.setProjectStatus("prj_memoprism", "active");
    }
  });

  it("reads an open brief again once it is saved", async () => {
    await openOverview(bare());
    const brief = vi.spyOn(api, "projectBrief");
    fireEvent.click(screen.getByRole("button", { name: "Prepare an AI brief" }));
    await waitFor(() => expect(brief).toHaveBeenCalled());
    const before = brief.mock.calls.length;
    save("Ship on Tuesday");
    await waitFor(() => expect(brief.mock.calls.length).toBeGreaterThan(before));
  });

  it("shows in About too when that was open before, and keeps what is being written there", async () => {
    const memory = vi.spyOn(api, "projectMemory");
    const go = async (tab: string) => { await act(async () => { window.location.hash = `#/projects/prj_memoprism${tab}`; window.dispatchEvent(new HashChangeEvent("hashchange")); }); };
    await openOverview(bare());
    await go("/context");
    const learned = await screen.findByRole("region", { name: "What Memoprism has learned" });
    await waitFor(() => expect(learned.querySelector(".project-memory-card")).toBeInTheDocument());
    expect(learned).not.toHaveTextContent("Ship on Tuesday");
    fireEvent.click(within(learned).getByRole("button", { name: /^Add to / }));
    fireEvent.change(within(learned).getByRole("textbox", { name: /What should Memoprism keep/ }), { target: { value: "Half a sentence" } });

    await go("");
    const mine = { ...chosen("Ship on Tuesday", "The client is away"), id: "mine" };
    vi.mocked(api.projectUnderstanding).mockResolvedValue(bare({ decisions: [mine] }));
    const [entry] = await memory.mock.results[0].value;
    memory.mockResolvedValue([{ ...entry, items: [mine, ...entry.items] }]);
    save("Ship on Tuesday", "The client is away");
    await screen.findByRole("region", { name: "Recent decisions" });
    await waitFor(() => expect(screen.getByRole("button", { name: "Add decision" })).toHaveFocus());

    await go("/context");
    const card = (await within(learned).findByText("Ship on Tuesday", { selector: ".decision-text" })).closest("li")!;
    expect(card).toHaveTextContent(/^Chosen/);
    expect(within(card).getByText("The client is away")).toBeVisible();
    expect(within(learned).getByRole("textbox", { name: /What should Memoprism keep/ })).toHaveValue("Half a sentence");
  });
});

describe("confirmed progress and pending work", () => {
  it("have no empty cards, and pending work can still be added", async () => {
    const add = vi.spyOn(api, "addProjectMemory");
    await openOverview(bare());
    expect(screen.queryByRole("heading", { name: "Confirmed progress" })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Pending work" })).not.toBeInTheDocument();
    expect(overview()).not.toHaveTextContent(/nothing (is )?(known to be )?open|no outcome/i);
    fireEvent.click(screen.getByRole("button", { name: "Add pending work" }));
    const field = screen.getByRole("textbox", { name: "What's pending?" });
    expect(field).toHaveFocus();
    fireEvent.change(field, { target: { value: "Ask for the logo" } });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() => expect(add).toHaveBeenCalledWith("prj_memoprism", "open_question", "Ask for the logo"));
    await waitFor(() => expect(screen.getByRole("button", { name: "Add pending work" })).toHaveFocus());
  });

  it("keep their column while the project is read again, and give it up when there is nothing for it", async () => {
    await openOverview(bare({ open: [understandingItem("a", "Send the invoice")] }));
    const rail = () => overview().querySelector(".overview-rail")!;
    expect(rail()).not.toHaveClass("is-held");
    let answer!: (data: ProjectUnderstanding) => void;
    vi.mocked(api.projectUnderstanding).mockReturnValue(new Promise((resolve) => { answer = resolve; }));
    await act(async () => { clearResourceCache("forget_project_memory"); });
    expect(rail()).toHaveClass("is-held");
    expect(rail().querySelector(".home-block")).toBeNull();
    await act(async () => { answer(bare()); });
    await waitFor(() => expect(rail()).not.toHaveClass("is-held"));
    expect(rail().querySelector(".home-block")).toBeNull();
  });

  it("leave a project that had none in one column while it is read again", async () => {
    await openOverview(bare());
    const rail = () => overview().querySelector(".overview-rail")!;
    await waitFor(() => expect(rail()).not.toHaveClass("is-held"));
    let answer!: (data: ProjectUnderstanding) => void;
    vi.mocked(api.projectUnderstanding).mockReturnValue(new Promise((resolve) => { answer = resolve; }));
    await act(async () => { clearResourceCache("forget_project_memory"); });
    expect(rail()).not.toHaveClass("is-held");
    await act(async () => { answer(bare({ open: [understandingItem("a", "Send the invoice")] })); });
    expect(await within(rail() as HTMLElement).findByText("Send the invoice")).toBeVisible();
  });

  it("list what both sources hold once, by id and then by words, with who says so and when", async () => {
    await openOverview(
      bare({
        open: [understandingItem("a", "Send the invoice"), understandingItem("b", "Ask for the logo")],
        progress: [{ text: "Pricing page shipped", at: now() - DAY, provenance: "agent_reported", sourceAgentName: "Claude Code", itemId: "done" }],
      }),
      (detail) => ({
        ...detail, taskLists: [],
        open: [listed("item:a", "Send invoice (renamed)"), listed("task:9", "ask for the logo."), listed("task:10", "Book the fair")],
        outcomes: [
          { text: "Pricing page shipped", source: "agent_reported", sourceLabel: "Reported by Claude Code", at: now() - DAY, evidence: [], itemId: "done" },
          { text: "Homepage approved", source: "user_confirmed", sourceLabel: "Confirmed by you", at: now() - 2 * DAY, evidence: [], itemId: "x" },
        ],
        confirmed: [
          { text: "Homepage approved", source: "user_confirmed", sourceLabel: "Confirmed by you", at: now() - 2 * DAY, evidence: [], itemId: "x" },
          { text: "Logo chosen", source: "user_confirmed", sourceLabel: "Confirmed by you, but something newer disagrees", at: now() - 20 * DAY, evidence: [], itemId: "y" },
        ],
      }),
    );
    const pending = within(screen.getByRole("heading", { name: "Pending work" }).closest("section")!);
    expect(pending.getAllByRole("listitem").map((item) => item.querySelector(".overview-item-text")!.textContent)).toEqual(["Send the invoice", "Ask for the logo", "Book the fair"]);
    expect(pending.getByText("Book the fair").closest("li")).toHaveTextContent(/Task list · Plan · /);
    const confirmed = within(screen.getByRole("heading", { name: "Confirmed progress" }).closest("section")!);
    expect(confirmed.getAllByRole("listitem").map((item) => item.firstChild!.textContent)).toEqual(["Homepage approved", "Logo chosen"]);
    // Also one from before the range says that something disagrees with it.
    expect(confirmed.getByText("Logo chosen", { exact: false })).toHaveTextContent("something newer disagrees");
    // What an app says is finished is not confirmed.
    const reported = within(screen.getByRole("heading", { name: "Reported and recorded" }).closest("section")!);
    expect(reported.getAllByRole("listitem")).toHaveLength(1);
    expect(reported.getByText("Pricing page shipped", { exact: false })).toHaveTextContent("Reported by Claude Code · yesterday");
  });

  it("do not call a failed check empty, and keep what the user confirmed", async () => {
    vi.spyOn(api, "projectUnderstanding").mockResolvedValue(bare({ progress: [{ text: "Homepage approved", at: now() - DAY, provenance: "user_confirmed", itemId: "x" }] }));
    vi.spyOn(api, "projectProgress").mockRejectedValue(new Error("Busy."));
    window.location.hash = "#/projects/prj_memoprism";
    render(<App />);
    expect(await screen.findByText("Pending work from your lists can't be checked right now.")).toBeVisible();
    expect(await screen.findByRole("region", { name: "Confirmed progress" })).toHaveTextContent("Homepage approved");
    expect(overview()).not.toHaveTextContent(/nothing open/i);
  });

  it("say why a list wasn't removed even after its data is gone from the page", async () => {
    await openOverview(bare(), (detail) => ({ ...detail, taskLists: previewProjectProgress("prj_portfolio", "7d").taskLists }));
    vi.spyOn(api, "removeProjectTasks").mockRejectedValue(new Error("database is locked"));
    fireEvent.click(screen.getByText("Launch plan"));
    fireEvent.click(screen.getByRole("button", { name: "Remove list" }));
    vi.mocked(api.projectProgress).mockReturnValue(new Promise(() => {}));
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    await act(async () => { (await import("./hooks/useResource")).clearResourceCache("remove_project_tasks"); });
    expect(screen.queryByText("Launch plan")).not.toBeInTheDocument();
    expect(await screen.findByText(/Couldn't remove Launch plan: Memoprism is busy/)).toHaveAttribute("role", "alert");
  });
});

describe("a project's row", () => {
  it("says what the time went into and what was last seen, not only that work was recorded", async () => {
    progressWith((data) => ({
      ...data, reviews: [],
      projects: data.projects.map((item) => (item.projectId !== "prj_portfolio" ? item : {
        ...item, change: null, next: null, last: last({ at: now() - DAY }),
        state: { kind: "recorded" as const, label: "Recorded work", detail: null, source: "observed" as const, sourceLabel: "Seen in your activity", at: now() },
        deliverables: [{ ...item.deliverables[0], name: "Pricing", seconds: 5_400, apps: ["Figma"], versions: 2 }],
      })),
    }));
    await openPage("#/projects", "Projects");
    const row = await waitFor(() => { const found = compareRow("Portfolio Website"); expect(found).toHaveTextContent("Pricing"); return found; });
    expect(row).toHaveTextContent("Pricing · 1h 30m across two Figma versions");
    expect(row).toHaveTextContent("Last viewed Homepage v2");
    expect(row).not.toHaveTextContent(/Recorded work|Next:/);
  });

  it("names the main app when no deliverable explains the time", async () => {
    progressWith((data) => ({
      ...data, reviews: [],
      projects: data.projects.map((item) => (item.projectId !== "prj_portfolio" ? item : { ...item, change: null, seconds: 5_400, deliverables: [{ ...item.deliverables[0], id: null, name: "Other project work", seconds: 5_400, apps: ["Figma", "Chrome"], versions: 0 }] })),
    }));
    await openPage("#/projects", "Projects");
    await waitFor(() => expect(compareRow("Portfolio Website").querySelector(".compare-change")).toHaveTextContent("Worked in Figma and Chrome"));
    expect(compareRow("Portfolio Website")).not.toHaveTextContent("No change recorded");
  });

  it("names a disagreement without its question", async () => {
    progressWith((data) => ({
      ...data, projects: data.projects.map((item) => (item.projectId !== "prj_portfolio" ? item : { ...item, state: { kind: "review_needed" as const, label: "Sources disagree", detail: null, source: null, sourceLabel: null, at: null } })),
    }));
    await openPage("#/projects", "Projects");
    await waitFor(() => expect(compareRow("Portfolio Website").querySelector(".compare-state")).toHaveTextContent("Sources disagree"));
    expect(compareRow("Portfolio Website")).not.toHaveTextContent("?");
  });

  it("opens to pending work and the way back, without a guess at what comes next", async () => {
    await openPage("#/projects", "Projects");
    await screen.findByText(/recorded in 4 active projects/);
    fireEvent.click(screen.getByRole("button", { name: "Show details of Memoprism" }));
    const detail = within(await screen.findByRole("group", { name: "Details of Memoprism" }));
    expect(await detail.findByRole("region", { name: "Pending work" })).toHaveTextContent(/^Pending workTest permissions on a clean Mac/);
    expect(detail.getByRole("region", { name: "Where you left off" })).toHaveTextContent(/collector\.rs/);
    expect(detail.queryByText(/Still open|Next:|^Resume/)).not.toBeInTheDocument();
  });
});

describe("a question in a project's Overview", () => {
  it("comes right after where you left off, where Now's link leads", async () => {
    offer("r1");
    await openOverview(bare(), (detail) => ({ ...detail, reviews: [review("r1", "prj_memoprism", QUESTION)] }));
    const question = await screen.findByText(QUESTION);
    const worked = screen.getByRole("region", { name: "What you worked on" });
    expect(question.compareDocumentPosition(worked) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("is not asked for before the page can show it", async () => {
    const asked = offer("r1");
    vi.spyOn(api, "projectsProgress").mockRejectedValue(new Error("Busy."));
    window.location.hash = "#/dashboard";
    render(<App />);
    await screen.findByRole("heading", { level: 2, name: "Continue working" });
    await act(async () => {});
    expect(asked).not.toHaveBeenCalled();
  });
});

describe("questions shown unasked", () => {
  const three = [review("r1", "prj_portfolio", QUESTION), review("r2", "prj_memoprism", "Is the collector finished?"), review("r3", "prj_research_copilot", "Is clustering finished?")];
  const withThree = () => {
    progressWith((data) => ({ ...data, reviews: three }));
    vi.spyOn(api, "projectProgress").mockImplementation(async (id, range) => ({ ...previewProjectProgress(id, range), reviews: three.filter((item) => item.projectId === id) }));
  };
  const asked = () => three.filter((item) => screen.queryAllByText(new RegExp(item.question.replace("?", "\\?"))).length > 0).map((item) => item.id);

  it("are one on Projects and the same one on Now, with the rest behind a button", async () => {
    withThree();
    offer("r2");
    await openPage("#/projects", "Projects");
    expect(await screen.findByText("Is the collector finished?")).toBeVisible();
    expect(asked()).toEqual(["r2"]);
    fireEvent.click(screen.getByRole("button", { name: "Review 3 updates" }));
    expect(asked()).toEqual(["r1", "r2", "r3"]);
    act(() => { window.location.hash = "#/dashboard"; });
    expect(await screen.findByRole("link", { name: "Review: Memoprism: Is the collector finished?" })).toHaveAttribute("href", "#/projects/prj_memoprism");
    expect(asked()).toEqual(["r2"]);
  });

  it("are none when none is offered, on Projects and on Now", async () => {
    withThree();
    offer(null);
    await openPage("#/projects", "Projects");
    expect(await screen.findByRole("button", { name: "Review 3 updates" })).toBeVisible();
    expect(asked()).toEqual([]);
    act(() => { window.location.hash = "#/dashboard"; });
    await screen.findByRole("heading", { level: 2, name: "Continue working" });
    await act(async () => {});
    expect(asked()).toEqual([]);
  });

  it("are not repeated in an open project", async () => {
    withThree();
    offer("r2");
    await openPage("#/projects", "Projects");
    await screen.findByText("Is the collector finished?");
    fireEvent.click(screen.getByRole("button", { name: "Show details of Memoprism" }));
    await within(await screen.findByRole("group", { name: "Details of Memoprism" })).findByRole("region", { name: "Recorded work" });
    expect(screen.getAllByText("Is the collector finished?")).toHaveLength(1);
  });

  it("say what answering does, and go with Not now without being settled", async () => {
    withThree();
    offer("r1").mockResolvedValueOnce({ reviewId: "r1" }).mockResolvedValue({ reviewId: null });
    const hide = vi.spyOn(api, "hideProgressReview").mockResolvedValue(undefined);
    const answer = vi.spyOn(api, "answerProgressReview");
    await openPage("#/projects", "Projects");
    const item = (await screen.findByText(QUESTION)).closest("li")!;
    expect(item).toHaveTextContent("Yes adds “Case study draft finished” to confirmed progress.");
    fireEvent.click(within(item).getByRole("button", { name: `Not now: Portfolio Website: ${QUESTION}` }));
    expect(hide).toHaveBeenCalledWith("r1");
    await waitFor(() => expect(screen.queryByText(QUESTION)).not.toBeInTheDocument());
    const all = screen.getByRole("button", { name: "Review 3 updates" });
    expect(all).toHaveFocus();
    expect(answer).not.toHaveBeenCalled();
    fireEvent.click(all);
    expect(screen.getByText(QUESTION)).toBeVisible();
  });

  it("can be put off from Now", async () => {
    withThree();
    offer("r1").mockResolvedValueOnce({ reviewId: "r1" }).mockResolvedValue({ reviewId: null });
    const hide = vi.spyOn(api, "hideProgressReview").mockResolvedValue(undefined);
    await openPage("#/dashboard", "Now");
    fireEvent.click(await screen.findByRole("button", { name: `Not now: Portfolio Website: ${QUESTION}` }));
    expect(hide).toHaveBeenCalledWith("r1");
    await waitFor(() => expect(asked()).toEqual([]));
  });
});

describe("Now's projects", () => {
  it("show a pending item with who says so and when, never as the next step", async () => {
    await openPage("#/dashboard", "Now");
    const item = (await screen.findByText("Test permissions on a clean Mac")).closest("p")!;
    expect(item).toHaveTextContent(/^Pending: Test permissions on a clean Mac Reported by Claude Code · /);
    expect(screen.queryByText(/Still open/)).not.toBeInTheDocument();
  });
});

describe("work outside any project", () => {
  it("has one place while there are active projects: See and assign", async () => {
    await openPage("#/projects", "Projects");
    expect(await screen.findByRole("button", { name: "See and assign" })).toBeVisible();
    expect(screen.queryByRole("heading", { name: "Unassigned work" })).not.toBeInTheDocument();
  });

  it("is grouped by topic only once it is known that no project is active", async () => {
    let answer: (value: Awaited<ReturnType<typeof api.listProjects>>) => void = () => {};
    const dashboard = vi.spyOn(api, "dashboard");
    vi.spyOn(api, "listProjects").mockReturnValue(new Promise((resolve) => { answer = resolve; }));
    await openPage("#/projects", "Projects");
    expect(screen.queryByRole("heading", { name: "Unassigned work" })).not.toBeInTheDocument();
    expect(dashboard).not.toHaveBeenCalled();
    await act(async () => answer([]));
    expect(await screen.findByRole("heading", { name: "Unassigned work" })).toBeVisible();
  });
});

describe("text prepared before something was removed", () => {
  const change = () => act(async () => { await api.saveSettings({ excludedDomains: ["restricted-client.example"] }); });

  it("goes from an answer about the project at once", async () => {
    await openOverview(bare());
    vi.spyOn(api, "searchWork").mockResolvedValue({ query: "x", rangeLabel: "the last 30 days", terms: ["x"], hits: [{ kind: "activity", title: "restricted-client.example pricing" }] } as Awaited<ReturnType<typeof api.searchWork>>);
    fireEvent.change(screen.getByRole("textbox", { name: "Ask about Memoprism" }), { target: { value: "pricing" } });
    fireEvent.click(screen.getByRole("button", { name: "Ask" }));
    expect(await screen.findByText("restricted-client.example pricing")).toBeVisible();
    await change();
    expect(screen.queryByText(/restricted-client/)).not.toBeInTheDocument();
    expect(screen.getByText(/Ask again/)).toBeVisible();
  });

  it("goes from a brief, but what the user edited stays with a warning", async () => {
    const brief = vi.spyOn(api, "projectBrief").mockResolvedValue({ markdown: "About restricted-client.example", sections: [], estimatedTokens: 1, budgetTokens: 1 });
    await openOverview(bare());
    fireEvent.click(screen.getByRole("button", { name: "Prepare an AI brief" }));
    const text = await screen.findByRole("textbox", { name: "Brief for your AI" });
    await waitFor(() => expect(text).toHaveValue("About restricted-client.example"));
    brief.mockReturnValue(new Promise(() => {}));
    await change();
    expect(text).toHaveValue("");
    fireEvent.change(text, { target: { value: "My own words" } });
    await change();
    expect(text).toHaveValue("My own words");
    expect(screen.getByText(/holds nothing you have since removed or excluded/)).toBeVisible();
  });
});

describe("when something is taken out of view", () => {
  const never = () => new Promise<never>(() => undefined);
  const withdraw = () => act(async () => { clearResourceCache("purge_excluded_data"); });

  it("keeps the wording typed for a question until it is answered", async () => {
    const [first] = previewProjectsProgress("7d").reviews;
    offer(first.id);
    await openPage("#/projects", "Projects");
    const openReview = async () => fireEvent.click(await screen.findByRole("button", { name: /^Review: / }));
    const field = () => screen.findByRole("textbox", { name: "Record it as" });
    await openReview();
    fireEvent.change(await field(), { target: { value: "Case study sent to Mei" } });
    await withdraw();
    await openReview();
    expect(await field()).toHaveValue("Case study sent to Mei");
    fireEvent.click(screen.getByRole("button", { name: "Yes, it's finished" }));
    fireEvent.click(await screen.findByRole("button", { name: /^Undo: You confirmed “Case study sent to Mei”/ }));
    await openReview();
    expect(await field()).toHaveValue(first.text);
  });

  it("keeps the rules for matching work open while the project is read again", async () => {
    await openOverview(bare());
    fireEvent.click(screen.getByRole("button", { name: "Match work" }));
    const dialog = await screen.findByRole("dialog");
    vi.spyOn(api, "projectUnderstanding").mockImplementation(never);
    await withdraw();
    expect(dialog).toBeInTheDocument();
  });

  it("clears the open Activity timeline at once", async () => {
    // Just after midnight the sample has nothing from today.
    vi.spyOn(api, "activity").mockResolvedValue(mockActivity);
    await openPage("#/activity", "Your local timeline");
    await waitFor(() => expect(document.querySelectorAll(".activity-row").length).toBeGreaterThan(0));
    vi.spyOn(api, "activity").mockImplementation(never);
    vi.spyOn(api, "screenContext").mockImplementation(never);
    await withdraw();
    expect(document.querySelectorAll(".activity-row")).toHaveLength(0);
  });

  it("still says why a list wasn't removed after the user left the page meanwhile", async () => {
    let fail!: (cause: Error) => void;
    vi.spyOn(api, "removeProjectTasks").mockReturnValue(new Promise((_, reject) => { fail = reject; }));
    window.location.hash = "#/projects/prj_portfolio";
    const { unmount } = render(<App />);
    const list = () => screen.findByText("Launch plan", { selector: ".imported-list summary" });
    const tasks = within((await list()).closest("details")!);
    fireEvent.click(await list());
    fireEvent.click(tasks.getByRole("button", { name: "Remove list" }));
    fireEvent.click(tasks.getByRole("button", { name: "Remove" }));
    unmount();
    await act(async () => { fail(new Error("The list is in use.")); });
    render(<App />);
    expect(await screen.findByText("Couldn't remove Launch plan: The list is in use.")).toBeInTheDocument();
  });
});
