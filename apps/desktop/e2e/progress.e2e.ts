/**
 * Where a freelancer's projects stand, without a timer, a model, an AI app or
 * the extension: two days of recorded work, then the projects, a correction,
 * an answered question, a weekly review and a hand-off. The app is quit and
 * opened again along the way. Last, a model that guesses changes none of it.
 */
import assert from "node:assert/strict";
import { after, afterEach, before, test } from "node:test";
import { type RunningApp, TestMac, until } from "./app.ts";

/** Two days ago, so the work is in the last 7 days whenever this runs. */
const at = (hour: number, minute: number) => {
  const date = new Date();
  date.setDate(date.getDate() - 2);
  date.setHours(hour, minute, 0, 0);
  return date;
};
const WORK = [
  { at: at(9, 0), minutes: 10, appName: "Figma", title: "Acme Pricing page v1" },
  { at: at(9, 20), minutes: 40, appName: "Figma", title: "Acme Pricing page v2" },
  { at: at(10, 0), minutes: 35, appName: "Figma", title: "Acme Pricing page v3" },
  { at: at(10, 35), minutes: 5, appName: "Preview", title: "Acme Pricing draft.pdf" },
  { at: at(11, 10), minutes: 20, appName: "Figma", title: "Acme Homepage v1" },
  { at: at(11, 40), minutes: 10, appName: "Figma", title: "Acme Homepage v2" },
  { at: at(13, 0), minutes: 45, appName: "Cursor", title: "login.ts — Atlas" },
  { at: at(15, 0), minutes: 15, appName: "Notes", title: "Groceries" },
];
const PLAN = "ID,Task,Status\nACM-1,Pricing draft,In progress\nACM-2,Client approval of the pricing,Waiting\n";

const mac = new TestMac("progress");
let app: RunningApp;
let broken = false;

const QUESTION = "Is the pricing draft finished?";
const row = (project: string) => `//li[contains(@class, "compare-row")][.//a[normalize-space(.)=${JSON.stringify(project)}]]`;
const timeOf = (project: string) => app.browser.$(`${row(project)}//div[contains(@class, "compare-time")]//strong`).getText();
const seeTime = (project: string, time: string) => until(`${project} at ${time}`, async () => (await timeOf(project)) === time);
const seeTotals = async () => {
  await app.see("2h 45m recorded in 2 active projects", ".compare-total");
  await app.see("15m unassigned", ".compare-summary");
};
/** Switches a segmented control, which keeps each label twice: regular and bold. */
async function pick(label: string) {
  await app.browser.$(`//button[@role="radio"][.//span[@aria-hidden="true" and normalize-space(.)=${JSON.stringify(label)}]]`).click();
}
const checked = (label: string) =>
  app.browser.$(`//button[@role="radio"][.//span[@aria-hidden="true" and normalize-space(.)=${JSON.stringify(label)}]]`).getAttribute("aria-checked");
const textarea = (label: string) => app.field(label).getValue() as Promise<string>;
async function picture(name: string) {
  await new Promise((resolve) => setTimeout(resolve, 1_000));
  await app.picture(name);
}
async function reopen() {
  assert.equal(await app.quit(), 0);
  app = await mac.launch();
  await app.see("Capturing on this Mac");
}
async function createProject(name: string) {
  await app.open("Projects");
  await app.press("New project");
  await app.field("Project name").setValue(name);
  await app.press("Create project", "//dialog");
  await app.browser.$(`//h1[normalize-space(.)=${JSON.stringify(name)}]`).waitForDisplayed();
}

/** Imports Acme's task list from its About tab, sees it on Overview, and comes back to Projects. */
async function importPlan(plan: string) {
  await app.browser.$(`${row("Acme")}//a[normalize-space(.)="Acme"]`).click();
  await app.browser.$(`//nav[@aria-label="Project sections"]//a[normalize-space(.)="About"]`).click();
  await app.press("Import a copy");
  await app.press("Import task list", "//dialog");
  await app.field("List name").setValue("Client plan");
  await app.field("Source text").setValue(plan);
  await app.press("Review tasks", "//dialog");
  await app.see("Client approval of the pricing", "dialog");
  await app.press("Import 2 tasks privately", "//dialog");
  await app.see("Imported 2 tasks from “Client plan” privately.");
  await app.browser.$(`//a[normalize-space(.)="See the list in Overview"]`).click();
  await app.see("Client plan", ".imported-lists");
  await app.open("Projects");
}
/** The text of Acme's update, as it would be copied. */
async function preparedUpdate(name: string, listed = false) {
  await app.browser.$(`${row("Acme")}//a[normalize-space(.)="Acme"]`).click();
  await app.see("What you worked on", "main");
  await app.press("Prepare an update");
  await until("the update text", async () => (await textarea("Update text")).includes("Acme"));
  if (listed) {
    await app.field("My imported task list").click();
    await until("the task list in the update", async () => (await textarea("Update text")).includes("Task list · Client plan"));
  }
  const text = await textarea("Update text");
  await picture(name);
  await app.press("Close", "//dialog");
  await app.browser.$("dialog").waitForExist({ reverse: true });
  await app.open("Projects");
  return text;
}

