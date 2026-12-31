import {
  BookMarked, Bot, Check, ChevronRight, CircleCheck, CircleHelp, Eye, GitCompareArrows, Heart, Lightbulb, MoreHorizontal, OctagonAlert, Pin, Plus,
  Ruler, Signpost, Target, Trash2, UserCheck, X, type LucideIcon,
} from "lucide-react";
import { FormEvent, useEffect, useId, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select-clean";
import { TextField } from "@/components/ui/text-field";
import { ShowAll } from "./ShowAll";
import { errorMessage } from "./ui";
import { DetailFields } from "./PersonalFacts";
import { useKeptState } from "../hooks/useKeptState";
import { useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import { formatRelativeTime } from "../lib/format";
import { count } from "../lib/progressFormat";
import { activityHref } from "../lib/routes";
import type {
  AgentProjectReport,
  DecisionDetails,
  EvidenceSource,
  MemoryKind,
  MemoryProvenance,
  ProjectMemory,
  ProjectMemoryAction,
  ProjectMemoryItem,
  WorkThread,
} from "../types";
import "./projects/project-tabs.css";

/** Unix seconds as the relative phrase the rest of the app uses ("12 minutes ago"). */
export function relativeSeconds(seconds: number, now = new Date()): string {
  return formatRelativeTime(new Date(seconds * 1000).toISOString(), now);
}

/** Where a memory item came from, in words: Observed, Inferred, You confirmed, Reported by <agent>. */
export function provenanceWords(provenance: MemoryProvenance, agentName?: string | null): string {
  switch (provenance) {
    case "observed": return "Seen in your activity";
    case "inferred": return "Memoprism's guess";
    case "user_confirmed": return "You confirmed";
    case "agent_reported": return `Reported by ${agentName || "an AI app"}`;
  }
}

/**
 * The small mark Now shows beside a claim. Observed and confirmed items carry
 * none; only guesses and what agents reported are flagged.
 */
export function claimMark(provenance: MemoryProvenance, agentName?: string | null): string | undefined {
  if (provenance === "inferred") return "Memoprism's guess";
  if (provenance === "agent_reported") return `reported by ${agentName || "an AI app"}`;
  return undefined;
}

const OPEN_KINDS = new Set<MemoryKind>(["blocker", "open_question"]);

/** The fields every correction needs, shared by Now's understanding items and Memory's stored items. */
export interface CorrectableItem {
  id: string;
  kind: MemoryKind;
  text: string;
  status: string;
  provenance: MemoryProvenance;
  /** The user's own reason for a decision, and what they ruled out. */
  reason?: string | null;
  ruledOut?: string | null;
}

/** Why it was decided and what was ruled out: the user's words, else Memoprism's guess at why. */
export function DecisionWhy({ item }: { item: Pick<CorrectableItem, "reason" | "ruledOut"> & { reasoning?: string | null } }) {
  const why = item.reason ?? item.reasoning;
  if (!why && !item.ruledOut) return null;
  return (
    <p className="fact-details">
      {why && <span>Why: {why}</span>}
      {item.ruledOut && <span>Ruled out: {item.ruledOut}</span>}
    </p>
  );
}

/** Links that open the activity behind a guess at its time. Activity the current exclusions hide has no entry here. */
export function EvidenceLinks({ sources = [] }: { sources?: EvidenceSource[] }) {
  if (!sources.length) return null;
  return (
    <small className="evidence-links">
      Based on{" "}
      {sources.map((source, index) => (
        <span key={`${source.at}-${source.label}`}>
          {index > 0 && ", "}
          <a className="now-link" href={activityHref(new Date(source.at * 1000).toISOString())} title="See in Activity">{source.label}</a>
        </span>
      ))}
    </small>
  );
}

/**
 * Where the keyboard goes when a correction removed the control it was on: this
 * row, else the next or previous one, else the section's heading. The page never scrolls.
 */
function focusAfterCorrection(root: HTMLElement | null): () => void {
  const row = root?.closest("li");
  const headingId = row?.closest("section")?.querySelector("h2")?.id;
  const rows = [row, row?.nextElementSibling, row?.previousElementSibling];
  return () => {
    if (document.activeElement && document.activeElement !== document.body) return;
    const nearRow = rows.find((item) => item?.isConnected);
    const near = nearRow?.querySelector<HTMLElement>(".memory-more") ?? nearRow?.querySelector<HTMLElement>("a, button");
    // By id: the section may have been drawn anew.
    const heading = headingId ? document.getElementById(headingId) : null;
    if (!near && heading) heading.tabIndex = -1;
    (near ?? heading)?.focus({ preventScroll: true });
  };
}

interface MemoryDraft { form: "edit" | "change" | "explain"; text?: string; details?: DecisionDetails }

/**
 * Compact corrections for one memory item: a "more" button that reveals
 * That's right, Edit, Resolved/Reopen, Not right and Forget in place. A current
 * decision can also be changed for a new one, or be given a reason.
 * `onChanged` runs after the backend accepted the change, so the caller can refresh.
 */
export function MemoryActions({ item, onChanged, hide = [] }: {
  item: CorrectableItem;
  onChanged: (action: ProjectMemoryAction) => void | Promise<void>;
  /** Actions the caller already offers inline. */
  hide?: ProjectMemoryAction[];
}) {
  // The row goes while its list loads again. What was typed, and why a change failed, must not.
  const [draft, setDraft] = useKeptState<MemoryDraft | undefined>(`memory-draft:${item.id}`, undefined);
  const [error, setError] = useKeptState(`memory-error:${item.id}`, "");
  const restored = useRef(draft !== undefined);
  const [open, setOpen] = useState(restored.current);
  const [form, setFormState] = useState(draft?.form);
  const [busy, setBusy] = useState(false);
  const setForm = (next: MemoryDraft["form"] | undefined) => { restored.current = false; setDraft(undefined); setFormState(next); };
  const groupId = useId();
  const root = useRef<HTMLDivElement>(null);
  const short = item.text.length > 60 ? `${item.text.slice(0, 57)}…` : item.text;

  const run = async (action: ProjectMemoryAction, text?: string, details?: DecisionDetails) => {
    setBusy(true);
    setError("");
    const restoreFocus = focusAfterCorrection(root.current);
    try {
      await (details ? api.projectMemoryAction(item.id, action, text, details) : api.projectMemoryAction(item.id, action, text));
      setForm(undefined);
      setOpen(false);
      await onChanged(action);
      // The list without the item renders first.
      setTimeout(restoreFocus, 0);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  const wording = draft?.text ?? item.text;
  const submitEdit = (event: FormEvent) => {
    event.preventDefault();
    const text = wording.trim();
    if (!text || text === item.text) { setForm(undefined); return; }
    void run("edit", text);
  };

  // Items derived from the user's own notes are changed by editing the note.
  if (item.id.startsWith("note:")) {
    return (
      <div className="memory-actions">
        <a className="now-link" href="#/profile" title="This comes from your note under About you">Edit note</a>
      </div>
    );
  }

  const openKind = OPEN_KINDS.has(item.kind);
  const decision = item.kind === "decision" && item.status === "current";
  const actions: { action: ProjectMemoryAction; label: string }[] = [
    ...(item.provenance !== "user_confirmed" && item.status !== "disputed" ? [{ action: "confirm" as const, label: "That's right" }] : []),
    ...(openKind && (item.status === "open" || item.status === "stale") ? [{ action: "resolve" as const, label: "Mark resolved" }] : []),
    ...(openKind && item.status === "stale" ? [{ action: "reopen" as const, label: "Still pending" }] : []),
    ...(item.status === "resolved" || item.status === "disputed" ? [{ action: "reopen" as const, label: "Reopen" }] : []),
    ...(item.status !== "disputed" ? [{ action: "dispute" as const, label: "Not right" }] : []),
    { action: "forget" as const, label: "Forget" },
  ].filter((entry) => !hide.includes(entry.action));

  return (
    <div className="memory-actions" ref={root}>
      <button
        type="button"
        className="memory-more"
        aria-label={`Correct “${short}”`}
        title="Correct this"
        aria-expanded={open}
        aria-controls={groupId}
        onClick={() => { setOpen((value) => !value); setForm(undefined); setError(""); }}
      >
        <MoreHorizontal size={15} aria-hidden="true" />
      </button>
      {open && form === "change" && (
        <DecisionForm changing busy={busy} autoFocus={!restored.current}
          text={draft?.text ?? ""} details={draft?.details ?? { reason: "", ruledOut: "" }}
          onChange={(text, details) => setDraft({ form, text, details })}
          onSubmit={(details, text) => void run("change", text, details)} onCancel={() => setForm(undefined)} />
      )}
      {open && form === "explain" && (
        <DecisionForm busy={busy} autoFocus={!restored.current}
          details={draft?.details ?? { reason: item.reason ?? "", ruledOut: item.ruledOut ?? "" }}
          onChange={(_text, details) => setDraft({ form, details })}
          onSubmit={(details) => void run("explain", undefined, details)} onCancel={() => setForm(undefined)} />
      )}
      {open && form !== "change" && form !== "explain" && (
        form === "edit" ? (
          <form id={groupId} className="memory-edit" onSubmit={submitEdit}>
            <TextField
              size="sm"
              label="Correct the wording"
              autoFocus={!restored.current}
              required
              maxLength={300}
              value={wording}
              onChange={(event) => setDraft({ form, text: event.target.value })}
              onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); setForm(undefined); } }}
            />
            <Button type="submit" size="sm" variant="primary" disabled={busy || !wording.trim()}>Save</Button>
            <Button size="sm" variant="ghost" onClick={() => setForm(undefined)}>Cancel</Button>
          </form>
        ) : (
          <div id={groupId} className="memory-action-row" role="group" aria-label={`Corrections for “${short}”`}>
            {actions.slice(0, 1).map(({ action, label }) => (
              <button key={action} type="button" className="now-link" disabled={busy} onClick={() => void run(action)}>{label}</button>
            ))}
            {!hide.includes("edit") && <button type="button" className="now-link" disabled={busy} onClick={() => setForm("edit")}>Edit</button>}
            {decision && <button type="button" className="now-link" disabled={busy} onClick={() => setForm("explain")}>{item.reason || item.ruledOut ? "Edit why" : "Add why"}</button>}
            {decision && <button type="button" className="now-link" disabled={busy} onClick={() => setForm("change")}>Changed my mind</button>}
            {actions.slice(1).map(({ action, label }) => (
              <button key={`${action}-${label}`} type="button" className="now-link" disabled={busy} onClick={() => void run(action)}>{label}</button>
            ))}
          </div>
        )
      )}
      {error && <p className="now-error" role="alert">{error}</p>}
    </div>
  );
}

