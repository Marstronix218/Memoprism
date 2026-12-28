import { useDeferredValue, useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog } from "@/components/ui/dialog";
import { Select } from "@/components/ui/select-clean";
import { TextField } from "@/components/ui/text-field";
import { useResource } from "../../hooks/useResource";
import { api } from "../../lib/api";
import { TASK_LIMIT, taskRows, type TaskColumns, type TaskField, type TaskTable } from "../../lib/taskTable";
import type { TaskList, TaskPreviewRow, TaskState } from "../../types";
import { relativeSeconds } from "../ProjectMemory";
import { errorMessage } from "../ui";
import { RefreshProblem } from "./progress/RefreshProblem";

const FIELDS: { id: TaskField; label: string }[] = [
  { id: "title", label: "Task name" }, { id: "sourceId", label: "ID" }, { id: "status", label: "Status" }, { id: "due", label: "Due date" },
];
const STATES: Record<TaskState, string> = {
  open: "Not started", in_progress: "In progress", waiting: "Waiting", testing: "Testing", done: "Done", cancelled: "Cancelled", unknown: "Kept as written",
};
const NEW_LIST = "new";
const NEW_TASK = "new";
const NONE = "none";

/** What importing the row does to the stored list, in words. */
function outcome(row: TaskPreviewRow): string {
  switch (row.match) {
    case "new": return "New";
    case "updated": {
      const before = [row.previousTitle && `“${row.previousTitle}”`, row.previousStatus !== row.status && row.previousStatus].filter(Boolean).join(", ");
      return before ? `Updated, was ${before}` : "Updated";
    }
    case "unchanged": return "No change";
    case "duplicate": return "Repeats an earlier row, left out";
    case "skipped": return row.note ? `Left out: ${row.note}` : "Left out";
    case "ambiguous": return row.candidates.length === 1 ? (row.candidates[0].title === row.title ? "Same name, different number" : "Same number, different name") : "Could be more than one task";
  }
}

/**
 * Checks a task table before it is kept: which column is which, what each
 * status means here, and which stored tasks a repeated import updates.
 */
