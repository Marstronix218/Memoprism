import { ClipboardPaste, FileText, ListChecks, Mail } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog } from "@/components/ui/dialog";
import { TextArea } from "@/components/ui/text-area";
import { TextField } from "@/components/ui/text-field";
import { api, isDesktopRuntime } from "../../lib/api";
import { importTable } from "../../lib/importTable";
import { findHighlights, HIGHLIGHT_LIMIT, IMPORT_LIMIT, readExport, type Highlight, type ImportDraft } from "../../lib/projectImport";
import { readTasks, type TaskTable } from "../../lib/taskTable";
import type { ProjectResourceRecord, TaskList } from "../../types";
import { errorMessage } from "../ui";
import { TaskImportReview } from "./TaskImportReview";
import "./project-import.css";

type Mode = "paste" | "file" | "tasks" | "mail";
const EMPTY: ImportDraft = { title: "", text: "" };

/** Says what the draft is, or what each way in takes. */
function hintFor(mode: Mode, draft: ImportDraft, native: boolean): string {
  if (mode === "tasks") return `Paste a table or one task per line${native ? ", or open a .csv, .tsv, .txt or .md file, such as an export from Linear, Notion, Jira or a spreadsheet" : ""}.`;
  if (draft.from === "Email") return "A copy of the message, without attachments. Edits here don't change the original. Clear the draft to read another.";
  if (draft.from === "File") return "A copy of the file. Edits here don't change the original. Clear the draft to choose another.";
  return `Paste an email, notes, a transcript or a table below.${native ? " Or choose a file up to 1 MB: .eml, .txt, .md, .csv or .tsv. Exports from Gmail, Google Docs, Sheets and Notion work in these formats; unzip a Notion export first." : ""}`;
}

/** A table with a task column, or checkboxes: offered as tasks, still saved as text otherwise. */
function looksLikeTasks(text: string): boolean {
  if (/^\s*[-*+•]?\s*\[[ xX]\]\s+\S/m.test(text)) return true;
  if (!/\t|\||: /.test(text.slice(0, 2_000))) return false;
  try {
    const { headers, columns } = readTasks(text);
    return headers.length > 1 && columns.title !== undefined && (columns.status !== undefined || columns.due !== undefined);
  } catch { return false; }
}

