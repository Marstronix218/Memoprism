import { ChevronRight } from "lucide-react";
import { FormEvent, useEffect, useId, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select-clean";
import { TextField } from "@/components/ui/text-field";
import { useFocusAfterChange } from "../../../hooks/useProjectProgress";
import { api } from "../../../lib/api";
import { dayLabel, deliverableTone, previousTime, readableDuration } from "../../../lib/progressFormat";
import { offerUndo } from "../../../lib/undo";
import type { DeliverableEdit, DeliverableRow } from "../../../types";
import { errorMessage } from "../../ui";
import { Swatch } from "./TimeBar";
import "./progress.css";

/** What the project's time went into, with why Memoprism thinks so and the ways to correct it. */
export function DeliverableList({ projectId, deliverables, comparable, onChanged }: {
  projectId: string;
  deliverables: DeliverableRow[];
  comparable: boolean;
  onChanged?: () => unknown;
}) {
  const list = useRef<HTMLUListElement>(null);
  const changed = useFocusAfterChange(list, deliverables);
  if (!deliverables.length) return <p className="progress-quiet">No recorded time in this range.</p>;
  return (
    <ul ref={list} tabIndex={-1} className="deliverable-list">
      {deliverables.map((item, index) => (
        <Deliverable
          key={item.id ?? "other"}
          projectId={projectId}
          item={item}
          tone={deliverableTone(item, index)}
          others={deliverables.filter((other) => other.id !== null && other.id !== item.id)}
          comparable={comparable}
          onChanged={async () => { changed(); await onChanged?.(); }}
        />
      ))}
    </ul>
  );
}

function Deliverable({ projectId, item, tone, others, comparable, onChanged }: {
  projectId: string;
  item: DeliverableRow;
  tone: ReturnType<typeof deliverableTone>;
  others: DeliverableRow[];
  comparable: boolean;
  onChanged: () => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [editing, setEditing] = useState<"rename" | "merge">();
  const [name, setName] = useState(item.name);
  const [targetId, setTargetId] = useState(others[0]?.id ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const panelId = useId();
  const toggle = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const edited = useRef<typeof editing>(undefined);
  // Each step replaces the buttons before it, so the focus follows: to the
  // choice first, never to the button that carries it out.
  useEffect(() => {
    if (editing === "merge") panel.current?.querySelector<HTMLElement>('[role="combobox"]')?.focus();
    else if (!editing && edited.current) panel.current?.querySelector<HTMLElement>(`[data-edit="${edited.current}"]`)?.focus();
    edited.current = editing;
  }, [editing]);
  const id = item.id;
  const target = others.find((other) => other.id === targetId);

  const edit = async (change: DeliverableEdit, message: string, plainMessage: string) => {
    if (!id) return;
    setBusy(true);
    setError("");
    try {
      offerUndo(await api.editProjectDeliverable(projectId, id, change), message, onChanged, plainMessage);
      edited.current = undefined;
      setEditing(undefined);
      toggle.current?.focus({ preventScroll: true });
      await onChanged();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };
  const rename = (event: FormEvent) => {
    event.preventDefault();
    const next = name.trim();
    if (next && next !== item.name) void edit({ action: "rename", name: next }, `Renamed ${item.name} to ${next}.`, "Renamed a deliverable.");
  };

  return (
    <li>
      <div className="deliverable-row">
        <button ref={toggle} type="button" className="deliverable-name" aria-expanded={open} aria-controls={open ? panelId : undefined} onClick={() => setOpen((value) => !value)}>
          <ChevronRight size={14} aria-hidden="true" /><Swatch tone={tone} /><span>{item.name}</span>
        </button>
        {comparable && <small>{previousTime(item.previousSeconds)}</small>}
        <strong>{readableDuration(item.seconds)}</strong>
      </div>
      <div className="deliverable-facts">
        {item.change && <small>Last change: {item.change.text} <span>({item.change.sourceLabel} · {dayLabel(item.change.at)})</span></small>}
        {item.openIssue && <small>Pending: {item.openIssue.text} <span>({item.openIssue.sourceLabel} · {dayLabel(item.openIssue.at)})</span></small>}
      </div>
      {open && (
        <div ref={panel} id={panelId} className="deliverable-panel">
          {id === null
            ? <p className="progress-quiet">Time in this project that doesn't clearly belong to one deliverable. Move an entry below to assign it.</p>
            : (
              <>
                <h5>Why this is listed</h5>
                <ul className="deliverable-why">
                  {item.renamed && <li>You named it.</li>}
                  {item.why.map((reason) => <li key={reason}>{reason}</li>)}
                </ul>
                {editing === "rename" ? (
                  <form className="deliverable-form" onSubmit={rename}>
                    <TextField label="New name" autoFocus maxLength={120} value={name} onChange={(event) => setName(event.target.value)} />
                    <Button type="submit" size="sm" variant="primary" disabled={busy || !name.trim() || name.trim() === item.name} loading={busy}>Save name</Button>
                    <Button size="sm" variant="ghost" disabled={busy} onClick={() => setEditing(undefined)}>Cancel</Button>
                  </form>
                ) : editing === "merge" ? (
                  <div key="merge" className="deliverable-form">
                    <Select label={`Merge ${item.name} into`} options={others.map((other) => ({ value: other.id!, label: other.name }))} value={targetId} onChange={setTargetId} />
                    <Button size="sm" variant="primary" disabled={busy || !target} loading={busy} onClick={() => target?.id && void edit({ action: "merge", targetId: target.id }, `Merged ${item.name} into ${target.name}.`, "Merged two deliverables.")}>Merge</Button>
                    <Button size="sm" variant="ghost" disabled={busy} onClick={() => setEditing(undefined)}>Cancel</Button>
                  </div>
                ) : (
                  <div key="actions" className="deliverable-actions">
                    <Button data-edit="rename" size="sm" variant="secondary" disabled={busy} onClick={() => { setName(item.name); setEditing("rename"); }}>Rename</Button>
                    {others.length > 0 && <Button data-edit="merge" size="sm" variant="secondary" disabled={busy} onClick={() => { setTargetId(others[0].id!); setEditing("merge"); }}>Merge…</Button>}
                    <Button size="sm" variant="ghost" disabled={busy} title="Its time moves to Other project work" onClick={() => void edit({ action: "dismiss" }, `Dismissed ${item.name}. Its time is under Other project work.`, "Dismissed a deliverable. Its time is under Other project work.")}>Not a deliverable</Button>
                  </div>
                )}
              </>
            )}
          {error && <p className="error-message" role="alert">{error}</p>}
        </div>
      )}
    </li>
  );
}
