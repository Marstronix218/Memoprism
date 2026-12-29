import { FormEvent, type RefObject, useId, useLayoutEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select-clean";
import { TextField } from "@/components/ui/text-field";
import { useFocusAfterChange } from "../../../hooks/useProjectProgress";
import { api } from "../../../lib/api";
import { activities, count, dayLabel, dayRange, readableDuration, timeRange, workTypeLabel, WORK_TYPES, type WorkActivity } from "../../../lib/progressFormat";
import { activityHref } from "../../../lib/routes";
import { offerUndo } from "../../../lib/undo";
import { useAppStatus } from "../../../state/AppStatus";
import type { DeliverableRow, TimeBlock, TimeCorrection, WorkType } from "../../../types";
import { errorMessage } from "../../ui";
import "./progress.css";

const SHOWN = 5;
const UNASSIGNED = "unassigned";
/** Deliverable choices that are not one: let Memoprism decide, no deliverable, or a new name. */
const AUTOMATIC = "automatic";
const OTHER = "other";
const NEW = "new";

/**
 * The sittings behind a total, newest first. Each links to Activity and can be
 * moved to another project, deliverable or work type. Moving one never
 * changes how much time was recorded.
 */
export function RecordedWork({ projectId, blocks, deliverables, deliverablesOf, onChanged }: {
  /** null for time that belongs to no project. */
  projectId: string | null;
  blocks: TimeBlock[];
  deliverables: DeliverableRow[];
  /** Known deliverables of another project, to offer them when time moves there. */
  deliverablesOf?: (projectId: string) => DeliverableRow[];
  onChanged?: () => unknown;
}) {
  const [all, setAll] = useState(false);
  const [movingId, setMovingId] = useState<string>();
  const root = useRef<HTMLDivElement>(null);
  const changed = useFocusAfterChange(root, blocks);
  return (
    <div ref={root} tabIndex={-1} className="recorded-work" role="group" aria-label={projectId === null ? "Unassigned time" : "Recorded work"}>
      {!blocks.length && <p className="progress-quiet">{projectId === null ? "Everything recorded in this range belongs to a project." : "No recorded work in this range."}</p>}
      <ul>
        {(all ? blocks : blocks.slice(0, SHOWN)).map((block) => (
          <Sitting
            key={block.id}
            projectId={projectId}
            block={block}
            deliverablesOf={(id) => (id === projectId ? deliverables : deliverablesOf?.(id) ?? [])}
            moving={movingId === block.id}
            onMove={(open) => setMovingId(open ? block.id : undefined)}
            onChanged={async () => { changed(); await onChanged?.(); }}
          />
        ))}
      </ul>
      {blocks.length > SHOWN && <ShowAll list={root} all={all} hidden={blocks.length - SHOWN} onChange={setAll} />}
    </div>
  );
}

/** The sittings of one work type, each window or page once with all its time, longest first. */
export function WorkedOn({ projectId, blocks, deliverablesOf, onChanged }: {
  projectId: string;
  blocks: TimeBlock[];
  deliverablesOf: (projectId: string) => DeliverableRow[];
  onChanged: () => Promise<void>;
}) {
  const [all, setAll] = useState(false);
  const [movingId, setMovingId] = useState<string>();
  const root = useRef<HTMLDivElement>(null);
  const items = activities(blocks);
  return (
    <div ref={root} className="recorded-work">
      <ul>
        {(all ? items : items.slice(0, SHOWN)).map((item) => (
          <Sitting
            key={item.block.id}
            projectId={projectId}
            block={item.block}
            activity={item}
            deliverablesOf={deliverablesOf}
            moving={movingId === item.block.id}
            onMove={(open) => setMovingId(open ? item.block.id : undefined)}
            onChanged={onChanged}
          />
        ))}
      </ul>
      {items.length > SHOWN && <ShowAll list={root} all={all} hidden={items.length - SHOWN} onChange={setAll} />}
    </div>
  );
}

/** Opens and closes a long list. While open it stays in view, so closing never means scrolling to the end. */
function ShowAll({ list, all, hidden, onChange }: { list: RefObject<HTMLElement | null>; all: boolean; hidden: number; onChange: (all: boolean) => void }) {
  const wasAll = useRef(all);
  useLayoutEffect(() => {
    // The rows on screen are gone: go back to the list, not to whatever followed it.
    if (wasAll.current && !all) list.current?.scrollIntoView({ block: "nearest" });
    wasAll.current = all;
  }, [all, list]);
  return <button type="button" className="now-link recorded-toggle" aria-expanded={all} onClick={() => onChange(!all)}>{all ? "Show fewer" : `Show ${count(hidden, "more entry", "more entries")}`}</button>;
}

function Sitting({ projectId, block, activity, deliverablesOf, moving, onMove, onChanged }: {
  projectId: string | null;
  block: TimeBlock;
  /** Set when `block` stands for every sitting in one window, listed under its work type. */
  activity?: WorkActivity;
  deliverablesOf: (projectId: string) => DeliverableRow[];
  moving: boolean;
  onMove: (open: boolean) => void;
  onChanged: () => Promise<void>;
}) {
  const panelId = useId();
  const button = useRef<HTMLButtonElement>(null);
  const title = block.title || block.app;
  const about = [
    block.title ? block.app : "No window title",
    !activity && workTypeLabel(block.workType),
    projectId !== null && (block.deliverableName ?? "Other project work"),
    activity && (activity.sessions > 1 ? `${activity.sessions} sessions, ${dayRange(activity.from, block.end)}` : dayLabel(block.start)),
    block.corrected && "Corrected by you",
  ].filter(Boolean).join(" · ");
  const close = () => {
    onMove(false);
    button.current?.focus({ preventScroll: true });
  };
  return (
    <li className="sitting">
      <div className="sitting-row">
        {!activity && <time dateTime={new Date(block.start * 1000).toISOString()}><b>{dayLabel(block.start)}</b> {timeRange(block.start, block.end)}</time>}
        <div>
          <a href={activityHref(new Date(block.start * 1000).toISOString())} title="See in Activity">{title}</a>
          <small>{about}</small>
        </div>
        <strong>{readableDuration(block.seconds)}</strong>
        <Button ref={button} size="sm" variant="ghost" aria-expanded={moving} aria-controls={moving ? panelId : undefined} aria-label={`${projectId === null ? "Assign" : "Move"} ${readableDuration(block.seconds)} in ${title}`} onClick={() => onMove(!moving)}>
          {projectId === null ? "Assign" : "Move"}
        </Button>
      </div>
      {moving && <MoveForm id={panelId} projectId={projectId} block={block} deliverablesOf={deliverablesOf} onClose={close} onChanged={onChanged} />}
    </li>
  );
}

function MoveForm({ id, projectId, block, deliverablesOf, onClose, onChanged }: {
  id: string;
  projectId: string | null;
  block: TimeBlock;
  deliverablesOf: (projectId: string) => DeliverableRow[];
  onClose: () => void;
  onChanged: () => Promise<void>;
}) {
  const { projects } = useAppStatus();
  const from = projectId ?? UNASSIGNED;
  const kept = block.deliverableId ?? OTHER;
  const [project, setProject] = useState(from);
  const [deliverable, setDeliverable] = useState(projectId === null ? AUTOMATIC : kept);
  const [name, setName] = useState("");
  const [workType, setWorkType] = useState<WorkType>(block.workType);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const moved = project !== from;
  const choices = (projects.data ?? []).filter((item) => item.status === "active" || item.id === projectId);
  const known = project === UNASSIGNED ? [] : deliverablesOf(project).filter((item) => item.id !== null);
  const fixed = [
    ...(moved ? [{ value: AUTOMATIC, label: "Let Memoprism decide" }] : []),
    ...known.map((item) => ({ value: item.id!, label: item.name })),
    // The sitting's own deliverable, even when the list doesn't have it.
    ...(!moved && block.deliverableId && !known.some((item) => item.id === block.deliverableId) ? [{ value: block.deliverableId, label: block.deliverableName ?? "Current deliverable" }] : []),
    { value: OTHER, label: "Other project work" },
    { value: NEW, label: "New deliverable…" },
  ];
  const deliverableChanged = project !== UNASSIGNED && (moved ? deliverable !== AUTOMATIC : deliverable !== kept);
  const ready = (moved || deliverableChanged || workType !== block.workType) && (deliverable !== NEW || !deliverableChanged || Boolean(name.trim()));

  const pickProject = (value: string) => {
    setProject(value);
    setDeliverable(value === from ? kept : AUTOMATIC);
  };
  const save = async (event: FormEvent) => {
    event.preventDefault();
    if (!ready || busy) return;
    const correction: TimeCorrection = { eventIds: block.eventIds };
    if (moved) correction.project = { id: project === UNASSIGNED ? null : project };
    if (deliverableChanged) correction.deliverable = deliverable === NEW ? { name: name.trim() } : deliverable === OTHER ? {} : { id: deliverable };
    if (workType !== block.workType) correction.workType = workType;
    const time = readableDuration(block.seconds);
    const message = moved ? `Moved ${time} to ${project === UNASSIGNED ? "Unassigned" : choices.find((item) => item.id === project)?.name ?? "another project"}.`
      : deliverableChanged ? `Moved ${time} to ${deliverable === NEW ? name.trim() : fixed.find((item) => item.value === deliverable)?.label}.`
      : `Changed ${time} to ${workTypeLabel(workType)}.`;
    const plainMessage = moved ? `Moved ${time} to ${project === UNASSIGNED ? "Unassigned" : "another project"}.` : deliverableChanged ? `Moved ${time} to another deliverable.` : undefined;
    setBusy(true);
    setError("");
    try {
      offerUndo(await api.correctProjectTime(correction), message, onChanged, plainMessage);
      onClose();
      await onChanged();
    } catch (cause) {
      setError(errorMessage(cause));
      setBusy(false);
    }
  };

  return (
    <form id={id} className="sitting-form" aria-label={`Correct ${block.title || block.app}`} onSubmit={(event) => void save(event)}>
      <Select label="Project" options={[...choices.map((item) => ({ value: item.id, label: item.name })), { value: UNASSIGNED, label: "Unassigned" }]} value={project} onChange={pickProject} />
      {project !== UNASSIGNED && <Select label="Deliverable" options={fixed} value={deliverable} onChange={setDeliverable} />}
      <Select label="Work type" options={WORK_TYPES} value={workType} onChange={(value) => setWorkType(value as WorkType)} />
      {project !== UNASSIGNED && deliverable === NEW && <TextField label="Deliverable name" autoFocus maxLength={120} value={name} onChange={(event) => setName(event.target.value)} />}
      <div className="sitting-form-actions">
        <Button type="submit" size="sm" variant="primary" disabled={!ready || busy} loading={busy}>Save</Button>
        <Button size="sm" variant="ghost" disabled={busy} onClick={onClose}>Cancel</Button>
        <small>The recorded time stays the same.</small>
      </div>
      {error && <p className="error-message" role="alert">{error}</p>}
    </form>
  );
}