/** Why a decision was made and what was ruled out, and with `changing` the decision that replaces it. Starts from the user's own words only. */
function DecisionForm({ changing = false, text = "", details, busy, autoFocus, onChange, onSubmit, onCancel }: {
  changing?: boolean;
  text?: string;
  details: DecisionDetails;
  busy: boolean;
  autoFocus: boolean;
  onChange: (text: string, details: DecisionDetails) => void;
  onSubmit: (details: DecisionDetails, text: string) => void;
  onCancel: () => void;
}) {
  return (
    <form
      className="fact-edit has-details"
      aria-label={changing ? undefined : "Why you decided this"}
      onSubmit={(event) => {
        event.preventDefault();
        if (!changing || text.trim()) onSubmit({ reason: details.reason.trim(), ruledOut: details.ruledOut.trim() }, text.trim());
      }}
      onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); onCancel(); } }}
    >
      {changing && <TextField size="sm" label="What did you decide instead?" autoFocus={autoFocus} required maxLength={300} value={text} onChange={(event) => onChange(event.target.value, details)} />}
      <DetailFields autoFocus={autoFocus && !changing} details={details} onChange={(next) => onChange(text, next)} />
      <div className="fact-form-actions">
        <Button type="submit" size="sm" variant="primary" disabled={busy || (changing && !text.trim())}>{changing ? "Save new decision" : "Save"}</Button>
        <Button size="sm" variant="ghost" disabled={busy} onClick={onCancel}>Cancel</Button>
      </div>
    </form>
  );
}