before(async () => {
  app = await mac.launch();
});
afterEach(async (context) => {
  if (!("passed" in context) || context.passed || broken) return;
  broken = true;
  await app.picture(`failed-${context.name.replace(/\W+/g, "-")}`).catch(() => undefined);
  console.log(`The window said:\n${await app.text().catch(() => "(nothing)")}`);
});
after(async () => {
  await app?.quit().catch(() => undefined);
  mac.remove();
});
const step = (name: string, run: () => Promise<void>) => test(name, async (context) => {
  if (broken) return context.skip("an earlier step failed");
  await run();
});

step("setup without a model, and a first look at Projects with nothing recorded", async () => {
  await app.see("Find what you were working on.");
  await app.press("Continue");
  await app.see("Choose what stays out.");
  await app.press("Continue");
  await app.see("Create your first project.");
  await app.press("Skip");
  await app.press("Continue");
  await app.see("Review your choices");
  await app.press("Finish setup");
  await app.see("Capturing on this Mac", "main", 60);
  await app.open("Projects");
  await app.see("No projects yet. Create one, or add a suggestion below.");
  await picture("01-no-projects");
});

step("projects created after the work show its time, each second once", async () => {
  assert.equal(await app.quit(), 0);
  mac.workedIn(WORK);
  app = await mac.launch();
  await app.see("Capturing on this Mac");
  await createProject("Acme");
  await createProject("Atlas");
  await app.open("Projects");
  await seeTotals();
  await seeTime("Acme", "2h");
  await seeTime("Atlas", "45m");
  await picture("02-by-work-type");
  await pick("By deliverable");
  await app.see("Pricing", ".compare-pieces");
  const pieces = await app.text(".compare-pieces");
  assert.match(pieces, /Pricing[\s\S]*1h 30m/);
  assert.match(pieces, /Homepage[\s\S]*30m/);
  await picture("03-by-deliverable");
  await pick("Week over week");
  await seeTotals();
  await picture("04-week-over-week");
  await pick("Last 30 days");
  // Nothing is kept from the 30 days before, so that comparison isn't offered.
  await app.see("so there is nothing to compare this range with", ".compare-choice");
  assert.equal(await checked("By work type"), "true");
  assert.equal(await app.browser.$(`//button[@role="radio"][contains(., "30 days vs")]`).isExisting(), false);
  await seeTotals();
  await picture("05-last-30-days");
  await pick("Today");
  await app.see("No recorded time", ".compare-rows");
  await picture("06-today");
  await pick("Last 7 days");
  await seeTotals();
  assert.equal(await checked("Week over week"), "true", "the chosen comparison is back with a range that has one");
  await pick("By work type");
});

step("a project shows the last thing worked on, and nothing it would have to guess", async () => {
  await app.browser.$(`${row("Atlas")}//a[normalize-space(.)="Atlas"]`).click();
  await app.see("login.ts", ".last-work");
  await app.see("Cursor", ".last-work");
  await app.see("What you worked on", "main");
  assert.ok(await app.browser.$(`//button[normalize-space(.)="Add pending work"]`).isExisting(), "pending work can be added while there is none");
  const headings = await app.browser.execute(() => Array.from(document.querySelectorAll(".project-overview h2"), (heading) => heading.textContent));
  assert.deepEqual(headings, ["Where you left off", "What you worked on", "Recent work and resources"], "no empty Confirmed progress, Pending work or question");
  assert.ok(!/objective|open question/i.test(await app.text(".project-overview")), "an unset objective takes no room");
  await picture("06a-overview-without-guesses");
  await app.open("Projects");
});

step("moving ten minutes to another project keeps the total, also after opening the app again", async () => {
  await app.press("Show details of Acme");
  await app.see("Recorded work", ".row-detail");
  await picture("07-details");
  await app.press("Unclassified");
  await app.see("Memoprism couldn't tell what kind of work this was.", ".work-type-panel");
  await app.see("Acme Pricing draft.pdf", ".work-type-panel");
  await picture("07a-unclassified");
  await app.press("Unclassified");
  await app.press("Move 10m in Acme Pricing page v1");
  await app.choose("Project", "Atlas");
  await picture("08-move-time");
  await app.press("Save");
  await seeTime("Acme", "1h 50m");
  await seeTime("Atlas", "55m");
  await seeTotals();
  await picture("09-moved");
  await app.press("Show projects");
  await app.see("Acme", ".sidebar-project-list");
  await picture("09-sidebar-opened");
  // WebKit stores such a choice just after the click, and nothing on the page
  // says when. A quit within milliseconds, as only a script manages, can come
  // before that, so stay as long as a person would.
  await new Promise((resolve) => setTimeout(resolve, 1_000));
  await reopen();
  await app.open("Projects");
  // The sidebar's list is still open, and closes when asked.
  await app.see("Acme", ".sidebar-project-list");
  await app.see("Atlas", ".sidebar-project-list");
  await picture("09a-sidebar-list");
  await app.press("Hide projects");
  await seeTime("Acme", "1h 50m");
  await seeTime("Atlas", "55m");
  await seeTotals();
});

