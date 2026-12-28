import {
  AppWindow, ArrowUpRight, BookOpen, Bot, Check, ChevronDown, CircleCheck, CircleHelp, Clock, Copy, Eye, FileText, Globe, Heart,
  History, Lightbulb, ListTodo, OctagonAlert, Pencil, PenLine, Plus, Ruler, Search, Signpost, Target, UserCheck, X, type LucideIcon,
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
import { dayLabel, dueLabel } from "../../lib/progressFormat";
import { projectHref, searchHref } from "../../lib/routes";
import { displayUrl } from "../../lib/workRecap";
import { ProjectAsk, ProjectBriefPanel } from "../../pages/NowPage";
import type { MemoryProvenance, ProgressOpenItem, ProjectContext, ProjectProgressItem, ProjectRecord, ProjectResource, ProjectUnderstanding, UnderstandingItem } from "../../types";
import { ContextFieldForm, SaveStatus } from "./ProjectContextTab";
import { provenanceLabel } from "./projectShared";
import { useContextField } from "./useContextField";
import { ProjectProgress } from "./ProjectProgress";
import { ProjectDiscoveries } from "./ProjectDiscoveries";
import { ProjectSources } from "./ProjectSources";
import { ReviewQueue } from "./progress/ReviewQueue";

type ContextResource = ReturnType<typeof useResource<ProjectContext>>;

/** Whether the understanding is in, so a section never says "nothing here" before it knows. */
type LoadState = "loading" | "failed" | "ready";

const CLAIM_LIMIT = 4;
const RESOURCE_LIMIT = 6;

function hasContent(understanding: ProjectUnderstanding): boolean {
  return Boolean(understanding.recap || understanding.narrative || understanding.objective || understanding.decisions.length
    || understanding.open.length || understanding.stale.length || understanding.progress.length || understanding.resources.length);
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
  const [label, Icon]: [string, LucideIcon] = item.kind === "constraint" ? ["Constraint", Ruler]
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

/** A blocker or an open question. `note` says when it was last seen, for one that went quiet. */
function OpenItem({ item, note, onChanged }: { item: UnderstandingItem; note?: string; onChanged: () => Promise<void> }) {
  const blocker = item.kind === "blocker";
  const Icon = blocker ? OctagonAlert : CircleHelp;
  return (
    <li className={`overview-open-item${blocker ? " is-blocker" : ""}`}>
      <span className="overview-tile" aria-hidden="true"><Icon size={17} /></span>
      <div className="overview-item-body">
        <p className="overview-item-kind"><strong>{blocker ? "Blocker" : "Open question"}</strong>{note && <span>{note}</span>}</p>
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

const LISTED_KINDS: Record<ProgressOpenItem["kind"], string> = { blocker: "Blocker", question: "Open question", waiting: "Waiting", testing: "Testing", task: "Task" };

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
 * Overview: ask within the project, where you left off, the objective, decisions,
 * what's still open, time and progress, recent sessions and the resources involved.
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
  const [revision, setRevision] = useState(0);
  const now = useNow(60_000);
  const data = understanding.data && hasContent(understanding.data) ? understanding.data : undefined;
  const corrected = async () => {
    setRevision((value) => value + 1);
    await understanding.reload();
  };
  const projectChanged = async () => {
    onActivityChange();
    await corrected();
  };
  const loaded = understanding.data !== undefined;
  const state: LoadState = loaded ? "ready" : understanding.error ? "failed" : "loading";
  // Finished work is listed once, under Time and progress.
  const sessions = data?.progress.filter((item) => !item.itemId) ?? [];
  const lastActive = data?.lastActiveAt ?? project.lastActiveAt;

  return (
    <div className="project-overview">
      <ProjectAsk projectId={project.id} name={project.name} />
      {progress.data && <ReviewQueue reviews={progress.data.reviews} decisions={progress.data.decisions} paused={Boolean(progress.failure)} onChanged={corrected} />}

      <section className="overview-leftoff" aria-labelledby="overview-leftoff-title">
        {/* Above what loads, so the buttons never move. */}
        <div className="overview-leftoff-head">
          <div>
            <h2 id="overview-leftoff-title">Where you left off</h2>
            {lastActive && <small>Last active {relativeSeconds(lastActive, now)}</small>}
          </div>
          <div className="overview-actions">
            <Button size="sm" variant={briefOpen ? "secondary" : "primary"} icon={<Copy size={15} />} aria-expanded={briefOpen} onClick={() => setBriefOpen((open) => !open)}>Prepare an AI brief</Button>
            <a className="overview-action" href={projectHref(project.id, "history")}><History size={15} aria-hidden="true" /> View history</a>
            <a className="overview-action" href={searchHref({ projectId: project.id })}><Search size={15} aria-hidden="true" /> Search this project</a>
          </div>
        </div>
        {briefOpen && <ProjectBriefPanel projectId={project.id} name={project.name} revision={revision} onClose={() => setBriefOpen(false)} />}
        {understanding.loading && !understanding.data && <p className="overview-quiet" role="status">Reading this project's recent work…</p>}
        {understanding.error && <p className="now-error" role="alert">Couldn't load what Memoprism understands: {understanding.error} <Button variant="secondary" size="sm" onClick={() => void understanding.reload()}>Try again</Button></p>}
        {data?.recap && <p className="overview-latest">{data.recap.text}</p>}
        {data?.narrative && (
          <div className="overview-guess">
            <Lightbulb size={16} aria-hidden="true" />
            <div>
              <p><span>Memoprism's guess:</span> {data.narrative.text}</p>
              {data.narrative.at && <EvidenceLinks sources={[{ label: "that work session", at: data.narrative.at }]} />}
            </div>
          </div>
        )}
        {!data?.recap && !data?.narrative && loaded && (project.latestHeadline && !understanding.data
          ? <p className="overview-latest">{project.latestHeadline}</p>
          : project.status !== "active" && <p className="overview-quiet">No recent work to show.</p>
        )}
        {project.status === "active" && loaded && (
          <ProjectDiscoveries
            project={project}
            data={understanding.data}
            refreshing={understanding.loading}
            onRefresh={reload}
            onChanged={projectChanged}
          />
        )}
        {visible && project.status === "active" && <ProjectSources projectId={project.id} data={understanding.data} onChanged={projectChanged} />}
      </section>

      <ObjectiveSection project={project} context={context} inferred={data?.objective} state={state} onCorrected={corrected} />

      <div className="home-pair">
        {data && data.decisions.length > 0 && (
          <Section id="overview-decisions" title="Recent decisions">
            <ShowMore className="decision-cards" items={data.decisions} limit={CLAIM_LIMIT} render={(item) => <DecisionCard key={item.id} item={item} onChanged={corrected} />} />
          </Section>
        )}
        <StillOpen project={project} understanding={data} listed={progress.failure ? undefined : progress.data?.open ?? []} state={state} onChanged={corrected} />
      </div>

      <ProjectProgress project={project} progress={progress} onChanged={projectChanged} />

      {sessions.length > 0 && (
        <Section id="overview-sessions" title="Recent sessions">
          <ShowMore className="home-trail" items={sessions} limit={CLAIM_LIMIT} render={(item) => <SessionItem key={`${item.sessionId ?? item.text}-${item.at}`} item={item} now={now} />} />
        </Section>
      )}

      {data && data.resources.length > 0 && (
        <Section id="overview-resources" title="Resources">
          <ShowMore className="overview-resources" items={data.resources} limit={RESOURCE_LIMIT} render={(resource) => <ResourceItem key={`${resource.kind}-${resource.url ?? resource.detail ?? resource.label}`} resource={resource} now={now} />} />
        </Section>
      )}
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

/** The user's objective when set (authoritative), else Memoprism's inferred one; editing saves the user's. */
function ObjectiveSection({ project, context, inferred, state, onCorrected }: {
  project: ProjectRecord;
  context: ContextResource;
  inferred?: UnderstandingItem;
  state: LoadState;
  onCorrected: () => Promise<void>;
}) {
  const editor = useContextField(project.id, "objective", context);
  const own = editor.saved.trim();
  const shown = editor.editing ? undefined : own ? "user_authored" as const : inferred?.provenance;
  const tone = shown === "user_authored" || shown === "user_confirmed" ? "is-yours" : shown === "inferred" ? "is-guess" : shown ? "is-reported" : "is-empty";
  // The user's own objective can run to paragraphs, which large type would make a wall.
  const size = (text: string) => `overview-objective-text${text.length > 200 ? " is-long" : ""}`;
  return (
    <section className={`overview-objective ${tone}`} aria-labelledby="overview-objective">
      <span className="overview-objective-icon" aria-hidden="true"><Target size={24} /></span>
      <div className="overview-objective-body">
        <div className="overview-objective-head">
          <h2 id="overview-objective">Current objective</h2>
          {!editor.editing && context.data && (
            <Button variant="ghost" size="sm" icon={<Pencil size={14} />} onClick={editor.start} aria-label="Edit current objective">{own ? "Edit" : "Set objective"}</Button>
          )}
        </div>
        {editor.editing ? (
          <ContextFieldForm editor={editor} label="Current objective" hint="When set, this replaces Memoprism's guess at the objective. Shared with AI apps that can read this project." minRows={2} />
        ) : own ? (
          <>
            <p className={size(own)}>{own}</p>
            <div className="overview-source"><Source provenance="user_authored" /></div>
            <SaveStatus editor={editor} />
          </>
        ) : inferred ? (
          <>
            <ul>
              <li className="overview-objective-claim">
                <div className="overview-item-body">
                  <p className={size(inferred.text)}>{inferred.text}</p>
                  {inferred.ruledOut && <p className="decision-reason"><small>Ruled out: </small>{inferred.ruledOut}</p>}
                  <Why item={inferred} />
                  <div className="overview-source">
                    <Source provenance={inferred.provenance} agentName={inferred.sourceAgentName} />
                    {inferred.provenance === "inferred" && <EvidenceLinks sources={inferred.sources} />}
                  </div>
                </div>
                <MemoryActions item={inferred} onChanged={onCorrected} />
              </li>
            </ul>
            <SaveStatus editor={editor} />
          </>
        ) : (
          <p className="overview-quiet">
            {context.error && !context.data || state === "failed" ? "Couldn't load the objective."
              : !context.data || state === "loading" ? "Loading…"
              : "No objective yet. Set one so Memoprism and your AI apps know what you're aiming for."}
          </p>
        )}
      </div>
    </section>
  );
}

function StillOpen({ project, understanding, listed, state, onChanged }: { project: ProjectRecord; understanding?: ProjectUnderstanding; listed?: ProgressOpenItem[]; state: LoadState; onChanged: () => Promise<void> }) {
  const [adding, setAdding] = useState(false);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const now = useNow(60_000);
  const open = understanding?.open ?? [];
  const stale = understanding?.stale ?? [];
  const known = new Set([...open, ...stale].map((item) => `item:${item.id}`));
  // Mostly unfinished tasks of an imported list, which project memory does not hold.
  // What both hold stays once, as the memory item the user can edit here. Without
  // `listed` nobody knows whether those are still open, which the section says.
  const more = (listed ?? []).filter((item) => ![item.id, ...item.also].some((id) => known.has(id)));

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!text.trim()) return;
    setBusy(true);
    setError("");
    try {
      await api.addProjectMemory(project.id, "open_question", text.trim());
      setText("");
      setAdding(false);
      await onChanged();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Section
      id="overview-open"
      title="Still open"
      action={!adding && <Button variant="ghost" size="sm" icon={<Plus size={14} />} onClick={() => setAdding(true)} aria-label="Add an open item">Add</Button>}
    >
      {adding && (
        <form className="overview-add" onSubmit={(event) => void submit(event)} onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); setAdding(false); } }}>
          <TextField size="sm" label="What's still open?" autoFocus required maxLength={300} value={text} onChange={(event) => setText(event.target.value)} />
          <Button type="submit" size="sm" variant="primary" disabled={busy || !text.trim()} loading={busy}>Add</Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => setAdding(false)}>Cancel</Button>
          {error && <p className="now-error" role="alert">{error}</p>}
        </form>
      )}
      {open.length + stale.length + more.length > 0 ? (
        <ShowMore
          className="overview-open-list"
          items={[
            ...open.map((item) => <OpenItem key={item.id} item={item} onChanged={onChanged} />),
            ...more.map((item) => <ListedItem key={item.id} item={item} />),
            ...stale.map((item) => <OpenItem key={item.id} item={item} onChanged={onChanged} note={`not seen since ${relativeSeconds(item.lastSupportedAt, now)}`} />),
          ]}
          limit={CLAIM_LIMIT}
          render={(item) => item}
        />
      ) : !adding && listed && (state === "ready"
        ? <p className="overview-empty"><CircleCheck size={17} aria-hidden="true" />Nothing open. Add a question or blocker to keep track of it.</p>
        : <p className="overview-empty">{state === "failed" ? "Couldn't load open items." : "Loading…"}</p>
      )}
      {!listed && <p className="overview-quiet">Open tasks from your lists can't be checked right now.</p>}
    </Section>
  );
}