/* Threads: the understanding's recap instead of raw counts ---------------- */

/** One line for a thread: Memoprism's observed recap when it has one, else the thread's own summary. */
export function ThreadRecapLine({ thread }: { thread: WorkThread }) {
  const project = thread.origin === "project" ? thread.id : undefined;
  const understanding = useResource(
    () => (project ? api.projectUnderstanding(project) : Promise.resolve(null)),
    [project],
    project ? `understanding:${project}` : undefined,
  );
  const data = understanding.data?.project.id === project ? understanding.data : undefined;
  return <p>{data?.recap?.text ?? thread.summary}</p>;
}

/* Memory page: Projects and agent reports --------------------------------- */

const KIND_LABELS: Record<MemoryKind, string> = {
  objective: "Objective",
  decision: "Decision",
  blocker: "Blocker",
  open_question: "Pending",
  constraint: "Constraint",
  preference: "Preference",
  completed: "Done",
  finding: "Finding",
  fact: "Fact",
};

const KIND_ICONS: Record<MemoryKind, LucideIcon> = {
  objective: Target,
  decision: Signpost,
  blocker: OctagonAlert,
  open_question: CircleHelp,
  constraint: Ruler,
  preference: Heart,
  completed: CircleCheck,
  finding: Lightbulb,
  fact: Pin,
};

