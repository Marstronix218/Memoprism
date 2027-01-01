/**
 * What someone does in their first days with Memoprism, in the order they
 * would: setup, Now, About you, Ask, Projects, Settings, closing the window, opening it
 * again and deleting everything. Each test starts where the last one ended.
 */
import assert from "node:assert/strict";
import { after, afterEach, before, test } from "node:test";
import { type RunningApp, TestMac, until, type Visit } from "./app.ts";

const at = (daysAgo: number, hour: number) => {
  const date = new Date();
  date.setDate(date.getDate() - daysAgo);
  date.setHours(hour, 10, 0, 0);
  return date;
};
const VISITS: Visit[] = [
  { at: at(6, 19), url: "https://travel.example/kyoto/temples", title: "Kyoto temples worth an early start" },
  { at: at(6, 20), url: "https://recipes.example/sourdough/starter", title: "Sourdough starter for beginners" },
  { at: at(5, 21), url: "https://stars.example/telescope/first", title: "Choosing a first telescope for the backyard" },
  { at: at(4, 19), url: "https://travel.example/kyoto/ryokan", title: "Kyoto ryokan or hotel: how to choose" },
  { at: at(4, 12), url: "https://online.bank.example/accounts", title: "Your accounts, Example Bank" },
  { at: at(3, 18), url: "https://recipes.example/sourdough/loaf", title: "Sourdough loaf with a crisp crust" },
  { at: at(3, 21), url: "https://stars.example/telescope/moon", title: "What a small telescope shows of the moon" },
  { at: at(2, 19), url: "https://travel.example/kyoto/trains", title: "Kyoto trains and buses for visitors" },
];
const NOW = `//section[@aria-labelledby="home-facts-title"]`;

const mac = new TestMac("first-days");
let app: RunningApp;
let broken = false;

/** The settings Memoprism has stored. */
const settings = () => JSON.parse(mac.query("SELECT value FROM settings WHERE key='settings'")[0].value as string);
const factCard = (text: string, within = "") => `${within}//li[contains(@class, "fact-card")][.//*[normalize-space(.)=${JSON.stringify(text)}]]`;
const recorded = (title: string) => mac.query("SELECT app_name FROM activity_events WHERE window_title=?", title).length > 0;

before(async () => {
  mac.browseInChrome("Sample person", VISITS);
  app = await mac.launch({ model: true });
});
afterEach(async (context) => {
  if (!("passed" in context) || context.passed || broken) return;
  // Later steps build on this one, so only the first failure says something.
  broken = true;
  await app.picture(`failed-${context.name.replace(/\W+/g, "-")}`).catch(() => undefined);
  console.log(`The window said:\n${await app.text().catch(() => "(nothing)")}`);
});
after(async () => {
  await app?.quit().catch(() => undefined);
  mac.remove();
});
/** Let labels, checkboxes and dialogs finish animating before the visual check. */
async function picture(name: string) {
  await new Promise((resolve) => setTimeout(resolve, 1_000));
  await app.picture(name);
}

const step = (name: string, run: () => Promise<void>) => test(name, async (context) => {
  if (broken) return context.skip("an earlier step failed");
  await run();
});

