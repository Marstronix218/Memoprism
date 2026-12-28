import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../../lib/api";
import { ProjectImportDialog } from "./ProjectImportDialog";

const projectId = "prj_memoprism";
const TABLE = "ID,Task,Status,Due\nACM-1,Pricing draft,In progress,2026-12-30\nACM-2,Client approval,Waiting,\n";

function openTasks(text = TABLE, name = "Client plan") {
  const onTasksSaved = vi.fn();
  const onSaved = vi.fn();
  const view = render(<ProjectImportDialog projectId={projectId} onClose={vi.fn()} onSaved={onSaved} onTasksSaved={onTasksSaved} />);
  fireEvent.click(screen.getByRole("button", { name: "Task list" }));
  if (name) fireEvent.change(screen.getByRole("textbox", { name: /List name/ }), { target: { value: name } });
  fireEvent.change(screen.getByRole("textbox", { name: "Source text" }), { target: { value: text } });
  fireEvent.click(screen.getByRole("button", { name: "Review tasks" }));
  return { onTasksSaved, onSaved, ...view };
}
const choose = async (label: RegExp | string, option: string | RegExp) => {
  fireEvent.click(screen.getByRole("combobox", { name: label }));
  fireEvent.click(await screen.findByRole("option", { name: option, hidden: true }));
};