const PROVENANCE_ICONS: Record<MemoryProvenance, LucideIcon> = { user_confirmed: UserCheck, agent_reported: Bot, observed: Eye, inferred: Lightbulb };

const HISTORY_STATUS: Record<string, string> = {
  historical: "Earlier objective",
  superseded: "Superseded",
  resolved: "Resolved",
  stale: "Not seen recently",
  disputed: "You said not right",
};

/** How a group is drawn: one statement, chosen / ruled out cards, icon tiles, or a dated trail. */
type MemoryForm = "statement" | "decision" | "tile" | "trail";
interface MemoryGroup { title: string; form: MemoryForm; items: ProjectMemoryItem[] }

function groupItems(items: ProjectMemoryItem[]): { groups: MemoryGroup[]; history: ProjectMemoryItem[]; retired: ProjectMemoryItem[] } {
  const take = (kinds: MemoryKind[], statuses: string[]) => items.filter((item) => !item.retired && kinds.includes(item.kind) && statuses.includes(item.status));
  const groups: MemoryGroup[] = [
    { title: "Current objective", form: "statement", items: take(["objective"], ["current"]) },
    { title: "Decisions", form: "decision", items: take(["decision"], ["current"]) },
    { title: "Pending work", form: "tile", items: take(["blocker", "open_question"], ["open"]) },
    { title: "Constraints", form: "tile", items: take(["constraint", "preference"], ["current"]) },
    // Stored by kind first: by date here, so a fresh finding isn't behind old completed work.
    { title: "Progress and findings", form: "trail", items: take(["completed", "finding", "fact"], ["recorded"]).sort((a, b) => b.lastSupportedAt - a.lastSupportedAt) },
  ];
  const shown = new Set(groups.flatMap((group) => group.items.map((item) => item.id)));
  return { groups: groups.filter((group) => group.items.length), history: items.filter((item) => !item.retired && !shown.has(item.id)), retired: items.filter((item) => item.retired) };
}

/** One registry project, for a section scoped to it: its id and every name its older records may use. */
export interface ScopedProject {
  id: string;
  name: string;
  /** Current name and aliases. */
  names: string[];
}

/**
 * What Memoprism keeps about each project, with where every item came from.
 * With `project`, only that project's memory and agent reports (a project's Context tab).
 */
export function ProjectMemorySection({ project, revision = 0 }: { project?: ScopedProject; revision?: number } = {}) {
  const memory = useResource(() => api.projectMemory(project?.id), [project?.id, revision], project ? `project-memory:${project.id}` : "project-memory");
  const reports = useResource(() => api.agentReports(), [], "agent-reports");
  const refresh = async () => {
    await Promise.all([memory.refresh(), reports.refresh()]);
  };

  if (project) {
    const keys = new Set(project.names.map((name) => name.trim().toLowerCase()));
    const scopedReports = {
      ...reports,
      data: reports.data?.filter((report) => keys.has(report.projectKey.trim().toLowerCase()) || (report.projectName !== undefined && keys.has(report.projectName.trim().toLowerCase()))),
    };
    // Scoped to one project, the backend answers with one entry or none.
    const entry = memory.data && (memory.data[0] ?? { project: { id: project.id, key: project.name.toLowerCase(), name: project.name, aliases: [] }, items: [] });
    return (
      <div className="project-memory">
        <ScopedMemory project={project} entry={entry} memory={memory} onChanged={refresh} />
        <AgentReports resource={scopedReports} onChanged={refresh} title="Updates from AI apps" />
      </div>
    );
  }

  return (
    <div className="project-memory">
      <section className="panel profile-section" aria-labelledby="project-memory-title">
        <div className="panel-header">
          <div>
            <h2 id="project-memory-title">Projects</h2>
            <p>Objectives, decisions and pending work Memoprism keeps per project. Each says where it came from; correct anything that's wrong.</p>
          </div>
        </div>
        {memory.error && <p className="notice error" role="alert">{memory.error} <Button variant="secondary" size="sm" onClick={() => void memory.reload()}>Try again</Button></p>}
        {memory.loading && !memory.data && <p className="field-hint" role="status">Loading project memory…</p>}
        {memory.data && (memory.data.length
          ? memory.data.map((entry) => <ProjectMemoryCard key={entry.project.key} entry={entry} onChanged={refresh} />)
          : <p className="field-hint">No projects yet. Name your projects above and Memoprism keeps their decisions and pending work here.</p>)}
      </section>
      <AgentReports resource={reports} onChanged={refresh} />
    </div>
  );
}

