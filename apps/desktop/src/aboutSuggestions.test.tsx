import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { api } from "./lib/api";
import type { AboutSuggestion, ProjectContext } from "./types";

const PROJECT = "prj_memoprism";
const suggestion = (overrides: Partial<AboutSuggestion> = {}): AboutSuggestion => ({ id: "s1", clientName: "Claude Code", text: "A **suggested** text.", createdAt: Math.floor(Date.now() / 1000) - 3_600, ...overrides });

/** What is stored, as the backend keeps it. */
let about: string;
let updatedAt: number;
let pending: AboutSuggestion[];
let announce: (projectId: string) => void;
const stopListening = vi.fn();
const stored = (): ProjectContext => ({ projectId: PROJECT, about, objective: "", instructions: "", updatedAt });
const store = (text: string, expected: number) => {
  if (expected !== updatedAt) throw "conflict: this project's context changed since you opened it.";
  about = text;
  updatedAt += 1;
  return stored();
};

beforeEach(() => {
  about = "";
  updatedAt = 10;
  pending = [suggestion()];
  stopListening.mockClear();
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "notInstalled" });
  vi.spyOn(api, "projectUserContext").mockImplementation(async () => stored());
  vi.spyOn(api, "saveProjectUserContext").mockImplementation(async (_, patch, expected) => store(patch.about!, expected));
  vi.spyOn(api, "projectAboutSuggestions").mockImplementation(async () => structuredClone(pending));
  vi.spyOn(api, "acceptProjectAboutSuggestion").mockImplementation(async (_, id, text, expected) => {
    if (!pending.some((item) => item.id === id)) throw "That suggestion is no longer waiting for you.";
    const next = store(text, expected);
    pending = pending.filter((item) => item.id !== id);
    return next;
  });
  vi.spyOn(api, "dismissProjectAboutSuggestion").mockImplementation(async (_, id) => { pending = pending.filter((item) => item.id !== id); });
  vi.spyOn(api, "onAboutSuggestion").mockImplementation(async (handler) => { announce = handler; return stopListening; });
});

const card = () => screen.getByRole("heading", { level: 2, name: "About this project" }).closest("section")!;
const button = (name: string | RegExp) => within(card()).getByRole("button", { name });
async function open() {
  window.location.hash = `#/projects/${PROJECT}/context`;
  const view = render(<App />);
  await screen.findByRole("button", { name: "Edit about this project" });
  await waitFor(() => expect(button("Edit about this project")).toBeEnabled());
  return view;
}
const offered = (app = "Claude Code") => screen.findByRole("article", { name: `${app} suggested a description` });
const editor = () => within(card()).getByRole("textbox");

