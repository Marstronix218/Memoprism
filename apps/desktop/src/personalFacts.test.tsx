import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import App from "./App";
import { api } from "./lib/api";
import { previewFacts } from "./lib/factsPreview";
import type { PersonalFact, PersonalFacts } from "./types";

const TOKYO = "Planning a trip to Tokyo";
const GUITAR = "Learning to play fingerstyle guitar";
const MARATHON = "Planning to run a half marathon in the spring";
const TYPOGRAPHY = "Interested in editorial typography";
const SHARED = "Added to About you. AI apps you let read your profile get it when it fits what they ask.";

const HOSTING = "Host client sites on one small server";
const EARLIER = "Host client sites on shared hosting";

const clone = <T,>(value: T): T => structuredClone(value);

async function openSection(hash: string, name: string) {
  window.location.hash = hash;
  render(<App />);
  return screen.findByRole("region", { name });
}
const openNow = () => openSection("#/dashboard", "Is this right about you?");
async function openMemory() {
  window.location.hash = "#/profile";
  render(<App />);
  await screen.findByText(says(TYPOGRAPHY));
  // The three parts, without the page header.
  return screen.getByRole("region", { name: "Waiting for you" }).parentElement as HTMLElement;
}
/** The innermost element with exactly this text, also when part of it is set apart. */
const says = (text: string) => (_: string, element: Element | null) => element?.textContent === text && ![...element.children].some((child) => child.textContent === text);
const row = (section: HTMLElement, text: string) => within(section).getByText(says(text)).closest("li") as HTMLElement;
/** Opens an approved fact's line, where its evidence and actions are. */
const openFact = (section: HTMLElement, text: string) => fireEvent.click(within(row(section, text)).getByRole("button", { expanded: false }));
const press = (scope: HTMLElement, name: string) => fireEvent.click(within(scope).getByRole("button", { name }));