/** "What Memoprism has learned" on a project's About tab. */
function ScopedMemory({ project, entry, memory, onChanged }: {
  project: ScopedProject;
  entry: ProjectMemory | null | undefined;
  memory: Pick<ReturnType<typeof useResource<ProjectMemory[]>>, "error" | "loading" | "data" | "reload">;
  onChanged: () => Promise<void>;
}) {
  const [adding, setAdding] = useState(false);
  const [reveal, setReveal] = useKeptState<string | undefined>(`memory-reveal:${project.id}`, undefined);
  return (
    <section className="about-tab-part" aria-labelledby="project-learned-title">
      <div className="about-tab-part-head">
        <span className="about-part-icon is-local" aria-hidden="true"><BookMarked size={20} /></span>
        <div>
          <h2 id="project-learned-title">What Memoprism has learned</h2>
          <p>Objectives, decisions and pending work Memoprism keeps for this project. Each says where it came from; correct anything that's wrong.</p>
        </div>
        {entry && !adding && <AddButton name={entry.project.name} onClick={() => setAdding(true)} />}
      </div>
      {memory.error && <p className="notice error" role="alert">{memory.error} <Button variant="secondary" size="sm" onClick={() => void memory.reload()}>Try again</Button></p>}
      {memory.loading && !memory.data && <p className="field-hint" role="status">Loading project memory…</p>}
      {/* Apart from the entry, so what is typed stays while that loads again. */}
      {adding && <AddMemoryForm project={project.id} name={project.name} onDone={async (item) => { setAdding(false); if (item) { setReveal(item.id); await onChanged(); } }} />}
      {entry && (
        <article className="project-memory-card is-bare" aria-label={`${entry.project.name} memory`}>
          <MemoryBody entry={entry} adding={adding} reveal={reveal} onReveal={setReveal} onChanged={onChanged} />
        </article>
      )}
    </section>
  );
}

function AddButton({ name, onClick }: { name: string; onClick: () => void }) {
  return <Button variant="secondary" size="sm" icon={<Plus size={15} />} aria-label={`Add to ${name}`} onClick={onClick}>Add</Button>;
}

function ProjectMemoryCard({ entry, onChanged }: { entry: ProjectMemory; onChanged: () => Promise<void> }) {
  const [adding, setAdding] = useState(false);
  const [reveal, setReveal] = useKeptState<string | undefined>(`memory-reveal:${entry.project.id}`, undefined);
  const headingId = useId();
  return (
    <article className="project-memory-card" aria-labelledby={headingId}>
      <header>
        <h3 id={headingId}>{entry.project.name}</h3>
        {!adding && <AddButton name={entry.project.name} onClick={() => setAdding(true)} />}
      </header>
      {adding && <AddMemoryForm project={entry.project.id} name={entry.project.name} onDone={async (item) => { setAdding(false); if (item) { setReveal(item.id); await onChanged(); } }} />}
      <MemoryBody entry={entry} adding={adding} reveal={reveal} onReveal={setReveal} onChanged={onChanged} />
    </article>
  );
}

/** Items or reports listed before "Show more". */
const SHOWN = 5;

const ACTIVE_STATUSES = new Set(["current", "open", "recorded", "stale"]);

/** How settled a decision is, from who says so: only the user's own word is a plain "Chosen". */
export function decisionLabel(provenance: MemoryProvenance): string {
  return provenance === "user_confirmed" ? "Chosen" : provenance === "agent_reported" ? "Reported choice" : "Likely chosen";
}

interface Conflict { text?: string; kind?: MemoryKind }

/** What an item disagrees with, unless that other item is already settled. */
export function conflictOf(item: ProjectMemoryItem, items: ProjectMemoryItem[]): Conflict | undefined {
  if (item.retired || !item.conflictsWith || !ACTIVE_STATUSES.has(item.status)) return undefined;
  const other = items.find(({ id }) => id === item.conflictsWith);
  if (other?.retired) return undefined;
  return other && !ACTIVE_STATUSES.has(other.status) ? undefined : { text: other?.text, kind: other?.kind };
}

/** What to do about it. Something reported done against an open item is not a contradiction: resolving settles it. */
function conflictAdvice(item: ProjectMemoryItem, other: Conflict): string {
  return item.kind === "completed" && (other.kind === "blocker" || other.kind === "open_question")
    ? "If it's done, mark the other one resolved. If it isn't, mark this Not right."
    : "Keep the one that's right and mark the other Not right.";
}

