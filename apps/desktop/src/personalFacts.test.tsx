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
const SHARED = "Added to Facts about you. Agents allowed to read your profile can now see it.";

const clone = <T,>(value: T): T => structuredClone(value);

async function openSection(hash: string, name: string) {
  window.location.hash = hash;
  render(<App />);
  return screen.findByRole("region", { name });
}
const openNow = () => openSection("#/dashboard", "Is this right about you?");
async function openMemory() {
  const section = await openSection("#/profile", "Facts about you");
  await within(section).findByText(TYPOGRAPHY);
  return section;
}
const row = (section: HTMLElement, text: string) => within(section).getByText(text).closest("li") as HTMLElement;
const press = (scope: HTMLElement, name: string) => fireEvent.click(within(scope).getByRole("button", { name }));

describe("facts on Now", () => {
  it("asks about stale plans first and says what Yes shares", async () => {
    const section = await openNow();

    const rows = within(section).getAllByRole("listitem").filter((item) => item.classList.contains("fact-row"));
    expect(rows.map((item) => item.querySelector(".fact-text")?.textContent)).toEqual([MARATHON, TOKYO, GUITAR]);
    expect(section).toHaveTextContent("Yes shares that fact with every agent you allow to read your profile.");
    expect(rows[0]).toHaveTextContent("Still true?");
    expect(within(rows[0]).queryByRole("button", { name: "Edit" })).not.toBeInTheDocument();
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
    expect(within(section).getByRole("status")).toHaveTextContent("Memoprism won't suggest that again.");
    expect(previewFacts().confirmed.some((fact) => fact.id === "fact-tokyo")).toBe(false);
  });

  it.each([["Yes", "still_true"], ["No", "no_longer_true"]])("answers Still true? with %s", async (label, action) => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openNow();

    press(row(section, MARATHON), label);

    await waitFor(() => expect(act).toHaveBeenCalledWith("fact-marathon", action, undefined));
    await waitFor(() => expect(within(section).queryByText(MARATHON)).not.toBeInTheDocument());
  });

  it("keeps the suggestion and says why when an answer fails", async () => {
    vi.spyOn(api, "personalFactAction").mockRejectedValue(new Error("The database is busy."));
    const section = await openNow();

    press(row(section, TOKYO), "Yes");

    expect(await within(section).findByRole("alert")).toHaveTextContent("The database is busy.");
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

    expect(row(section, TYPOGRAPHY)).toHaveTextContent("not shared with agents: it names something you exclude");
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
    expect(within(section).getByRole("link", { name: "2 more in Memory" })).toHaveAttribute("href", "#/profile");
  });

  it("says so when the facts can't be loaded", async () => {
    vi.spyOn(api, "personalFacts").mockRejectedValue(new Error("The database is busy."));
    const section = await openNow();

    expect(within(section).getByRole("alert")).toHaveTextContent("The database is busy.");
  });

  it("is absent when nothing waits", async () => {
    vi.spyOn(api, "personalFacts").mockResolvedValue({ ...clone(previewFacts()), suggested: [], needsReview: [] });
    window.location.hash = "#/dashboard";
    render(<App />);
    await screen.findByRole("heading", { level: 2, name: "Recently remembered" });

    expect(screen.queryByRole("region", { name: "Is this right about you?" })).not.toBeInTheDocument();
  });
});

describe("facts on Memory", () => {
  it("lists plans to re-check, suggestions and approved facts", async () => {
    const section = await openMemory();

    for (const [title, text] of [["Plans gone quiet", MARATHON], ["Waiting for your answer", TOKYO], ["Approved by you", TYPOGRAPHY]]) {
      const group = within(section).getByRole("heading", { level: 3, name: title }).parentElement!;
      expect(within(group).getByText(text)).toBeInTheDocument();
    }
    expect(row(section, MARATHON)).toHaveTextContent(/Based on activity from .+ to .+\. That activity has been deleted, because Memoprism keeps detailed activity for 30 days\./);
  });

  it("moves an approved suggestion to the approved facts", async () => {
    const section = await openMemory();

    press(row(section, TOKYO), "Yes");

    await waitFor(() => expect(row(section, TOKYO)).toHaveTextContent("You approved it"));
  });

  it("edits an approved fact", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openMemory();

    press(section, `Edit fact: ${TYPOGRAPHY}`);
    fireEvent.change(within(section).getByRole("textbox", { name: /Edit the wording/ }), { target: { value: "Interested in book typography" } });
    press(section, "Save");

    expect(await within(section).findByText("Interested in book typography")).toBeInTheDocument();
    expect(act).toHaveBeenCalledWith("fact-typography", "edit", "Interested in book typography");
    expect(within(section).queryByRole("textbox")).not.toBeInTheDocument();
  });

  it("deletes an approved fact only after confirming", async () => {
    const act = vi.spyOn(api, "personalFactAction");
    const section = await openMemory();

    press(section, `Delete fact: ${TYPOGRAPHY}`);
    expect(act).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole("button", { name: "Delete fact" }));

    await waitFor(() => expect(act).toHaveBeenCalledWith("fact-typography", "delete", undefined));
    await waitFor(() => expect(within(section).queryByText(TYPOGRAPHY)).not.toBeInTheDocument());
  });

  it("shows local counts and why suggestions were dropped", async () => {
    const facts: PersonalFacts = { ...clone(previewFacts()), counts: { approvedUnchanged: 7, approvedEdited: 3, rejected: 5 }, dropped: { evidence: 11, relevance: 12, sensitive: 13, duplicate: 14, limit: 15, wording: 16 } };
    vi.spyOn(api, "personalFacts").mockResolvedValue(facts);
    const section = await openMemory();
    const value = (term: string) => within(section).getByText(term).parentElement!.querySelector("dd")!.textContent;

    expect(value("Approved unchanged")).toBe("7");
    expect(value("Approved after editing")).toBe("3");
    expect(value("Rejected")).toBe("5");
    expect(within(section).getByText("81 dropped before you saw them")).toBeInTheDocument();
    expect(value("Not seen on at least two different days")).toBe("11");
    expect(value("The activity it cited didn't clearly match")).toBe("12");
    expect(section).toHaveTextContent("These counts stay on this Mac");
  });
});
