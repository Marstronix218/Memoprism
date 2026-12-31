import {
  AppWindow, ArrowUpRight, BookOpen, Bot, Check, ChevronDown, CircleHelp, Clock, Copy, Eye, FileText, Globe, Heart,
  History, Lightbulb, ListTodo, OctagonAlert, PenLine, Plus, Ruler, Search, Signpost, UserCheck, X, type LucideIcon,
} from "lucide-react";
import { FormEvent, ReactNode, useEffect, useId, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { TextField } from "@/components/ui/text-field";
import { errorMessage } from "../ui";
import { decisionLabel, EvidenceLinks, MemoryActions, relativeSeconds } from "../ProjectMemory";
import { useProjectProgress, useProjectsView } from "../../hooks/useProjectProgress";
import { useResource } from "../../hooks/useResource";
import { useAutoRefresh } from "../../hooks/useAutoRefresh";
import { reopenableWebUrl, useNow } from "../../lib/activityDetails";
import { api } from "../../lib/api";
import { dayLabel, dueLabel, splitOutcomes, wordKey } from "../../lib/progressFormat";
import { projectHref, searchHref } from "../../lib/routes";
import { displayUrl } from "../../lib/workRecap";
import { ProjectAsk, ProjectBriefPanel } from "../../pages/NowPage";
import type { MemoryProvenance, ProgressFact, ProgressOpenItem, ProjectContext, ProjectProgressItem, ProjectRecord, ProjectResource, ProjectUnderstanding, UnderstandingItem } from "../../types";
import { LastWork, provenanceLabel } from "./projectShared";
import { AddDecision } from "./AddDecision";
import { ImportedLists, ProjectProgress } from "./ProjectProgress";
import { ProjectDiscoveries } from "./ProjectDiscoveries";
import { ProjectSources } from "./ProjectSources";
import { Outcome } from "./progress/Outcomes";
import { ReviewQueue } from "./progress/ReviewQueue";
import { savedValue } from "./useContextField";

type ContextResource = ReturnType<typeof useResource<ProjectContext>>;

const CLAIM_LIMIT = 4;
const RESOURCE_LIMIT = 6;

const asFact = (item: ProjectProgressItem): ProgressFact => ({ text: item.text, source: item.provenance, sourceLabel: provenanceLabel(item.provenance, item.sourceAgentName), at: item.at, evidence: item.sources ?? [], itemId: item.itemId });

/** What an app reported or a tool recorded as finished, once each, newest first. It is not confirmed, so it is kept apart from what is. */
function reportedProgress(understanding: ProjectUnderstanding | undefined, outcomes: ProgressFact[], confirmed: ProgressFact[]): ProgressFact[] {
  const known = [...outcomes, ...confirmed];
  const ids = new Set(known.map((fact) => fact.itemId));
  const words = new Set(known.map((fact) => wordKey(fact.text)));
  const remembered = (understanding?.progress ?? []).filter((item) => item.itemId && item.provenance !== "inferred" && item.provenance !== "user_confirmed" && !ids.has(item.itemId) && !words.has(wordKey(item.text)));
  return [
    ...splitOutcomes(outcomes).reported,
    ...remembered.map(asFact),
  ].sort((a, b) => b.at - a.at);
}

/** A list that shows its first few items and expands in place. */
function ShowMore<T>({ items, limit, className, render }: { items: T[]; limit: number; className: string; render: (item: T) => ReactNode }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const hidden = items.length - limit;
  return (
    <>
      <ul id={id} className={className}>{(open || hidden <= 0 ? items : items.slice(0, limit)).map(render)}</ul>
      {hidden > 0 && (
        <button type="button" className="now-more" aria-expanded={open} aria-controls={id} onClick={() => setOpen((value) => !value)}>
          <ChevronDown size={14} aria-hidden="true" />{open ? "Show fewer" : `Show ${hidden} more`}
        </button>
      )}
    </>
  );
}

const SOURCE_ICONS: Record<MemoryProvenance | "user_authored", LucideIcon> = {
  user_authored: PenLine, user_confirmed: UserCheck, agent_reported: Bot, observed: Eye, inferred: Lightbulb,
};

/** Who says so: the words, with an icon. */
function Source({ provenance, agentName }: { provenance: MemoryProvenance | "user_authored"; agentName?: string }) {
  const Icon = SOURCE_ICONS[provenance];
  return <span className={`home-memo-source is-${provenance}`}><Icon size={13} aria-hidden="true" />{provenanceLabel(provenance, agentName)}</span>;
}

/** The user's reason is quoted; Memoprism's or an app's account of why is not. */
function Why({ item }: { item: UnderstandingItem }) {
  if (!item.reason && !item.reasoning) return null;
  return <p className="decision-reason"><small>Why: </small>{item.reason ? <q>{item.reason}</q> : item.reasoning}</p>;
}

/** What was chosen against what was ruled out. Constraints and preferences arrive in the same list and say what they are. */
function DecisionCard({ item, onChanged }: { item: UnderstandingItem; onChanged: () => Promise<void> }) {
  const guess = item.provenance === "inferred";
  const settled = item.provenance === "user_confirmed";
  const [label, Icon]: [string, LucideIcon] = item.kind === "fact" ? ["Note", PenLine]
    : item.kind === "constraint" ? ["Constraint", Ruler]
    : item.kind === "preference" ? ["Preference", Heart]
    : [decisionLabel(item.provenance), settled ? Check : Signpost];
  return (
    <li className={`decision-card overview-decision${guess ? " is-guess" : ""}`}>
      <div className={`decision-sides${item.ruledOut ? " has-both" : ""}`}>
        <div className={`decision-side is-chosen${settled ? "" : " is-unconfirmed"}`}>
          <span className="decision-mark" aria-hidden="true"><Icon size={15} /></span>
          <div><small>{label}</small><span className="decision-text">{item.text}</span></div>
        </div>
        {item.ruledOut && (
          <div className="decision-side is-ruled-out">
            <span className="decision-mark" aria-hidden="true"><X size={15} /></span>
            <div><small>Ruled out: </small><s className="decision-text">{item.ruledOut}</s></div>
          </div>
        )}
      </div>
      <Why item={item} />
      <div className="decision-foot">
        <div className="overview-source">
          <Source provenance={item.provenance} agentName={item.sourceAgentName} />
          {guess && <EvidenceLinks sources={item.sources} />}
        </div>
        <MemoryActions item={item} onChanged={onChanged} />
      </div>
    </li>
  );
}

/** A blocker or something pending. `note` says when it was last seen, for one that went quiet. */
function OpenItem({ item, note, onChanged }: { item: UnderstandingItem; note?: string; onChanged: () => Promise<void> }) {
  const blocker = item.kind === "blocker";
  const Icon = blocker ? OctagonAlert : CircleHelp;
  return (
    <li className={`overview-open-item${blocker ? " is-blocker" : ""}`}>
      <span className="overview-tile" aria-hidden="true"><Icon size={17} /></span>
      <div className="overview-item-body">
        <p className="overview-item-kind"><strong>{blocker ? "Blocker" : "Pending"}</strong>{note && <span>{note}</span>}</p>
        <p className="overview-item-text">{item.text}</p>
        {item.ruledOut && <p className="decision-reason"><small>Ruled out: </small>{item.ruledOut}</p>}
        <Why item={item} />
        <div className="overview-source">
          <Source provenance={item.provenance} agentName={item.sourceAgentName} />
          {item.provenance === "inferred" && <EvidenceLinks sources={item.sources} />}
        </div>
      </div>
      <MemoryActions item={item} onChanged={onChanged} />
    </li>
  );
}

const LISTED_KINDS: Record<ProgressOpenItem["kind"], string> = { blocker: "Blocker", question: "Pending", waiting: "Waiting", testing: "Testing", task: "Task" };

/** Open according to an imported list, whose own status is changed where the list lives. */
function ListedItem({ item }: { item: ProgressOpenItem }) {
  return (
    <li className="overview-open-item">
      <span className="overview-tile" aria-hidden="true"><ListTodo size={17} /></span>
      <div className="overview-item-body">
        <p className="overview-item-kind"><strong>{LISTED_KINDS[item.kind]}</strong>{item.dueOn && <span>{item.overdue ? "past its due date, " : "due "}{dueLabel(item.dueOn)}</span>}</p>
        <p className="overview-item-text">{item.text}</p>
        <div className="overview-source"><small>{item.sourceLabel} · {dayLabel(item.at)}</small></div>
      </div>
    </li>
  );
}

function SessionItem({ item, now }: { item: ProjectProgressItem; now: Date }) {
  return (
    <li className="home-memo">
      <span className="home-memo-icon" aria-hidden="true"><Clock size={16} /></span>
      <div>
        <p className="home-memo-kind">
          <strong>{relativeSeconds(item.at, now)}</strong><span aria-hidden="true"> · </span>
          <Source provenance={item.provenance} agentName={item.sourceAgentName} />
        </p>
        <p className="home-memo-text">{item.text}</p>
        {item.provenance === "inferred" && <EvidenceLinks sources={item.sources} />}
      </div>
    </li>
  );
}

function Section({ id, title, action, children }: { id: string; title: string; action?: ReactNode; children: ReactNode }) {
  return (
    <section className="home-block" aria-labelledby={id}>
      <div className="home-block-head">
        <h2 id={id}>{title}</h2>
        {action}
      </div>
      {children}
    </section>
  );
}

/**
 * Overview: ask within the project, where you left off, what the time went
 * into, the work and resources behind it, what is confirmed, what is only
 * reported, what is pending and what was decided. The last four take no room
 * while there is nothing to say. In wide windows the last two are a right column.
 */
export function ProjectOverview({ project, context, visible, onActivityChange }: {
  project: ProjectRecord;
  context: ContextResource;
  visible: boolean;
  onActivityChange: () => void;
}) {
  const understanding = useResource(() => api.projectUnderstanding(project.id), [project.id, project.name], `understanding:${project.id}`);
  const progress = useProjectProgress(project.id, useProjectsView().range);
  const { reload } = understanding;
  const wasVisible = useRef(visible);
  useEffect(() => {
    if (visible && !wasVisible.current) void reload();
    wasVisible.current = visible;
  }, [visible, reload]);
  useAutoRefresh(() => {
    if (!understanding.loading) void reload();
  }, 30_000, visible && project.status === "active");
  const [briefOpen, setBriefOpen] = useState(false);
  const [deciding, setDeciding] = useState(false);
  const decide = useRef<HTMLButtonElement>(null);
  const closeDecision = () => {
    setDeciding(false);
    decide.current?.focus();
  };
  const [revision, setRevision] = useState(0);
  const now = useNow(60_000);
  const data = understanding.data ?? undefined;
  const corrected = async () => {
    setRevision((value) => value + 1);
    await understanding.reload();
  };
  const projectChanged = async () => {
    onActivityChange();
    await corrected();
  };
  const decisionSaved = async () => {
    await projectChanged();
    // In one column the decisions are far below the form.
    setTimeout(() => document.getElementById("overview-decisions")?.closest("section")?.scrollIntoView?.({ block: "nearest" }), 0);
  };
  const loaded = understanding.data !== undefined;
  const active = project.status === "active";
  // Finished work is listed once, further down.
  const sessions = data?.progress.filter((item) => !item.itemId) ?? [];
  // Without the figures, project memory still knows what the user confirmed.
  const confirmed = progress.data?.confirmed ?? (data?.progress ?? []).filter((item) => item.itemId && item.provenance === "user_confirmed").map(asFact);
  const reported = reportedProgress(data, progress.data?.outcomes ?? [], confirmed);
  const lastActive = data?.lastActiveAt ?? project.lastActiveAt;
  // Both come from the same place; whichever is here first will do.
  const last = data?.lastArtifact ?? progress.data?.project.last;
  const objective = savedValue(context.data, "objective").trim();
  // Hold the right column until what goes in it is known, so the page doesn't change width and back.
  // A project that had none keeps its one column.
  const unknown = [understanding, progress].some((resource) => resource.loading && resource.data === undefined);
  const rail = useRef<HTMLDivElement>(null);
  const hadRail = useRef(true);
  useEffect(() => {
    if (!unknown) hadRail.current = Boolean(rail.current?.querySelector(":scope > .home-block"));
  });

  return (
    <div className="project-overview">
      <div className="overview-main">
        <ProjectAsk projectId={project.id} name={project.name} onAddDecision={active ? () => setDeciding(true) : undefined} />

        <section className="overview-leftoff" aria-labelledby="overview-leftoff-title">
          {/* Above what loads, so the buttons never move. */}
          <div className="overview-leftoff-head">
            <div>
              <h2 id="overview-leftoff-title">Where you left off</h2>
              {lastActive && <small>Last active {relativeSeconds(lastActive, now)}</small>}
            </div>
            <div className="overview-actions">
              <Button size="sm" variant={briefOpen ? "secondary" : "primary"} icon={<Copy size={15} />} aria-expanded={briefOpen} onClick={() => setBriefOpen((open) => !open)}>Prepare an AI brief</Button>
              {/* Project memory takes entries for active projects only. Pressing it again keeps what was typed. */}
              {active && <Button ref={decide} size="sm" variant="secondary" icon={<Plus size={15} />} aria-expanded={deciding} onClick={() => setDeciding(true)}>Add decision</Button>}
              <a className="overview-action" href={projectHref(project.id, "history")}><History size={15} aria-hidden="true" /> View history</a>
              <a className="overview-action" href={searchHref({ projectId: project.id })}><Search size={15} aria-hidden="true" /> Search this project</a>
            </div>
          </div>
          {active && deciding && <AddDecision projectId={project.id} onSaved={decisionSaved} onClose={closeDecision} />}
          {briefOpen && <ProjectBriefPanel projectId={project.id} name={project.name} revision={revision} onClose={() => setBriefOpen(false)} />}
          {understanding.loading && !loaded && <p className="overview-quiet" role="status">Reading this project's recent work…</p>}
          {understanding.error && <p className="now-error" role="alert">Couldn't load what Memoprism understands: {understanding.error} <Button variant="secondary" size="sm" onClick={() => void understanding.reload()}>Try again</Button></p>}
          {last ? <LastWork last={last} periodStart={progress.data?.period.start} />
            : loaded && <p className="overview-quiet">{data?.recap?.text ?? (active ? "Memoprism has no window, page or file to go back to yet. It fills in as you work on this project." : "No recent work to show.")}</p>}
          {objective && (
            <p className="overview-objective-line">
              <span title={objective}>Objective: {objective}</span>
              <a className="now-link" href={projectHref(project.id, "context")} aria-label="Edit objective">Edit</a>
            </p>
          )}
        </section>

        {/* Now's Review link leads here, so the question is near the top. */}
        {progress.data && <ReviewQueue reviews={progress.data.reviews} decisions={progress.data.decisions} paused={Boolean(progress.failure)} onChanged={corrected} />}

        <ProjectProgress project={project} progress={progress} onChanged={projectChanged} />

        <Section id="overview-work" title="Recent work and resources">
          {sessions.length > 0 && (
            <div className="overview-part">
              <h3>Recent sessions</h3>
              <ShowMore className="home-trail" items={sessions} limit={CLAIM_LIMIT} render={(item) => <SessionItem key={`${item.sessionId ?? item.text}-${item.at}`} item={item} now={now} />} />
            </div>
          )}
          {data && data.resources.length > 0 && (
            <div className="overview-part">
              <h3>Resources</h3>
              <ShowMore className="overview-resources" items={data.resources} limit={RESOURCE_LIMIT} render={(resource) => <ResourceItem key={`${resource.kind}-${resource.url ?? resource.detail ?? resource.label}`} resource={resource} now={now} />} />
            </div>
          )}
          <ImportedLists projectId={project.id} detail={progress.data} outdated={Boolean(progress.failure)} onChanged={projectChanged} />
          {active && (
            <ProjectDiscoveries project={project} data={understanding.data} refreshing={understanding.loading} onRefresh={reload} onChanged={projectChanged} />
          )}
          {visible && active && <ProjectSources projectId={project.id} data={understanding.data} onChanged={projectChanged} />}
        </Section>

        {confirmed.length > 0 && (
          <Section id="overview-confirmed" title="Confirmed progress">
            <ShowMore className="fact-lines" items={confirmed} limit={CLAIM_LIMIT} render={(fact) => <Outcome key={`${fact.at}-${fact.text}`} fact={fact} />} />
          </Section>
        )}

        {reported.length > 0 && (
          <Section id="overview-reported" title="Reported and recorded">
            <ShowMore className="fact-lines" items={reported} limit={CLAIM_LIMIT} render={(fact) => <Outcome key={`${fact.at}-${fact.text}`} fact={fact} />} />
          </Section>
        )}
      </div>

      <div ref={rail} className={`overview-rail${unknown && hadRail.current ? " is-held" : ""}`}>
        <PendingWork project={project} understanding={data} listed={progress.failure ? undefined : progress.data?.open ?? []} failed={Boolean(understanding.failure) && !loaded} onChanged={corrected} />

        {data && data.decisions.length > 0 && (
          <Section id="overview-decisions" title="Recent decisions">
            <ShowMore className="decision-cards" items={data.decisions} limit={CLAIM_LIMIT} render={(item) => <DecisionCard key={item.id} item={item} onChanged={corrected} />} />
          </Section>
        )}
      </div>
    </div>
  );
}

const RESOURCE_ICONS: Record<ProjectResource["kind"], LucideIcon> = { file: FileText, doc: BookOpen, site: Globe, window: AppWindow };

function ResourceItem({ resource, now }: { resource: ProjectResource; now: Date }) {
  const [failed, setFailed] = useState(false);
  const url = reopenableWebUrl(resource.url);
  // Host and path (never the query) tell pages with the same title apart.
  const where = url ? displayUrl(url) : resource.detail;
  const Icon = RESOURCE_ICONS[resource.kind] ?? Globe;
  return (
    <li className={`overview-resource is-${resource.kind}`}>
      <span className="overview-tile" aria-hidden="true"><Icon size={17} /></span>
      <div className="overview-item-body">
        {resource.kind === "file" ? <code>{resource.label}</code> : <span>{resource.label}</span>}
        {where && <small>{where}</small>}
        <small>{relativeSeconds(resource.lastAt, now)}{failed && <span className="overview-failed" role="alert"> · Couldn't open</span>}</small>
      </div>
      {url && (
        <button type="button" className="now-open" aria-label={`Open ${resource.label} in your browser`} title="Open in your browser" onClick={() => { setFailed(false); void api.openResource(url).catch(() => setFailed(true)); }}>
          <ArrowUpRight size={16} aria-hidden="true" />
        </button>
      )}
    </li>
  );
}

/** What is pending in project memory and in imported lists. Adding to it is always at hand; the list itself only when it has something. */
function PendingWork({ project, understanding, listed, failed, onChanged }: {
  project: ProjectRecord;
  understanding?: ProjectUnderstanding;
  /** Missing when the lists couldn't be checked, which is not the same as nothing pending. */
  listed?: ProgressOpenItem[];
  failed: boolean;
  onChanged: () => Promise<void>;
}) {
  const [adding, setAdding] = useState(false);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const add = useRef<HTMLButtonElement>(null);
  const wasAdding = useRef(false);
  useEffect(() => {
    if (!adding && wasAdding.current) add.current?.focus();
    wasAdding.current = adding;
  }, [adding]);
  const now = useNow(60_000);
  const open = understanding?.open ?? [];
  const stale = understanding?.stale ?? [];
  const remembered = [...open, ...stale];
  const known = new Set(remembered.map((item) => `item:${item.id}`));
  const words = new Set(remembered.map((item) => wordKey(item.text)));
  // Mostly unfinished tasks of an imported list, which project memory does not hold.
  // What both hold stays once, as the memory item the user can edit here.
  const more = (listed ?? []).filter((item) => ![item.id, ...item.also].some((id) => known.has(id)) && !words.has(wordKey(item.text)));

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!text.trim()) return;
    const first = remembered.length + more.length === 0;
    setBusy(true);
    setError("");
    try {
      await api.addProjectMemory(project.id, "open_question", text.trim());
      setText("");
      setAdding(false);
      await onChanged();
      // The first item can open the right column, which starts above what is on screen.
      if (first) setTimeout(() => document.getElementById("overview-pending")?.closest("section")?.scrollIntoView?.({ block: "nearest" }), 0);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      {(remembered.length + more.length > 0 || !listed || failed) && (
        <Section id="overview-pending" title="Pending work">
          {remembered.length + more.length > 0 && (
            <ShowMore
              className="overview-open-list"
              items={[
                ...open.map((item) => <OpenItem key={item.id} item={item} note={`noted ${dayLabel(item.createdAt, now)}`} onChanged={onChanged} />),
                ...more.map((item) => <ListedItem key={item.id} item={item} />),
                ...stale.map((item) => <OpenItem key={item.id} item={item} onChanged={onChanged} note={`not seen since ${relativeSeconds(item.lastSupportedAt, now)}`} />),
              ]}
              limit={CLAIM_LIMIT}
              render={(item) => item}
            />
          )}
          {failed && <p className="overview-quiet">Pending work in project memory couldn't be loaded.</p>}
          {!listed && <p className="overview-quiet">Pending work from your lists can't be checked right now.</p>}
        </Section>
      )}
      {adding ? (
        <form className="overview-add" onSubmit={(event) => void submit(event)} onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); setAdding(false); } }}>
          <TextField size="sm" label="What's pending?" autoFocus required maxLength={300} value={text} onChange={(event) => setText(event.target.value)} />
          <Button type="submit" size="sm" variant="primary" disabled={busy || !text.trim()} loading={busy}>Add</Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => setAdding(false)}>Cancel</Button>
          {error && <p className="now-error" role="alert">{error}</p>}
        </form>
      ) : <Button ref={add} className="overview-add-button" variant="ghost" size="sm" icon={<Plus size={14} />} onClick={() => setAdding(true)}>Add pending work</Button>}
    </>
  );
}