step("setup: collection, exclusions, a project, the model, and history", async () => {
  await app.see("Find what you were working on.");
  const everyChromeProfile = app.browser.$(`//input[@aria-label="Select all Google Chrome profiles"]`);
  await everyChromeProfile.waitForExist();
  await everyChromeProfile.click();
  await app.see("1 of 1 selected");
  assert.ok(await app.browser.$(".setup-footer button:last-child").isDisplayed({ withinViewport: true }), "Continue is visible while reviewing sources");
  await picture("01-setup-collection");
  await app.browser.$(".browser-group-toggle").click();
  await app.see("Sample person", ".setup-browser-groups");
  await picture("01a-selected-profile");
  await app.press("Continue");

  await app.see("Choose what stays out.");
  await app.field("Site").setValue("bank.example");
  await app.press("Add site");
  await app.see("bank.example: excluded. Nothing already stored matches.");
  await picture("02-setup-exclusions");
  await app.press("Continue");

  await app.see("Create your first project.");
  await app.press("Create project");
  await app.see("Give the project a name, or skip this step.");
  await app.field("Project name").setValue("Kitchen renovation");
  await app.press("Create project");

  await app.see("The local model is ready.");
  await app.press("Continue");
  await app.see("Review your choices");
  await app.see("1 browser profile selected for history import.");
  assert.ok(await app.browser.$(".setup-review .ui-chk__box").isDisplayed({ withinViewport: true }), "Collection choice is visible");
  assert.ok(await app.field("Start collecting app activity").isSelected());
  assert.ok(await app.browser.$(".setup-footer button:last-child").isDisplayed({ withinViewport: true }), "Finish setup stays in view");
  await picture("03-setup-ready");
  await app.press("Finish setup");
  await app.see("Capturing on this Mac", "main", 60);

  const visited = mac.query("SELECT url FROM activity_events WHERE url IS NOT NULL").map((row) => row.url as string);
  assert.equal(visited.length, VISITS.length - 1, "every visit is imported once, except the excluded site's");
  assert.ok(!visited.some((url) => url.includes("bank.example")), "an excluded site is never stored");
  assert.ok(settings().excludedDomains.includes("bank.example"));
  assert.deepEqual(mac.query("SELECT name FROM projects WHERE status='active'").map((row) => row.name), ["Kitchen renovation"]);
});

step("Now: records the window in front, and never a private one", async () => {
  await app.see("No activity linked yet", ".home-cards");
  mac.showWindow({ appName: "Google Chrome", bundleId: "com.google.Chrome", title: "A private page", mode: "incognito" });
  await new Promise((resolve) => setTimeout(resolve, 7_000));
  mac.showWindow({ appName: "Preview", bundleId: "com.apple.Preview", title: "Kitchen renovation budget.pdf" });
  await until("the window to be recorded", () => recorded("Kitchen renovation budget.pdf"), 30);
  assert.ok(!recorded("A private page"), "a private window is never recorded");
  await app.see("Kitchen renovation", ".home-cards");
  await app.see("Kyoto trains and buses for visitors", ".recent-list");
  assert.ok(await app.browser.$("#now-ask-input").isDisplayed({ withinViewport: true }), "Ask is immediately visible");
  assert.ok(await app.browser.$('button[aria-label="Open Kyoto trains and buses for visitors in your browser"]').isDisplayed({ withinViewport: true }));
  assert.ok(!(await app.text(".recent-list")).includes("Example Bank"));
  await picture("04-now");
});

step("Now: jumps from an imported page to its visit and remembers when recent work is hidden", async () => {
  const page = "Kyoto trains and buses for visitors";
  await app.browser.$(`a[aria-label="See ${page} in Activity"]`).click();
  await app.see(page, ".activity-row.is-linked");
  await picture("04a-linked-visit");
  await app.open("Now");
  await app.see("Kitchen renovation budget.pdf", ".recent-list");
  // The project list is read again every 30 seconds, and the budget belongs to the project.
  await until("the project card to show the budget's activity", async () => {
    const cards = await app.text(".home-cards");
    return cards.includes("Kitchen renovation") && !cards.includes("No activity linked yet");
  }, 60);
  await picture("04b-now-with-app");
  await app.press("Hide recent work");
  await app.browser.$(".recent-list").waitForExist({ reverse: true });
  await app.open("About you");
  await app.open("Now");
  await app.see("Show", ".home-recent");
  assert.ok(!(await app.text(".home-recent")).includes(page));
  await app.press("Show recent work");
  await app.see(page, ".recent-list");
  await app.see("Kitchen renovation budget.pdf", ".recent-list");
  await app.see("Previous app", ".now-examples");
});