const NONE: string[] = [];

/**
 * One group of a project's memory: folded, its first few items and any in
 * conflict, which is what Now sends people here to settle.
 */
function CappedGroup({ entry, group, reveal, onReveal, onChanged }: { entry: ProjectMemory; group: MemoryGroup; reveal?: string; onReveal: (id: string | undefined) => void; onChanged: () => Promise<void> }) {
  const root = useRef<HTMLDivElement>(null);
  // Both kept: the list goes while it loads again after a correction.
  const [all, setAll] = useKeptState(`memory-all:${entry.project.id}:${group.title}`, false);
  // Later items that stay while folded, so rows don't vanish as things are settled.
  const [held, setHeld] = useKeptState(`memory-held:${entry.project.id}:${group.title}`, NONE);
  const conflicts = new Map(group.items.map((item) => [item.id, conflictOf(item, entry.items)]));
  const unfoldable = group.items.filter((item, index) => index < SHOWN || conflicts.get(item.id));
  const folded = group.items.filter((item, index) => index < SHOWN || conflicts.get(item.id) || held.includes(item.id));
  const shown = all ? group.items : folded;
  useEffect(() => {
    const late = group.items.slice(SHOWN).filter((item) => conflicts.get(item.id) && !held.includes(item.id));
    if (late.length) setHeld([...held, ...late.map((item) => item.id)]);
    if (!group.items.some((item) => item.id === reveal)) return;
    if (!shown.some((item) => item.id === reveal)) setAll(true);
    onReveal(undefined);
  });
  const hidden = group.items.length - folded.length;
  return (
    <div className="project-memory-group capped-list" ref={root}>
      <h4>{group.title}</h4>
      <ul className={`memory-form is-${group.form}`}>
        {shown.map((item) => (
          <MemoryEntry key={item.id} item={item} form={group.form} conflict={conflicts.get(item.id)} onChanged={() => { setHeld(shown.map(({ id }) => id)); return onChanged(); }} />
        ))}
      </ul>
      {(all ? unfoldable.length < group.items.length : hidden > 0) && (
        <ShowAll list={root} all={all} more={`Show ${count(hidden, "more item")}`} onChange={(next) => { setAll(next); if (!next) setHeld(NONE); }} />
      )}
    </div>
  );
}

function MemoryBody({ entry, adding, reveal, onReveal, onChanged }: { entry: ProjectMemory; adding: boolean; reveal?: string; onReveal: (id: string | undefined) => void; onChanged: () => Promise<void> }) {
  const { groups, history, retired } = groupItems(entry.items);
  return (
    <>
      {groups.length === 0 && !adding && <p className="fact-empty">Nothing kept for this project yet.</p>}
      {groups.map((group) => <CappedGroup key={`${entry.project.id}:${group.title}`} entry={entry} group={group} reveal={reveal} onReveal={onReveal} onChanged={onChanged} />)}
      {history.length > 0 && (
        <details className="project-memory-history">
          <summary><ChevronRight size={15} aria-hidden="true" />History ({history.length})</summary>
          <ul className="memory-form is-trail">
            {/* What a correction brings back may land below the fold. */}
            {history.map((item) => <MemoryEntry key={item.id} item={item} form="trail" historical conflict={conflictOf(item, entry.items)} onChanged={() => { onReveal(item.id); return onChanged(); }} />)}
          </ul>
        </details>
      )}
      {retired.length > 0 && (
        <details className="project-memory-history">
          <summary><ChevronRight size={15} aria-hidden="true" />Earlier guesses ({retired.length})</summary>
          <p className="field-hint">Memoprism no longer makes guesses like these. They aren't shown anywhere else or shared with AI apps. Forget any you don't want kept.</p>
          <ul className="memory-form is-trail">
            {retired.map((item) => <MemoryEntry key={item.id} item={item} form="trail" onChanged={onChanged} />)}
          </ul>
        </details>
      )}
    </>
  );
}

const RETIRED_HIDE: ProjectMemoryAction[] = ["confirm", "edit", "resolve", "reopen", "dispute"];

/** Where an item came from, always in words. */
function Source({ item }: { item: ProjectMemoryItem }) {
  const Icon = PROVENANCE_ICONS[item.provenance];
  return <span className={`memory-source is-${item.provenance}`}><Icon size={14} aria-hidden="true" /><span>{provenanceWords(item.provenance, item.sourceAgentName)}</span></span>;
}