describe("facts on Now", () => {
  it("asks about stale plans first and says what Yes shares", async () => {
    const section = await openNow();

    const rows = within(section).getAllByRole("listitem").filter((item) => item.classList.contains("fact-card"));
    expect(rows.map((item) => item.querySelector(".fact-card-text")?.textContent)).toEqual([MARATHON, TOKYO, GUITAR]);
    expect(section).toHaveTextContent("Yes shares that fact with every app you let read your profile.");
    expect(rows[0]).toHaveTextContent("Still true?");
    expect(within(rows[0]).queryByRole("button", { name: "Edit" })).not.toBeInTheDocument();
  });

  it("shows the reason and ruled-out text a stale plan would share again", async () => {
    const facts = previewFacts();
    vi.spyOn(api, "personalFacts").mockResolvedValue({
      ...facts, needsReview: facts.needsReview.map((fact) => ({ ...fact, reason: "To get outside more", ruledOut: "A full marathon" })),
    });
    const card = row(await openNow(), MARATHON);

    expect(card).toHaveTextContent("Why: To get outside more");
    expect(card).toHaveTextContent("Ruled out: A full marathon");
  });

  it("says why each approved fact is asked about again", async () => {
    const facts = previewFacts();
    const [plan] = facts.needsReview;
    const at = (month: number, date: number) => new Date(new Date().getFullYear(), month, date, 12).getTime() / 1000;
    vi.spyOn(api, "personalFacts").mockResolvedValue({ ...facts, needsReview: [
      { ...plan, id: "ended", text: "Planning a trip to Oslo", endsOn: `${new Date().getFullYear()}-01-05`, ended: true },
      { ...plan, id: "quiet", text: "Learning marimba", category: "skill", lastSupportedAt: at(0, 2), confirmedAt: at(0, 9) },
    ] });
    const section = await openNow();

    expect(row(section, "Planning a trip to Oslo")).toHaveTextContent("It ended on Jan 5, so AI apps no longer get it.");
    expect(row(section, "Learning marimba")).toHaveTextContent("Nothing since Jan 9, so AI apps no longer get it.");
    expect(within(section).getByRole("group", { name: "Still true? Learning marimba" })).toBeInTheDocument();
  });

  it("counts the days seen only when the evidence reaches back to the first one", async () => {
    const facts = previewFacts();
    const [tokyo, guitar] = facts.suggested;
    vi.spyOn(api, "personalFacts").mockResolvedValue({
      ...facts, suggested: [{ ...tokyo, firstSupportedAt: tokyo.firstSupportedAt - 10 * 86_400 }, guitar],
    });
    const section = await openNow();

    expect(within(row(section, GUITAR)).getByRole("img", { name: /^Seen on / })).toBeInTheDocument();
    expect(row(section, GUITAR)).toHaveTextContent("Seen on 2 days");
    expect(within(row(section, TOKYO)).queryByRole("img", { name: /^Seen on / })).not.toBeInTheDocument();
    expect(row(section, TOKYO)).toHaveTextContent(/Seen from .+ to /);
    expect(row(section, TOKYO)).not.toHaveTextContent(/Seen on \d+ days/);
  });

  it("approves a suggestion with Yes", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openNow();

    press(row(section, TOKYO), "Yes");

    await waitFor(() => expect(within(section).queryByText(TOKYO)).not.toBeInTheDocument());
    expect(act).toHaveBeenCalledWith("fact-tokyo", "approve", undefined);
    expect(within(section).getByRole("status")).toHaveTextContent(SHARED);
    expect(previewFacts().confirmed[0]).toMatchObject({ id: "fact-tokyo", userEdited: false });
  });

  it("approves the edited wording with Edit, and Escape changes nothing", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openNow();

    press(row(section, TOKYO), "Edit");
    const field = within(section).getByRole("textbox", { name: /Edit the wording/ });
    expect(field).toHaveValue(TOKYO);
    fireEvent.change(field, { target: { value: "Changed my mind" } });
    fireEvent.keyDown(field, { key: "Escape" });
    expect(within(section).queryByRole("textbox")).not.toBeInTheDocument();
    expect(act).not.toHaveBeenCalled();

    press(row(section, TOKYO), "Edit");
    fireEvent.change(within(section).getByRole("textbox", { name: /Edit the wording/ }), { target: { value: " Planning a spring trip to Tokyo " } });
    press(row(section, TOKYO), "Save and approve");

    await waitFor(() => expect(within(section).queryByText(TOKYO)).not.toBeInTheDocument());
    expect(act).toHaveBeenCalledWith("fact-tokyo", "approve", "Planning a spring trip to Tokyo");
    expect(previewFacts().confirmed[0]).toMatchObject({ text: "Planning a spring trip to Tokyo", userEdited: true });
  });

  it("rejects a suggestion with No", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openNow();

    press(row(section, TOKYO), "No");

    await waitFor(() => expect(within(section).queryByText(TOKYO)).not.toBeInTheDocument());
    expect(act).toHaveBeenCalledWith("fact-tokyo", "reject", undefined);
    expect(within(section).getByRole("status")).toHaveTextContent("Memoprism deleted that suggestion and won't make it again.");
    expect(previewFacts().confirmed.some((fact) => fact.id === "fact-tokyo")).toBe(false);
  });

  it("brings a suggestion back with Undo after No", async () => {
    const section = await openNow();

    press(row(section, TOKYO), "No");
    await waitFor(() => expect(within(section).queryByText(TOKYO)).not.toBeInTheDocument());
    fireEvent.click(await screen.findByRole("button", { name: `Undo: You said No to “${TOKYO}”.` }));

    expect(await screen.findByText(TOKYO)).toBeInTheDocument();
    expect(previewFacts().suggested.some((fact) => fact.id === "fact-tokyo")).toBe(true);
    expect(screen.queryByRole("button", { name: /^Undo:/ })).not.toBeInTheDocument();
  });

  it("says what will appear, and when, before the first fact", async () => {
    vi.spyOn(api, "personalFacts").mockResolvedValue({
      ...previewFacts(), suggested: [], needsReview: [], confirmed: [], earlier: [],
      counts: { ...previewFacts().counts, approvedUnchanged: 0, approvedEdited: 0, rejected: 0 },
    });
    const section = await openSection("#/dashboard", "Facts about you");

    expect(section).toHaveTextContent("only a yes is shared with AI apps you let read your profile");
    expect(section).toHaveTextContent("on two different days");
    expect(within(section).queryByRole("button")).not.toBeInTheDocument();
  });

  it.each([["Yes", "still_true"], ["No", "no_longer_true"]])("answers Still true? with %s", async (label, action) => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openNow();

    press(row(section, MARATHON), label);

    await waitFor(() => expect(act).toHaveBeenCalledWith("fact-marathon", action, undefined));
    await waitFor(() => expect(within(section).queryByText(MARATHON)).not.toBeInTheDocument());
  });

  it("keeps the suggestion and says why when an answer fails", async () => {
    vi.spyOn(api, "personalFactAction").mockRejectedValue("database error: database is locked");
    const section = await openNow();

    press(row(section, TOKYO), "Yes");

    expect(await within(section).findByRole("alert")).toHaveTextContent("Memoprism is busy saving something. Try again in a moment.");
    expect(within(row(section, TOKYO)).getByRole("button", { name: "Yes" })).toBeEnabled();
    expect(within(section).getByRole("status")).toBeEmptyDOMElement();
  });

  it("says nothing changed when the suggestion is already gone", async () => {
    const facts = clone(previewFacts());
    const section = await openNow();
    vi.spyOn(api, "personalFactAction").mockRejectedValue(new Error("That fact is no longer here."));
    vi.spyOn(api, "personalFacts").mockResolvedValue({ ...facts, suggested: facts.suggested.filter((fact) => fact.id !== "fact-tokyo") });

    press(row(section, TOKYO), "Yes");

    await waitFor(() => expect(within(section).queryByText(TOKYO)).not.toBeInTheDocument());
    expect(within(section).getByRole("status")).toHaveTextContent("is no longer available, so nothing was changed.");
  });

  it("marks an approved fact agents don't get", async () => {
    const facts = clone(previewFacts());
    vi.spyOn(api, "personalFacts").mockResolvedValue({ ...facts, confirmed: [{ ...facts.confirmed[0], shared: false, evidence: [], evidenceHidden: true }] });
    const section = await openMemory();

    const local = within(section).getByRole("region", { name: "Only on this Mac" });
    expect(within(local).getByRole("heading", { level: 3, name: "Approved, but not shared" }).parentElement).toHaveTextContent(TYPOGRAPHY);
    expect(within(section).getByRole("region", { name: "Shared with your AI apps" })).not.toHaveTextContent(TYPOGRAPHY);
    openFact(section, TYPOGRAPHY);
    expect(row(section, TYPOGRAPHY)).toHaveTextContent("hidden by your exclusions");
  });

  it("shows the evidence with dates under Why this?", async () => {
    const section = await openNow();
    const tokyo = row(section, TOKYO);

    const why = within(tokyo).getByText("Why this?").closest("details")!;
    expect(why).not.toHaveAttribute("open");
    expect(within(why).getByText("Tokyo hotels near Shinjuku")).toBeInTheDocument();
    expect(why.querySelectorAll("time")).toHaveLength(3);
    expect(why).toHaveTextContent("Google Chrome · booking.example · page visit");
  });

  it("shows three at most and links to the rest", async () => {
    const facts = clone(previewFacts());
    const extra = (id: string): PersonalFact => ({ ...clone(facts.suggested[1]), id, text: `Learning ${id}` });
    vi.spyOn(api, "personalFacts").mockResolvedValue({ ...facts, suggested: [...facts.suggested, extra("pottery"), extra("chess")] });
    const section = await openNow();

    expect(within(section).getAllByRole("button", { name: "Yes" })).toHaveLength(3);
    expect(within(section).getByRole("link", { name: "2 more under About you" })).toHaveAttribute("href", "#/profile");
  });

  it("says so when the facts can't be loaded", async () => {
    vi.spyOn(api, "personalFacts").mockRejectedValue("database error: database is locked");
    const section = await openNow();

    expect(within(section).getByRole("alert")).toHaveTextContent("Memoprism is busy saving something. Try again in a moment.");
  });

  it("is absent when nothing waits", async () => {
    vi.spyOn(api, "personalFacts").mockResolvedValue({ ...clone(previewFacts()), suggested: [], needsReview: [] });
    window.location.hash = "#/dashboard";
    render(<App />);
    await screen.findByRole("heading", { level: 2, name: "Recently remembered" });

    expect(screen.queryByRole("region", { name: "Is this right about you?" })).not.toBeInTheDocument();
  });
});

