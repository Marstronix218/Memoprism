import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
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
    expect(decisions).toHaveTextContent("Because Capabilities are enforced by the runtime");
    const open = within(memoprism).getByRole("heading", { name: "Open items" }).parentElement!;
    expect(open).toHaveTextContent("Accessibility permission prompt fails after reinstall");
    expect(open).toHaveTextContent("Inferred");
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

  it("sends items from the user's notes to the note instead of offering corrections", () => {
    const onChanged = vi.fn();
    render(<MemoryActions item={{ id: "note:corr-7", kind: "fact", text: "Releases ship on Fridays", status: "recorded", provenance: "user_confirmed" }} onChanged={onChanged} />);

    expect(screen.getByRole("link", { name: "Edit note" })).toHaveAttribute("href", "#/profile");
    for (const name of [/^Correct/, "That's right", "Not right", "Forget", "Mark resolved"]) {
      expect(screen.queryByRole("button", { name })).not.toBeInTheDocument();
    }
    expect(api.projectMemoryAction).not.toHaveBeenCalled();
  });

  it("confirms an inferred item", async () => {
    render(<ProjectMemorySection />);

    fireEvent.click(await screen.findByRole("button", { name: "Correct “Accessibility permission prompt fails after reinstall”" }));
    fireEvent.click(screen.getByRole("button", { name: "That's right" }));

    await waitFor(() => expect(api.projectMemoryAction).toHaveBeenCalledWith("mem-blocker", "confirm", undefined));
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

  it("lists agent reports as unverified and deletes one", async () => {
    vi.mocked(api.agentReports).mockResolvedValueOnce(clone(mockAgentReports)).mockResolvedValue(clone(mockAgentReports.slice(1)));
    render(<ProjectMemorySection />);

    const reports = (await screen.findByRole("heading", { name: "Agent reports" })).closest("section")!;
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

    expect(await screen.findByRole("heading", { level: 2, name: "Project memory" })).toBeInTheDocument();
    expect(screen.getByText(/Project memory now lives in each project/)).toBeInTheDocument();
    const links = screen.getByRole("heading", { level: 2, name: "Project memory" }).closest("section")!;
    expect(await within(links).findByRole("link", { name: "Memoprism" })).toHaveAttribute("href", "#/projects/prj_memoprism/context");
    expect(screen.queryByRole("heading", { level: 2, name: "Agent reports" })).not.toBeInTheDocument();
  });

  it("shows one project's memory and agent reports when scoped to it", async () => {
    render(<ProjectMemorySection project={{ id: "prj_memoprism", name: "Memoprism", names: ["Memoprism", "Memoprism implementation"] }} />);

    expect(await screen.findByRole("heading", { level: 2, name: "What Memoprism has learned" })).toBeInTheDocument();
    expect(api.projectMemory).toHaveBeenCalledWith("prj_memoprism");
    const reports = screen.getByRole("heading", { level: 2, name: "Agent-reported updates" }).closest("section")!;
    expect(await within(reports).findByText("Moved permission checks to Tauri capabilities.")).toBeInTheDocument();
  });
});
