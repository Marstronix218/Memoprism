import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { api } from "./lib/api";

async function openContext(projectId: string) {
  window.location.hash = `#/projects/${projectId}/context`;
  render(<App />);
  await screen.findByText("Memoprism");
  const heading = await screen.findByRole("heading", { level: 2, name: "Knowledge and resources" });
  return heading.closest("section")!;
}

function row(section: HTMLElement, label: string) {
  return within(section).getByText(label).closest("li")!;
}

beforeEach(() => {
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "notInstalled" });
  vi.spyOn(api, "projectBrief").mockResolvedValue(null);
});

describe("knowledge and resources", () => {
  it("shows an empty state with the add menu", async () => {
    const section = await openContext("prj_research_copilot");
    expect(await within(section).findByText(/Nothing attached yet/)).toBeInTheDocument();
    fireEvent.click(within(section).getByRole("button", { name: "Add" }));
    const menu = within(section).getByRole("menu", { name: "Add a resource" });
    expect(within(menu).getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["Note", "Paste text", "File…", "Folder…", "Link"]);
  });

  it("adds a note, private by default", async () => {
    const add = vi.spyOn(api, "addProjectResource");
    const section = await openContext("prj_research_copilot");
    fireEvent.click(within(section).getByRole("button", { name: "Add" }));
    fireEvent.click(within(section).getByRole("menuitem", { name: "Note" }));
    const dialog = await screen.findByRole("dialog", { name: "Add a note" });
    fireEvent.change(within(dialog).getByRole("textbox", { name: /^Note/ }), { target: { value: "Prefer SPECTER embeddings for clustering." } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Add" }));

    await waitFor(() => expect(add).toHaveBeenCalledWith("prj_research_copilot", { kind: "note", label: undefined, content: "Prefer SPECTER embeddings for clustering." }));
    const item = await within(section).findByText("Prefer SPECTER embeddings for clustering.", { selector: "strong" });
    expect(within(item.closest("li")!).getByRole("switch", { name: "Shared with AI apps" })).not.toBeChecked();
  });

  it("attaches a file or folder chosen in the Mac's own window, and keeps typing a path possible", async () => {
    const add = vi.spyOn(api, "addProjectResource");
    const choose = vi.spyOn(api, "chooseProjectPath").mockResolvedValueOnce(null).mockResolvedValue("/Users/me/code/site");
    const section = await openContext("prj_research_copilot");
    fireEvent.click(within(section).getByRole("button", { name: "Add" }));
    fireEvent.click(within(section).getByRole("menuitem", { name: "Folder…" }));
    const dialog = await screen.findByRole("dialog", { name: "Attach a folder" });
    const path = within(dialog).getByRole("textbox", { name: /Or type its path/ });

    // Cancel in that window changes nothing.
    fireEvent.click(within(dialog).getByRole("button", { name: "Choose a folder…" }));
    await waitFor(() => expect(choose).toHaveBeenCalledWith(true));
    await waitFor(() => expect(within(dialog).getByRole("button", { name: "Choose a folder…" })).toBeEnabled());
    expect(path).toHaveValue("");
    expect(within(dialog).queryByRole("alert")).not.toBeInTheDocument();

    fireEvent.click(within(dialog).getByRole("button", { name: "Choose a folder…" }));
    await waitFor(() => expect(path).toHaveValue("/Users/me/code/site"));
    expect(add).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Add" }));
    await waitFor(() => expect(add).toHaveBeenCalledWith("prj_research_copilot", { kind: "folder", path: "/Users/me/code/site", label: undefined }));
  });

  it("shows links as references that are never fetched", async () => {
    const section = await openContext("prj_memoprism");
    const link = await within(section).findByText("Tauri capabilities guide");
    expect(within(link.closest("li")!).getByText(/saved as a reference, not fetched/)).toBeInTheDocument();
    expect(link.closest("li")).toHaveTextContent("Off. Private. AI apps don't get this attachment.");
  });

  it("shows a link's host and path but not its query", async () => {
    vi.spyOn(api, "listProjectResources").mockResolvedValue([{ id: "r1", projectId: "prj_memoprism", kind: "url", label: "Sign in", location: "https://example.com/admin?token=secret", sharedWithAgents: false, pinned: false, createdAt: 1, updatedAt: 1 } as unknown as Awaited<ReturnType<typeof api.listProjectResources>>[number]]);
    const section = await openContext("prj_memoprism");
    await within(section).findByText("Sign in");
    expect(row(section, "Sign in")).toHaveTextContent("example.com/admin");
    expect(row(section, "Sign in")).not.toHaveTextContent("secret");
  });

  it("toggles sharing with AI apps", async () => {
    const update = vi.spyOn(api, "updateProjectResource");
    const section = await openContext("prj_memoprism");
    await within(section).findByText("Release checklist");
    const toggle = within(row(section, "Release checklist")).getByRole("switch", { name: "Shared with AI apps" });
    expect(toggle).not.toBeChecked();
    fireEvent.click(toggle);

    await waitFor(() => expect(update).toHaveBeenCalledWith("res-preview-2", { sharedWithAgents: true }));
    await waitFor(() => expect(within(row(section, "Release checklist")).getByRole("switch", { name: "Shared with AI apps" })).toBeChecked());
  });

  it("removes a resource only after confirming, explaining the original is untouched", async () => {
    const remove = vi.spyOn(api, "removeProjectResource");
    const section = await openContext("prj_memoprism");
    await within(section).findByText("Release checklist");
    fireEvent.click(within(section).getByRole("button", { name: "Remove Release checklist" }));
    const dialog = await screen.findByRole("dialog", { name: 'Remove "Release checklist"?' });
    expect(within(dialog).getByText(/deletes Memoprism's stored copy/)).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(remove).not.toHaveBeenCalled();

    fireEvent.click(within(section).getByRole("button", { name: "Remove Release checklist" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: 'Remove "Release checklist"?' })).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(remove).toHaveBeenCalledWith("res-preview-2"));
    await waitFor(() => expect(within(section).queryByText("Release checklist")).not.toBeInTheDocument());
  });

  it("views a note's stored text", async () => {
    const section = await openContext("prj_memoprism");
    await within(section).findByText("Release checklist");
    fireEvent.click(within(section).getByRole("button", { name: "View Release checklist" }));
    const dialog = await screen.findByRole("dialog", { name: "Release checklist" });
    expect(await within(dialog).findByText(/Sign, notarize, staple/)).toBeInTheDocument();
  });
});