step("an imported task list is reviewed first, kept private, and never doubled", async () => {
  await importPlan(PLAN);
  await importPlan(PLAN);
  assert.deepEqual(
    mac.query("SELECT title, status FROM project_tasks ORDER BY title").map((task) => ({ ...task })),
    [{ title: "Client approval of the pricing", status: "Waiting" }, { title: "Pricing draft", status: "In progress" }],
  );
  assert.equal(mac.query("SELECT COUNT(*) AS rows FROM project_resources")[0].rows, 0, "a task list is not also saved as a document");
});

step("a likely finished draft is asked about; confirming it leaves the approval open", async () => {
  await app.see(QUESTION, ".review-queue", 30);
  await app.see("Yes adds “Pricing draft finished” to confirmed progress and marks “Pricing draft” as done.", ".review-queue");
  const rows = await app.text(".compare-rows");
  assert.ok(!rows.includes(QUESTION), "the question is asked once, not again in the project's row");
  assert.ok(!rows.includes("Sources disagree"), "a draft that may be finished is no conflict");
  assert.ok(rows.includes("Waiting"), "the list's own status still says where the work stands");
  await picture("10-question");
  await app.browser.$(`//button[starts-with(@aria-label, "Review: ")]`).click();
  await app.see("Anything you leave unticked stays pending.", ".review-queue");
  assert.equal(await app.field("Client approval of the pricing").isSelected(), false, "approval is never preselected");
  await picture("11-answering");
  await app.press("Yes, it's finished");
  await app.see("You confirmed", ".review-answers");
  await app.see("Client approval of the pricing", ".compare-rows");
  await app.see("Waiting", ".compare-rows");
  await picture("12-confirmed");
  await reopen();
  await app.open("Projects");
  await app.see("Your recent answers", ".review-queue");
});

step("the weekly review says what was confirmed and what still waits, and can be edited", async () => {
  await app.press("Weekly review");
  await until("the review text", async () => (await textarea("Weekly review text")).includes("Confirmed by you"));
  const text = await textarea("Weekly review text");
  for (const words of ["Acme", "1h 50m", "Atlas", "55m", "Client approval of the pricing"]) assert.ok(text.includes(words), `${words} in:\n${text}`);
  await picture("13-weekly-review");
  await app.field("Atlas").click();
  await until("a review without Atlas", async () => !(await textarea("Weekly review text")).includes("Atlas"));
  await app.press("Close dialog");
  await app.browser.$("dialog").waitForExist({ reverse: true });
});

step("the hand-off covers one project only and leaves the private list out", async () => {
  await app.browser.$(`${row("Acme")}//a[normalize-space(.)="Acme"]`).click();
  await app.see("What you worked on", "main");
  await app.see("1h 50m", ".project-progress-total");
  await picture("14-overview");
  await app.browser.$("#overview-progress").scrollIntoView();
  await picture("15-overview-progress");
  await app.press("Design");
  const design = await app.text(".work-type-panel");
  for (const words of ["Confirmed progress", "Pricing draft finished", "Acme Pricing page v2", "1h 15m", "Acme Homepage v1"]) assert.ok(design.includes(words), `${words} in:\n${design}`);
  assert.ok(!(await app.text(".work-type-panel .recorded-work")).includes("draft.pdf"), "the unclassified PDF is not listed under Design");
  await picture("15a-design");
  await app.press("Design");
  await app.press("Prepare an update");
  await until("the update text", async () => (await textarea("Update text")).includes("Acme"));
  const text = await textarea("Update text");
  for (const other of ["Atlas", "login", "2h 45m", "Groceries", "ACM-1"]) assert.ok(!text.includes(other), `${other} in:\n${text}`);
  assert.match(text, /wait for my go-ahead/, "the assistant is told to ask first");
  await picture("16-update");
  await app.press("Close", "//dialog");
  await app.browser.$("dialog").waitForExist({ reverse: true });
});

