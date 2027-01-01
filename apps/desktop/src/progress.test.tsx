import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import App from "./App";
import { ProjectRowDetail } from "./components/projects/progress/ProjectRowDetail";
import { ReviewQueue } from "./components/projects/progress/ReviewQueue";
import { resetProjectsView } from "./hooks/useProjectProgress";
import { clearResourceCache } from "./hooks/useResource";
import { api } from "./lib/api";
import { previewOfferReview, previewProjectsProgress } from "./lib/progressPreview";
import { chooseOption } from "./test/select";
import type { ProjectRecord, ProjectsProgress, ReviewCandidate, ReviewDecision } from "./types";

const PORTFOLIO = "Portfolio Website";
const COPILOT = "Research Copilot";
const LONG = /^Cross-institutional/;

async function openProjects() {
  window.location.hash = "#/projects";
  render(<App />);
  await screen.findByText(/recorded in 4 active projects/);
}

const main = () => within(screen.getByRole("main"));
// By their own elements: a search by role reads the whole page each time, which a busy machine turns into timeouts.
const row = (name: string | RegExp) => screen.getByText(name, { selector: ".compare-name a" }).closest<HTMLElement>(".compare-row")!;
const queue = () => within(document.querySelector<HTMLElement>(".review-queue-root")!);
const time = (name: string) => row(name).querySelector<HTMLElement>(".compare-time")!;
const totalLine = () => document.querySelector<HTMLElement>(".compare-total")!;
const summary = () => screen.getByRole("region", { name: "Recorded time" });
const pick = (name: string | RegExp) => fireEvent.click(main().getByRole("radio", { name }));
const modes = () => within(main().getByRole("radiogroup", { name: "Compare project time" })).getAllByRole("radio").map((item) => item.querySelector(".ui-seg__text")!.textContent);
const modeStatus = () => document.querySelector<HTMLElement>(".compare-modes > [role=status]")!;
const NOTHING_BEFORE = "Memoprism keeps activity for 30 days, so there is nothing to compare this range with.";
/** What every progress read says when recent activity couldn't be matched. */
const UNMATCHED = "Memoprism couldn't match your latest activity to your projects, so these figures may be out of date. Try again.";
const order = () => [...document.querySelectorAll(".compare-name a")].map((link) => link.textContent);

/** The preview's own figures with some of them changed. */
function progressWith(change: (data: ProjectsProgress) => ProjectsProgress) {
  return vi.spyOn(api, "projectsProgress").mockImplementation(async (range) => change(previewProjectsProgress(range)));
}

async function expand(name: string) {
  fireEvent.click(main().getByRole("button", { name: `Show details of ${name}` }));
  const detail = await screen.findByRole("group", { name: `Details of ${name}` });
  await within(detail).findByRole("region", { name: "Recorded work" });
  return within(detail);
}

beforeEach(() => {
  resetProjectsView();
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "notInstalled" });
  vi.spyOn(api, "projectBrief").mockResolvedValue(null);
  vi.spyOn(api, "offerProgressReview").mockImplementation(async () => previewOfferReview());
});