describe("why you chose it", () => {
  const field = (scope: HTMLElement, name: string) => within(scope).getByRole("textbox", { name: new RegExp(name) });
  const type = (scope: HTMLElement, name: string, value: string) => fireEvent.change(field(scope, name), { target: { value } });
  const asked = (section: HTMLElement) => within(section).findByRole("form", { name: "Why you chose this" });

  it("asks once after a Yes, starts empty and saves only what the user typed", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openNow();
    expect(within(section).queryByRole("form")).not.toBeInTheDocument();

    press(row(section, TOKYO), "Yes");

    const question = await asked(section);
    expect(question).toHaveTextContent(`“${TOKYO}”`);
    expect(field(question, "Why")).toHaveValue("");
    expect(within(question).queryByRole("textbox", { name: /decide against/ })).not.toBeInTheDocument();
    expect(within(question).getByRole("button", { name: "Save" })).toBeDisabled();
    type(question, "Why", " Cherry blossoms ");
    expect(field(question, "decide against")).toHaveValue("");
    press(question, "Save");

    await waitFor(() => expect(act).toHaveBeenLastCalledWith("fact-tokyo", "edit", TOKYO, { reason: "Cherry blossoms", ruledOut: "", endsOn: "" }));
    await waitFor(() => expect(within(section).queryByRole("form")).not.toBeInTheDocument());
    expect(within(section).getByRole("status")).toHaveTextContent("Saved with what you added.");
    expect(previewFacts().confirmed[0]).toMatchObject({ id: "fact-tokyo", reason: "Cherry blossoms", ruledOut: null, userEdited: false });
  });

  it("also asks when a plan ends, and shows it with the plan", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const year = new Date().getFullYear() + 1;
    const section = await openNow();
    press(row(section, TOKYO), "Yes");
    const question = await asked(section);
    fireEvent.change(within(question).getByLabelText(/When does it end\?/), { target: { value: `${year}-04-10` } });
    press(question, "Save");
    await waitFor(() => expect(act).toHaveBeenLastCalledWith("fact-tokyo", "edit", TOKYO, { reason: "", ruledOut: "", endsOn: `${year}-04-10` }));
    await waitFor(() => expect(previewFacts().confirmed[0]).toMatchObject({ id: "fact-tokyo", endsOn: `${year}-04-10`, reason: null }));

    fireEvent.click(screen.getByRole("link", { name: "About you" }));
    const chip = (await screen.findByText(says(TOKYO))).closest("li")!;
    expect(chip).toHaveTextContent(`ends Apr 10, ${year}`);
    fireEvent.click(within(chip).getByRole("button", { expanded: false }));
    fireEvent.click(within(chip).getByRole("button", { name: `Edit fact: ${TOKYO}` }));
    fireEvent.change(within(chip).getByLabelText(/Ends/), { target: { value: "" } });
    press(chip, "Save");
    await waitFor(() => expect(previewFacts().confirmed[0].endsOn).toBeNull());
  });

  it("can be skipped, and the fact stays approved without a reason", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openNow();

    press(row(section, TOKYO), "Yes");
    press(await asked(section), "Skip");

    expect(within(section).queryByRole("form")).not.toBeInTheDocument();
    expect(act).toHaveBeenCalledTimes(1);
    expect(previewFacts().confirmed[0]).toMatchObject({ id: "fact-tokyo", reason: null, ruledOut: null });
  });

  it("asks about the edited wording", async () => {
    const section = await openNow();

    press(row(section, TOKYO), "Edit");
    fireEvent.change(within(section).getByRole("textbox", { name: /Edit the wording/ }), { target: { value: "Going to Osaka" } });
    press(row(section, TOKYO), "Save and approve");

    expect(await asked(section)).toHaveTextContent("“Going to Osaka”");
  });

  it("isn't asked after a No, or for a fact that is no choice", async () => {
    const facts = clone(previewFacts());
    const interest: PersonalFact = { ...clone(facts.suggested[0]), id: "fact-maps", text: "Interested in old maps", category: "interest" };
    vi.spyOn(api, "personalFacts").mockResolvedValue({ ...facts, suggested: [facts.suggested[1], interest] });
    const answered = vi.spyOn(api, "personalFactAction").mockImplementation(async (id) => {
      const all = [...facts.suggested, ...facts.needsReview, interest];
      const chosen = all.find((fact) => fact.id === id)!;
      return { ...facts, suggested: [facts.suggested[1], interest].filter((fact) => fact.id !== id), confirmed: [{ ...chosen, status: "confirmed" }] };
    });
    const section = await openNow();
    for (const [text, name] of [["Interested in old maps", "Yes"], [GUITAR, "No"]]) {
      press(row(section, text), name);
      await waitFor(() => expect(within(section).getByRole("status")).not.toBeEmptyDOMElement());
      await waitFor(() => expect(within(section).queryByText(text)).not.toBeInTheDocument());
      expect(within(section).queryByRole("form")).not.toBeInTheDocument();
    }
    expect(answered).toHaveBeenCalledTimes(2);
  });

  it("keeps what was typed when saving fails", async () => {
    const section = await openNow();
    press(row(section, TOKYO), "Yes");
    const question = await asked(section);
    vi.spyOn(api, "personalFactAction").mockRejectedValue(new Error("That text is empty or names an excluded site."));

    type(question, "Why", "Cherry blossoms");
    type(question, "decide against", "Seoul");
    press(question, "Save");

    expect(await within(question).findByRole("alert")).toHaveTextContent("names an excluded site");
    expect(field(question, "decide against")).toHaveValue("Seoul");
  });
});