describe("task list import", () => {
  beforeEach(() => { vi.spyOn(api, "addProjectImport"); });

  it("shows each task with its id, status and due date, and saves only what stays ticked", async () => {
    const { onTasksSaved } = openTasks();
    const dialog = screen.getByRole("dialog", { name: "Review tasks" });
    expect(within(dialog).getByText(/never changed, and briefs leave it out/)).toBeVisible();
    expect(await within(dialog).findByText(/ACM-1 · In progress · Due .*30/)).toBeVisible();
    fireEvent.click(within(dialog).getByRole("checkbox", { name: "Client approval" }));
    fireEvent.click(await within(dialog).findByRole("button", { name: "Import 1 task privately" }));
    await waitFor(() => expect(onTasksSaved).toHaveBeenCalled());
    expect(onTasksSaved.mock.calls[0][0]).toMatchObject({ source: "Client plan", tasks: [{ title: "Pricing draft", sourceId: "ACM-1" }] });
    // Never stored a second time as a document an assistant could be given.
    expect(api.addProjectImport).not.toHaveBeenCalled();
  });

  it("tries again when the lists already here couldn't be read, and imports then", async () => {
    vi.spyOn(api, "projectProgress").mockRejectedValueOnce(new Error("Memoprism couldn't match your latest activity to your projects, so these figures may be out of date. Try again."));
    openTasks();
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(/^Couldn't check for earlier lists: Memoprism couldn't match your latest activity to your projects\. Try again$/);
    expect(screen.getByRole("button", { name: "Import privately" })).toBeDisabled();
    const retry = within(alert).getByRole("button", { name: "Try again" });
    retry.focus();
    fireEvent.click(retry);
    expect(alert).toHaveTextContent("Trying again…");
    expect(await screen.findByRole("button", { name: "Import 2 tasks privately" })).toBeEnabled();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByRole("dialog", { name: "Review tasks" })).toContainElement(document.activeElement as HTMLElement);
  });

  it("updates the earlier list on a repeated import and says what changed and what is missing", async () => {
    const first = openTasks();
    fireEvent.click(await screen.findByRole("button", { name: "Import 2 tasks privately" }));
    await waitFor(() => expect(first.onTasksSaved).toHaveBeenCalled());
    first.unmount();

    const { onTasksSaved } = openTasks("ID,Task,Status\nACM-1,Pricing draft,Done\n");
    expect(await screen.findByRole("combobox", { name: "Save as" })).toHaveTextContent("Update “Client plan”");
    expect(await screen.findByText("Updated, was In progress")).toBeVisible();
    expect(screen.getByText(/“Client approval” is not in this version.*doesn't assume it is done/)).toBeVisible();
    fireEvent.click(await screen.findByRole("button", { name: "Import 1 task privately" }));
    await waitFor(() => expect(onTasksSaved).toHaveBeenCalled());
    expect(onTasksSaved.mock.calls[0][0].tasks).toHaveLength(2);
    expect((await api.projectProgress(projectId, "7d")).taskLists).toHaveLength(1);
  });

  it("asks which stored task an ambiguous row is, and leaves it out until answered", async () => {
    vi.spyOn(api, "projectProgress").mockResolvedValue({
      ...(await api.projectProgress(projectId, "7d")),
      taskLists: [{ projectId, source: "Client plan", importedAt: 1, tasks: ["a", "b"].map((id) => ({ id, title: "Draft", sourceId: `ACM-${id}`, status: "Open", state: "open", dueOn: null, inLatest: true, stateSince: 1 })) }],
    });
    vi.spyOn(api, "previewTaskImport").mockImplementation(async (_project, _source, rows) => ({
      missing: [],
      rows: rows.map((row) => ({
        title: row.title, sourceId: null, status: null, state: "open", dueOn: null, note: null, previousTitle: null, previousStatus: null,
        match: row.title !== "Draft" ? "new" : row.sameAs === undefined ? "ambiguous" : "updated", candidates: row.title === "Draft" && row.sameAs === undefined ? [{ id: "a", title: "Draft" }, { id: "b", title: "Draft" }] : [],
      })),
    }));
    const save = vi.spyOn(api, "importProjectTasks");
    openTasks("Draft\nHomepage");
    expect(await screen.findByText(/1 row needs your choice of which task it is/)).toBeVisible();
    expect(screen.getByRole("button", { name: "Import 1 task privately" })).toBeEnabled();
    await choose(/Which stored task is “Draft”/, /ACM-b/);
    fireEvent.click(await screen.findByRole("button", { name: "Import 2 tasks privately" }));
    await waitFor(() => expect(save).toHaveBeenCalled());
    expect(save.mock.calls[0][2][0]).toMatchObject({ title: "Draft", sameAs: "b" });
  });

  it("lets the user correct the columns and return to the text", async () => {
    openTasks("Item\tPhase\nPricing\tTesting");
    expect(await screen.findByRole("checkbox", { name: "Pricing" })).toBeChecked();
    await choose("Status", "Phase");
    expect(await screen.findByText("Testing")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(screen.getByRole("textbox", { name: "Source text" })).toHaveValue("Item\tPhase\nPricing\tTesting");
  });

  it("offers a pasted Notion table as tasks, and says when a list can't be read", async () => {
    render(<ProjectImportDialog projectId={projectId} onClose={vi.fn()} onSaved={vi.fn()} onTasksSaved={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Notion" }));
    const text = screen.getByRole("textbox", { name: "Source text" });
    fireEvent.change(text, { target: { value: "Plain meeting text" } });
    expect(screen.queryByRole("button", { name: "Use as a task list" })).not.toBeInTheDocument();
    fireEvent.change(text, { target: { value: "Task\tStatus\nPricing\tDone" } });
    fireEvent.click(screen.getByRole("button", { name: "Use as a task list" }));
    expect(await screen.findByRole("dialog", { name: "Review tasks" })).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    fireEvent.click(screen.getByRole("button", { name: "Task list" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Source text" }), { target: { value: "# Only a heading" } });
    fireEvent.click(screen.getByRole("button", { name: "Review tasks" }));
    expect(screen.getByRole("alert")).toHaveTextContent("No tasks found");
  });

  it("keeps the review open when saving fails", async () => {
    vi.spyOn(api, "importProjectTasks").mockRejectedValueOnce(new Error("The project changed."));
    const { onTasksSaved } = openTasks();
    fireEvent.click(await screen.findByRole("button", { name: "Import 2 tasks privately" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("The project changed.");
    expect(onTasksSaved).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Import 2 tasks privately" }));
    await waitFor(() => expect(onTasksSaved).toHaveBeenCalled());
  });
});
