import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import App from "../../App";
import { api } from "../../lib/api";

const projectId = "prj_memoprism";

async function openAbout() {
  window.location.hash = `#/projects/${projectId}/context`;
  render(<App />);
  return (await screen.findByRole("heading", { name: "One-time import" })).closest("section")!;
}
async function tab(name: "Overview" | "About") {
  const link = within(screen.getByRole("navigation", { name: "Project sections" })).getByRole("link", { name });
  fireEvent.click(link);
  await waitFor(() => expect(link).toHaveAttribute("aria-current", "page"));
  return screen.findByRole("region", { name });
}
function pasteInto(name: string, title: string, text: string) {
  fireEvent.change(screen.getByRole("textbox", { name }), { target: { value: title } });
  fireEvent.change(screen.getByRole("textbox", { name: "Source text" }), { target: { value: text } });
}

// Each of these goes through the whole app, which a busy machine does slowly.
describe("importing from About", { timeout: 20_000 }, () => {
  it("lists the source at once, and keeps the notice and unsaved notes", async () => {
    const section = await openAbout();
    const overview = await tab("Overview");
    expect(await within(overview).findByRole("heading", { name: "Recent work and resources" })).toBeVisible();
    expect(within(overview).queryByRole("button", { name: /import/i })).not.toBeInTheDocument();
    await tab("About");
    expect(section).toHaveTextContent(/saves a copy on this Mac\. It doesn't connect to or sync with the source, and never changes the original\./);
    fireEvent.click(await screen.findByRole("button", { name: "Edit about this project" }));
    fireEvent.change(screen.getByRole("textbox", { name: /About this project/ }), { target: { value: "Half-typed notes" } });

    fireEvent.click(within(section).getByRole("button", { name: "Import a copy" }));
    pasteInto("Source title", "Kickoff", "Decision: Ship the import on Friday.");
    fireEvent.click(screen.getByRole("button", { name: "Review import" }));
    fireEvent.click(screen.getByRole("button", { name: "Import privately" }));

    const list = await screen.findByRole("list", { name: "Attached resources" });
    expect(await within(list).findByText("Pasted text · Kickoff")).toBeVisible();
    expect(within(section).getByRole("status")).toHaveTextContent("Imported “Pasted text · Kickoff” privately.");
    expect(screen.getByRole("textbox", { name: /About this project/ })).toHaveValue("Half-typed notes");
  });

  it("shows a new source's suggestions when the user returns to Overview", async () => {
    const section = await openAbout();
    await tab("Overview");
    await tab("About");
    fireEvent.click(within(section).getByRole("button", { name: "Import a copy" }));
    pasteInto("Source title", "Agenda", "Decision: Meet every Tuesday.");
    fireEvent.click(screen.getByRole("button", { name: "Review import" }));
    fireEvent.click(screen.getByRole("button", { name: "Import privately" }));
    await within(section).findByRole("status");
    await tab("Overview");
    const suggestions = await screen.findByRole("region", { name: "From email and documents" });
    expect(await within(suggestions).findByText("Decision: Meet every Tuesday.")).toBeVisible();
    expect(within(suggestions).getByRole("link", { name: "Manage in About" })).toHaveAttribute("href", expect.stringContaining(`${projectId}/context`));
  });

  it("links an imported task list to Overview, where it is shown and can be removed", async () => {
    const section = await openAbout();
    await tab("Overview");
    await tab("About");
    fireEvent.click(within(section).getByRole("button", { name: "Import a copy" }));
    fireEvent.click(screen.getByRole("button", { name: "Import task list" }));
    pasteInto("List name", "Client plan", "Task,Status\nPricing draft,Open");
    fireEvent.click(screen.getByRole("button", { name: "Review tasks" }));
    // By its text: a search by role reads the whole page, which a busy machine turns into timeouts.
    fireEvent.click((await screen.findByText("Import 1 task privately", {}, { timeout: 5_000 })).closest("button")!);
    const notice = await within(section).findByText(/^Imported 1 task/, {}, { timeout: 5_000 });
    expect(notice).toHaveAttribute("role", "status");
    expect(notice).toHaveTextContent("Imported 1 task from “Client plan” privately.");
    fireEvent.click(within(notice).getByRole("link", { name: "See the list in Overview" }));
    const summary = await screen.findByText("Client plan", { selector: ".imported-list summary" });
    await waitFor(() => expect(summary).toBeVisible());
    const list = within(summary.closest("details")!);
    fireEvent.click(summary);
    fireEvent.click(list.getByRole("button", { name: "Remove list" }));
    fireEvent.click(list.getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(screen.queryByText("Client plan", { selector: ".imported-list summary" })).not.toBeInTheDocument());
    expect((await api.projectProgress(projectId, "7d")).taskLists).toEqual([]);
  });

  it("still lists a source saved under an older label, and removes it", async () => {
    const old = await api.addProjectImport(projectId, "Google Drive · Status", "Blocker: Waiting for assets.");
    const remove = vi.spyOn(api, "removeProjectResource");
    await openAbout();
    expect(await screen.findByRole("button", { name: "View Google Drive · Status" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Remove Google Drive · Status" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(screen.queryByText("Google Drive · Status")).not.toBeInTheDocument());
    expect(remove).toHaveBeenCalledWith(old.id);
  });

  it("is offered for active projects only", async () => {
    await api.setProjectStatus(projectId, "archived");
    window.location.hash = `#/projects/${projectId}/context`;
    render(<App />);
    expect(await screen.findByRole("heading", { name: "Knowledge and resources" })).toBeVisible();
    expect(screen.queryByRole("button", { name: "Import a copy" })).not.toBeInTheDocument();
    await api.setProjectStatus(projectId, "active");
  });
});