describe("decisions on About you", () => {
  const group = (section: HTMLElement, name: string) => within(section).getByRole("heading", { level: 3, name }).closest(".memory-group") as HTMLElement;
  const fill = (scope: HTMLElement, values: Record<string, string>) => {
    for (const [name, value] of Object.entries(values)) fireEvent.change(within(scope).getByRole("textbox", { name: new RegExp(name) }), { target: { value } });
  };

  it("lists decisions with why and what was ruled out, apart from plain facts", async () => {
    const section = await openMemory();

    const decision = row(group(section, "Decisions"), HOSTING);
    expect(decision).toHaveTextContent("Why: One predictable bill when traffic jumps");
    expect(decision).toHaveTextContent("Ruled out: Serverless hosting");
    expect(within(group(section, "Facts")).queryByText(HOSTING)).not.toBeInTheDocument();
    expect(group(section, "Decisions")).toHaveTextContent("A project's own decisions stay on its page in Projects.");
  });

  it("adds a decision in the user's words", async () => {
    const add = vi.spyOn(api, "addPersonalDecision");
    const section = await openMemory();

    press(section, "Add decision");
    fill(section, { "What did you decide\\?": "Bill by the project", Why: "Clients like a fixed price", "Decided against": "Hourly billing" });
    press(section, "Save decision");

    await waitFor(() => expect(row(group(section, "Decisions"), "Bill by the project")).toHaveTextContent("Ruled out: Hourly billing"));
    expect(add).toHaveBeenCalledWith("Bill by the project", { reason: "Clients like a fixed price", ruledOut: "Hourly billing" });
    expect(within(section).getByText(/^Decision saved\./)).toBeInTheDocument();
    expect(within(section).queryByRole("textbox")).not.toBeInTheDocument();
  });

  it("replaces a changed decision and keeps the old one under Earlier decisions", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openMemory();

    press(section, `Changed my mind: ${HOSTING}`);
    const form = row(section, HOSTING);
    // The old reason is not carried over to the new choice.
    for (const box of within(form).getAllByRole("textbox")) expect(box).toHaveValue("");
    fill(form, { "What did you decide instead": "Host client sites with a managed service", Why: "No server upkeep" });
    press(form, "Save new decision");

    await waitFor(() => expect(within(group(section, "Decisions")).getByText("Host client sites with a managed service")).toBeInTheDocument());
    expect(act).toHaveBeenCalledWith("fact-hosting", "change", "Host client sites with a managed service", { reason: "No server upkeep", ruledOut: "" });
    expect(within(group(section, "Decisions")).queryByText(HOSTING)).not.toBeInTheDocument();
    const earlier = within(section).getByText("Earlier decisions (2)").closest("details")!;
    expect(earlier.closest("section")).toHaveAccessibleName("Only on this Mac");
    expect(within(earlier).getByText(HOSTING)).toBeInTheDocument();
    expect(within(section).getByText(new RegExp(`AI apps no longer get “${HOSTING}”`))).toBeInTheDocument();
  });

  it("edits or clears the reason, and adds one to a fact approved without it", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openMemory();

    press(section, `Edit decision: ${HOSTING}`);
    fill(row(section, HOSTING), { Why: " " });
    press(row(section, HOSTING), "Save");
    await waitFor(() => expect(act).toHaveBeenCalledWith("fact-hosting", "edit", HOSTING, { reason: "", ruledOut: "Serverless hosting" }));
    await waitFor(() => expect(row(section, HOSTING)).not.toHaveTextContent("Why:"));

    press(row(section, GUITAR), "Yes");
    // Learning something is rarely a choice between options, so nothing is asked.
    const shared = within(section).getByRole("region", { name: "Shared with your AI apps" });
    await within(shared).findByText(says(GUITAR));
    expect(within(section).queryByRole("form", { name: "Why you chose this" })).not.toBeInTheDocument();
    openFact(section, GUITAR);
    press(section, `Edit fact: ${GUITAR}`);
    fill(row(section, GUITAR), { "Decided against": "Piano" });
    press(row(section, GUITAR), "Save");
    await waitFor(() => expect(row(group(section, "Decisions"), GUITAR)).toHaveTextContent("Ruled out: Piano"));
  });

  it("deletes a current and an earlier decision only after confirming", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openMemory();

    const focus = vi.spyOn(HTMLElement.prototype, "focus");
    for (const [button, text, id] of [[`Delete earlier decision: ${EARLIER}`, EARLIER, "fact-shared-hosting"], [`Delete decision: ${HOSTING}`, HOSTING, "fact-hosting"]]) {
      act.mockClear();
      fireEvent.click(within(section).getByRole("button", { name: button, hidden: true }));
      expect(act).not.toHaveBeenCalled();
      fireEvent.click(await screen.findByRole("button", { name: "Delete decision" }));
      await waitFor(() => expect(act).toHaveBeenCalledWith(id, "delete", undefined));
      await waitFor(() => expect(within(section).queryByText(text)).not.toBeInTheDocument());
    }
    expect(within(section).getByText(/^No decisions yet\./)).toBeInTheDocument();
    // Focus stays by the decisions, without scrolling the page.
    await waitFor(() => expect(within(section).getByRole("heading", { level: 3, name: "Decisions" })).toHaveFocus());
    expect(focus).toHaveBeenLastCalledWith({ preventScroll: true });
    expect(within(section).queryByText(/Earlier decisions/)).not.toBeInTheDocument();
  });
});