step("Now: suggests facts from what was seen, and keeps the answers", async () => {
  await app.open("About you");
  await app.press("Refresh understanding");
  await app.see("Updated from recent activity.", "main", 60);
  await app.open("Now");
  await app.see("Is this right about you?");
  for (const fact of ["Planning a trip to Kyoto", "Learning to bake sourdough", "Interested in backyard telescopes"]) await app.see(fact);
  await app.browser.$("#home-facts-title").scrollIntoView({ block: "start" });
  await picture("05-now-questions");

  await app.press("Yes", factCard("Planning a trip to Kyoto", NOW));
  await app.field("Why did you choose this?").setValue("Autumn leaves");
  await app.press("Save", NOW);
  await app.see("Saved with what you added.");
  await app.press("No", factCard("Interested in backyard telescopes", NOW));
  await app.see("You said No to “Interested in backyard telescopes”.");
  await app.press("Dismiss", '//div[@aria-label="Undo"]');
  await until("the No to be stored", () => mac.query("SELECT 1 FROM personal_facts WHERE status='rejected'").length === 1);
  assert.deepEqual(
    mac.query("SELECT text, status, reason FROM personal_facts ORDER BY status").map((row) => ({ ...row })),
    [
      { text: "Planning a trip to Kyoto", status: "confirmed", reason: "Autumn leaves" },
      { text: "", status: "rejected", reason: null },
      { text: "Learning to bake sourdough", status: "suggested", reason: null },
    ],
    "a Yes is kept with its reason, a No leaves no words behind, and no answer changes nothing",
  );
});

step("About you: shows what is shared and what still waits, and takes a note", async () => {
  await app.open("About you");
  await app.see("Planning a trip to Kyoto", `[aria-labelledby="profile-shared-title"]`);
  await app.see("Autumn leaves", `[aria-labelledby="profile-shared-title"]`);
  await app.see("Learning to bake sourdough", `[aria-labelledby="profile-waiting-title"]`);
  assert.ok(!(await app.text("main")).includes("telescopes"), "a fact that got a No is gone");
  await app.press("Add decision");
  await app.field("What did you decide?").setValue("Use oak for the counters");
  await app.press("Save decision");
  await app.see("Decision saved.");
  await app.see("Use oak for the counters", `[aria-labelledby="profile-shared-title"]`);
  await app.browser.$("#profile-shared-title").scrollIntoView({ block: "start" });
  await picture("06-about-you");
});

step("Ask: answers with approved facts only, next to what it found", async () => {
  await app.open("Now");
  await app.browser.$("#now-ask-input").setValue("What am I planning for Kyoto?");
  await app.press("Ask");
  await app.see("Writing the answer…", ".now-transcript");
  const soFar = await app.text(".now-transcript .now-answer");
  assert.ok(soFar.startsWith("Stand-in"), `the answer shows while it is written: “${soFar}”`);
  assert.ok(!soFar.endsWith("Kyoto?”."), "the answer was not finished yet");
  await app.see("Stand-in answer to “What am I planning for Kyoto?”.", ".now-transcript");
  await app.see("Found in the last 30 days", ".now-transcript");
  await app.see("You approved this", ".now-transcript");
  await picture("07-ask");
  const asked = mac.modelRequests().findLast((request) => request.schema.length === 0);
  assert.equal(asked?.question, "What am I planning for Kyoto?");
  assert.ok(asked.system.includes("Planning a trip to Kyoto"), "the model gets the approved fact");
  for (const secret of ["Learning to bake sourdough", "backyard telescopes", "bank.example", "A private page"]) {
    assert.ok(!asked.system.includes(secret), `the model must not get “${secret}”`);
  }

  // No word in common with the fact: the model has to say that it belongs.
  await app.press("New chat");
  await app.browser.$("#now-ask-input").setValue("When does the Golden Pavilion open?");
  await app.press("Ask");
  await app.see("Stand-in answer to “When does the Golden Pavilion open?”.", ".now-transcript");
  const requests = mac.modelRequests();
  const chosenFrom = requests.findLast((request) => request.schema.includes("belongs_to"));
  assert.ok(chosenFrom, "the model is asked which facts belong");
  assert.ok(chosenFrom.question.includes("Planning a trip to Kyoto"), "the model chooses among the approved facts");
  assert.ok(!chosenFrom.question.includes("Learning to bake sourdough"), "a fact without an answer is not offered");
  assert.ok(requests.at(-1)!.system.includes("Planning a trip to Kyoto"), "the fact it chose is used in the answer");
});