/** One stored item: what it says, where it came from, when it was last seen, and its corrections. */
function MemoryEntry({ item, form, conflict, onChanged, historical = false }: {
  item: ProjectMemoryItem;
  form: MemoryForm;
  conflict?: Conflict;
  onChanged: () => Promise<void>;
  historical?: boolean;
}) {
  const Icon = KIND_ICONS[item.kind];
  const status = historical ? (item.changedAt ? "You changed your mind; AI apps don't get it" : HISTORY_STATUS[item.status] ?? item.status) : undefined;
  const facts = (
    <small className="memory-facts">
      {form !== "decision" && form !== "statement" && <strong>{KIND_LABELS[item.kind]}</strong>}
      {status && <span className={item.status === "stale" ? "is-stale" : undefined}>{status}</span>}
      <Source item={item} />
      <span>last seen {relativeSeconds(item.lastSupportedAt)}</span>
    </small>
  );
  const evidence = item.provenance === "inferred" && (
    <EvidenceLinks sources={item.evidence.flatMap(({ label, at }) => (label && at ? [{ label, at }] : [])).slice(0, 3)} />
  );
  const conflictNote = conflict && (
    <p className="memory-conflict">
      <GitCompareArrows size={16} aria-hidden="true" />
      <span><strong>Conflicts with {conflict.text ? `“${conflict.text}”` : "another item"}.</strong> {conflictAdvice(item, conflict)}</span>
    </p>
  );
  const actions = <MemoryActions item={item} hide={item.retired ? RETIRED_HIDE : undefined} onChanged={() => onChanged()} />;
  const className = `project-memory-entry${conflict ? " is-conflict" : ""}`;

  if (form === "decision") {
    return (
      <li className={`${className} decision-card`}>
        <DecisionSides item={item} />
        {conflictNote}
        <div className="decision-foot">
          <div>{facts}{evidence}</div>
          {actions}
        </div>
      </li>
    );
  }
  return (
    <li className={`${className} kind-${item.kind}`}>
      <span className="memory-icon" aria-hidden="true"><Icon size={form === "trail" ? 15 : 18} /></span>
      <div className="memory-body">
        {form === "trail" && facts}
        <strong className="memory-text">{item.text}</strong>
        <DecisionWhy item={item} />
        {form !== "trail" && facts}
        {evidence}
        {conflictNote}
      </div>
      {actions}
    </li>
  );
}

/** What was chosen against what was ruled out, and why. Only the user's own reason is quoted. */
function DecisionSides({ item }: { item: ProjectMemoryItem }) {
  const settled = item.provenance === "user_confirmed";
  const why = item.reason ?? item.reasoning;
  return (
    <>
      <div className={`decision-sides${item.ruledOut ? " has-both" : ""}`}>
        <div className={`decision-side is-chosen${settled ? "" : " is-unconfirmed"}`}>
          <span className="decision-mark" aria-hidden="true">{settled ? <Check size={15} /> : <Signpost size={14} />}</span>
          <div><small>{decisionLabel(item.provenance)} </small><strong className="decision-text">{item.text}</strong></div>
        </div>
        {item.ruledOut && (
          <div className="decision-side is-ruled-out">
            <span className="decision-mark" aria-hidden="true"><X size={15} /></span>
            <div><small>Ruled out: </small><s className="decision-text">{item.ruledOut}</s></div>
          </div>
        )}
      </div>
      {why && <p className="decision-reason"><small>Why: </small>{item.reason ? <q>{why}</q> : why}</p>}
    </>
  );
}

const ADD_KINDS: MemoryKind[] = ["decision", "blocker", "open_question", "objective", "constraint", "preference", "completed", "finding", "fact"];

