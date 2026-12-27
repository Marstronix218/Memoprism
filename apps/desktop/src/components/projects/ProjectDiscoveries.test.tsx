import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import * as apiModule from "../../lib/api";
import { api } from "../../lib/api";
import { mockProjectUnderstanding } from "../../lib/mockData";
import type { ProjectResource, ProjectResourceRecord, ProjectUnderstanding } from "../../types";
import { ProjectDiscoveries } from "./ProjectDiscoveries";

const projectId = "prj_memoprism";
const page = (label: string, url?: string): ProjectResource => ({ kind: "doc", label, url, count: 2, lastAt: 1 });

function understanding(resources: ProjectResource[] = []): ProjectUnderstanding {
  return { ...mockProjectUnderstanding("Memoprism implementation")!, resources };
}

async function open(data: ProjectUnderstanding | null = understanding(), refreshing = false) {
  const project = await api.getProject(projectId);
  const onChanged = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
  const onRefresh = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
  render(<ProjectDiscoveries project={project} data={data} refreshing={refreshing} onRefresh={onRefresh} onChanged={onChanged} />);
  return { onChanged, onRefresh };
}

async function review() {
  fireEvent.click(screen.getByRole("button", { name: "Review matches" }));
  return screen.findByRole("dialog", { name: "Review matches" });
}