describe("comparing projects", () => {
  it("adds up active projects, and keeps unassigned and suggested time apart", async () => {
    await openProjects();
    expect(totalLine()).toHaveTextContent("11h recorded in 4 active projects");
    expect(summary()).toHaveTextContent("1h 15m unassigned");
    expect(summary()).toHaveTextContent("45m in suggested projects");
    expect(summary()).toHaveTextContent(/5h 10m more than .+, up to the same time/);
    expect(time("Memoprism")).toHaveTextContent("6h 5m");
    expect(time(PORTFOLIO)).toHaveTextContent("2h 55m");
    expect(time(COPILOT)).toHaveTextContent("2h");
    expect(screen.getByRole("region", { name: "Suggested" })).toHaveTextContent("45m recorded in this range");
  });

  it("shows time by work type, by deliverable and against the week before, each with words for its bars", async () => {
    await openProjects();
    expect(main().getByRole("radio", { name: "By work type" })).toBeChecked();
    expect(within(time("Memoprism")).getByRole("img")).toHaveAccessibleName("6h 5m: Design 1h 35m, Development 3h 55m, Research 35m");
    expect(within(main().getByRole("list", { name: "Legend" })).getAllByRole("listitem").map((item) => item.textContent)).toEqual(["Design", "Development", "Research", "Planning", "Unclassified"]);

    pick("By deliverable");
    expect(within(time("Memoprism")).getByRole("img")).toHaveAccessibleName("6h 5m: Collector 3h 55m, Onboarding 1h 35m, Other project work 35m");
    expect(within(row("Memoprism")).getByRole("img", { name: "Collector: 3h 55m" })).toBeInTheDocument();

    pick("Week over week");
    expect(time("Memoprism")).toHaveTextContent("2h 35m more");
    const bars = within(time("Memoprism")).getAllByRole("img");
    expect(bars.map((bar) => bar.getAttribute("aria-label")!.replace(/^.*: /, ""))).toEqual(["6h 5m", "3h 30m"]);
    expect(main().getByRole("list", { name: "Legend" }).children).toHaveLength(2);
    expect(totalLine()).toHaveTextContent("11h");
  });

  it("draws every bar on one scale", async () => {
    await openProjects();
    const share = (name: string) => [...time(name).querySelectorAll<HTMLElement>(".time-bar > i")].reduce((sum, part) => sum + parseFloat(part.style.width), 0);
    expect(share("Memoprism")).toBeCloseTo(100, 1);
    expect(share(COPILOT)).toBeCloseTo((120 / 365) * 100, 1);
  });

  it("follows the range in the total, the rows, the comparison and the review", async () => {
    await openProjects();
    pick("Today");
    await waitFor(() => expect(totalLine()).toHaveTextContent("3h 35m recorded in 4 active projects"));
    expect(summary()).toHaveTextContent(/Today, .+ · 1h 15m more than yesterday, /);
    expect(time(COPILOT)).toHaveTextContent("30m");
    expect(main().getByRole("radio", { name: "Today vs yesterday" })).toBeInTheDocument();
    expect(main().getByRole("button", { name: "Daily review" })).toBeInTheDocument();

    pick("Last 30 days");
    await waitFor(() => expect(totalLine()).toHaveTextContent("16h 50m"));
    expect(main().getByRole("button", { name: "30-day review" })).toBeInTheDocument();
  });

  it("offers no comparison for 30 days, and says why where it would be chosen", async () => {
    // The app measures a number for the time before, but nothing is left of it to compare with.
    progressWith((data) => ({ ...data, projects: data.projects.map((item) => ({ ...item, previousSeconds: 7_200 })) }));
    await openProjects();
    expect(screen.queryByText(NOTHING_BEFORE)).not.toBeInTheDocument();
    pick("Last 30 days");
    await waitFor(() => expect(totalLine()).toHaveTextContent("16h 50m"));
    expect(modes()).toEqual(["By work type", "By deliverable"]);
    expect(within(document.querySelector<HTMLElement>(".compare-choice")!).getByText(NOTHING_BEFORE)).toBeVisible();
    expect(screen.getAllByText(NOTHING_BEFORE)).toHaveLength(1);
    expect(main().queryByText(/\d[hm] (more|less)|about the same/)).not.toBeInTheDocument();
  });

  it("falls back to work types at 30 days, says so once, and brings the comparison back with a range that has one", async () => {
    await openProjects();
    pick("Week over week");
    const status = modeStatus();
    expect(status).toHaveTextContent(/^Showing .+, week over week\.$/);
    const said: string[] = [];
    const watch = new MutationObserver(() => said.push(status.textContent!));
    watch.observe(status, { childList: true, characterData: true, subtree: true });
    pick("Last 30 days");
    await waitFor(() => expect(main().getByRole("radio", { name: "By work type" })).toBeChecked());
    expect(within(time("Memoprism")).getAllByRole("img")).toHaveLength(1);
    await waitFor(() => expect(said).toHaveLength(1));
    expect(said[0]).toMatch(/^Showing .+, by work type\. Memoprism keeps activity for 30 days/);
    watch.disconnect();

    pick("Today");
    await waitFor(() => expect(main().getByRole("radio", { name: "Today vs yesterday" })).toBeChecked());
    pick("Last 7 days");
    await waitFor(() => expect(main().getByRole("radio", { name: "Week over week" })).toBeChecked());
    expect(within(time("Memoprism")).getAllByRole("img")).toHaveLength(2);
  });

  it("keeps a mode chosen at 30 days when the range changes", async () => {
    await openProjects();
    pick("Week over week");
    pick("Last 30 days");
    await waitFor(() => expect(modes()).toHaveLength(2));
    pick("By deliverable");
    pick("Last 7 days");
    await waitFor(() => expect(modes()).toHaveLength(3));
    expect(main().getByRole("radio", { name: "By deliverable" })).toBeChecked();
  });

  it("moves through the modes with the keyboard at 30 days, with one stop for Tab", async () => {
    await openProjects();
    pick("Week over week");
    pick("Last 30 days");
    await waitFor(() => expect(modes()).toHaveLength(2));
    const group = main().getByRole("radiogroup", { name: "Compare project time" });
    const [byType, byDeliverable] = within(group).getAllByRole("radio");
    const press = (key: string) => fireEvent.keyDown(document.activeElement!, { key });
    const at = (option: HTMLElement) => {
      expect(option).toHaveFocus();
      expect(option).toBeChecked();
      expect(within(group).getAllByRole("radio").filter((item) => item.tabIndex === 0)).toEqual([option]);
    };
    byType.focus();
    at(byType);
    press("ArrowRight");
    at(byDeliverable);
    press("ArrowRight");
    at(byType);
    press("End");
    at(byDeliverable);
    press("Home");
    at(byType);
  });

  it("names the state's own item and source, and the next item apart from it", async () => {
    progressWith((data) => ({
      ...data,
      projects: data.projects.map((item) => (item.projectId === "prj_memoprism" ? {
        ...item,
        state: { kind: "blocked", label: "Blocked", detail: "No signing certificate", source: "user_confirmed", sourceLabel: "Noted by you", at: item.lastAt },
        next: { id: "task:1", text: "Send invoice 14", kind: "task", source: "task_list", sourceLabel: "Task list · Plan", at: 1, dueOn: "2026-12-24", overdue: true, also: [] },
      } : item)),
    }));
    await openProjects();
    const state = row("Memoprism").querySelector(".compare-state");
    expect(state).toHaveTextContent(/Blocked.*No signing certificateNoted by you · .*Pending: Send invoice 14 · past due Dec 24Task list · Plan · .+$/);
  });

  it("keeps showing the figures when a refresh fails, and says so", async () => {
    await openProjects();
    vi.spyOn(api, "projectsProgress").mockRejectedValue(new Error("database is locked"));
    await api.correctProjectTime({ eventIds: [1], workType: "writing" });
    expect(await main().findByText(/Couldn't refresh these figures/)).toBeInTheDocument();
    expect(totalLine()).toHaveTextContent(/recorded in 4 active projects/);
  });

  it("shows a partial earlier period without a difference", async () => {
    progressWith((data) => ({ ...data, coverage: { ...data.coverage, comparison: "partial", comparisonNote: "Capture was off for part of the week before." } }));
    await openProjects();
    pick("Week over week");
    expect(summary()).toHaveTextContent("Capture was off for part of the week before.");
    expect(within(time("Memoprism")).getAllByRole("img")).toHaveLength(2);
    expect(main().queryByText(/\d[hm] (more|less)|about the same/)).not.toBeInTheDocument();
    expect(modeStatus()).toHaveTextContent(/, week over week\. Capture was off for part of the week before\.$/);
  });

  it("never shows missing earlier recording as zero time", async () => {
    const change = (comparison: "full" | "partial") => (data: ProjectsProgress) => ({
      ...data, coverage: { ...data.coverage, comparison }, projects: data.projects.map((item) => (item.projectId === "prj_memoprism" ? { ...item, previousSeconds: 0 } : item)),
    });
    const load = progressWith(change("partial"));
    await openProjects();
    pick("Week over week");
    expect(time("Memoprism")).toHaveTextContent("6h 5mNo earlier recording");
    expect(time("Memoprism")).not.toHaveTextContent(/(^|\D)0m/);
    expect(within(time("Memoprism")).getAllByRole("img")).toHaveLength(1);

    // With the whole week before recorded, nothing in it is a fact.
    load.mockImplementation(async (range) => change("full")(previewProjectsProgress(range)));
    fireEvent.focus(window);
    await waitFor(() => expect(within(time("Memoprism")).getAllByRole("img")).toHaveLength(2));
    expect(time("Memoprism")).not.toHaveTextContent("No earlier recording");
  });

  it("does not announce a comparison that isn't there", async () => {
    progressWith((data) => ({ ...data, coverage: { ...data.coverage, comparison: "unavailable", comparisonNote: "Recording began on Dec 24." } }));
    await openProjects();
    pick("Week over week");
    // A range that crosses into a new year names both years ("Dec 26, 2026 – Jan 1, 2027"); no other comma belongs here.
    expect(modeStatus()).toHaveTextContent(/^Showing (?:[^,]|, \d{4}\b)+\. Recording began on Dec 24\.$/);
    expect(within(time("Memoprism")).getAllByRole("img")).toHaveLength(1);
  });

  it("sorts by time or by most recent, pinned projects first either way", async () => {
    await openProjects();
    expect(order().slice(0, 3)).toEqual(["Memoprism", PORTFOLIO, COPILOT]);
    await chooseOption(main().getByRole("combobox", { name: "Sort projects" }), "Most recent");
    expect(order().slice(0, 3)).toEqual(["Memoprism", COPILOT, PORTFOLIO]);
  });

  it("keeps a pinned project first when another has more time", async () => {
    progressWith((data) => ({ ...data, projects: data.projects.map((item) => (item.projectId === "prj_memoprism" ? { ...item, seconds: 60 } : item)) }));
    await openProjects();
    expect(order()[0]).toBe("Memoprism");
  });

  it("says what the total covers when search or a filter hides projects", async () => {
    await openProjects();
    fireEvent.change(main().getByRole("textbox", { name: "Find a project" }), { target: { value: "portfolio" } });
    expect(totalLine()).toHaveTextContent("2h 55m recorded in 1 of 4 active projects");
    expect(summary()).toHaveTextContent("11h in all active projects");

    fireEvent.change(main().getByRole("textbox", { name: "Find a project" }), { target: { value: "" } });
    pick("Suggested");
    expect(totalLine()).toHaveTextContent("45m recorded in 1 suggested project");
    expect(summary()).toHaveTextContent("11h in all active projects");
  });

  it("remembers the range, the mode and the open rows while the app is open", async () => {
    await openProjects();
    pick("Today");
    pick("By deliverable");
    await expand(COPILOT);
    window.location.hash = "#/dashboard";
    await screen.findByRole("heading", { level: 1, name: "Now" });
    window.location.hash = "#/projects";
    await screen.findByText(/recorded in 4 active projects/);
    expect(main().getByRole("radio", { name: "Today" })).toBeChecked();
    expect(main().getByRole("radio", { name: "By deliverable" })).toBeChecked();
    expect(main().getByRole("button", { name: `Hide details of ${COPILOT}` })).toHaveAttribute("aria-expanded", "true");
  });
});

describe("a project's row", () => {
  it("tells what changed apart from where it stands, each with its source", async () => {
    await openProjects();
    const change = row("Memoprism").querySelector(".compare-change")!;
    const state = row("Memoprism").querySelector(".compare-state")!;
    expect(change).toHaveTextContent("Permission check moved into the collectorReported by Claude Code · yesterday");
    expect(state).toHaveTextContent("Pending work");
    expect(state).toHaveTextContent("Test permissions on a clean Mac");
    expect(row(LONG).querySelector(".compare-state")).toHaveTextContent("No recorded activity");
    expect(row(LONG)).toHaveTextContent("No recorded time");
    expect(document.querySelector(".compare")).not.toHaveTextContent(/delayed|abandoned|behind|stalled/i);
  });

  it("expands, opens and prepares a brief separately", async () => {
    await openProjects();
    const toggle = main().getByRole("button", { name: "Show details of Memoprism" });
    const brief = main().getByRole("button", { name: "Prepare a brief for Memoprism" });
    expect(main().getByRole("link", { name: "Memoprism" })).toHaveAttribute("href", "#/projects/prj_memoprism");

    // Native buttons: Enter and Space arrive as clicks.
    toggle.focus();
    expect(toggle).toHaveFocus();
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(document.getElementById(toggle.getAttribute("aria-controls")!)).toBeInTheDocument();
    expect(toggle).toHaveFocus();
    expect(brief).toHaveAttribute("aria-expanded", "false");
    expect(window.location.hash).toBe("#/projects");
    fireEvent.click(toggle);
    expect(screen.queryByRole("group", { name: "Details of Memoprism" })).not.toBeInTheDocument();

    fireEvent.click(brief);
    expect(screen.getByRole("group", { name: "Brief for Memoprism" })).toBeInTheDocument();
    expect(toggle).toHaveAttribute("aria-expanded", "false");
  });

  it("breaks an open project down, with the evidence in Activity", async () => {
    await openProjects();
    const detail = await expand("Memoprism");
    expect(detail.getByRole("region", { name: "Time by work type" })).toHaveTextContent("Developmentbefore: 3h 30m3h 55m");
    expect(detail.getByRole("region", { name: "Time by deliverable" })).toHaveTextContent("Collectorbefore: 3h 30m3h 55m");
    expect(detail.getByRole("region", { name: "Reported and recorded" })).toHaveTextContent("Permission check moved into the collector");
    expect(detail.getByRole("region", { name: "Pending work" })).toHaveTextContent(/^Pending workTest permissions on a clean MacPending · Reported by Claude Code · /);
    expect(detail.getByRole("link", { name: "collector.rs — memoprism" }).getAttribute("href")).toMatch(/^#\/activity/);
  });

  it("counts tasks with what the count is based on", async () => {
    await openProjects();
    const detail = await expand(PORTFOLIO);
    expect(detail.getByText(/tasks done in Launch plan/)).toHaveTextContent("1 of 2 tasks done in Launch plan");
  });

  it("asks once for the page and once for each project that is opened", async () => {
    const all = vi.spyOn(api, "projectsProgress");
    const one = vi.spyOn(api, "projectProgress");
    await openProjects();
    expect(all).toHaveBeenCalledTimes(1);
    expect(one).not.toHaveBeenCalled();
    await expand(COPILOT);
    expect(one.mock.calls).toEqual([["prj_research_copilot", "7d"]]);
    expect(all).toHaveBeenCalledTimes(1);
  });

  it("opens the app of what was last seen, and says when that app can't be opened", async () => {
    const detail = await api.projectProgress("prj_memoprism", "7d");
    const project = (await api.listProjects()).find((item) => item.id === "prj_memoprism") as ProjectRecord;
    vi.spyOn(api, "projectProgress").mockResolvedValue(detail);
    const open = vi.spyOn(api, "openApplication").mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("not found"));
    render(<ProjectRowDetail project={project} range="7d" />);
    expect(await screen.findByRole("region", { name: "Where you left off" })).toHaveTextContent("Viewed collector.rs — memoprism");
    const resume = screen.getByRole("button", { name: "Open Cursor" });
    fireEvent.click(resume);
    expect(open).toHaveBeenCalledWith("Cursor");
    fireEvent.click(resume);
    expect(await screen.findByText("Couldn't open Cursor.")).toBeInTheDocument();
  });
});

describe("the review queue", () => {
  const QUESTION = "Is the case study draft finished?";
  const review = async () => {
    await openProjects();
    fireEvent.click(await queue().findByRole("button", { name: `Review: Portfolio Website: ${QUESTION}` }));
    return within(queue().getByRole("button", { name: `Close: Portfolio Website: ${QUESTION}` }).closest("li")!);
  };

  it("confirms with the user's own words, and leaves what they didn't tick open", async () => {
    const send = vi.spyOn(api, "answerProgressReview");
    const item = await review();
    expect(item.getByRole("checkbox", { name: "Finish case study draft" })).toBeChecked();
    expect(item.getByRole("checkbox", { name: "Client approval of the case study" })).not.toBeChecked();
    expect(item.getByText("Anything you leave unticked stays pending.")).toBeInTheDocument();
    const words = item.getByRole("textbox", { name: "Record it as" });
    expect(words).toHaveFocus();
    fireEvent.change(words, { target: { value: "Case study v4 written" } });
    fireEvent.click(item.getByRole("button", { name: "Yes, it's finished" }));

    await waitFor(() => expect(row(PORTFOLIO).querySelector(".compare-change")).toHaveTextContent("Case study v4 writtenConfirmed by you · today"));
    expect(send).toHaveBeenCalledWith("review-case-study", { decision: "confirmed", text: "Case study v4 written", close: ["task:draft"] });
    expect(row(PORTFOLIO).querySelector(".compare-state")).toHaveTextContent("WaitingClient approval of the case studyNoted by you · ");
    expect(screen.getByText("Confirmed: Case study v4 written. Still pending: Client approval of the case study.")).toHaveAttribute("role", "status");
    expect(time(PORTFOLIO)).toHaveTextContent("2h 55m");
    await waitFor(() => expect(main().getByRole("heading", { name: "Your recent answers" })).toHaveFocus());
  });

  it("closes the approval too when the user ticks it", async () => {
    // What was viewed an hour ago is only "today" away from midnight.
    vi.setSystemTime(new Date().setHours(12, 0, 0, 0));
    onTestFinished(() => { vi.useRealTimers(); });
    const item = await review();
    fireEvent.click(item.getByRole("checkbox", { name: "Client approval of the case study" }));
    fireEvent.click(item.getByRole("button", { name: "Yes, it's finished" }));
    await waitFor(() => expect(row(PORTFOLIO).querySelector(".compare-state")).toHaveTextContent("Last viewed Portfolio case study v4Figma · today"));
  });

  it("offers no choice about the task that a doubted outcome is itself about", async () => {
    const review: ReviewCandidate = {
      id: "review-again", projectId: "prj_portfolio", kind: "recheck", question: "Is the case study draft still finished?", text: "Case study draft finished",
      why: "You confirmed this earlier. A later list says “Reopened”.", source: "task_list", at: 1, evidence: [],
      closes: [{ id: "task:draft", text: "Finish case study draft", sameTask: true }, { id: "task:approval", text: "Client approval", sameTask: false }],
    };
    const send = vi.spyOn(api, "answerProgressReview").mockResolvedValue({ id: "answer-1", projectId: "prj_portfolio", decision: "confirmed", text: "Case study draft finished", decidedAt: 2 } as ReviewDecision);
    render(<ReviewQueue reviews={[review]} decisions={[]} />);
    fireEvent.click(screen.getByRole("button", { name: "Review 1 update" }));
    fireEvent.click(screen.getByRole("button", { name: `Review: ${review.question}` }));
    expect(screen.getByText("If it still holds, this counts as done: Finish case study draft.")).toBeInTheDocument();
    expect(screen.getAllByRole("checkbox")).toEqual([screen.getByRole("checkbox", { name: "Client approval" })]);
    fireEvent.click(screen.getByRole("button", { name: "Yes, it still holds" }));
    await waitFor(() => expect(send).toHaveBeenCalledWith("review-again", { decision: "confirmed", text: "Case study draft finished", close: ["task:draft"] }));
    expect(await screen.findByText("Confirmed: Case study draft finished. Still pending: Client approval.")).toBeInTheDocument();
  });

  it.each([
    ["Still working", "still_working", `Still in progress: “${QUESTION}”`],
    ["Dismiss", "dismissed", `Dismissed: “${QUESTION}”`],
  ])("%s records no outcome, and can be undone", async (button, decision, text) => {
    const send = vi.spyOn(api, "answerProgressReview");
    const item = await review();
    fireEvent.click(item.getByRole("button", { name: button }));
    const undo = await queue().findByRole("button", { name: `Undo: ${text}, ${PORTFOLIO} · today` });
    expect(send).toHaveBeenCalledWith("review-case-study", { decision });
    expect(row(PORTFOLIO)).not.toHaveTextContent("Confirmed by you · today");
    expect(row(PORTFOLIO)).toHaveTextContent("2 open");

    fireEvent.click(undo);
    expect(await queue().findByRole("button", { name: `Review: Portfolio Website: ${QUESTION}` })).toBeInTheDocument();
    // A question changes nothing about where the work stands.
    expect(row(PORTFOLIO).querySelector(".compare-state")).toHaveTextContent("Waiting2 openClient approval of the case study");
    expect(main().queryByText(text)).not.toBeInTheDocument();
  });

  it("tells answers given within one minute apart", () => {
    const decisions = [1, 2].map((second): ReviewDecision => ({ id: `quick${second}`, projectId: "p", decision: "dismissed", text: null, decidedAt: new Date(2026, 5, 1, 9, 30, second).getTime() / 1000 }));
    render(<ReviewQueue reviews={[]} decisions={decisions} projectNames={new Map([["p", "Acme"]])} />);
    fireEvent.click(screen.getByRole("button", { name: "Show 2 earlier answers" }));
    const names = screen.getAllByRole("button", { name: /^Undo: You dismissed a suggestion, Acme · Jun 1, / }).map((button) => button.getAttribute("aria-label"));
    expect(new Set(names).size).toBe(2);
  });

  it("follows the suggestion's wording until the user writes their own", () => {
    const item: ReviewCandidate = { id: "r", projectId: "p", kind: "finished", question: "Is it finished?", text: "First wording", why: "Seen", source: "inferred", at: 1, evidence: [], closes: [] };
    const { rerender } = render(<ReviewQueue reviews={[item]} decisions={[]} />);
    fireEvent.click(screen.getByRole("button", { name: "Review 1 update" }));
    fireEvent.click(screen.getByRole("button", { name: "Review: Is it finished?" }));
    const field = screen.getByRole("textbox", { name: "Record it as" });
    rerender(<ReviewQueue reviews={[{ ...item, text: "Second wording" }]} decisions={[]} />);
    expect(field).toHaveValue("Second wording");
    fireEvent.change(field, { target: { value: "My words" } });
    rerender(<ReviewQueue reviews={[{ ...item, text: "Third wording" }]} decisions={[]} />);
    expect(field).toHaveValue("My words");
  });

  it("tells older answers without words apart by project and time", () => {
    const decisions = [1, 2].map((id): ReviewDecision => ({ id: `old${id}`, projectId: "p", decision: "dismissed", text: null, decidedAt: new Date(2026, 5, 1, 9 + id).getTime() / 1000 }));
    render(<ReviewQueue reviews={[]} decisions={decisions} projectNames={new Map([["p", "Acme"]])} />);
    fireEvent.click(screen.getByRole("button", { name: "Show 2 earlier answers" }));
    const names = screen.getAllByRole("button", { name: /^Undo: You dismissed a suggestion, Acme · Jun 1, / }).map((button) => button.getAttribute("aria-label"));
    expect(new Set(names).size).toBe(2);
  });

  it("can also be answered in the project's details, when it isn't already asked above", async () => {
    vi.mocked(api.offerProgressReview).mockResolvedValue({ reviewId: null });
    await openProjects();
    const detail = await expand(PORTFOLIO);
    fireEvent.click(detail.getByRole("button", { name: "Review 1 update" }));
    fireEvent.click(detail.getByRole("button", { name: `Review: ${QUESTION}` }));
    fireEvent.click(detail.getByRole("button", { name: "Yes, it's finished" }));
    await waitFor(() => expect(row(PORTFOLIO).querySelector(".compare-change")).toHaveTextContent("Case study draft finishedConfirmed by you · today"));
    expect(main().queryByRole("button", { name: /^Review 1 update|^Review: / })).not.toBeInTheDocument();
  });

  it("keeps the question and the wording when saving fails", async () => {
    vi.spyOn(api, "answerProgressReview").mockRejectedValue(new Error("database is locked"));
    const item = await review();
    fireEvent.change(item.getByRole("textbox", { name: "Record it as" }), { target: { value: "My words" } });
    fireEvent.click(item.getByRole("button", { name: "Yes, it's finished" }));
    expect(await item.findByRole("alert")).toHaveTextContent("Memoprism is busy saving something. Try again in a moment.");
    expect(item.getByRole("textbox", { name: "Record it as" })).toHaveValue("My words");
  });

  it("stays out of the way when there is nothing to answer, and folds the list away", () => {
    const { rerender } = render(<ReviewQueue reviews={[]} decisions={[]} />);
    expect(screen.queryByRole("region")).not.toBeInTheDocument();
    const reviews = [1, 2, 3, 4, 5].map((id): ReviewCandidate => ({ id: `r${id}`, projectId: "p", kind: "finished", question: `Question ${id}?`, text: "Done", why: "Seen twice", source: "inferred", at: 1, evidence: [], closes: [] }));
    rerender(<ReviewQueue reviews={reviews} decisions={[]} />);
    expect(screen.getByRole("heading", { name: "Updates to review" })).toBeInTheDocument();
    expect(screen.queryByText(/^Question \d\?$/)).not.toBeInTheDocument();
    const toggle = screen.getByRole("button", { name: "Review 5 updates" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(toggle);
    expect(screen.getAllByText(/^Question \d\?$/)).toHaveLength(5);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(toggle);
    expect(screen.queryByText(/^Question \d\?$/)).not.toBeInTheDocument();
  });
});

describe("correcting recorded time", () => {
  it("moves a sitting to another project: both rows change, the total doesn't, and Undo restores it", async () => {
    const correct = vi.spyOn(api, "correctProjectTime");
    await openProjects();
    const detail = await expand("Memoprism");
    fireEvent.click(detail.getByRole("button", { name: "Move 55m in Memoprism onboarding v3" }));
    expect(detail.getByRole("button", { name: "Save" })).toBeDisabled();
    await chooseOption(detail.getByRole("combobox", { name: "Project" }), COPILOT);
    fireEvent.click(detail.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(time("Memoprism")).toHaveTextContent("5h 10m"));
    expect(time(COPILOT)).toHaveTextContent("2h 55m");
    expect(totalLine()).toHaveTextContent("11h");
    expect(correct).toHaveBeenCalledWith({ eventIds: [3], project: { id: "prj_research_copilot" } });
    await waitFor(() => expect(detail.queryByText("Memoprism onboarding v3")).not.toBeInTheDocument());

    fireEvent.click(await screen.findByRole("button", { name: `Undo: Moved 55m to ${COPILOT}.` }));
    await waitFor(() => expect(time("Memoprism")).toHaveTextContent("6h 5m"));
    expect(time(COPILOT)).toHaveTextContent("2h");
    expect(await detail.findByText("Memoprism onboarding v3")).toBeInTheDocument();
  });

  it("changes a sitting's work type and deliverable without moving it", async () => {
    const correct = vi.spyOn(api, "correctProjectTime");
    await openProjects();
    const detail = await expand("Memoprism");
    fireEvent.click(detail.getByRole("button", { name: "Move 35m in Memoprism: Tauri capabilities" }));
    await chooseOption(detail.getByRole("combobox", { name: "Work type" }), "Planning");
    await chooseOption(detail.getByRole("combobox", { name: "Deliverable" }), "New deliverable…");
    expect(detail.getByRole("button", { name: "Save" })).toBeDisabled();
    fireEvent.change(detail.getByRole("textbox", { name: "Deliverable name" }), { target: { value: "Permissions" } });
    fireEvent.click(detail.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(detail.getByRole("region", { name: "Time by deliverable" })).toHaveTextContent("Permissions"));
    expect(correct).toHaveBeenCalledWith({ eventIds: [5], deliverable: { name: "Permissions" }, workType: "planning" });
    expect(detail.getByRole("region", { name: "Time by work type" })).toHaveTextContent("Planning");
    expect(time("Memoprism")).toHaveTextContent("6h 5m");
    expect(detail.getByText(/Corrected by you/)).toBeInTheDocument();
  });

  it("assigns time that belongs to no project", async () => {
    await openProjects();
    fireEvent.click(main().getByRole("button", { name: "See and assign" }));
    fireEvent.click(await main().findByRole("button", { name: "Assign 1h in Inbox" }));
    await chooseOption(main().getByRole("combobox", { name: "Project" }), PORTFOLIO);
    fireEvent.click(main().getByRole("button", { name: "Save" }));
    await waitFor(() => expect(time(PORTFOLIO)).toHaveTextContent("3h 55m"));
    expect(totalLine()).toHaveTextContent("12h");
    expect(summary()).toHaveTextContent("15m unassigned");
    await waitFor(() => expect(main().queryByRole("button", { name: "Assign 1h in Inbox" })).not.toBeInTheDocument());
  });

  it("keeps the form and says so when a correction fails", async () => {
    vi.spyOn(api, "correctProjectTime").mockRejectedValue(new Error("database is locked"));
    await openProjects();
    const detail = await expand("Memoprism");
    fireEvent.click(detail.getByRole("button", { name: "Move 55m in Memoprism onboarding v3" }));
    await chooseOption(detail.getByRole("combobox", { name: "Project" }), "Unassigned");
    fireEvent.click(detail.getByRole("button", { name: "Save" }));
    expect(await detail.findByRole("alert")).toHaveTextContent("Memoprism is busy saving something. Try again in a moment.");
    expect(time("Memoprism")).toHaveTextContent("6h 5m");
  });
});

describe("the work behind a work type", () => {
  const openType = async (project: string, name: string) => {
    await openProjects();
    const detail = await expand(project);
    const region = within(detail.getByRole("region", { name: "Time by work type" }));
    const toggle = region.getByRole("button", { name });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    return { detail, toggle, region, panel: within(region.getByRole("group", { name: `${name} details` })) };
  };

  it("opens to its own windows, longest first, and closes again", async () => {
    const { toggle, region, panel } = await openType("Memoprism", "Development");
    expect(panel.getAllByRole("link").map((link) => link.textContent)).toEqual(["permissions.rs — memoprism", "collector.rs — memoprism"]);
    expect(panel.queryByText("Memoprism onboarding v3")).not.toBeInTheDocument();
    expect(panel.queryByText("Reported and recorded")).not.toBeInTheDocument();
    fireEvent.click(toggle);
    expect(region.queryByRole("group", { name: "Development details" })).not.toBeInTheDocument();
  });

  it("shows the commits made with development", async () => {
    const { panel } = await openType(COPILOT, "Development");
    expect(panel.getByText("Reported and recorded")).toBeInTheDocument();
    expect(panel.queryByText("Confirmed progress")).not.toBeInTheDocument();
    expect(panel.getByText("Committed “Group papers by topic (#12)”")).toBeInTheDocument();
  });

  it("gives unclassified time a work type, and keeps the total", async () => {
    const correct = vi.spyOn(api, "correctProjectTime");
    const { detail, region, panel } = await openType(COPILOT, "Unclassified");
    expect(panel.getByText(/couldn't tell what kind of work this was/)).toBeInTheDocument();
    fireEvent.click(panel.getByRole("button", { name: "Move 15m in Research Copilot" }));
    await chooseOption(panel.getByRole("combobox", { name: "Work type" }), "Planning");
    fireEvent.click(panel.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(region.queryByRole("button", { name: "Unclassified" })).not.toBeInTheDocument());
    expect(correct).toHaveBeenCalledWith({ eventIds: [13], workType: "planning" });
    expect(region.getByRole("button", { name: "Planning" })).toBeInTheDocument();
    expect(totalLine()).toHaveTextContent("11h");
    // The row it was on is gone; the keyboard stays in the list.
    expect(detail.getByRole("region", { name: "Time by work type" })).toContainElement(document.activeElement as HTMLElement);
  });
});

describe("correcting deliverables", () => {
  const openDeliverable = async (name: string) => {
    await openProjects();
    const detail = await expand("Memoprism");
    const list = within(detail.getByRole("region", { name: "Time by deliverable" }));
    fireEvent.click(list.getByRole("button", { name }));
    return list;
  };

  it("says why one is listed, renames it, and undoes that", async () => {
    const list = await openDeliverable("Onboarding");
    expect(list.getByText("Named in 2 recorded windows: Memoprism onboarding v3")).toBeInTheDocument();
    fireEvent.click(list.getByRole("button", { name: "Rename" }));
    fireEvent.change(list.getByRole("textbox", { name: "New name" }), { target: { value: "First run" } });
    fireEvent.click(list.getByRole("button", { name: "Save name" }));
    expect(await list.findByRole("button", { name: "First run" })).toBeInTheDocument();
    expect(await list.findByText("You named it.")).toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "Undo: Renamed Onboarding to First run." }));
    // Undoing can put back a rule about what to show, so the list is read again.
    expect(await screen.findByRole("button", { name: "Onboarding" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "First run" })).not.toBeInTheDocument();
  });

  it("merges one into another without changing the project's time", async () => {
    const list = await openDeliverable("Onboarding");
    fireEvent.click(list.getByRole("button", { name: "Merge…" }));
    expect(list.getByRole("combobox", { name: "Merge Onboarding into" })).toHaveTextContent("Collector");
    fireEvent.click(list.getByRole("button", { name: "Merge" }));
    await waitFor(() => expect(list.queryByRole("button", { name: "Onboarding" })).not.toBeInTheDocument());
    expect(list.getByRole("button", { name: "Collector" }).closest("li")).toHaveTextContent("5h 30m");
    expect(time("Memoprism")).toHaveTextContent("6h 5m");
  });

  it("moves the focus to the choice, never to the button that carries it out", async () => {
    const list = await openDeliverable("Onboarding");
    fireEvent.click(list.getByRole("button", { name: "Merge…" }));
    expect(list.getByRole("combobox", { name: "Merge Onboarding into" })).toHaveFocus();
    fireEvent.click(list.getByRole("button", { name: "Cancel" }));
    expect(list.getByRole("button", { name: "Merge…" })).toHaveFocus();
    fireEvent.click(list.getByRole("button", { name: "Rename" }));
    expect(list.getByRole("textbox", { name: "New name" })).toHaveFocus();
    fireEvent.click(list.getByRole("button", { name: "Cancel" }));
    expect(list.getByRole("button", { name: "Rename" })).toHaveFocus();
  });

  it("dismisses one, and its time stays in the project", async () => {
    const list = await openDeliverable("Onboarding");
    fireEvent.click(list.getByRole("button", { name: "Not a deliverable" }));
    await waitFor(() => expect(list.queryByRole("button", { name: "Onboarding" })).not.toBeInTheDocument());
    expect(list.getByRole("button", { name: "Other project work" }).closest("li")).toHaveTextContent("2h 10m");
    expect(time("Memoprism")).toHaveTextContent("6h 5m");
  });
});

describe("the review to copy", () => {
  const openReview = async () => {
    await openProjects();
    fireEvent.click(main().getByRole("button", { name: "Weekly review" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Weekly review" }));
    return { dialog, text: await dialog.findByRole<HTMLTextAreaElement>("textbox", { name: "Weekly review text" }) };
  };

  it("prepares the text again for the chosen projects and sections", async () => {
    const { dialog, text } = await openReview();
    expect(text.value).toContain("Memoprism: 6h 5m recorded");
    fireEvent.click(dialog.getByRole("checkbox", { name: "Memoprism" }));
    await waitFor(() => expect(text.value).not.toContain("Memoprism: 6h 5m"));
    expect(text.value).toContain("Portfolio Website: 2h 55m recorded");
    fireEvent.click(dialog.getByRole("checkbox", { name: "Where time went" }));
    await waitFor(() => expect(text.value).not.toContain("recorded\n"));
    expect(text.value).toContain("Committed “Group papers by topic (#12)”");
  });

  it("keeps the user's edits when the choices change, and copies those", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const { dialog, text } = await openReview();
    fireEvent.change(text, { target: { value: "My own summary" } });
    fireEvent.click(dialog.getByRole("checkbox", { name: "Memoprism" }));
    const replace = await dialog.findByRole("button", { name: "Replace my edits" });
    expect(text).toHaveValue("My own summary");
    fireEvent.click(dialog.getByRole("button", { name: "Copy review" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("My own summary"));
    fireEvent.click(replace);
    expect(text.value).toContain("Portfolio Website: 2h 55m recorded");
  });

  it("shows where each line comes from", async () => {
    const { dialog } = await openReview();
    const sources = dialog.getByText("Where each line comes from").closest("details")!;
    expect(sources).toHaveTextContent("Research Copilot: Committed “Group papers by topic (#12)”Git commit");
    expect(sources).toHaveTextContent("Memoprism: 6h 5m recordedMeasured from activity on this Mac");
    expect(sources).toHaveTextContent("Portfolio Website: Is the case study draft finished? Not confirmed.");
  });

  it("offers nothing to copy after a failure, keeps the user's own text with a warning, and recovers", async () => {
    const { dialog, text } = await openReview();
    await waitFor(() => expect(text.value).toContain("Memoprism: 6h 5m recorded"));
    const load = vi.spyOn(api, "progressReport").mockRejectedValue(new Error(UNMATCHED));
    fireEvent.click(dialog.getByRole("checkbox", { name: "Memoprism" }));
    expect(await dialog.findByRole("alert")).toHaveTextContent("Couldn't prepare the text: Memoprism couldn't match your latest activity to your projects. Try again");
    expect(text).toHaveValue("");
    expect(dialog.getByRole("button", { name: "Copy review" })).toBeDisabled();
    expect(dialog.queryByText("Where each line comes from")).not.toBeInTheDocument();

    fireEvent.change(text, { target: { value: "My own summary" } });
    expect(dialog.getByText(/couldn't be checked against your latest activity/)).toBeVisible();
    expect(dialog.getByRole("button", { name: "Copy review" })).toBeEnabled();
    load.mockRestore();
    fireEvent.click(dialog.getByRole("button", { name: "Try again" }));
    fireEvent.click(await dialog.findByRole("button", { name: "Replace my edits" }));
    expect(dialog.queryByRole("alert")).not.toBeInTheDocument();
    expect(text.value).toContain("Portfolio Website: 2h 55m recorded");
    expect(text.value.match(/Portfolio Website: 2h 55m recorded/g)).toHaveLength(1);
    expect(dialog.getByText("Where each line comes from")).toBeVisible();
  });

  it("prepares the text again when the work changes while it is open", async () => {
    const { dialog, text } = await openReview();
    await waitFor(() => expect(text.value).toContain("Memoprism: 6h 5m recorded"));
    await act(async () => { await api.correctProjectTime({ eventIds: [3], project: { id: "prj_research_copilot" } }); });
    await waitFor(() => expect(text.value).toContain("Memoprism: 5h 10m recorded"));
    fireEvent.change(text, { target: { value: "My own summary" } });
    await act(async () => { await api.correctProjectTime({ eventIds: [3], project: { id: "prj_memoprism" } }); });
    expect(await dialog.findByText(/Your edited text doesn't include the latest changes/)).toBeVisible();
    expect(text).toHaveValue("My own summary");
    fireEvent.click(dialog.getByRole("button", { name: "Replace my edits" }));
    expect(text.value).toContain("Memoprism: 6h 5m recorded");
  });

  it("drops the prepared text and its sources when something is excluded, and warns about edited text", async () => {
    const { dialog, text } = await openReview();
    await waitFor(() => expect(text.value).toContain("Memoprism: 6h 5m recorded"));
    vi.spyOn(api, "progressReport").mockRejectedValue(new Error(UNMATCHED));
    await act(async () => { await api.saveSettings({ excludedDomains: ["restricted-client.example"] }); });
    expect(await dialog.findByRole("alert")).toBeVisible();
    expect(text).toHaveValue("");
    expect(dialog.queryByText(/6h 5m/)).not.toBeInTheDocument();
    fireEvent.change(text, { target: { value: "My own summary" } });
    await act(async () => { await api.saveSettings({ excludedDomains: [] }); });
    expect(text).toHaveValue("My own summary");
    expect(dialog.getByText(/holds nothing you have since removed or excluded/)).toBeVisible();
  });

  it("asks for a choice when everything is left out", async () => {
    const { dialog } = await openReview();
    for (const box of within(dialog.getByRole("group", { name: "Projects" })).getAllByRole("checkbox")) fireEvent.click(box);
    expect(await dialog.findByText("Choose at least one project and one section.")).toBeInTheDocument();
  });
});

describe("when figures are missing", () => {
  it("leaves the list usable after a failure, and tries again", async () => {
    const load = vi.spyOn(api, "projectsProgress").mockRejectedValue(new Error("database is locked"));
    window.location.hash = "#/projects";
    render(<App />);
    const alert = await screen.findByText(/Couldn't add up your recorded time: Memoprism is busy/);
    expect(row("Memoprism")).toHaveTextContent("Time not available");
    expect(row("Memoprism")).toHaveTextContent("Edited collector.rs and permissions.rs");
    expect(main().getByRole("button", { name: "Add project" })).toBeEnabled();
    load.mockRestore();
    fireEvent.click(within(alert).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(totalLine()).toHaveTextContent("11h"));
    expect(time("Memoprism")).toHaveTextContent("6h 5m");
  });

  it("lists projects while the time is still being added up", async () => {
    vi.spyOn(api, "projectsProgress").mockReturnValue(new Promise(() => {}));
    window.location.hash = "#/projects";
    render(<App />);
    expect(await screen.findByText("Adding up recorded time…")).toBeInTheDocument();
    expect(await main().findByRole("link", { name: "Memoprism" })).toBeInTheDocument();
  });

  it("retries one project's detail on its own", async () => {
    const load = vi.spyOn(api, "projectProgress").mockRejectedValue(new Error("busy"));
    await openProjects();
    fireEvent.click(main().getByRole("button", { name: "Show details of Memoprism" }));
    const detail = within(screen.getByRole("group", { name: "Details of Memoprism" }));
    expect(await detail.findByRole("alert")).toHaveTextContent("Couldn't load this project's recorded work: busy");
    load.mockRestore();
    fireEvent.click(detail.getByRole("button", { name: "Try again" }));
    expect(await detail.findByRole("region", { name: "Recorded work" })).toBeInTheDocument();
  });

  it("invites a first project when there is none", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([]);
    window.location.hash = "#/projects";
    render(<App />);
    expect(await screen.findByText(/No projects yet\. Create one/)).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Recorded time" })).not.toBeInTheDocument();
    expect(main().getByRole("button", { name: "New project" })).toBeEnabled();
  });

  it("explains an empty first day", async () => {
    progressWith((data) => ({
      ...data, reviews: [], totals: { assignedSeconds: 0, previousAssignedSeconds: 0, unassignedSeconds: 0, previousUnassignedSeconds: 0, suggestedSeconds: 0, archivedSeconds: 0 },
      coverage: { ...data.coverage, recordedSince: null, pausedSeconds: 0, comparison: "unavailable", comparisonNote: "Nothing was recorded before this." },
      projects: data.projects.map((item) => ({ ...item, seconds: 0, previousSeconds: 0, workTypes: [], deliverables: [], change: null, next: null, openCount: 0, last: null })),
    }));
    await openProjects();
    expect(summary()).toHaveTextContent("Nothing has been recorded yet. As you work, Memoprism adds up the time here by itself.");
    expect(time("Memoprism")).toHaveTextContent("No recorded time");
    expect(within(row("Memoprism")).getByText("No change recorded")).toBeInTheDocument();
  });

  it("states gaps, capture that is off and missing window titles", async () => {
    progressWith((data) => ({ ...data, coverage: { ...data.coverage, collectionEnabled: false, titlesMissing: true, emptyDays: [data.period.start, data.period.start + 86_400] } }));
    await openProjects();
    expect(summary()).toHaveTextContent("Capture is off, so new work isn't added.");
    expect(summary()).toHaveTextContent("Capture was paused for 45m.");
    expect(summary()).toHaveTextContent(/Nothing was recorded on .+ and .+\./);
    expect(within(summary()).getByRole("link", { name: "Check the Accessibility permission" })).toHaveAttribute("href", "#/settings");
  });

  it("names a browser whose titles are missing and opens the permission", async () => {
    const opened = vi.spyOn(api, "openAutomationSettings").mockResolvedValue();
    progressWith((data) => ({ ...data, coverage: { ...data.coverage, untitledBrowsers: ["Google Chrome"] } }));
    await openProjects();
    expect(summary()).toHaveTextContent("Most recent Google Chrome windows have no title, so that time may not be matched to a project.");
    fireEvent.click(within(summary()).getByRole("button", { name: "Open Automation settings" }));
    expect(opened).toHaveBeenCalledOnce();
  });

  it("says when capture is paused now", async () => {
    await openProjects();
    expect(summary()).not.toHaveTextContent("Capture is paused");
    vi.spyOn(api, "captureState").mockResolvedValue({ ...(await api.captureState()), state: "paused", label: "Paused" });
    fireEvent.focus(window);
    await waitFor(() => expect(summary()).toHaveTextContent("Capture is paused, so new work isn't added until it resumes."));
  });
});

describe("when recent activity can't be matched", () => {
  const failAll = () => {
    const loads = [vi.spyOn(api, "projectsProgress"), vi.spyOn(api, "projectProgress"), vi.spyOn(api, "unassignedTime")];
    for (const load of loads) load.mockRejectedValue(new Error(UNMATCHED));
    return () => loads.forEach((load) => load.mockRestore());
  };

  it("says so on the page, in open projects and for unassigned time, announces it once, and recovers together", async () => {
    await openProjects();
    const memoprism = await expand("Memoprism");
    const portfolio = await expand(PORTFOLIO);
    fireEvent.click(main().getByRole("button", { name: "See and assign" }));
    await main().findByRole("button", { name: "Assign 1h in Inbox" });
    const recover = failAll();
    fireEvent.focus(window);

    expect(await screen.findByText(/^Couldn't refresh these figures: Memoprism couldn't match your latest activity to your projects\. What you see is from today, /)).toBeInTheDocument();
    expect(memoprism.getByText(/^Couldn't refresh this project's figures: /)).toBeVisible();
    expect(portfolio.getByText(/^Couldn't refresh this project's figures: /)).toBeVisible();
    expect(main().getByText(/^Couldn't refresh unassigned time: .+ What you see is from today, /)).toBeVisible();
    expect(main().getAllByRole("alert")).toHaveLength(1);

    // What was recorded stays; what it says about now doesn't.
    expect(totalLine()).toHaveTextContent("11h");
    expect(row("Memoprism").querySelector(".compare-state")).toHaveTextContent("Can't be checked right now");
    expect(row(PORTFOLIO).querySelector(".compare-state")).not.toHaveTextContent("Waiting");
    expect(main().queryByText("Test permissions on a clean Mac")).not.toBeInTheDocument();
    expect(memoprism.getByRole("region", { name: "Pending work" })).toHaveTextContent(/^Pending workPending work can't be checked right now\.$/);

    recover();
    fireEvent.click(within(summary()).getAllByRole("button", { name: "Try again" })[0]);
    await waitFor(() => expect(screen.queryByText(/couldn't match your latest activity/)).not.toBeInTheDocument());
    expect(totalLine()).toHaveTextContent("11h recorded in 4 active projects");
    expect(time("Memoprism")).toHaveTextContent("6h 5m");
    expect(summary()).toHaveTextContent("1h 15m unassigned");
    expect(row("Memoprism").querySelector(".compare-state")).toHaveTextContent("Pending work");
    expect(memoprism.getAllByRole("region", { name: "Recorded work" })).toHaveLength(1);
  });

  it("lets questions be read, but not answered, until it can check", async () => {
    await openProjects();
    fireEvent.click(await queue().findByRole("button", { name: /^Review: / }));
    fireEvent.change(queue().getByRole("textbox", { name: "Record it as" }), { target: { value: "My words" } });
    const recover = failAll();
    fireEvent.focus(window);
    expect(await queue().findByText("You can answer once Memoprism can check your latest activity.")).toBeVisible();
    for (const name of ["Yes, it's finished", "Still working", "Dismiss"]) expect(queue().getByRole("button", { name })).toBeDisabled();
    recover();
    fireEvent.click(within(summary()).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(queue().getByRole("button", { name: "Yes, it's finished" })).toBeEnabled());
    expect(queue().getByRole("textbox", { name: "Record it as" })).toHaveValue("My words");
  });

  it("keeps one warning through retries in the background, and says when the user's own retry fails", async () => {
    await openProjects();
    failAll();
    fireEvent.focus(window);
    const alert = await main().findByRole("alert");
    const words = alert.textContent;
    const said: (string | null)[] = [];
    const watch = new MutationObserver(() => said.push(alert.textContent));
    watch.observe(alert, { childList: true, characterData: true, subtree: true });
    const calls = vi.mocked(api.projectsProgress).mock.calls.length;
    fireEvent.focus(window);
    await waitFor(() => expect(api.projectsProgress).toHaveBeenCalledTimes(calls + 1));
    await act(async () => {});
    expect(main().getByRole("alert")).toBe(alert);
    expect(said).toEqual([]);
    fireEvent.click(within(alert).getByRole("button", { name: "Try again" }));
    expect(alert).toHaveTextContent("Trying again…");
    await waitFor(() => expect(alert.textContent).toBe(words));
    watch.disconnect();
  });

  it("moves the keyboard to the figures when a retry takes the button away", async () => {
    await openProjects();
    const recover = failAll();
    fireEvent.focus(window);
    const button = within(await main().findByRole("alert")).getByRole("button", { name: "Try again" });
    button.focus();
    recover();
    fireEvent.click(button);
    await waitFor(() => expect(button).not.toBeInTheDocument());
    expect(summary()).toHaveFocus();
  });

  it("doesn't leave figures from before an exclusion on screen when the reload fails", async () => {
    await openProjects();
    const detail = await expand("Memoprism");
    expect(detail.getByRole("link", { name: "Memoprism onboarding v3" })).toBeInTheDocument();
    const recover = failAll();
    await act(async () => { await api.saveSettings({ excludedApps: ["Figma"] }); });
    expect(await screen.findByText(/^Couldn't add up your recorded time: Memoprism couldn't match your latest activity to your projects\. Your projects are still listed below\./)).toBeInTheDocument();
    expect(main().queryByText("Memoprism onboarding v3")).not.toBeInTheDocument();
    expect(document.querySelector(".review-queue-root")).not.toBeInTheDocument();
    expect(row("Memoprism")).toHaveTextContent("Time not available");
    recover();
    fireEvent.click(within(summary()).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(totalLine()).toHaveTextContent("11h"));
  });
});

describe("the wording of an answered question", () => {
  const QUESTION = "Is restricted-client.example pricing ready?";
  const PRIVATE = /restricted-client\.example/;
  const review = (): ReviewCandidate => ({ ...previewProjectsProgress("7d").reviews[0], question: QUESTION, text: "restricted-client.example pricing ready" });
  const names = new Map([["prj_portfolio", PORTFOLIO]]);

  /** Answers the question and shows the answer the way the app returns it: without its words. */
  async function answer(button: string, decision: ReviewDecision["decision"]) {
    const stored: ReviewDecision = { id: "answer-1", projectId: "prj_portfolio", decision, text: null, decidedAt: Date.now() / 1000 };
    vi.spyOn(api, "answerProgressReview").mockResolvedValue(stored);
    const view = render(<ReviewQueue reviews={[review()]} decisions={[]} projectNames={names} />);
    fireEvent.click(await screen.findByRole("button", { name: /^Review:/ }));
    fireEvent.click(screen.getByRole("button", { name: button }));
    await waitFor(() => expect(screen.queryByRole("button", { name: /^Close:/ })).not.toBeInTheDocument());
    const after = <ReviewQueue reviews={[]} decisions={[stored]} projectNames={names} />;
    view.rerender(after);
    return { view, after };
  }
  const undo = () => screen.getByRole("button", { name: /^Undo: / });

  const ANSWERS = [
    ["Dismiss", "dismissed", "You dismissed a suggestion"],
    ["Still working", "still_working", "You said it's still in progress"],
  ] as const;
  const CHANGES: [string, () => Promise<unknown>][] = [
    ["a task list is removed", () => api.removeProjectTasks("prj_portfolio", "Launch plan")],
    ["a site is excluded", () => api.saveSettings({ excludedDomains: ["restricted-client.example"] })],
    ["a project is deleted", () => api.deleteProject("prj_portfolio", true)],
    ["everything cached is cleared", async () => clearResourceCache("set_exclusions")],
  ];

  describe.each(ANSWERS)("%s", (button, decision, generic) => {
    it.each(CHANGES)("leaves the text and the button's name when %s", async (_when, change) => {
      await answer(button, decision);
      expect(undo()).toHaveAccessibleName(expect.stringContaining(QUESTION));
      await act(async () => { await change(); });
      expect(document.body).not.toHaveTextContent(PRIVATE);
      expect(undo().getAttribute("aria-label")).toMatch(new RegExp(`^Undo: ${generic}, ${PORTFOLIO} · today, \\d`));
    });

    it.each(CHANGES)("doesn't come back on another visit after %s", async (_when, change) => {
      const { view, after } = await answer(button, decision);
      view.unmount();
      await change();
      render(after);
      fireEvent.click(screen.getByRole("button", { name: "Show 1 earlier answer" }));
      expect(document.body).not.toHaveTextContent(PRIVATE);
      expect(undo()).toHaveAccessibleName(expect.stringContaining(generic));
      expect(undo().getAttribute("aria-label")).not.toMatch(PRIVATE);
    });
  });

  it("is not kept when something is excluded while the answer is being saved", async () => {
    const saving = vi.spyOn(api, "answerProgressReview").mockImplementation(async () => {
      await api.saveSettings({ excludedDomains: ["restricted-client.example"] });
      return { id: "answer-1", projectId: "prj_portfolio", decision: "dismissed", text: null, decidedAt: Date.now() / 1000 };
    });
    const { rerender } = render(<ReviewQueue reviews={[review()]} decisions={[]} />);
    fireEvent.click(await screen.findByRole("button", { name: /^Review:/ }));
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Your answer is saved."));
    rerender(<ReviewQueue reviews={[]} decisions={[await saving.mock.results[0].value as ReviewDecision]} />);
    expect(document.body).not.toHaveTextContent(PRIVATE);
    expect(undo().getAttribute("aria-label")).not.toMatch(PRIVATE);
  });

  it("goes from the announcement too, and an undone answer leaves nothing behind", async () => {
    await openProjects();
    fireEvent.click(await queue().findByRole("button", { name: /^Review: / }));
    fireEvent.click(queue().getByRole("button", { name: "Yes, it's finished" }));
    const said = await screen.findByText(/^Confirmed: Case study draft finished\. Still pending: Client approval of the case study\.$/);
    fireEvent.click(await queue().findByRole("button", { name: /^Undo: You confirmed/ }));
    await waitFor(() => expect(said).toHaveTextContent("Undone. The question is open again."));
    fireEvent.click(await queue().findByRole("button", { name: /^Review: / }));
    fireEvent.click(queue().getByRole("button", { name: "Yes, it's finished" }));
    await waitFor(() => expect(said).toHaveTextContent(/^Confirmed: /));
    await act(async () => { await api.removeProjectTasks("prj_portfolio", "Launch plan"); });
    // The questions are read again, so the announcement is a new, empty one.
    await waitFor(() => expect(queue().getByRole("status")).toBeEmptyDOMElement());
    expect(screen.queryByText(/Client approval of the case study\.$/)).not.toBeInTheDocument();
  });
});