export function TaskImportReview({ projectId, table, name: suggested, onBack, onClose, onSaved }: {
  projectId: string;
  table: TaskTable;
  name: string;
  onBack: () => void;
  onClose: () => void;
  onSaved: (list: TaskList) => void;
}) {
  const stored = useResource(() => api.projectProgress(projectId, "7d").then((detail) => detail.taskLists), [projectId]);
  const lists = stored.data ?? [];
  const [chosenList, setChosenList] = useState<string>();
  const [name, setName] = useState(suggested);
  const [columns, setColumns] = useState<TaskColumns>(table.columns.title === undefined ? { ...table.columns, title: 0 } : table.columns);
  const [left, setLeft] = useState<number[]>([]);
  /** Row → the stored task the user says it is, "" for a new one. */
  const [same, setSame] = useState<Record<number, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  // A list with this very name is the earlier version of it.
  const target = chosenList ?? lists.find((list) => list.source.toLowerCase() === suggested.toLowerCase())?.source ?? NEW_LIST;
  const source = target === NEW_LIST ? name.trim() : target;
  const taken = target === NEW_LIST && lists.some((list) => list.source.toLowerCase() === source.toLowerCase());
  const kept = taskRows(table, columns).map((row, index) => ({ index, row: { ...row, sameAs: same[index] } })).filter(({ index }) => !left.includes(index));
  const tooMany = kept.length > TASK_LIMIT;
  const request = useDeferredValue(JSON.stringify({ source, rows: kept.map(({ row }) => row) }));
  const indexes = useDeferredValue(kept.map(({ index }) => index).join(","));
  const preview = useResource(async () => {
    const { source: list, rows } = JSON.parse(request) as { source: string; rows: typeof kept[number]["row"][] };
    if (!list || !rows.length || rows.length > TASK_LIMIT || !stored.data) return undefined;
    return { indexes, ...(await api.previewTaskImport(projectId, list, rows)) };
  }, [projectId, request, indexes, Boolean(stored.data)]);
  // Matches rows by position, so a preview of an earlier selection must not label this one.
  const current = preview.data?.indexes === kept.map(({ index }) => index).join(",") ? preview.data : undefined;
  const results = new Map(kept.map(({ index }, position) => [index, current?.rows[position]]));
  const undecided = current?.rows.filter((row) => row.match === "ambiguous").length ?? 0;
  const count = current?.rows.filter((row) => row.match !== "duplicate" && row.match !== "skipped" && row.match !== "ambiguous").length ?? 0;

  const save = async () => {
    setBusy(true);
    setError("");
    try { onSaved(await api.importProjectTasks(projectId, source, kept.map(({ row }) => row))); }
    catch (cause) { setError(errorMessage(cause)); setBusy(false); }
  };

  return (
    <Dialog open size="lg" title="Review tasks" closeLabel="Close import"
      description="Saved in this project as a dated, private copy. The original list is never changed, and briefs leave it out."
      onOpenChange={(open) => { if (!open && !busy) onClose(); }}
      footer={<>
        {(error || preview.error) && <p className="source-error" role="alert">{error || preview.error}</p>}
        <Button variant="secondary" disabled={busy} onClick={onBack}>Back</Button>
        <Button variant="primary" loading={busy} disabled={busy || preview.loading || !current || !count || taken} onClick={() => void save()}>
          {count ? `Import ${count} ${count === 1 ? "task" : "tasks"} privately` : "Import privately"}
        </Button>
      </>}
    >
      <div tabIndex={-1} className="source-import refresh-home">
        {stored.failure && !stored.data && <RefreshProblem what="Couldn't check for earlier lists" error={stored.failure} onRetry={stored.refresh} />}
        <div className="task-import-target">
          {lists.length > 0 && <Select label="Save as" value={target} disabled={busy} onChange={setChosenList}
            options={[
              ...lists.map((list) => ({ value: list.source, label: `Update “${list.source}”`, description: `Imported ${relativeSeconds(list.importedAt)}` })),
              { value: NEW_LIST, label: "A new list" },
            ]} />}
          {target === NEW_LIST && <TextField label="List name" value={name} maxLength={80} disabled={busy} onChange={(event) => setName(event.target.value)}
            error={!source ? "Name the list, so a later import can update it." : taken ? "This project already has a list with that name. Update it, or choose another name." : undefined} />}
        </div>
        {table.headers.length > 1 && (
          <div className="task-import-columns" role="group" aria-label="Columns">
            {FIELDS.map((field) => (
              <Select key={field.id} size="sm" label={field.label} disabled={busy} value={String(columns[field.id] ?? NONE)}
                options={[...(field.id === "title" ? [] : [{ value: NONE, label: "Not in the list" }]), ...table.headers.map((header, index) => ({ value: String(index), label: header }))]}
                onChange={(value) => { setSame({}); setColumns({ ...columns, [field.id]: value === NONE ? undefined : Number(value) }); }} />
            ))}
          </div>
        )}
        {tooMany && <p role="alert">Import up to {TASK_LIMIT} tasks at a time. Export a smaller selection, or untick some.</p>}
        <ul className="task-import-rows" aria-label="Tasks to import">
          {taskRows(table, columns).slice(0, TASK_LIMIT).map((row, index) => {
            const result = results.get(index);
            const included = !left.includes(index);
            const facts = [
              row.sourceId,
              row.status && (result && result.state !== "unknown" && STATES[result.state].toLowerCase() !== row.status.toLowerCase() ? `${row.status} (${STATES[result.state].toLowerCase()})` : row.status),
              result?.dueOn ? `Due ${new Date(`${result.dueOn}T12:00`).toLocaleDateString("en-US", { dateStyle: "medium" })}` : row.due && `Due “${row.due}”`,
            ].filter(Boolean).join(" · ");
            return (
              <li key={index} className={included && result?.match !== "skipped" && result?.match !== "duplicate" ? undefined : "is-left-out"}>
                <Checkbox label={row.title || "No task name"} aria-label={row.title || `Row ${index + 1}, no task name`} description={facts || undefined} checked={included} disabled={busy}
                  onChange={(event) => { const checked = event.target.checked; setLeft((value) => (checked ? value.filter((item) => item !== index) : [...value, index])); }} />
                {result && <small className={`is-${result.match}`}>{outcome(result)}{result.note && result.match !== "skipped" ? `. ${result.note}` : ""}</small>}
                {/* The choice stays after it settles the match, so it can be changed. */}
                {result && (result.match === "ambiguous" || same[index] !== undefined) && (
                  <Select size="sm" aria-label={`Which stored task is “${row.title}”?`} placeholder="Choose the task…" disabled={busy}
                    value={same[index] === undefined ? null : same[index] || NEW_TASK}
                    options={[...lists.find((list) => list.source === source)?.tasks.filter((task) => result.candidates.some((item) => item.id === task.id) || task.id === same[index])
                      .map((task) => ({ value: task.id, label: task.title, description: [task.sourceId, task.status].filter(Boolean).join(" · ") || undefined })) ?? [], { value: NEW_TASK, label: "A new task" }]}
                    onChange={(value) => setSame({ ...same, [index]: value === NEW_TASK ? "" : value })} />
                )}
              </li>
            );
          })}
        </ul>
        <p role="status">
          {preview.loading ? "Comparing with this project…" : undecided > 0 ? `${undecided} ${undecided === 1 ? "row needs" : "rows need"} your choice of which task ${undecided === 1 ? "it is. Until then it is" : "they are. Until then they are"} left out.` : ""}
        </p>
        {current && current.missing.length > 0 && (
          <p>{current.missing.length === 1 ? `“${current.missing[0].title}” is` : `${current.missing.length} stored tasks are`} not in this version. {current.missing.length === 1 ? "It stays" : "They stay"}, marked as missing from the latest import. Memoprism doesn't assume {current.missing.length === 1 ? "it is" : "they are"} done.</p>
        )}
      </div>
    </Dialog>
  );
}