describe("project activity discoveries", () => {
  it("explains how to improve an empty project and lets the user refresh matches", async () => {
    const { onRefresh } = await open(null);
    expect(screen.getByText(/No matches yet/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Match work" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "Review matches" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Refresh matches" }));
    expect(onRefresh).toHaveBeenCalledOnce();
  });

  it("shows evidence counts and disables repeated refreshes while loading", async () => {
    const { onRefresh } = await open(understanding(), true);
    expect(screen.getByText("3 sessions · 6 pages · 5 files · 2 searches · 1 screen summary")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Refresh matches" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Refresh matches" }));
    expect(onRefresh).not.toHaveBeenCalled();
  });

  it("offers one sanitized reference per page and omits unsafe addresses and file names", async () => {
    vi.spyOn(api, "listProjectResources").mockResolvedValue([]);
    const add = vi.spyOn(api, "addProjectResource");
    await open(understanding([
      page("Project spec", "https://example.com/project?session=private#section"),
      page("Duplicate visit", "https://example.com/project?different=query"),
      page("Run code", "javascript:alert(1)"),
      page("Password URL", "https://user:password@example.com/private"),
      page("Local file", "file:///Users/me/private.md"),
      { kind: "file", label: "private.md", count: 1, lastAt: 1 },
    ]));
    const dialog = await review();
    const checkbox = await within(dialog).findByRole("checkbox", { name: "Project spec" });
    await waitFor(() => expect(checkbox).toBeEnabled());
    expect(within(dialog).getAllByRole("checkbox")).toHaveLength(1);
    expect(checkbox).not.toBeChecked();
    expect(within(dialog).getByRole("button", { name: "Save selected" })).toBeDisabled();
    expect(add).not.toHaveBeenCalled();
    fireEvent.click(checkbox);
    fireEvent.click(within(dialog).getByRole("button", { name: "Save selected" }));
    await waitFor(() => expect(add).toHaveBeenCalledWith(projectId, { kind: "url", label: "Project spec", url: "https://example.com/project" }));
    expect(await screen.findByRole("status")).toHaveTextContent("Saved 1 link to this project.");
    expect(screen.getByRole("link", { name: "View in About" })).toHaveAttribute("href", "#/projects/prj_memoprism/context");
  });

  it("saves only selected pages as private references using the existing resource contract", async () => {
    const add = vi.spyOn(api, "addProjectResource");
    await open(understanding([page("Keep this spec", "https://example.com/spec"), page("Leave this page", "https://example.com/other")]));
    const dialog = await review();
    const checkbox = await within(dialog).findByRole("checkbox", { name: "Keep this spec" });
    await waitFor(() => expect(checkbox).toBeEnabled());
    fireEvent.click(checkbox);
    fireEvent.click(within(dialog).getByRole("button", { name: "Save selected" }));
    await screen.findByRole("status");
    expect(add).toHaveBeenCalledOnce();
    const resources = await api.listProjectResources(projectId);
    const kept = resources.find((item) => item.location === "https://example.com/spec");
    expect(kept).toMatchObject({ kind: "url", sharedWithAgents: false, pinned: false, mode: "reference" });
    expect(resources.some((item) => item.location === "https://example.com/other")).toBe(false);
  });

  it("marks an existing reference as saved and prevents duplicate additions", async () => {
    vi.spyOn(api, "listProjectResources").mockResolvedValue([{
      id: "saved", projectId, kind: "url", label: "Previously saved", location: "https://example.com/spec", mode: "reference", status: "ready", pinned: false, sharedWithAgents: false, createdAt: 1, updatedAt: 1,
    } satisfies ProjectResourceRecord]);
    const add = vi.spyOn(api, "addProjectResource");
    await open(understanding([page("Project spec", "https://example.com/spec?token=secret")]));
    const dialog = await review();
    const checkbox = await within(dialog).findByRole("checkbox", { name: "Project spec" });
    await waitFor(() => expect(checkbox).toBeChecked());
    expect(checkbox).toBeDisabled();
    expect(within(dialog).getByRole("button", { name: "Save selected" })).toBeDisabled();
    expect(add).not.toHaveBeenCalled();
  });

  it("keeps the saved reference if refreshing the project then fails", async () => {
    const { onChanged } = await open(understanding([page("Review notes", "https://example.com/notes")]));
    onChanged.mockRejectedValueOnce(new Error("Refresh unavailable"));
    const dialog = await review();
    const item = within(dialog).getByRole("checkbox", { name: "Review notes" });
    await waitFor(() => expect(item).toBeEnabled());
    fireEvent.click(item);
    fireEvent.click(within(dialog).getByRole("button", { name: "Save selected" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Saved 1 link. Couldn't refresh the project.");
    await waitFor(() => expect(item).toBeChecked());
    expect(item).toBeDisabled();
    expect(onChanged).toHaveBeenCalledOnce();
  });

  it("keeps saves disabled when existing links cannot load and recovers through retry", async () => {
    const load = vi.spyOn(api, "listProjectResources")
      .mockRejectedValueOnce(new Error("Database busy"))
      .mockResolvedValueOnce([]);
    const add = vi.spyOn(api, "addProjectResource");
    await open(understanding([page("Project spec", "https://example.com/spec")]));
    const dialog = await review();
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Database busy");
    expect(within(dialog).getByRole("checkbox", { name: "Project spec" })).toBeDisabled();
    expect(within(dialog).getByRole("button", { name: "Save selected" })).toBeDisabled();
    expect(add).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(within(dialog).getByRole("checkbox", { name: "Project spec" })).toBeEnabled());
    expect(load).toHaveBeenCalledTimes(2);
    expect(within(dialog).queryByRole("alert")).not.toBeInTheDocument();
  });

  it("preserves a successful save and retries only the failed page after a partial failure", async () => {
    const originalAdd = api.addProjectResource;
    const add = vi.spyOn(api, "addProjectResource")
      .mockImplementationOnce(originalAdd)
      .mockRejectedValueOnce(new Error("Database busy"))
      .mockImplementation(originalAdd);
    const { onChanged } = await open(understanding([page("First page", "https://example.com/first"), page("Second page", "https://example.com/second")]));
    const dialog = await review();
    const first = await within(dialog).findByRole("checkbox", { name: "First page" });
    await waitFor(() => expect(first).toBeEnabled());
    fireEvent.click(first);
    fireEvent.click(within(dialog).getByRole("checkbox", { name: "Second page" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Save selected" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Saved 1 link. Couldn't save “Second page”. Database busy");
    await waitFor(() => expect(first).toBeDisabled());
    expect(first).toBeChecked();
    expect(within(dialog).getByRole("checkbox", { name: "Second page" })).toBeChecked();
    await waitFor(() => expect(within(dialog).getByRole("button", { name: "Save selected" })).toBeEnabled());
    fireEvent.click(within(dialog).getByRole("button", { name: "Save selected" }));
    await screen.findByRole("status");
    expect(add.mock.calls.map(([, input]) => "url" in input ? input.url : undefined)).toEqual(["https://example.com/first", "https://example.com/second", "https://example.com/second"]);
    expect(onChanged).toHaveBeenCalledTimes(2);
  });

  it("requires confirmation before unlinking a session and keeps its source activity accessible", async () => {
    vi.spyOn(apiModule, "isDesktopRuntime").mockReturnValue(true);
    const reassign = vi.spyOn(api, "reassignWorkSession").mockResolvedValue(undefined);
    const data = understanding();
    data.sessions = [{ ...data.sessions[0], windows: ["Project spec — Preview"] }];
    const { onChanged } = await open(data);
    const dialog = await review();
    expect(within(dialog).getByText("Project spec — Preview")).toBeInTheDocument();
    expect(within(dialog).getByRole("link", { name: "See all sessions in History" })).toHaveAttribute("href", "#/projects/prj_memoprism/history");
    fireEvent.click(within(dialog).getByRole("button", { name: "Not this project" }));
    expect(reassign).not.toHaveBeenCalled();
    expect(within(dialog).getByText(/The activity and any saved links will stay/)).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(reassign).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Not this project" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Unlink session" }));
    await waitFor(() => expect(reassign).toHaveBeenCalledWith(data.sessions[0].id, null));
    await waitFor(() => expect(onChanged).toHaveBeenCalledOnce());
  });
});