step("Ask in a project: a decision comes back in the user's words, with the address the model never got", async () => {
  const address = "builder@kitchen.example";
  await app.open("Projects");
  await app.browser.$(`//main//a[normalize-space(.)="Kitchen renovation"]`).click();
  await app.press("Add decision");
  await app.field("What did you decide?").setValue(`Send the plans to ${address}`);
  await app.press("Save decision");
  await app.see(`Send the plans to ${address}`, ".decision-cards");
  assert.deepEqual(
    mac.query("SELECT text FROM project_memory_items WHERE kind='decision'").map((row) => row.text),
    ["Send the plans to [redacted]"],
    "what AI apps and prompts read holds no address",
  );
  const ask = app.browser.$(".project-ask textarea");
  await ask.setValue("What did I decide?");
  await app.browser.$(".project-ask .now-ask-send").click();
  await app.see(`Send the plans to ${address}`, ".project-ask .now-answer");
  assert.ok(!(await app.text(".project-ask .now-answer")).includes("["), "no label of the model's is shown");
  const request = mac.modelRequests().findLast((sent) => sent.question === "What did I decide?");
  assert.match(request!.system, /Send the plans to email-address-\d+/);
  assert.ok(!JSON.stringify(mac.modelRequests()).includes(address), "the model never gets the address");
  await app.see("Is one missing?", ".project-ask-result");
  await app.browser.$(".project-ask").scrollIntoView({ block: "start" });
  await picture("07a-ask-decisions");
  await app.press("Add a decision", "//section[contains(@class,'project-ask')]");
  await app.see("What did you decide?", ".overview-add");
  await app.press("Cancel");
});

/** The page's introduction. A low window, like GitHub's, leaves it out on purpose to make room for the projects. */
async function seeProjectsIntro() {
  const words = "Everything Memoprism keeps is organized by project.";
  if (!await app.browser.execute(() => matchMedia("(max-height: 720px)").matches)) return app.see(words);
  const intro = await app.browser.$(".projects-page .page-header p");
  await intro.waitForExist();
  assert.equal(await intro.getProperty("textContent"), words);
  assert.equal(await intro.isDisplayed(), false, "a low window hides the introduction");
}

step("Projects: a suggestion that is another spelling of a project can be merged into it", async () => {
  const showProjects = async () => {
    await app.open("Projects");
    await seeProjectsIntro();
    assert.equal(await app.browser.$(`//nav[@aria-label="Primary navigation"]//a[starts-with(@href, "#/projects/")]`).isExisting(), false, "the sidebar lists no individual projects until asked to");
  };
  await showProjects();
  await app.see("Sourdough", ".project-drafts");
  await app.press("New project");
  await app.field("Project name").setValue("Sourdough.app");
  await app.press("Create project", "//dialog");
  await app.browser.$(`//h1[normalize-space(.)="Sourdough.app"]`).waitForDisplayed();
  await showProjects();
  await app.see("Looks like the same project as Sourdough.app.", ".project-drafts");
  await picture("08-projects");

  await app.press("Merge with Sourdough.app");
  await app.see("“Sourdough” becomes another name for it", "dialog");
  await picture("09-projects-merge");
  await app.press("Merge projects", "//dialog");
  await app.see("Merged Sourdough into Sourdough.app.");
  await app.browser.$(".project-drafts").waitForExist({ reverse: true });
  assert.deepEqual(
    mac.query("SELECT name, status FROM projects WHERE name LIKE 'Sourdough%' ORDER BY name").map((row) => ({ ...row })),
    [{ name: "Sourdough", status: "merged" }, { name: "Sourdough.app", status: "active" }],
  );

  // The sidebar's own list leads straight to a project's page.
  await app.press("Show projects");
  await app.browser.$(`//ul[@aria-label="Active projects"]//a[normalize-space(.)="Sourdough.app"]`).click();
  await app.browser.$(`//h1[normalize-space(.)="Sourdough.app"]`).waitForDisplayed();
  assert.equal(await app.text(".sidebar-project[aria-current=page]"), "Sourdough.app", "the open project is marked");
  await picture("09a-projects-sidebar");
  await app.press("Hide projects");
  assert.equal(await app.browser.$(".sidebar-project-list").isExisting(), false, "the list closes again");
});

