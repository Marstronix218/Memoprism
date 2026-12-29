import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { MemoryActions, ProjectMemorySection } from "./components/ProjectMemory";
import { api } from "./lib/api";
import { mockAgentReports, mockProjectMemory } from "./lib/mockData";

const clone = <T,>(value: T): T => structuredClone(value);

function project(name: string) {
  return screen.getByRole("heading", { level: 3, name }).closest("article") as HTMLElement;
}

describe("Memory: projects", () => {
  beforeEach(() => {
    vi.spyOn(api, "projectMemory").mockResolvedValue(clone(mockProjectMemory));
    vi.spyOn(api, "agentReports").mockResolvedValue(clone(mockAgentReports));
    vi.spyOn(api, "projectMemoryAction").mockResolvedValue(null);
    vi.spyOn(api, "addProjectMemory").mockImplementation(async (_project, kind, text) => ({ ...clone(mockProjectMemory[0].items[0]), id: "added", kind, text }));
    vi.spyOn(api, "deleteAgentReport").mockResolvedValue(true);
  });

  it("lists each project's items by kind, with where each came from in words", async () => {
    render(<ProjectMemorySection />);

    await screen.findByRole("heading", { level: 3, name: "Memoprism implementation" });
    const memoprism = project("Memoprism implementation");
    const objective = within(memoprism).getByRole("heading", { name: "Current objective" }).parentElement!;
    expect(objective).toHaveTextContent("Ship the Memoprism desktop alpha with local-only collection");
    expect(objective).toHaveTextContent("You confirmed");
    const decisions = within(memoprism).getByRole("heading", { name: "Decisions" }).parentElement!;
    expect(decisions).toHaveTextContent("Use Tauri capabilities instead of a custom permission bridge");
    expect(decisions).toHaveTextContent("Reported by Claude Code");
    expect(decisions).toHaveTextContent("Why: Capabilities are enforced by the runtime");
    const open = within(memoprism).getByRole("heading", { name: "Pending work" }).parentElement!;
    expect(open).toHaveTextContent("Test permissions on a clean Mac");
    expect(open).toHaveTextContent("Reported by Claude Code");
    expect(open).not.toHaveTextContent("Accessibility permission prompt fails after reinstall");
    const earlier = within(memoprism).getByText("Earlier guesses (1)").closest("details")!;
    expect(earlier).not.toHaveAttribute("open");
    expect(earlier).toHaveTextContent("Accessibility permission prompt fails after reinstall");
    expect(earlier).toHaveTextContent("Memoprism's guess");
  });

  it("calls a decision chosen only when the user said so", async () => {
    const memory = clone(mockProjectMemory);
    const decision = memory[0].items.find((item) => item.kind === "decision")!;
    memory[0].items = [
      { ...decision, id: "d-user", text: "Mine", provenance: "user_confirmed" },
      { ...decision, id: "d-app", text: "Theirs", provenance: "agent_reported" },
      { ...decision, id: "d-guess", text: "Guessed", provenance: "inferred" },
    ];
    vi.mocked(api.projectMemory).mockResolvedValue(memory);
    render(<ProjectMemorySection />);

    const label = async (text: string) => (await screen.findByText(text)).closest("li")!;
    expect(await label("Mine")).toHaveTextContent(/^Chosen Mine/);
    expect(await label("Theirs")).toHaveTextContent(/^Reported choice Theirs/);
    expect(await label("Guessed")).toHaveTextContent(/^Likely chosen Guessed/);
  });

  it("asks to resolve, not dispute, an open item that was reported done", async () => {
    const memory = clone(mockProjectMemory);
    const blocker = memory[0].items.find((item) => item.kind === "open_question")!;
    const done = memory[0].items.find((item) => item.kind === "completed")!;
    memory[0].items = [blocker, { ...done, conflictsWith: blocker.id }];
    vi.mocked(api.projectMemory).mockResolvedValue(memory);
    render(<ProjectMemorySection />);

    const note = (await screen.findByText(/^Conflicts with/)).closest("p")!;
    expect(note).toHaveTextContent(`Conflicts with “${blocker.text}”. If it's done, mark the other one resolved.`);
    expect(note).not.toHaveTextContent("Keep the one that's right");
  });

  it("keeps superseded and resolved items in a collapsed history", async () => {
    render(<ProjectMemorySection />);

    const history = (await screen.findByText(/^History/)).closest("details")!;
    expect(history).not.toHaveAttribute("open");
    expect(history).toHaveTextContent("Use Electron for the desktop shell");
    expect(history).toHaveTextContent("Superseded");
  });

  it("forgets an item and reloads project memory", async () => {
    render(<ProjectMemorySection />);

    fireEvent.click(await screen.findByRole("button", { name: "Correct “Accessibility permission prompt fails after reinstall”" }));
    fireEvent.click(screen.getByRole("button", { name: "Forget" }));

    await waitFor(() => expect(api.projectMemoryAction).toHaveBeenCalledWith("mem-blocker", "forget", undefined));
    await waitFor(() => expect(api.projectMemory).toHaveBeenCalledTimes(2));
  });

  it("keeps the page still and focuses the next row after an item is forgotten", async () => {
    const focus = vi.spyOn(HTMLElement.prototype, "focus");
    const first = clone(mockProjectMemory[0].items[0]);
    const two = [first, { ...first, id: "second", text: "Second item" }];
    function List() {
      const [items, setItems] = useState(two);
      return <section><h2>Open</h2><ul>{items.map((item) => <li key={item.id}><MemoryActions item={item} onChanged={() => setItems(two.slice(1))} /></li>)}</ul></section>;
    }
    render(<List />);
    fireEvent.click(screen.getByRole("button", { name: `Correct “${two[0].text}”` }));
    const forget = screen.getByRole("button", { name: "Forget" });
    forget.focus();
    fireEvent.click(forget);
    await waitFor(() => expect(screen.getByRole("button", { name: "Correct “Second item”" })).toHaveFocus());
    expect(focus).toHaveBeenLastCalledWith({ preventScroll: true });
  });

  it("sends items from the user's notes to the note instead of offering corrections", () => {
    const onChanged = vi.fn();
    render(<MemoryActions item={{ id: "note:corr-7", kind: "fact", text: "Releases ship on Fridays", status: "recorded", provenance: "user_confirmed" }} onChanged={onChanged} />);

    expect(screen.getByRole("link", { name: "Edit note" })).toHaveAttribute("href", "#/profile");
    for (const name of [/^Correct/, "That's right", "Not right", "Forget", "Mark resolved"]) {
      expect(screen.queryByRole("button", { name })).not.toBeInTheDocument();
    }
    expect(api.projectMemoryAction).not.toHaveBeenCalled();
  });

  it("confirms an item the user hasn't confirmed yet", async () => {
    render(<ProjectMemorySection />);

    fireEvent.click(await screen.findByRole("button", { name: "Correct “Test permissions on a clean Mac”" }));
    fireEvent.click(screen.getByRole("button", { name: "That's right" }));

    await waitFor(() => expect(api.projectMemoryAction).toHaveBeenCalledWith("device", "confirm", undefined));
  });

  it("adds why and what was ruled out to a project decision", async () => {
    render(<ProjectMemorySection />);

    fireEvent.click(await screen.findByRole("button", { name: /^Correct “Use Tauri capabilities/ }));
    fireEvent.click(screen.getByRole("button", { name: "Add why" }));
    const form = screen.getByRole("form", { name: "Why you decided this" });
    // Memoprism's or an agent's reason is never put in the user's mouth.
    expect(within(form).getByRole("textbox", { name: /Why/ })).toHaveValue("");
    fireEvent.change(within(form).getByRole("textbox", { name: /Decided against/ }), { target: { value: " A custom bridge " } });
    fireEvent.click(within(form).getByRole("button", { name: "Save" }));

    await waitFor(() => expect(api.projectMemoryAction).toHaveBeenCalledWith("mem-decision", "explain", undefined, { reason: "", ruledOut: "A custom bridge" }));
    await waitFor(() => expect(screen.queryByRole("form", { name: "Why you decided this" })).not.toBeInTheDocument());
  });

  it("changes a project decision for a new one, and shows the old one as history", async () => {
    render(<ProjectMemorySection />);

    fireEvent.click(await screen.findByRole("button", { name: /^Correct “Use Tauri capabilities/ }));
    fireEvent.click(screen.getByRole("button", { name: "Changed my mind" }));
    fireEvent.change(screen.getByRole("textbox", { name: "What did you decide instead?" }), { target: { value: "Write our own bridge" } });
    fireEvent.change(screen.getByRole("textbox", { name: /Why/ }), { target: { value: "Fewer prompts" } });
    fireEvent.click(screen.getByRole("button", { name: "Save new decision" }));
    await waitFor(() => expect(api.projectMemoryAction).toHaveBeenCalledWith("mem-decision", "change", "Write our own bridge", { reason: "Fewer prompts", ruledOut: "" }));
  });

  it("shows the user's reason, what was ruled out, and which decisions they changed", async () => {
    const [entry] = clone(mockProjectMemory);
    const decision = entry.items.find((item) => item.id === "mem-decision")!;
    vi.mocked(api.projectMemory).mockResolvedValue([{ ...entry, items: [
      { ...decision, provenance: "user_confirmed", reason: "The runtime enforces them", ruledOut: "A custom bridge" },
      { ...decision, id: "old", text: "Write our own bridge", status: "superseded", changedAt: 1, supersededBy: "mem-decision" },
    ] }]);
    render(<ProjectMemorySection />);

    const row = (await screen.findByText("Use Tauri capabilities instead of a custom permission bridge", { selector: "strong" })).closest("li")!;
    expect(row).toHaveTextContent("Why: The runtime enforces them");
    expect(row).toHaveTextContent("Ruled out: A custom bridge");
    const history = screen.getByText(/^History/).closest("details")!;
    expect(history).toHaveTextContent("You changed your mind; AI apps don't get it");
    // Only a current decision can be changed.
    fireEvent.click(within(history).getByRole("button", { name: /^Correct/, hidden: true }));
    expect(within(history).queryByRole("button", { name: "Changed my mind", hidden: true })).not.toBeInTheDocument();
  });

  it("adds a decision with why and what was ruled out", async () => {
    render(<ProjectMemorySection />);

    fireEvent.click(await screen.findByRole("button", { name: "Add to Memoprism website" }));
    const form = screen.getByRole("form", { name: "Add to Memoprism website" });
    fireEvent.change(within(form).getByRole("textbox", { name: "What should Memoprism keep?" }), { target: { value: "Launch page stays static" } });
    fireEvent.change(within(form).getByRole("textbox", { name: /Why/ }), { target: { value: "Nothing to run" } });
    fireEvent.click(within(form).getByRole("button", { name: "Save" }));

    await waitFor(() => expect(api.addProjectMemory).toHaveBeenCalledWith("memoprism-website", "decision", "Launch page stays static", { reason: "Nothing to run", ruledOut: "" }));
  });

  it("adds something the user states about a project", async () => {
    render(<ProjectMemorySection />);

    fireEvent.click(await screen.findByRole("button", { name: "Add to Memoprism website" }));
    const form = screen.getByRole("form", { name: "Add to Memoprism website" });
    fireEvent.change(within(form).getByRole("textbox", { name: "What should Memoprism keep?" }), { target: { value: "Launch page stays static" } });
    fireEvent.click(within(form).getByRole("button", { name: "Save" }));

    await waitFor(() => expect(api.addProjectMemory).toHaveBeenCalledWith("memoprism-website", "decision", "Launch page stays static"));
    await waitFor(() => expect(screen.queryByRole("form", { name: "Add to Memoprism website" })).not.toBeInTheDocument());
  });

  it("lists AI app reports as unverified and deletes one", async () => {
    vi.mocked(api.agentReports).mockResolvedValueOnce(clone(mockAgentReports)).mockResolvedValue(clone(mockAgentReports.slice(1)));
    render(<ProjectMemorySection />);

    const reports = (await screen.findByRole("heading", { name: "Updates from AI apps" })).closest("section")!;
    expect(reports).toHaveTextContent(/Unverified/);
    expect(await within(reports).findByText("Moved permission checks to Tauri capabilities.")).toBeInTheDocument();
    expect(reports).toHaveTextContent("Decisions: Use Tauri capabilities instead of a custom permission bridge");
    const remove = within(reports).getAllByRole("button", { name: /^Delete report from Claude Code/ });
    expect(remove).toHaveLength(2);

    fireEvent.click(remove[0]);

    await waitFor(() => expect(api.deleteAgentReport).toHaveBeenCalledWith("report-preview-1"));
    await waitFor(() => expect(within(reports).queryByText("Moved permission checks to Tauri capabilities.")).not.toBeInTheDocument());
    expect(api.projectMemory).toHaveBeenCalledTimes(2);
  });

  it("moves from the Memory page into each project's Context tab", async () => {
    window.location.hash = "#/profile";
    render(<App />);

    const links = (await screen.findByText("Memory in your projects")).closest("details")!;
    expect(links).toHaveTextContent("Each project keeps its own memory");
    expect(await within(links).findByRole("link", { name: "Memoprism", hidden: true })).toHaveAttribute("href", "#/projects/prj_memoprism/context");
    expect(screen.queryByRole("heading", { level: 2, name: "Updates from AI apps" })).not.toBeInTheDocument();
  });

  it("shows one project's memory and AI app reports when scoped to it", async () => {
    render(<ProjectMemorySection project={{ id: "prj_memoprism", name: "Memoprism", names: ["Memoprism", "Memoprism implementation"] }} />);

    expect(await screen.findByRole("heading", { level: 2, name: "What Memoprism has learned" })).toBeInTheDocument();
    expect(api.projectMemory).toHaveBeenCalledWith("prj_memoprism");
    const reports = screen.getByRole("heading", { level: 2, name: "Updates from AI apps" }).closest("section")!;
    expect(await within(reports).findByText("Moved permission checks to Tauri capabilities.")).toBeInTheDocument();
  });
});