step("undoing the answer brings the question back everywhere", async () => {
  await app.open("Projects");
  await app.press("Show 1 earlier answer");
  await app.browser.$(`//button[starts-with(@aria-label, "Undo: You confirmed")]`).click();
  await app.see(QUESTION, ".review-queue");
  await app.press("Weekly review");
  await until("the review text", async () => (await textarea("Weekly review text")).includes("Acme"));
  assert.ok(!(await textarea("Weekly review text")).includes("Confirmed by you"));
  await app.press("Close dialog");
  await app.browser.$("dialog").waitForExist({ reverse: true });
  await app.open("Now");
  await app.see(`Acme: ${QUESTION}`, ".home-tasks");
  await picture("17-now");
});

step("“Not now” stops the asking on every page and keeps the question in the list", async () => {
  await app.press(`Not now: Acme: ${QUESTION}`);
  await until("the question to leave Now", async () => !(await app.text("main")).includes(QUESTION));
  await app.open("Projects");
  await app.see("Review 1 update", ".review-queue");
  assert.ok(!(await app.text("main")).includes(QUESTION), "Projects doesn't ask it either");
  await picture("17a-not-now");
  await reopen();
  assert.ok(!(await app.text("main")).includes(QUESTION), "it isn't asked after opening the app again");
  await app.open("Projects");
  await app.press("Review 1 update");
  await app.see(QUESTION, ".review-queue");
});

step("a task that is blocked again is no longer proposed as done, until the user says so again", async () => {
  await app.browser.$(`//button[starts-with(@aria-label, "Review: ")]`).click();
  await app.press("Yes, it's finished");
  await app.see("You confirmed", ".review-answers");
  assert.match(await preparedUpdate("18-update-approved"), /Pricing draft finished: mark as done/);

  await importPlan(PLAN.replace("Pricing draft,In progress", "Pricing draft,Blocked"));
  await app.see("Is the pricing draft still finished?", ".review-queue");
  await app.see("Sources disagree", ".compare-rows");
  assert.ok(!(await app.text(".compare-rows")).includes("still finished?"), "the row names the conflict, not the question");
  await picture("19-blocked-again");
  const listed = await preparedUpdate("20-update-withheld", true);
  assert.ok(!listed.includes("mark as done"), listed);
  assert.match(listed, /Propose no status changes/);
  const withheld = await preparedUpdate("21-update-without-list");
  assert.ok(!withheld.includes("mark as done"), withheld);
  for (const secret of ["Blocked", "ACM-1", "Client plan"]) assert.ok(!withheld.includes(secret), `${secret} in:\n${withheld}`);

  await reopen();
  await app.open("Projects");
  await app.see("Is the pricing draft still finished?", ".review-queue");
  await app.browser.$(`//button[starts-with(@aria-label, "Review: ")]`).click();
  await app.see("If it still holds, this counts as done: Pricing draft", ".review-queue");
  await picture("22-still-holds");
  await app.press("Yes, it still holds");
  await app.browser.$(`//button[starts-with(@aria-label, "Review: ")]`).waitForExist({ reverse: true });
  const again = await preparedUpdate("23-update-confirmed-again", true);
  assert.match(again, /Pricing draft \(ACM-1\): mark as done/);
  assert.equal(again.split("## Pending work")[1]?.includes("Pricing draft"), false, again);
});

step("a model's goals, questions and blockers are never kept or shown", async () => {
  assert.equal(await app.quit(), 0);
  app = await mac.launch({ model: true });
  await app.see("Capturing on this Mac");
  // The stand-in sends its guesses beside a finding in the same answer. The
  // scheduler looks once a minute, and may build the first profile before it.
  await until("a finding from the model", () =>
    mac.query("SELECT 1 FROM project_memory_items WHERE kind='finding' AND text LIKE 'Had % open'").length > 0, 300);
  assert.deepEqual(mac.query("SELECT kind, text FROM project_memory_items WHERE kind IN ('objective','blocker','open_question') OR text LIKE '%discount%'"), []);
  assert.deepEqual(mac.query("SELECT id FROM work_sessions WHERE summary_json LIKE '%discount%'"), []);
  await app.open("Projects");
  await app.see("1h 50m", ".compare-rows");
  assert.ok(!(await app.text("main")).includes("discount"), "Projects shows no guess");
  await app.browser.$(`${row("Acme")}//a[normalize-space(.)="Acme"]`).click();
  await app.see("What you worked on", "main");
  await app.see("Client approval of the pricing", ".project-overview");
  const overview = await app.text(".project-overview");
  assert.ok(!overview.includes("discount") && !overview.includes("Objective:"), overview);
  await picture("24-with-a-model");
  await app.press("Prepare an AI brief");
  const brief = await until("the brief", async () => {
    const text = await app.browser.$(".now-brief-editor textarea").getValue() as string;
    return text.includes("Acme") && text;
  });
  assert.ok(!brief.includes("discount"), brief);
  await app.open("Now");
  await app.see("Acme", ".home-cards");
  assert.ok(!(await app.text("main")).includes("discount"), "Now shows no guess");
});
