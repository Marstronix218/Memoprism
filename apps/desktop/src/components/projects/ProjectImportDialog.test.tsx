import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import * as apiModule from "../../lib/api";
import { api } from "../../lib/api";
import { ProjectImportDialog } from "./ProjectImportDialog";

const projectId = "prj_memoprism";
const encoded = (text: string) => btoa(String.fromCharCode(...new TextEncoder().encode(text)));

function open(native = false) {
  vi.spyOn(apiModule, "isDesktopRuntime").mockReturnValue(native);
  const onSaved = vi.fn();
  const onClose = vi.fn();
  const onTasksSaved = vi.fn();
  render(<ProjectImportDialog projectId={projectId} onClose={onClose} onSaved={onSaved} onTasksSaved={onTasksSaved} />);
  return { onSaved, onClose, onTasksSaved };
}

function paste(text: string, title = "") {
  fireEvent.change(screen.getByRole("textbox", { name: "Source text" }), { target: { value: text } });
  if (title) fireEvent.change(screen.getByRole("textbox", { name: "Source title" }), { target: { value: title } });
}

function review() {
  fireEvent.click(screen.getByRole("button", { name: "Review import" }));
  return screen.getByRole("dialog", { name: "Review import" });
}

describe("project source imports", () => {
  it("names each way to import once, and says it is a one-time local copy", () => {
    const mail = vi.spyOn(api, "previewSelectedMail");
    const file = vi.spyOn(api, "chooseProjectPath");
    open(true);
    const dialog = screen.getByRole("dialog", { name: "Import a copy" });
    expect(within(screen.getByRole("group", { name: "How to import" })).getAllByRole("button").map((button) => button.textContent))
      .toEqual(["Paste text", "Choose file", "Import task list", "Read selected email in Apple Mail"]);
    expect(dialog).toHaveTextContent("A one-time import. Memoprism saves only what you keep, on this Mac. It doesn't connect to or sync with the source, and never changes the original.");
    fireEvent.click(screen.getByRole("button", { name: "Import task list" }));
    for (const name of ["Choose file", "Import task list", "Read selected email in Apple Mail"]) expect(screen.getAllByRole("button", { name })).toHaveLength(1);
    expect(screen.getByRole("button", { name: "Open list file" })).toBeEnabled();
    expect(mail).not.toHaveBeenCalled();
    expect(file).not.toHaveBeenCalled();
  });

  it("offers only pasting outside the Mac app", () => {
    open();
    expect(within(screen.getByRole("group", { name: "How to import" })).getAllByRole("button").map((button) => button.textContent)).toEqual(["Paste text", "Import task list"]);
    fireEvent.click(screen.getByRole("button", { name: "Import task list" }));
    expect(screen.queryByRole("button", { name: "Open list file" })).not.toBeInTheDocument();
    expect(screen.queryByText(/choose a file|open a/i)).not.toBeInTheDocument();
  });

  it("opens a task list from a file with its columns, and refuses an email there", async () => {
    const choose = vi.spyOn(api, "chooseProjectPath").mockResolvedValueOnce("/tmp/mail.eml").mockResolvedValue("/tmp/Plan.csv");
    vi.spyOn(api, "previewProjectImport").mockResolvedValue(encoded("Task,Status\nDraft,Open"));
    open(true);
    fireEvent.click(screen.getByRole("button", { name: "Import task list" }));
    fireEvent.click(screen.getByRole("button", { name: "Open list file" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("An email can't be read as a task list. Use “Choose file” to import it.");
    fireEvent.click(screen.getByRole("button", { name: "Open list file" }));
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Source text" })).toHaveValue("Task,Status\nDraft,Open"));
    expect(screen.getByRole("textbox", { name: "List name" })).toHaveValue("Plan");
    expect(choose).toHaveBeenCalledTimes(2);
  });

  it("labels an .eml file as email", async () => {
    vi.spyOn(api, "chooseProjectPath").mockResolvedValue("/tmp/mail.eml");
    vi.spyOn(api, "previewProjectImport").mockResolvedValue(encoded("Subject: Delivery\r\nFrom: Lin\r\n\r\nPlease check the draft."));
    open(true);
    fireEvent.click(screen.getByRole("button", { name: "Choose file" }));
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Source title" })).toHaveValue("Delivery"));
    expect(within(review()).getByRole("heading", { name: "Email · Delivery" })).toBeVisible();
  });

  it("keeps drafts separate when switching, never replaces one unasked, and lets the user clear it", async () => {
    const choose = vi.spyOn(api, "chooseProjectPath").mockResolvedValue("/tmp/Meeting.md");
    vi.spyOn(api, "previewProjectImport").mockResolvedValue(encoded("# Meeting\nDecision: Keep the date."));
    open(true);
    const text = screen.getByRole("textbox", { name: "Source text" });
    fireEvent.click(screen.getByRole("button", { name: "Choose file" }));
    await waitFor(() => expect(text).toHaveValue("# Meeting\nDecision: Keep the date."));
    fireEvent.click(screen.getByRole("button", { name: "Paste text" }));
    expect(text).toHaveValue("");
    paste("タスク\t担当者\n見積もり送付\tミカ", "Launch");
    fireEvent.click(screen.getByRole("button", { name: "Use first row as column names" }));
    await waitFor(() => expect(text).toHaveValue("タスク: 見積もり送付 · 担当者: ミカ"));
    fireEvent.click(screen.getByRole("button", { name: "Choose file" }));
    expect(text).toHaveValue("# Meeting\nDecision: Keep the date.");
    expect(choose).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "Clear draft" }));
    expect(text).toHaveValue("");
    expect(screen.getByRole("textbox", { name: "Source title" })).toHaveValue("");
    fireEvent.click(screen.getByRole("button", { name: "Choose file" }));
    await waitFor(() => expect(text).toHaveValue("# Meeting\nDecision: Keep the date."));
    expect(choose).toHaveBeenCalledTimes(2);
  });

  it("reads the selected Mail message only after an explicit click and waits for review before saving", async () => {
    const mail = vi.spyOn(api, "previewSelectedMail").mockResolvedValue({ title: "Launch", text: "Subject: Launch\nPlease review the launch plan.\nDecision: Ship Friday." });
    const add = vi.spyOn(api, "addProjectImport");
    open(true);
    expect(mail).not.toHaveBeenCalled();
    expect(add).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Read selected email in Apple Mail" }));
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Source title" })).toHaveValue("Launch"));
    expect(mail).toHaveBeenCalledOnce();
    expect(screen.getByRole("textbox", { name: "Source text" })).toHaveValue("Subject: Launch\nPlease review the launch plan.\nDecision: Ship Friday.");
    review();
    expect(screen.getAllByRole("checkbox")).toHaveLength(2);
    expect(add).not.toHaveBeenCalled();
  });

  it("saves only checked suggestions in a private project resource", async () => {
    const add = vi.spyOn(api, "addProjectImport");
    const { onSaved } = open();
    paste("Subject: Launch\nContext that should stay out.\nDecision: Ship Friday.\nPlease review the launch plan.", "Launch");
    const dialog = review();
    fireEvent.click(within(dialog).getByRole("checkbox", { name: "Please review the launch plan." }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Import privately" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
    expect(add).toHaveBeenCalledWith(projectId, "Pasted text · Launch", "Decision: Ship Friday.");
    const saved = await api.getProjectResource(onSaved.mock.calls[0][0].id);
    expect(saved).toMatchObject({ projectId, kind: "text", content: "Decision: Ship Friday.", sharedWithAgents: false, pinned: false });
  });

  it("requires a selected line and preserves the edited draft when returning from review", () => {
    open();
    paste("Decision: Ship Monday.", "Revised launch");
    review();
    fireEvent.click(screen.getByRole("checkbox", { name: "Decision: Ship Monday." }));
    expect(screen.getByRole("button", { name: "Import privately" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(screen.getByRole("textbox", { name: "Source text" })).toHaveValue("Decision: Ship Monday.");
    expect(screen.getByRole("textbox", { name: "Source title" })).toHaveValue("Revised launch");
    paste("Decision: Ship Tuesday.");
    review();
    expect(screen.getByRole("checkbox", { name: "Decision: Ship Tuesday." })).toBeChecked();
  });

  it("lets the user keep the full Japanese source after reviewing detected suggestions", async () => {
    const add = vi.spyOn(api, "addProjectImport");
    const { onSaved } = open();
    const text = "設計について打ち合わせました。\n決定事項：青いデザインを採用。\n担当：佐藤さん\n背景も含めて保存します。";
    paste(text, "設計会議");
    review();
    expect(screen.getAllByRole("checkbox")).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: "Full text" }));
    expect(screen.getByText(/設計について打ち合わせました。/).textContent).toBe(text);
    fireEvent.click(screen.getByRole("button", { name: "Import privately" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
    expect(add).toHaveBeenCalledWith(projectId, "Pasted text · 設計会議", text);
  });

  it("imports a Notion Markdown export with its page heading as title", async () => {
    const path = "/tmp/Release 0123456789abcdef0123456789abcdef.md";
    const choose = vi.spyOn(api, "chooseProjectPath").mockResolvedValue(path);
    const preview = vi.spyOn(api, "previewProjectImport").mockResolvedValue(encoded("# Release plan\n\nDecision: Publish the guide.\nBackground notes."));
    const add = vi.spyOn(api, "addProjectImport");
    const { onSaved } = open(true);
    expect(preview).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Choose file" }));
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Source title" })).toHaveValue("Release plan"));
    expect(choose).toHaveBeenCalledWith(false);
    expect(preview).toHaveBeenCalledWith(path);
    review();
    fireEvent.click(screen.getByRole("button", { name: "Import privately" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
    expect(add).toHaveBeenCalledWith(projectId, "File · Release plan", "Decision: Publish the guide.");
  });

  it("turns a CSV export into readable rows before review", async () => {
    const path = "/tmp/Launch tasks.csv";
    vi.spyOn(api, "chooseProjectPath").mockResolvedValue(path);
    const preview = vi.spyOn(api, "previewProjectImport").mockResolvedValue(encoded("Task,Owner,Status\nReview draft,Ana,Open\nPublish guide,Ken,Done"));
    const add = vi.spyOn(api, "addProjectImport");
    const { onSaved } = open(true);
    fireEvent.click(screen.getByRole("button", { name: "Choose file" }));
    const content = "Task: Review draft · Owner: Ana · Status: Open\nTask: Publish guide · Owner: Ken · Status: Done";
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Source text" })).toHaveValue(content));
    expect(preview).toHaveBeenCalledWith(path);
    review();
    expect(screen.getAllByRole("checkbox")).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Import privately" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
    expect(add).toHaveBeenCalledWith(projectId, "File · Launch tasks", "Task: Review draft · Owner: Ana · Status: Open");
  });

  it("allows retry after Mail refuses access and never saves the failed preview", async () => {
    const mail = vi.spyOn(api, "previewSelectedMail")
      .mockRejectedValueOnce(new Error("Select one message in Mail."))
      .mockResolvedValueOnce({ title: "Plan", text: "Please approve the plan." });
    const add = vi.spyOn(api, "addProjectImport");
    open(true);
    fireEvent.click(screen.getByRole("button", { name: "Read selected email in Apple Mail" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Select one message in Mail.");
    expect(screen.getByRole("textbox", { name: "Source text" })).toHaveValue("");
    expect(add).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Read selected email in Apple Mail" }));
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Source text" })).toHaveValue("Please approve the plan."));
    expect(mail).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("preserves reviewed selections after a save error and retries without closing", async () => {
    const originalAdd = api.addProjectImport;
    const add = vi.spyOn(api, "addProjectImport").mockRejectedValueOnce(new Error("Database busy")).mockImplementation(originalAdd);
    const { onSaved, onClose } = open();
    paste("Decision: Publish Friday.", "Launch");
    review();
    fireEvent.click(screen.getByRole("button", { name: "Import privately" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Database busy");
    expect(screen.getByRole("checkbox", { name: "Decision: Publish Friday." })).toBeChecked();
    expect(onSaved).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Import privately" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
    expect(add).toHaveBeenCalledTimes(2);
    expect(add.mock.calls[0]).toEqual(add.mock.calls[1]);
  });

  it("cancels a file picker without trying to preview or importing anything", async () => {
    vi.spyOn(api, "chooseProjectPath").mockResolvedValue(null);
    const preview = vi.spyOn(api, "previewProjectImport");
    const add = vi.spyOn(api, "addProjectImport");
    open(true);
    fireEvent.click(screen.getByRole("button", { name: "Choose file" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Choose file" })).toBeEnabled());
    expect(preview).not.toHaveBeenCalled();
    expect(add).not.toHaveBeenCalled();
    expect(screen.getByRole("textbox", { name: "Source text" })).toHaveValue("");
  });
});