describe("facts on About you", () => {
  it("lists plans to re-check, suggestions and approved facts", async () => {
    const section = await openMemory();

    for (const [title, text] of [["Waiting for you", MARATHON], ["Waiting for you", TOKYO], ["Shared with your AI apps", TYPOGRAPHY]]) {
      expect(within(within(section).getByRole("region", { name: title })).getByText(says(text))).toBeInTheDocument();
    }
    expect(row(section, MARATHON)).toHaveTextContent(/Based on activity from .+ to .+\. That activity has been deleted, because Memoprism keeps detailed activity for 30 days\./);
  });

  it("has three parts, each with one sharing rule", async () => {
    const page = await openMemory();

    expect(within(page).getAllByRole("heading", { level: 2 }).map((heading) => heading.textContent)).toEqual(["Waiting for you", "Shared with your AI apps", "Only on this Mac"]);
    expect(within(page).getByRole("region", { name: "Waiting for you" })).toHaveTextContent("AI apps don't get these.");
    expect(within(page).getByRole("region", { name: "Shared with your AI apps" })).toHaveTextContent("get what fits their question from this list");
    const local = within(page).getByRole("region", { name: "Only on this Mac" });
    expect(local).toHaveTextContent("AI apps never get these.");
    for (const text of ["Summary", "What Memoprism has learned", "Earlier decisions"]) expect(local).toHaveTextContent(text);
  });

  it("copies the profile only on the press, exactly as shown, after the user trims it", async () => {
    const write = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: write } });
    const page = await openMemory();

    press(page, "Copy my profile");
    const dialog = await screen.findByRole("dialog", { name: "Copy my profile" });
    const text = (await within(dialog).findByRole("textbox", { name: "What will be copied" })) as HTMLTextAreaElement;
    expect(text.value).toContain(`- ${TYPOGRAPHY}`);
    expect(text.value).toContain(`- ${HOSTING} (reason: One predictable bill when traffic jumps; ruled out: Serverless hosting)`);
    // Nothing waiting for an answer, changed or guessed.
    for (const kept of [TOKYO, MARATHON, EARLIER, "TypeScript & React"]) expect(text.value).not.toContain(kept);
    expect(write).not.toHaveBeenCalled();
    const trimmed = text.value.replace(`- ${TYPOGRAPHY}\n`, "");
    fireEvent.change(text, { target: { value: trimmed } });
    press(dialog, "Copy");
    await waitFor(() => expect(write).toHaveBeenCalledExactlyOnceWith(trimmed));
    expect(await within(dialog).findByText(/Nothing was sent anywhere/)).toBeInTheDocument();
    Reflect.deleteProperty(navigator, "clipboard");
  });

  it("moves an approved suggestion to the approved facts", async () => {
    const section = await openMemory();

    press(row(section, TOKYO), "Yes");

    const plans = await within(section).findByRole("heading", { level: 4, name: "Plans" });
    const group = plans.closest(".memory-group") as HTMLElement;
    openFact(group, TOKYO);
    expect(row(group, TOKYO)).toHaveTextContent("You approved it");
  });

  it("groups approved facts by kind, one line each that opens to why it is there", async () => {
    const section = await openMemory();

    const interests = within(section).getByRole("heading", { level: 4, name: "Interests" }).closest(".memory-group") as HTMLElement;
    // A kind without a fact has no row.
    expect(within(section).queryByRole("heading", { level: 4, name: "Routines" })).not.toBeInTheDocument();
    expect(within(interests).queryByText("Why this?")).not.toBeInTheDocument();
    openFact(interests, TYPOGRAPHY);
    const line = row(interests, TYPOGRAPHY);
    for (const text of ["Why this?", "Seen on 2 days", "Choosing a typeface for long reading", "You approved it"]) expect(line).toHaveTextContent(text);
    fireEvent.click(within(line).getByRole("button", { expanded: true }));
    expect(within(interests).queryByText("Why this?")).not.toBeInTheDocument();
  });

  it("edits an approved fact", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openMemory();

    openFact(section, TYPOGRAPHY);
    press(section, `Edit fact: ${TYPOGRAPHY}`);
    fireEvent.change(within(section).getByRole("textbox", { name: /Edit the wording/ }), { target: { value: "Interested in book typography" } });
    press(section, "Save");

    expect(await within(section).findByText(says("Interested in book typography"))).toBeInTheDocument();
    expect(act).toHaveBeenCalledWith("fact-typography", "edit", "Interested in book typography");
    expect(within(section).queryByRole("textbox")).not.toBeInTheDocument();
  });

  it("deletes an approved fact only after confirming", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openMemory();

    openFact(section, TYPOGRAPHY);
    press(section, `Delete fact: ${TYPOGRAPHY}`);
    expect(act).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole("button", { name: "Delete fact" }));

    await waitFor(() => expect(act).toHaveBeenCalledWith("fact-typography", "delete", undefined));
    await waitFor(() => expect(within(section).queryByText(says(TYPOGRAPHY))).not.toBeInTheDocument());
  });

  it("keeps the counts in Settings, not beside the facts", async () => {
    const facts: PersonalFacts = { ...clone(previewFacts()), counts: { approvedUnchanged: 7, approvedEdited: 3, rejected: 5 }, dropped: { evidence: 11, relevance: 12, sensitive: 13, duplicate: 14, limit: 15, wording: 16 } };
    vi.spyOn(api, "personalFacts").mockResolvedValue(facts);
    window.location.hash = "#/settings";
    render(<App />);
    const section = (await screen.findByText("Feedback report")).closest("section")!;
    await within(section).findByText("Approved unchanged");
    const value = (term: string) => within(section).getByText(term).parentElement!.querySelector("dd")!.textContent;

    expect(value("Approved unchanged")).toBe("7");
    expect(value("Approved after editing")).toBe("3");
    expect(value("Rejected")).toBe("5");
    expect(within(section).getByText("81 dropped before you saw them")).toBeInTheDocument();
    expect(value("Not seen on at least two different days")).toBe("11");
    expect(value("The activity it cited didn't clearly match")).toBe("12");
    expect(section).toHaveTextContent("These counts are never part of the report");
  });
});