describe("a description suggested by an AI app", () => {
  it("is saved with Use this when nothing is written yet", async () => {
    await open();
    const draft = await offered();
    expect(draft).toHaveTextContent("1 hour ago");
    expect(draft).toHaveTextContent("Other AI apps can't see this until you use it.");
    expect(draft).toHaveTextContent("A **suggested** text.");
    expect(draft).toHaveTextContent("If you dismiss it, Claude Code can't suggest another for this project for 30 days.");
    expect(card()).toHaveTextContent("AI apps can suggest text, but nothing changes until you accept it.");
    expect(within(card()).queryByRole("region", { name: "Current text" })).not.toBeInTheDocument();
    expect(api.acceptProjectAboutSuggestion).not.toHaveBeenCalled();

    fireEvent.click(button("Use this description from Claude Code"));
    await waitFor(() => expect(screen.queryByRole("article", { name: /suggested a description/ })).not.toBeInTheDocument());
    expect(api.acceptProjectAboutSuggestion).toHaveBeenCalledExactlyOnceWith(PROJECT, "s1", "A **suggested** text.", 10);
    expect(within(card()).getByText("suggested")).toBeInTheDocument();
    expect(within(card()).getByRole("status")).toHaveTextContent("Saved");
    expect(screen.getByRole("heading", { level: 2, name: "About this project" })).toHaveFocus();
  });

  it("is shown beside the current text, and says that it replaces it", async () => {
    about = "My own words";
    await open();
    await offered();
    expect(within(card()).getByRole("region", { name: "Current text" })).toHaveTextContent("My own words");
    expect(within(card()).queryByRole("button", { name: /^Use this/ })).not.toBeInTheDocument();
    expect(about).toBe("My own words");
    fireEvent.click(button("Replace current text with the description from Claude Code"));
    await waitFor(() => expect(about).toBe("A **suggested** text."));
    await waitFor(() => expect(within(card()).queryByText("My own words")).not.toBeInTheDocument());
  });

  it("can be edited first, and is guarded while it holds changes", async () => {
    await open();
    await offered();
    fireEvent.click(button("Edit the description from Claude Code"));
    expect(editor()).toHaveValue("A **suggested** text.");
    expect(editor()).toHaveAttribute("maxlength", "50000");
    expect(within(card()).queryByRole("button", { name: "Edit about this project" })).not.toBeInTheDocument();
    fireEvent.change(editor(), { target: { value: "My version" } });

    window.location.hash = `#/projects/${PROJECT}/history`;
    const confirm = await screen.findByText("Discard unsaved changes?");
    fireEvent.click(within(confirm.closest<HTMLElement>("[role='dialog'], [role='alertdialog'], dialog")!).getByRole("button", { name: "Keep editing" }));
    expect(editor()).toHaveValue("My version");

    fireEvent.click(button("Save"));
    await waitFor(() => expect(api.acceptProjectAboutSuggestion).toHaveBeenCalledWith(PROJECT, "s1", "My version", 10));
    expect(await within(card()).findByText("My version", { selector: "p" })).toBeInTheDocument();
    expect(within(card()).queryByRole("textbox")).not.toBeInTheDocument();
  });

  it("returns to the suggestion when an edit is cancelled", async () => {
    await open();
    await offered();
    fireEvent.click(button("Edit the description from Claude Code"));
    fireEvent.click(button("Cancel"));
    await offered();
    expect(button("Edit the description from Claude Code")).toHaveFocus();
    expect(about).toBe("");
  });

  it("goes when dismissed, and leaves the text and the other app's suggestion", async () => {
    about = "My own words";
    pending = [suggestion({ id: "s2", clientName: "Cursor", text: "From Cursor" }), suggestion()];
    await open();
    await offered();
    expect(within(card()).getAllByRole("article").map((item) => item.querySelector("h3")?.textContent)).toEqual(["Cursor suggested a description", "Claude Code suggested a description"]);
    fireEvent.click(button("Dismiss the description from Cursor"));
    await waitFor(() => expect(screen.queryByRole("article", { name: /^Cursor/ })).not.toBeInTheDocument());
    expect(api.dismissProjectAboutSuggestion).toHaveBeenCalledWith(PROJECT, "s2");
    expect(within(card()).getByRole("status")).toHaveTextContent("Suggestion dismissed");
    expect(await offered()).toBeInTheDocument();
    expect(about).toBe("My own words");
  });

  it("replaces nothing on a conflict, and shows the latest text to choose again", async () => {
    await open();
    await offered();
    about = "Written elsewhere";
    updatedAt = 20;
    fireEvent.click(button("Use this description from Claude Code"));
    expect(await within(card()).findByRole("alert")).toHaveTextContent("nothing was replaced");
    expect(within(card()).getByRole("region", { name: "Current text" })).toHaveTextContent("Written elsewhere");
    expect(about).toBe("Written elsewhere");
    fireEvent.click(button("Replace current text with the description from Claude Code"));
    await waitFor(() => expect(about).toBe("A **suggested** text."));
    expect(api.acceptProjectAboutSuggestion).toHaveBeenLastCalledWith(PROJECT, "s1", "A **suggested** text.", 20);
  });

  it("keeps the edit on a conflict, beside the latest text", async () => {
    await open();
    await offered();
    fireEvent.click(button("Edit the description from Claude Code"));
    fireEvent.change(editor(), { target: { value: "My version" } });
    about = "Written elsewhere";
    updatedAt = 20;
    fireEvent.click(button("Save"));
    expect(await within(card()).findByRole("alert")).toHaveTextContent("Your edit is kept.");
    expect(within(card()).getByRole("region", { name: "Current text" })).toHaveTextContent("Written elsewhere");
    expect(editor()).toHaveValue("My version");
    expect(about).toBe("Written elsewhere");
    fireEvent.click(button("Replace current text"));
    await waitFor(() => expect(about).toBe("My version"));
  });

  it("says when it couldn't be used or dismissed, and tries again", async () => {
    await open();
    await offered();
    vi.mocked(api.acceptProjectAboutSuggestion).mockRejectedValueOnce("Disk full");
    fireEvent.click(button("Use this description from Claude Code"));
    expect(button("Dismiss the description from Claude Code")).toBeDisabled();
    expect(button("Edit about this project")).toBeDisabled();
    expect(await within(card()).findByRole("alert")).toHaveTextContent("Couldn't use this description: Disk full");
    vi.mocked(api.dismissProjectAboutSuggestion).mockRejectedValueOnce("Busy");
    fireEvent.click(button("Dismiss the description from Claude Code"));
    await waitFor(() => expect(within(card()).getByRole("alert")).toHaveTextContent("Couldn't dismiss it: Busy"));

    fireEvent.click(button("Edit the description from Claude Code"));
    fireEvent.change(editor(), { target: { value: "My version" } });
    vi.mocked(api.acceptProjectAboutSuggestion).mockRejectedValueOnce("Disk full");
    fireEvent.click(button("Save"));
    expect(await within(card()).findByRole("alert")).toHaveTextContent("Couldn't save: Disk full");
    fireEvent.click(button("Try again"));
    await waitFor(() => expect(about).toBe("My version"));
  });

  it("waits while the user edits the text themselves", async () => {
    about = "My own words";
    pending = [];
    await open();
    fireEvent.click(button("Edit about this project"));
    fireEvent.change(editor(), { target: { value: "Half-typed" } });
    pending = [suggestion()];
    act(() => announce(PROJECT));
    expect(await within(card()).findByText("Claude Code suggested a description. Save or cancel your edit to review it.")).toBeInTheDocument();
    expect(screen.queryByRole("article", { name: /suggested a description/ })).not.toBeInTheDocument();
    expect(editor()).toHaveValue("Half-typed");
    fireEvent.click(button("Cancel"));
    expect(await offered()).toBeInTheDocument();
  });

  it("keeps the edit when a newer one replaces it, and leaves the newer one to review", async () => {
    await open();
    await offered();
    fireEvent.click(button("Edit the description from Claude Code"));
    fireEvent.change(editor(), { target: { value: "My version" } });
    pending = [suggestion({ id: "s9", text: "Newer text" })];
    act(() => announce(PROJECT));
    expect(await within(card()).findByText(/Claude Code sent a newer description while you were editing\. Your text is kept\./)).toBeInTheDocument();
    expect(editor()).toHaveValue("My version");
    fireEvent.click(button("Save"));
    await waitFor(() => expect(about).toBe("My version"));
    expect(api.acceptProjectAboutSuggestion).not.toHaveBeenCalled();
    expect(await offered()).toHaveTextContent("Newer text");
    await waitFor(() => expect(button("Replace current text with the description from Claude Code")).toBeEnabled());
  });

  it.each(["dismissed", "withdrawn"])("ignores a second click meant for one that was just %s", async (how) => {
    pending = [suggestion({ id: "s2", clientName: "Cursor", text: "From Cursor" }), suggestion()];
    await open();
    await offered("Cursor");
    if (how === "dismissed") fireEvent.click(button("Dismiss the description from Cursor"));
    else { pending = [suggestion()]; act(() => announce(PROJECT)); }
    await waitFor(() => expect(screen.queryByRole("article", { name: /^Cursor/ })).not.toBeInTheDocument());
    const left = within(await offered()).getAllByRole("button");
    expect(left).toHaveLength(3);
    left.forEach((action) => { expect(action).toBeDisabled(); fireEvent.click(action); });
    expect(api.dismissProjectAboutSuggestion).toHaveBeenCalledTimes(how === "dismissed" ? 1 : 0);
    expect(api.acceptProjectAboutSuggestion).not.toHaveBeenCalled();
    if (how === "dismissed") expect(screen.getByRole("heading", { level: 2, name: "About this project" })).toHaveFocus();
    await waitFor(() => left.forEach((action) => expect(action).toBeEnabled()));
    fireEvent.click(button("Dismiss the description from Claude Code"));
    await waitFor(() => expect(pending).toEqual([]));
  });

  it("never turns into a newer one under the user's click", async () => {
    await open();
    const draft = await offered();
    const use = button("Use this description from Claude Code");
    pending = [suggestion({ id: "s5", clientName: "Cursor", text: "From Cursor" }), suggestion({ id: "s9", text: "Newer text" })];
    act(() => announce(PROJECT));
    expect(await within(draft).findByText(/Claude Code sent a newer version\./)).toBeInTheDocument();
    // The same card and buttons, with another app's below them.
    expect(within(card()).getAllByRole("article")[0]).toBe(draft);
    expect(await offered("Cursor")).toBeInTheDocument();
    expect(button("Use this description from Claude Code")).toBe(use);
    expect(draft).toHaveTextContent("A **suggested** text.");
    expect(card()).not.toHaveTextContent("Newer text");
    for (const name of ["Use this", "Edit the", "Dismiss the"]) expect(within(draft).getByRole("button", { name: new RegExp(`^${name}`) })).toBeDisabled();
    fireEvent.click(use);
    expect(api.acceptProjectAboutSuggestion).not.toHaveBeenCalled();

    fireEvent.click(within(draft).getByRole("button", { name: "Show it" }));
    expect(await offered()).toHaveTextContent("Newer text");
    expect(card()).not.toHaveTextContent("A **suggested** text.");
    expect(button("Edit the description from Claude Code")).toHaveFocus();
    fireEvent.click(button("Use this description from Claude Code"));
    await waitFor(() => expect(api.acceptProjectAboutSuggestion).toHaveBeenCalledExactlyOnceWith(PROJECT, "s9", "Newer text", 10));
  });

  it("finds out on saving that it was replaced, and keeps the edit", async () => {
    await open();
    await offered();
    fireEvent.click(button("Edit the description from Claude Code"));
    fireEvent.change(editor(), { target: { value: "My version" } });
    pending = [];
    fireEvent.click(button("Save"));
    expect(await within(card()).findByText(/no longer available\. Your text is kept/)).toBeInTheDocument();
    expect(about).toBe("");
    fireEvent.click(button("Try again"));
    await waitFor(() => expect(about).toBe("My version"));
  });

  it("shows every character that would be saved, with nothing rendered or folded", async () => {
    const text = [
      "# Title", "", "```js hidden-label", "code", "``` closing-label", "",
      "[site](https://example.com/a \"link title\") [ref][1]", "[1]: https://example.com/ref 'reference title'",
      "![pixel](https://evil.example/p.png)", '<img src="https://evil.example/q.png"><script>alert(1)</script><!-- comment -->',
      "    indented", ...Array.from({ length: 60 }, (_, line) => `Line ${line}`), "The very end",
    ].join("\n");
    pending = [suggestion({ text })];
    // As tall as it would be on screen, so that folding would show.
    vi.spyOn(Element.prototype, "scrollHeight", "get").mockReturnValue(2_000);
    await open();
    const draft = await offered();
    const source = draft.querySelector(".about-source")!;
    expect(source.textContent).toBe(text);
    expect(source.childElementCount).toBe(0);
    expect(draft.querySelector("img, a, script, pre, h1, .is-clipped")).toBeNull();
    expect(within(draft).queryByRole("button", { name: "Show all" })).not.toBeInTheDocument();
    fireEvent.click(button("Use this description from Claude Code"));
    await waitFor(() => expect(api.acceptProjectAboutSuggestion).toHaveBeenCalledWith(PROJECT, "s1", text, 10));
  });

  it("leaves the text usable when suggestions can't be loaded", async () => {
    about = "My own words";
    vi.mocked(api.projectAboutSuggestions).mockRejectedValue("Busy");
    await open();
    expect(await within(card()).findByRole("alert")).toHaveTextContent("Couldn't check for suggested descriptions.");
    expect(within(card()).getByText("My own words")).toBeInTheDocument();
    expect(button("Edit about this project")).toBeEnabled();
    vi.mocked(api.projectAboutSuggestions).mockImplementation(async () => pending);
    fireEvent.click(button("Try again"));
    expect(await offered()).toBeInTheDocument();
    expect(within(card()).queryByRole("alert")).not.toBeInTheDocument();
  });

  it("appears when an app sends one for this project, and stops listening on leaving", async () => {
    pending = [];
    const { unmount } = await open();
    await waitFor(() => expect(api.projectAboutSuggestions).toHaveBeenCalled());
    const asked = vi.mocked(api.projectAboutSuggestions).mock.calls.length;
    pending = [suggestion()];
    act(() => announce("prj_other"));
    expect(api.projectAboutSuggestions).toHaveBeenCalledTimes(asked);
    act(() => announce(PROJECT));
    expect(await offered()).toBeInTheDocument();
    unmount();
    expect(stopListening).toHaveBeenCalled();
  });
});

describe("the preview's suggestions", () => {
  it("are accepted and dismissed like the app's, and refuse one that is gone", async () => {
    vi.restoreAllMocks();
    const [first] = await api.projectAboutSuggestions(PROJECT);
    const { updatedAt: seen } = await api.projectUserContext(PROJECT);
    await expect(api.acceptProjectAboutSuggestion(PROJECT, first.id, "Text", seen - 1)).rejects.toThrow(/^conflict:/);
    expect((await api.acceptProjectAboutSuggestion(PROJECT, first.id, "Text", seen)).about).toBe("Text");
    expect(await api.projectAboutSuggestions(PROJECT)).toEqual([]);
    await expect(api.acceptProjectAboutSuggestion(PROJECT, first.id, "Text", seen)).rejects.toThrow(/no longer available/);
  });
});