step("Settings: updates, pausing, recording, exclusions and Labs all take effect", async () => {
  await app.open("Settings");
  await app.see("Account and beta access");
  await app.see("Development access");
  await app.press("Check for updates", "//main");
  await app.see("Development copies of Memoprism don't check for updates.");
  assert.equal(settings().updateChecksEnabled, true);
  await app.field("Check for updates automatically").click();
  await until("the choice to be stored", () => settings().updateChecksEnabled === false);
  await app.press("Pause until I resume", "//main");
  await app.see("Resume capture", "main");
  mac.showWindow({ appName: "TextEdit", bundleId: "com.apple.TextEdit", title: "Written while paused" });
  await new Promise((resolve) => setTimeout(resolve, 7_000));
  assert.ok(!recorded("Written while paused"), "nothing is recorded while paused");
  await app.press("Resume capture", "//main");
  mac.showWindow({ appName: "TextEdit", bundleId: "com.apple.TextEdit", title: "Written after resuming" });
  await until("recording to resume", () => recorded("Written after resuming"), 30);

  await app.field("App name").setValue("TextEdit");
  await app.press("Add app");
  await app.see("Delete matching stored data?");
  await picture("10-settings-exclusion");
  await app.browser.$(`//dialog//button[starts-with(normalize-space(.), "Also delete")]`).click();
  await app.see("already stored for TextEdit.");
  assert.ok(!recorded("Written after resuming"), "excluding an app can delete what it left");

  await app.field("Labs").click();
  await app.see("Workflow Discovery", "nav");
  assert.equal(settings().labsEnabled, true);
  await picture("11-settings");
});

step("closing the window hides it once Memoprism has explained that, and recording goes on", async () => {
  // The same request macOS sends for the red button and ⌘W.
  await app.browser.closeWindow();
  await app.see("Memoprism keeps recording");
  await picture("12-close-notice");
  await app.press("Close window");
  await until("the choice to be stored", () => settings().closeNoticeSeen);
  assert.ok(app.running, "closing the window does not quit Memoprism");
  mac.showWindow({ appName: "Notes", bundleId: "com.apple.Notes", title: "Written with the window closed" });
  await until("recording with the window closed", () => recorded("Written with the window closed"), 30);
});

step("opened again without the model: everything is still there, and Ask still finds things", async () => {
  assert.equal(await app.quit(), 0, "Memoprism closes by itself when asked to");
  assert.deepEqual(mac.query("PRAGMA integrity_check").map((row) => row.integrity_check), ["ok"]);
  app = await mac.launch();
  await app.see("Capturing on this Mac");
  await app.see("Kitchen renovation", ".home-cards");
  await app.see("Learning to bake sourdough");
  await app.browser.$("#now-ask-input").setValue("Kyoto");
  await app.press("Ask");
  await app.see("The on-device model isn't running, so here is what Memoprism found.", ".now-transcript");
  await app.see("Kyoto trains and buses for visitors", ".now-transcript");
  await picture("13-reopened");
  await app.press("New chat");
  await app.browser.$("#now-ask-input").setValue("PDF");
  await app.press("Ask");
  await app.see("Kitchen renovation budget.pdf", ".now-transcript");
  await app.press("New chat");
  await app.press("Last 7 days");
  await app.see("What Memoprism saw in the last 7 days", ".now-transcript");
  await app.see("Kyoto trains and buses for visitors", ".now-transcript");
  await app.press("New chat");
  await app.press("Previous app");
  await app.see("Written with the window closed", ".now-transcript");
  await app.open("About you");
  await app.see("Planning a trip to Kyoto", `[aria-labelledby="profile-shared-title"]`);
  // An approved fact joins its kind on the sheet, as a line that opens.
  const sheet = `//section[@aria-labelledby="profile-shared-title"]`;
  await app.press("Yes", factCard("Learning to bake sourdough"));
  await app.see("Learning to bake sourdough", ".fact-lines-list");
  await app.press("Learning to bake sourdough", sheet);
  await app.see("Sourdough loaf with a crisp crust", ".fact-line-detail");
  assert.ok(await app.browser.$(`${sheet}//button[@aria-label="Delete fact: Learning to bake sourdough"]`).isDisplayed());
  await app.browser.$("#profile-shared-title").scrollIntoView({ block: "start" });
  await picture("13aa-about-you-fact");
});

