import { BookOpen, FileText, FolderOpen, ListChecks, Mail, NotebookPen, type LucideIcon } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog } from "@/components/ui/dialog";
import { TextArea } from "@/components/ui/text-area";
import { TextField } from "@/components/ui/text-field";
import { api, isDesktopRuntime } from "../../lib/api";
import { importTable } from "../../lib/importTable";
import { findHighlights, HIGHLIGHT_LIMIT, IMPORT_LIMIT, readExport, type Highlight, type ImportDraft, type ImportSource } from "../../lib/projectImport";
import { readTasks, type TaskTable } from "../../lib/taskTable";
import type { ProjectResourceRecord, TaskList } from "../../types";
import { errorMessage } from "../ui";
import { TaskImportReview } from "./TaskImportReview";
import "./project-import.css";

const SOURCES: { name: ImportSource; icon: LucideIcon; hint: string }[] = [
  { name: "Email", icon: Mail, hint: "Select one message in Apple Mail, choose a downloaded .eml from Gmail, or paste the message below. Attachments stay out." },
  { name: "Google Drive", icon: FolderOpen, hint: "Choose a Google Docs export (.txt or .md), a Sheets export (.csv or .tsv), or paste the content below." },
  { name: "Notion", icon: BookOpen, hint: "Export as Markdown & CSV, unzip the download and choose a page or table. You can also paste the text below." },
  { name: "Meeting notes", icon: NotebookPen, hint: "Choose a text or Markdown file, or paste meeting notes or a transcript below." },
  { name: "Task list", icon: ListChecks, hint: "Export a table from Linear, Notion, Jira or a spreadsheet (.csv or .tsv), or paste a list below. Memoprism keeps it as a dated copy and never changes the original." },
];
const EMPTY = { title: "", text: "" };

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
  const [source, setSource] = useState(SOURCES[0]);
  const [drafts, setDrafts] = useState<Partial<Record<ImportSource, ImportDraft>>>({});
  const draft = drafts[source.name] ?? EMPTY;
  const setDraft = (value: ImportDraft) => setDrafts((current) => ({ ...current, [source.name]: value }));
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
  const label = Array.from(`${source.name} · ${title}`).slice(0, 200).join("");
  const hasTable = (source.name === "Google Drive" || source.name === "Notion") && /^[^\n]*\t[^\n]*\n/.test(draft.text);

  const isTaskTable = source.name !== "Task list" && source.name !== "Email" && looksLikeTasks(draft.text);

  const run = async (work: () => Promise<void>) => {
    setError("");
    setBusy(true);
    try { await work(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  const loadFile = () => run(async () => {
    const path = await api.chooseProjectPath(false);
    if (path) setDraft(readExport(source.name, path, await api.previewProjectImport(path)));
  });
  const reviewTasks = (text: string) => {
    setError("");
    try { setTasks(readTasks(text)); }
    catch (cause) { setError(errorMessage(cause)); }
  };
  const startReview = () => {
    if (source.name === "Task list") { reviewTasks(draft.text); return; }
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

  if (tasks) return <TaskImportReview projectId={projectId} table={tasks} name={draft.title.trim() || "Task list"} onBack={() => setTasks(undefined)} onClose={onClose} onSaved={onTasksSaved} />;
  return (
    <Dialog open size="lg" title={review ? "Review import" : "Import a source"} closeLabel="Close import"
      description="Saved in About. Private by default. Your project search and briefs can use the text you keep."
      onOpenChange={(open) => { if (!open && !busy) onClose(); }}
      footer={<>
        {error && <p className="source-error" role="alert">{error}</p>}
        <Button variant="secondary" disabled={busy} onClick={() => {
          if (review) { setReview(undefined); setError(""); } else onClose();
        }}>{review ? "Back" : "Cancel"}</Button>
        {review
          ? <Button variant="primary" disabled={busy || !content} loading={busy} onClick={() => void save()}>Import privately</Button>
          : <Button variant="primary" disabled={busy || !draft.text.trim() || tooLong} onClick={startReview}>{source.name === "Task list" ? "Review tasks" : "Review import"}</Button>}
      </>}
    >
      {!review ? (
        <div className="source-import" key="draft">
          <div className="source-choices" role="group" aria-label="Source">
            {SOURCES.map((item) => (
              <Button key={item.name} size="sm" variant={source === item ? "primary" : "secondary"} disabled={busy} aria-pressed={source === item}
                icon={<item.icon size={15} />} onClick={() => { setSource(item); setError(""); }}>{item.name}</Button>
            ))}
          </div>
          <p>{source.hint}</p>
          {isDesktopRuntime() && !draft.text && (
            <div className="source-choices">
              {source.name === "Email" && (
                <Button size="sm" variant="secondary" disabled={busy} onClick={() => void run(async () => setDraft(await api.previewSelectedMail()))}>Read selected email in Mail</Button>
              )}
              <Button size="sm" variant="secondary" icon={<FileText size={14} />} disabled={busy} onClick={() => void loadFile()}>Choose file…</Button>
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
          <TextField label={source.name === "Task list" ? "List name" : "Source title"} optional value={draft.title} maxLength={180} disabled={busy}
            onChange={(event) => setDraft({ ...draft, title: event.target.value })} placeholder={source.name === "Task list" ? "Such as “Client plan”" : "Defaults to the subject, heading or Untitled"} />
          <TextArea label="Source text" value={draft.text} minRows={5} maxRows={9} disabled={busy}
            placeholder={source.name === "Task list" ? "Paste a table with a header row, or one task per line…" : "Paste or edit the text to review…"}
            error={tooLong ? "Keep up to 200,000 characters. Shorten the text before review." : undefined}
            onChange={(event) => { setDraft({ ...draft, text: event.target.value }); setError(""); }}
            hint={source.name === "Task list" ? "You check names, ids, statuses and due dates before anything is saved." : "Review finds possible decisions, deadlines, actions, blockers and questions on this Mac."} />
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
