import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { api } from "../../lib/api";
import { ProjectSources } from "./ProjectSources";

const projectId = "prj_memoprism";

function open() {
  const onChanged = vi.fn().mockResolvedValue(undefined);
  const view = render(<ProjectSources projectId={projectId} onChanged={onChanged} />);
  return { onChanged, ...view };
}

describe("project source suggestions", () => {
  it("takes no room while loading or without saved text", async () => {
    const list = vi.spyOn(api, "listProjectResources").mockResolvedValue([]);
    const { container } = open();
    expect(container).toBeEmptyDOMElement();
    await waitFor(() => expect(list).toHaveBeenCalled());
    await act(async () => {});
    expect(container).toBeEmptyDOMElement();
  });

  it("lets the owner trace lines to a saved private source and explicitly promote an edited decision", async () => {
    const add = vi.spyOn(api, "addProjectMemory");
    const source = await api.addProjectImport(projectId, "Notion · Launch", "Other background.\nDecision: Ship on Tuesday.");
    const { onChanged } = open();
    fireEvent.click(await screen.findByRole("button", { name: "Notion · Launch · Line 2" }));
    const view = screen.getByRole("dialog", { name: "Notion · Launch" });
    expect(view.querySelector("mark")).toHaveTextContent("Decision: Ship on Tuesday.");
    expect(view).toHaveTextContent("Other background.");
    fireEvent.click(within(view).getByRole("button", { name: "Close" }));
    fireEvent.click(screen.getByRole("button", { name: "Add decision" }));
    expect(add).not.toHaveBeenCalled();
    expect(screen.getByText(/AI apps with project access/)).toBeVisible();
    fireEvent.change(screen.getByRole("textbox", { name: "Review the text" }), { target: { value: "Ship on Tuesday." } });
    fireEvent.click(screen.getByRole("button", { name: "Add to project memory" }));
    await waitFor(() => expect(onChanged).toHaveBeenCalledOnce());
    expect(add).toHaveBeenCalledWith(projectId, "decision", "Ship on Tuesday.");
    expect((await api.getProjectResource(source.id)).sharedWithAgents).toBe(false);
  });

  it("does not keep independent copies of excerpts after the document is removed", async () => {
    const resource = await api.addProjectImport(projectId, "Email · Review", "Please update the agenda.");
    const { unmount } = open();
    expect(await screen.findByText("Please update the agenda.")).toBeVisible();
    unmount();
    await api.removeProjectResource(resource.id);
    const list = vi.spyOn(api, "listProjectResources");
    open();
    await waitFor(() => expect(list).toHaveBeenCalledWith(projectId));
    expect(screen.queryByText("Please update the agenda.")).not.toBeInTheDocument();
  });

  it("does not write to memory on import, cancel or read failure", async () => {
    const add = vi.spyOn(api, "addProjectMemory");
    vi.spyOn(api, "listProjectResources").mockRejectedValueOnce(new Error("Unavailable"));
    await api.addProjectImport(projectId, "Google Drive · Status", "Blocker: Waiting for assets.");
    open();
    fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
    fireEvent.click(await screen.findByRole("button", { name: "Add to Pending work" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(add).not.toHaveBeenCalled();
  });
});