function AddMemoryForm({ project, name, onDone }: { project: string; name: string; onDone: (added?: ProjectMemoryItem) => Promise<void> | void }) {
  const [kind, setKind] = useState<MemoryKind>("decision");
  const [text, setText] = useState("");
  const [details, setDetails] = useState<DecisionDetails>({ reason: "", ruledOut: "" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!text.trim()) return;
    setBusy(true);
    setError("");
    try {
      const why = { reason: details.reason.trim(), ruledOut: details.ruledOut.trim() };
      const added = await (kind === "decision" && (why.reason || why.ruledOut)
        ? api.addProjectMemory(project, kind, text.trim(), why)
        : api.addProjectMemory(project, kind, text.trim()));
      await onDone(added);
    } catch (cause) {
      setError(errorMessage(cause));
      setBusy(false);
    }
  };
  return (
    <form className="project-memory-add" aria-label={`Add to ${name}`} onSubmit={(event) => void submit(event)}>
      <Select size="sm" label="Kind" options={ADD_KINDS.map((value) => ({ value, label: KIND_LABELS[value] }))} value={kind} onChange={(value) => setKind(value as MemoryKind)} />
      <TextField size="sm" label="What should Memoprism keep?" required autoFocus maxLength={300} value={text} onChange={(event) => setText(event.target.value)} />
      {kind === "decision" && <div className="fact-edit has-details"><DetailFields details={details} onChange={setDetails} /></div>}
      <div className="inline-actions">
        <Button variant="ghost" size="sm" onClick={() => void onDone()}>Cancel</Button>
        <Button type="submit" variant="primary" size="sm" disabled={busy || !text.trim()}>Save</Button>
      </div>
      {error && <p className="error-message" role="alert">{error}</p>}
    </form>
  );
}

const REPORT_LISTS: { key: "completed" | "decisions" | "openItems" | "resolved" | "constraints"; label: string; icon: LucideIcon }[] = [
  { key: "completed", label: "Done", icon: CircleCheck },
  { key: "decisions", label: "Decisions", icon: Signpost },
  { key: "openItems", label: "Open", icon: CircleHelp },
  { key: "resolved", label: "Resolved", icon: Check },
  { key: "constraints", label: "Constraints", icon: Ruler },
];

function AgentReports({ resource, onChanged, title = "Updates from AI apps" }: {
  resource: Pick<ReturnType<typeof useResource<AgentProjectReport[]>>, "data" | "error">;
  onChanged: () => Promise<void>;
  title?: string;
}) {
  const [busyId, setBusyId] = useState<string>();
  const [error, setError] = useState("");
  const remove = async (report: AgentProjectReport) => {
    setBusyId(report.id);
    setError("");
    try {
      await api.deleteAgentReport(report.id);
      await onChanged();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusyId(undefined);
    }
  };
  const reports = resource.data ?? [];
  const root = useRef<HTMLDivElement>(null);
  const [all, setAll] = useState(false);
  return (
    <section className="about-tab-part" aria-labelledby="agent-reports-title">
      <div className="about-tab-part-head">
        <span className="about-part-icon is-reported" aria-hidden="true"><Bot size={20} /></span>
        <div>
          <h2 id="agent-reports-title">{title}</h2>
          <p>
            Unverified. Connected AI apps you allowed to report progress sent these; Memoprism hasn't checked them against your activity,
            so what they say shows as “reported by” until you confirm it. Deleting a report also removes anything only it supported.
          </p>
        </div>
      </div>
      {resource.error && <p className="notice error" role="alert">{resource.error}</p>}
      {error && <p className="notice error" role="alert">{error}</p>}
      {resource.data && !reports.length && <p className="fact-empty">No AI app has reported on a project.</p>}
      {reports.length > 0 && (
        <div className="capped-list" ref={root}>
          <ul className="agent-reports">
            {(all ? reports : reports.slice(0, SHOWN)).map((report) => (
              <li key={report.id}>
                <header>
                  <div className="report-from">
                    <strong>{report.clientName}</strong>
                    <span className="report-unverified">Unverified</span>
                    <small>{[report.projectName ?? report.projectKey, relativeSeconds(report.receivedAt)].join(" · ")}</small>
                  </div>
                  <Button
                    variant="ghost"
                    size="sm"
                    icon={<Trash2 size={15} />}
                    disabled={busyId === report.id}
                    aria-label={`Delete report from ${report.clientName}, ${relativeSeconds(report.receivedAt)}`}
                    onClick={() => void remove(report)}
                  >
                    Delete
                  </Button>
                </header>
                {report.summary && <p className="report-summary">{report.summary}</p>}
                {REPORT_LISTS.filter(({ key }) => report[key].length).map(({ key, label, icon: Icon }) => (
                  <div key={key} className="report-list">
                    <span className="report-list-label"><Icon size={14} aria-hidden="true" />{label}: </span>
                    <ul>{report[key].map((text, index) => <li key={index}>{text}</li>)}</ul>
                  </div>
                ))}
              </li>
            ))}
          </ul>
          {reports.length > SHOWN && <ShowAll list={root} all={all} more={`Show ${count(reports.length - SHOWN, "more update")}`} onChange={setAll} />}
        </div>
      )}
    </section>
  );
}
