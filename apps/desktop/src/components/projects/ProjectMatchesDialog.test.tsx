import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { api } from "../../lib/api";
import type { ProjectAssociation, ProjectResourceRecord } from "../../types";
import { ProjectMatchesDialog } from "./ProjectMatchesDialog";

const projectId = "prj_memoprism";
const rule: ProjectAssociation = { id: "rule-1", projectId, kind: "folder", mode: "include", value: "/Users/me/code/site", createdAt: 1 };

function open() {
  const onChanged = vi.fn();
  const onClose = vi.fn();
  render(<ProjectMatchesDialog projectId={projectId} onClose={onClose} onChanged={onChanged} />);
  return { onChanged, onClose };
}

describe("project matching rules", () => {
  it("saves a project web prefix and removes it while preserving the scoped project ID", async () => {
    const add = vi.spyOn(api, "addProjectAssociation");
    const remove = vi.spyOn(api, "removeProjectAssociation");
    const { onChanged } = open();
    const field = await screen.findByRole("textbox", { name: "Project web address" });
    fireEvent.change(field, { target: { value: "https://github.com/team/project?token=ignored#section" } });
    fireEvent.click(screen.getByRole("button", { name: "Match web address" }));
    expect(await screen.findByText("https://github.com/team/project")).toBeInTheDocument();
    expect(add).toHaveBeenCalledWith(projectId, "urlPrefix", "https://github.com/team/project?token=ignored#section");
    expect(field).toHaveValue("");
    expect(onChanged).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "Remove matching rule https://github.com/team/project" }));
    await waitFor(() => expect(remove).toHaveBeenCalledWith(projectId, expect.any(String)));
    await waitFor(() => expect(screen.queryByText("https://github.com/team/project")).not.toBeInTheDocument());
    expect(onChanged).toHaveBeenCalledTimes(2);
  });

  it("chooses a folder without saving on cancel, then saves the selected path explicitly", async () => {
    const choose = vi.spyOn(api, "chooseProjectPath").mockResolvedValueOnce(null).mockResolvedValueOnce(rule.value);
    const add = vi.spyOn(api, "addProjectAssociation");
    open();
    const pick = await screen.findByRole("button", { name: "Choose a folder…" });
    fireEvent.click(pick);
    await waitFor(() => expect(choose).toHaveBeenCalledWith(true));
    await waitFor(() => expect(pick).toBeEnabled());
    expect(screen.getByRole("textbox", { name: "Folder path" })).toHaveValue("");
    expect(add).not.toHaveBeenCalled();
    fireEvent.click(pick);
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Folder path" })).toHaveValue(rule.value));
    expect(add).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Match folder" }));
    await waitFor(() => expect(add).toHaveBeenCalledWith(projectId, "folder", rule.value));
    expect(await screen.findByText(rule.value)).toBeInTheDocument();
  });

  it("keeps invalid input for correction and shows native errors without announcing success", async () => {
    vi.spyOn(api, "addProjectAssociation").mockRejectedValue(new Error("Add a path to match just this project."));
    const { onChanged } = open();
    const field = await screen.findByRole("textbox", { name: "Project web address" });
    fireEvent.change(field, { target: { value: "https://github.com" } });
    fireEvent.click(screen.getByRole("button", { name: "Match web address" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Add a path to match just this project.");
    expect(field).toHaveValue("https://github.com");
    expect(onChanged).not.toHaveBeenCalled();
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });

  it("protects the matching rule for an attached folder and directs management to About", async () => {
    vi.spyOn(api, "listProjectAssociations").mockResolvedValue([rule]);
    vi.spyOn(api, "listProjectResources").mockResolvedValue([{
      id: "folder", projectId, kind: "folder", label: "Site", location: `${rule.value}/`, mode: "reference", status: "ready", pinned: false, sharedWithAgents: false, createdAt: 1, updatedAt: 1,
    } satisfies ProjectResourceRecord]);
    const { onClose } = open();
    const list = await screen.findByRole("list", { name: "Matching rules" });
    expect(within(list).queryByRole("button", { name: /^Remove/ })).not.toBeInTheDocument();
    const link = within(list).getByRole("link", { name: "Manage this attached folder in About" });
    expect(link).toHaveAttribute("href", "#/projects/prj_memoprism/context");
    fireEvent.click(link);
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("offers retry after a load failure without enabling edits on incomplete data", async () => {
    const load = vi.spyOn(api, "listProjectAssociations").mockRejectedValueOnce(new Error("Database busy")).mockResolvedValueOnce([]);
    open();
    expect(await screen.findByRole("alert")).toHaveTextContent("Database busy");
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("textbox", { name: "Project web address" })).toBeEnabled();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("allows inspecting an archived project but hides editing", async () => {
    const project = await api.getProject(projectId);
    vi.spyOn(api, "getProject").mockResolvedValue({ ...project, status: "archived" });
    vi.spyOn(api, "listProjectAssociations").mockResolvedValue([rule]);
    open();
    expect(await screen.findByText("Restore or accept this project before changing its matches.")).toBeInTheDocument();
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: `Remove matching rule ${rule.value}` })).toBeDisabled();
  });
});