step("Projects: a new project finds existing work without a model, and selected pages stay private", async () => {
  const page = "Kyoto trains and buses for visitors";
  await app.browser.execute(() => { window.location.hash = "/projects"; });
  await seeProjectsIntro();
  await app.press("New project");
  await app.field("Project name").setValue("Kyoto");
  await app.press("Create project", "//dialog");
  await app.browser.$(`//h1[normalize-space(.)="Kyoto"]`).waitForDisplayed();
  await app.see("From your activity", "main");
  for (const title of VISITS.filter((visit) => visit.url.includes("/kyoto/")).map((visit) => visit.title)) {
    await app.see(title, ".overview-resources");
  }
  const resources = await app.text(".overview-resources");
  for (const unrelated of ["sourdough", "telescope", "bank.example", "A private page"]) {
    assert.ok(!resources.toLowerCase().includes(unrelated.toLowerCase()), `Kyoto resources exclude “${unrelated}”`);
  }
  await picture("13a-project-populated");

  await app.press("Review matches");
  await app.see("Pages to keep", "dialog");
  const choice = app.field(page);
  assert.equal(await choice.isSelected(), false, "a found page is not selected for saving automatically");
  await choice.click();
  await picture("13b-review-project-matches");
  await app.press("Save selected", "//dialog");
  await app.browser.$("dialog").waitForExist({ reverse: true });
  await app.browser.$(`//nav[@aria-label="Project sections"]//a[normalize-space(.)="About"]`).click();
  await app.see(page, ".resource-tiles");
  await app.see("Private. AI apps don't get this attachment.", ".resource-tiles");
  assert.deepEqual(
    mac.query("SELECT r.kind, r.location, r.shared_with_agents FROM project_resources r JOIN projects p ON p.id=r.project_id WHERE p.name='Kyoto'").map((row) => ({ ...row })),
    [{ kind: "url", location: "https://travel.example/kyoto/trains", shared_with_agents: 0 }],
    "only the selected page becomes a private reference",
  );
  await picture("13c-kept-project-page");

  // With Labs on, the open list makes the sidebar taller than the window: it scrolls, and the edge shade says so.
  await app.press("Show projects");
  await app.see("Kyoto", ".sidebar-project[aria-current=page]");
  await picture("13ca-long-sidebar");
  await app.press("Hide projects");
});

step("Projects: new work appears in the open project without a model", async () => {
  await app.browser.$(`//nav[@aria-label="Project sections"]//a[normalize-space(.)="Overview"]`).click();
  await app.see("From your activity", "main");
  assert.ok(!(await app.text(".overview-resources")).includes("Kyoto itinerary.pdf"));
  mac.showWindow({ appName: "Preview", bundleId: "com.apple.Preview", title: "Kyoto itinerary.pdf" });
  await until("the new Kyoto window to be recorded", () => recorded("Kyoto itinerary.pdf"), 30);
  await app.press("Refresh matches");
  await app.see("Kyoto itinerary.pdf", ".overview-resources", 30);
  assert.equal(await app.browser.$("h1").getText(), "Kyoto", "the project stays open while new work is found");
  await picture("13d-project-keeps-growing");
});