/** Only the final, reviewed text or tasks are kept. Navigation back preserves edits. */
export function ProjectImportDialog({ projectId, onClose, onSaved, onTasksSaved }: {
  projectId: string;
  onClose: () => void;
  onSaved: (resource: ProjectResourceRecord) => void;
  onTasksSaved: (list: TaskList) => void;
}) {
  const native = isDesktopRuntime();
  const [mode, setMode] = useState<Mode>("paste");
  const [drafts, setDrafts] = useState<Partial<Record<Mode, ImportDraft>>>({});
  const draft = drafts[mode] ?? EMPTY;
  const asTasks = mode === "tasks";
  const setDraft = (value: ImportDraft, target = mode) => setDrafts((current) => ({ ...current, [target]: value }));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [review, setReview] = useState<Highlight[]>();
  const [tasks, setTasks] = useState<TaskTable>();
  const [full, setFull] = useState(false);
  const [selected, setSelected] = useState<number[]>([]);
  const highlights = review ?? [];
  const content = full ? draft.text.trim() : highlights.filter((row) => selected.includes(row.line)).map((row) => row.text).join("\n");
  const tooLong = draft.text.length > IMPORT_LIMIT;
  const title = draft.title.trim() || draft.text.match(/^Subject:[ \t]*(.+)$/im)?.[1]?.trim() || draft.text.match(/^# +(.+)$/m)?.[1]?.trim() || "Untitled";
  const label = Array.from(`${draft.from ?? "Pasted text"} · ${title}`).slice(0, 200).join("");
  const isDocument = !asTasks && draft.from !== "Email";
  const hasTable = isDocument && /^[^\n]*\t[^\n]*\n/.test(draft.text);
  const isTaskTable = isDocument && looksLikeTasks(draft.text);

  const run = async (work: () => Promise<void>) => {
    setError("");
    setBusy(true);
    try { await work(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  const readFile = async (tasks: boolean) => {
    const path = await api.chooseProjectPath(false);
    return path ? readExport(path, await api.previewProjectImport(path), tasks) : undefined;
  };
  /** Reads only on this click. A draft already there is shown again instead of being replaced. */
  const choose = (next: Mode, read?: () => Promise<ImportDraft | undefined>) => {
    setError("");
    if (!read || drafts[next]?.text) { setMode(next); return; }
    void run(async () => {
      const value = await read();
      if (!value) return;
      setDraft(value, next);
      setMode(next);
    });
  };
  const reviewTasks = (text: string) => {
    setError("");
    try { setTasks(readTasks(text)); }
    catch (cause) { setError(errorMessage(cause)); }
  };
  const startReview = () => {
    if (asTasks) { reviewTasks(draft.text); return; }
    const matches = findHighlights(draft.text);
    setFull(!matches.length);
    setSelected(matches.map((row) => row.line));
    setError("");
    setReview(matches);
  };
  const save = () => run(async () => {
    const resource = await api.addProjectImport(projectId, label, content);
    onSaved(resource);
  });

  const choice = (value: Mode) => ({ size: "sm", variant: mode === value ? "primary" : "secondary", disabled: busy, "aria-pressed": mode === value }) as const;

  if (tasks) return <TaskImportReview projectId={projectId} table={tasks} name={draft.title.trim() || "Task list"} onBack={() => setTasks(undefined)} onClose={onClose} onSaved={onTasksSaved} />;
  return (
    <Dialog open size="lg" title={review ? "Review import" : "Import a copy"} closeLabel="Close import"
      description={review
        ? "Saved in About on this Mac. Private by default. Your project search and briefs can use the text you keep."
        : "A one-time import. Memoprism saves only what you keep, on this Mac. It doesn't connect to or sync with the source, and never changes the original."}
      onOpenChange={(open) => { if (!open && !busy) onClose(); }}
      footer={<>
        {error && <p className="source-error" role="alert">{error}</p>}
        <Button variant="secondary" disabled={busy} onClick={() => {
          if (review) { setReview(undefined); setError(""); } else onClose();
        }}>{review ? "Back" : "Cancel"}</Button>
        {review
          ? <Button variant="primary" disabled={busy || !content} loading={busy} onClick={() => void save()}>Import privately</Button>
          : <Button variant="primary" disabled={busy || !draft.text.trim() || tooLong} onClick={startReview}>{asTasks ? "Review tasks" : "Review import"}</Button>}
      </>}
    >
      {!review ? (
        <div className="source-import" key="draft">
          <div className="source-choices" role="group" aria-label="How to import">
            <Button {...choice("paste")} icon={<ClipboardPaste size={15} />} onClick={() => choose("paste")}>Paste text</Button>
            {native && <Button {...choice("file")} icon={<FileText size={15} />} onClick={() => choose("file", () => readFile(false))}>Choose file</Button>}
            <Button {...choice("tasks")} icon={<ListChecks size={15} />} onClick={() => choose("tasks")}>Import task list</Button>
            {native && <Button {...choice("mail")} icon={<Mail size={15} />} onClick={() => choose("mail", async () => ({ ...await api.previewSelectedMail(), from: "Email" }))}>Read selected email in Apple Mail</Button>}
          </div>
          <p>{hintFor(mode, draft, native)}</p>
          {native && asTasks && !draft.text && (
            <div className="source-choices">
              <Button size="sm" variant="secondary" icon={<FileText size={14} />} disabled={busy} onClick={() => void run(async () => {
                const value = await readFile(true);
                if (value) setDraft(value);
              })}>Open list file</Button>
              <small>Up to 1 MB</small>
            </div>
          )}
          {draft.text && <div className="source-choices">
            {hasTable && <Button size="sm" variant="secondary" disabled={busy} onClick={() => void run(async () => {
              setDraft({ ...draft, text: importTable(draft.text, "\t") });
            })}>Use first row as column names</Button>}
            {isTaskTable && <Button size="sm" variant="secondary" icon={<ListChecks size={14} />} disabled={busy} onClick={() => reviewTasks(draft.text)}>Use as a task list</Button>}
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => { setDraft(EMPTY); setError(""); }}>Clear draft</Button>
          </div>}
          <TextField label={asTasks ? "List name" : "Source title"} optional value={draft.title} maxLength={180} disabled={busy}
            onChange={(event) => setDraft({ ...draft, title: event.target.value })} placeholder={asTasks ? "Such as “Client plan”" : "Defaults to the subject, heading or Untitled"} />
          <TextArea label="Source text" value={draft.text} minRows={5} maxRows={9} disabled={busy}
            placeholder={asTasks ? "Paste a table with a header row, or one task per line…" : "Paste or edit the text to review…"}
            error={tooLong ? "Keep up to 200,000 characters. Shorten the text before review." : undefined}
            onChange={(event) => { setDraft({ ...draft, text: event.target.value }); setError(""); }}
            hint={asTasks ? "You check names, ids, statuses and due dates before anything is saved." : "Review finds possible decisions, deadlines, actions, blockers and questions on this Mac."} />
        </div>
      ) : (
        <div className="source-import" key="review">
          <h3>{label}</h3>
          {highlights.length > 0 ? (
            <div className="source-choices" role="group" aria-label="What to save">
              <Button size="sm" variant={full ? "secondary" : "primary"} disabled={busy} aria-pressed={!full} onClick={() => setFull(false)}>Selected lines ({selected.length})</Button>
              <Button size="sm" variant={full ? "primary" : "secondary"} disabled={busy} aria-pressed={full} onClick={() => setFull(true)}>Full text</Button>
            </div>
          ) : <p>No clear action or decision found. Review the full text below or go back to edit it.</p>}
          {full ? <pre className="source-original">{content}</pre> : <>
            <p>Only checked lines and the title will be saved. Check the wording before you rely on it.{highlights.length === HIGHLIGHT_LIMIT && " Showing the first 16 suggestions."}</p>
            {highlights.map(({ line, kind, text }) => (
              <Checkbox key={line} label={text} aria-label={text} description={`${kind} · Line ${line}`} checked={selected.includes(line)} disabled={busy}
                onChange={(event) => {
                  const checked = event.target.checked;
                  setSelected((current) => checked ? [...current, line] : current.filter((value) => value !== line));
                }} />
            ))}
          </>}
        </div>
      )}
    </Dialog>
  );
}