step("Projects: the first decision is saved from Overview, with why, and reaches the brief", async () => {
  await app.press("Add decision");
  await app.field("What did you decide?").setValue("Travel in November");
  await app.field("Why? (optional)").setValue("The maples are red");
  await picture("13da-add-decision");
  await app.press("Save decision");
  await app.see("Travel in November", ".decision-cards");
  await app.see("Chosen", ".decision-cards");
  await app.see("The maples are red", ".decision-cards");
  assert.deepEqual(
    mac.query("SELECT i.kind, i.provenance, d.reason FROM project_memory_items i JOIN project_decision_details d ON d.item_id=i.id WHERE i.text='Travel in November'").map((row) => ({ ...row })),
    [{ kind: "decision", provenance: "user_confirmed", reason: "The maples are red" }],
  );
  await app.browser.$("#overview-decisions").scrollIntoView();
  await picture("13db-first-decision");
  await app.press("Prepare an AI brief");
  await until("the decision in the brief", async () => (await app.browser.$(".now-brief-editor textarea").getValue()).includes("Travel in November"));
  await app.press("Prepare an AI brief");
});

step("Projects: a selected email becomes private project knowledge only after review", async () => {
  const sources = "//section[@aria-label='From email and documents']";
  const textResources = () => mac.query(
    "SELECT r.label, r.content, r.shared_with_agents, r.pinned FROM project_resources r JOIN projects p ON p.id=r.project_id WHERE p.name='Kyoto' AND r.kind='text'",
  ).map((row) => ({ ...row }));
  assert.equal(await app.browser.$(sources).isExisting(), false, "Overview says nothing of sources while there are none");
  await app.browser.$(`//nav[@aria-label="Project sections"]//a[normalize-space(.)="About"]`).click();
  await app.press("Import a copy");
  await app.press("Read selected email in Apple Mail", "//dialog");
  await until("the selected message to appear", async () => (await app.field("Source text").getValue()).includes("Private background."));
  await picture("13e-preview-email");
  await app.press("Review import", "//dialog");
  await app.see("Deadline · Line 5", "dialog");
  assert.deepEqual(textResources(), [], "preview and analysis make no database copy");
  const deadline = app.field("Please confirm by Friday.");
  assert.ok(await deadline.isSelected());
  await deadline.click();
  await picture("13f-choose-lines");
  await app.press("Import privately", "//dialog");
  await app.see("Imported “Email · Kyoto booking” privately.");
  await app.see("Email · Kyoto booking", ".resource-tiles");
  await picture("13fa-imported-in-about");
  await app.browser.$(`//nav[@aria-label="Project sections"]//a[normalize-space(.)="Overview"]`).click();
  await app.see("Decision: Stay in Gion.", ".project-sources");
  assert.deepEqual(textResources(), [{ label: "Email · Kyoto booking", content: "Decision: Stay in Gion.", shared_with_agents: 0, pinned: 0 }]);
  assert.equal(mac.query("SELECT id FROM project_memory_items WHERE text='Decision: Stay in Gion.'").length, 0);
  await app.press("Email · Kyoto booking · Line 1", sources);
  await app.see("Decision: Stay in Gion.", "dialog mark");
  await app.press("Close", "//dialog");
  await app.press("Add decision", sources);
  await app.see("AI apps with project access may read this entry.", "dialog");
  await app.field("Review the text").setValue("Stay in Gion");
  await app.press("Add to project memory", "//dialog");
  await app.see("Stay in Gion", ".decision-cards");
  await app.see("In project memory", ".project-sources");
  await picture("13g-accepted-decision");
  await app.browser.$(`//nav[@aria-label="Project sections"]//a[normalize-space(.)="About"]`).click();
  await app.see("Email · Kyoto booking", ".resource-tiles");
});

step("Delete everything empties the database and starts over", async () => {
  await app.open("Settings");
  await app.press("Delete everything");
  await app.see("Delete everything?");
  await app.press("Delete permanently");
  await app.see("Find what you were working on.", "body", 30);
  for (const table of ["activity_events", "personal_facts", "projects", "user_corrections", "project_resources", "project_memory_items",
    "activity_corrections", "project_deliverables", "progress_reviews", "project_tasks"]) {
    assert.equal(mac.query(`SELECT COUNT(*) AS rows FROM ${table}`)[0].rows, 0, `${table} is empty`);
  }
  await picture("14-deleted");
});
