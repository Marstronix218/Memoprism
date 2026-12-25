import { ArrowUpRight, ChevronDown, Copy, History, Pencil, Plus, Search } from "lucide-react";
import { FormEvent, ReactNode, useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { TextField } from "@/components/ui/text-field";
import { errorMessage } from "../ui";
import { DecisionWhy, EvidenceLinks, MemoryActions, relativeSeconds } from "../ProjectMemory";
import { useResource } from "../../hooks/useResource";
import { reopenableWebUrl, useNow } from "../../lib/activityDetails";
import { api } from "../../lib/api";
import { projectHref, searchHref } from "../../lib/routes";
import { displayUrl } from "../../lib/workRecap";
import { ProjectAsk, ProjectBriefPanel } from "../../pages/NowPage";
import type { ProjectContext, ProjectRecord, ProjectResource, ProjectUnderstanding, UnderstandingItem } from "../../types";
import { ContextFieldForm, SaveStatus } from "./ProjectContextTab";
import { provenanceLabel } from "./projectShared";
import { useContextField } from "./useContextField";

type ContextResource = ReturnType<typeof useResource<ProjectContext>>;

const CLAIM_LIMIT = 4;
const RESOURCE_LIMIT = 5;

function hasContent(understanding: ProjectUnderstanding): boolean {
  return Boolean(understanding.recap || understanding.narrative || understanding.objective || understanding.decisions.length
    || understanding.open.length || understanding.stale.length || understanding.progress.length || understanding.resources.length);
}

/** A list that shows its first few rows and expands in place. */
function ShowMore<T>({ items, limit, render }: { items: T[]; limit: number; render: (item: T) => ReactNode }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const hidden = items.length - limit;
  return (
    <>
      <ul id={id} className="overview-list">{(open || hidden <= 0 ? items : items.slice(0, limit)).map(render)}</ul>
      {hidden > 0 && (
        <button type="button" className="now-more" aria-expanded={open} aria-controls={id} onClick={() => setOpen((value) => !value)}>
          <ChevronDown size={14} aria-hidden="true" />{open ? "Show fewer" : `Show ${hidden} more`}
        </button>
      )}
    </>
  );
}

/** A decision or open item with its provenance and the usual corrections in place. */
function Claim({ item, onChanged, note }: { item: UnderstandingItem; onChanged: () => Promise<void>; note?: string }) {
  const meta = [item.kind === "blocker" ? "Blocker" : undefined, provenanceLabel(item.provenance, item.sourceAgentName), note].filter(Boolean).join(" · ");
  return (
    <li className="overview-claim">
      <div>
        <span title={item.reasoning && !item.reason ? `Why: ${item.reasoning}` : undefined}>{item.text}</span>
        {(item.reason || item.ruledOut) && <DecisionWhy item={item} />}
        <small>{meta}</small>
        {item.provenance === "inferred" && <EvidenceLinks sources={item.sources} />}
      </div>
      <MemoryActions item={item} onChanged={onChanged} />
    </li>
  );
}

function Section({ id, title, action, children }: { id: string; title: string; action?: ReactNode; children: ReactNode }) {
  return (
    <section className="overview-section" aria-labelledby={id}>
      <div className="overview-section-head">
        <h2 id={id}>{title}</h2>
        {action}
      </div>
      {children}
    </section>
  );
}

/**
 * Overview: ask within the project, where you left off, the objective, decisions,
 * what's still open, recent progress and the resources involved.
 */
export function ProjectOverview({ project, context }: { project: ProjectRecord; context: ContextResource }) {
  const understanding = useResource(() => api.projectUnderstanding(project.id), [project.id], `understanding:${project.id}`);
  const [briefOpen, setBriefOpen] = useState(false);
  const [revision, setRevision] = useState(0);
  const now = useNow(60_000);
  const data = understanding.data && hasContent(understanding.data) ? understanding.data : undefined;
  const corrected = async () => {
    setRevision((value) => value + 1);
    await understanding.reload();
  };
  const lastActive = data?.lastActiveAt ?? project.lastActiveAt;

  return (
    <div className="project-overview">
      <ProjectAsk projectId={project.id} name={project.name} />

      <section className="overview-section overview-leftoff" aria-labelledby="overview-leftoff-title">
        <div className="overview-section-head">
          <h2 id="overview-leftoff-title">Where you left off</h2>
          {lastActive && <small>Last active {relativeSeconds(lastActive, now)}</small>}
        </div>
        {/* Above what loads, so the buttons never move. */}
        <div className="overview-actions">
          <Button variant={briefOpen ? "secondary" : "primary"} icon={<Copy size={15} />} aria-expanded={briefOpen} onClick={() => setBriefOpen((open) => !open)}>Prepare an AI brief</Button>
          <a className="ghost-button" href={projectHref(project.id, "history")}><History size={15} aria-hidden="true" /> View history</a>
          <a className="ghost-button" href={searchHref({ projectId: project.id })}><Search size={15} aria-hidden="true" /> Search this project</a>
        </div>
        {briefOpen && <ProjectBriefPanel projectId={project.id} name={project.name} revision={revision} onClose={() => setBriefOpen(false)} />}
        {understanding.loading && !understanding.data && <p className="field-hint" role="status">Reading this project's recent work…</p>}
        {understanding.error && !understanding.data && <p className="now-error" role="alert">Couldn't load what Memoprism understands: {understanding.error} <Button variant="secondary" size="sm" onClick={() => void understanding.reload()}>Try again</Button></p>}
        {data?.recap && <p className="overview-lede">{data.recap.text}</p>}
        {data?.narrative && <p className="overview-likely"><span>Memoprism's guess:</span> {data.narrative.text}</p>}
        {data?.narrative?.at && <EvidenceLinks sources={[{ label: "that work session", at: data.narrative.at }]} />}
        {!data?.recap && !data?.narrative && understanding.data !== undefined && (
          <p className="overview-lede is-quiet">
            {project.latestHeadline ?? "Memoprism hasn't seen work for this project yet. As you work, the files, pages and decisions it notices show up here."}
          </p>
        )}
      </section>

      <ObjectiveSection project={project} context={context} inferred={data?.objective} onCorrected={corrected} />

      {data && data.decisions.length > 0 && (
        <Section id="overview-decisions" title="Recent decisions">
          <ShowMore items={data.decisions} limit={CLAIM_LIMIT} render={(item) => <Claim key={item.id} item={item} onChanged={corrected} />} />
        </Section>
      )}

      <StillOpen project={project} understanding={data} onChanged={corrected} />

      {data && data.progress.length > 0 && (
        <Section id="overview-progress" title="Recent progress">
          <ShowMore
            items={data.progress}
            limit={CLAIM_LIMIT}
            render={(item) => (
              <li key={`${item.itemId ?? item.sessionId ?? item.text}-${item.at}`} className="overview-claim">
                <div>
                  <span>{item.text}</span>
                  <small>{[relativeSeconds(item.at, now), provenanceLabel(item.provenance, item.sourceAgentName)].join(" · ")}</small>
                  {item.provenance === "inferred" && <EvidenceLinks sources={item.sources} />}
                </div>
              </li>
            )}
          />
        </Section>
      )}

      {data && data.resources.length > 0 && (
        <Section id="overview-resources" title="Resources">
          <ShowMore items={data.resources} limit={RESOURCE_LIMIT} render={(resource) => <ResourceItem key={`${resource.kind}-${resource.url ?? resource.detail ?? resource.label}`} resource={resource} now={now} />} />
        </Section>
      )}
    </div>
  );
}

function ResourceItem({ resource, now }: { resource: ProjectResource; now: Date }) {
  const [failed, setFailed] = useState(false);
  const url = reopenableWebUrl(resource.url);
  // Host and path (never the query) tell pages with the same title apart.
  const where = url ? displayUrl(url) : resource.detail;
  return (
    <li className="overview-resource">
      <div>
        {resource.kind === "file" ? <code title={resource.detail ?? resource.label}>{resource.label}</code> : <span title={resource.label}>{resource.label}</span>}
        <small title={where}>{[where, relativeSeconds(resource.lastAt, now), failed ? "Couldn't open" : undefined].filter(Boolean).join(" · ")}</small>
      </div>
      {url && (
        <button type="button" className="now-open" aria-label={`Open ${resource.label} in your browser`} onClick={() => { setFailed(false); void api.openResource(url).catch(() => setFailed(true)); }}>
          <ArrowUpRight size={15} aria-hidden="true" />
        </button>
      )}
    </li>
  );
}

/** The user's objective when set (authoritative), else Memoprism's inferred one; editing saves the user's. */
function ObjectiveSection({ project, context, inferred, onCorrected }: {
  project: ProjectRecord;
  context: ContextResource;
  inferred?: UnderstandingItem;
  onCorrected: () => Promise<void>;
}) {
  const editor = useContextField(project.id, "objective", context);
  const own = editor.saved.trim();
  return (
    <Section
      id="overview-objective"
      title="Current objective"
      action={!editor.editing && context.data && (
        <Button variant="ghost" size="sm" icon={<Pencil size={14} />} onClick={editor.start} aria-label="Edit current objective">{own ? "Edit" : "Set objective"}</Button>
      )}
    >
      {editor.editing ? (
        <ContextFieldForm editor={editor} label="Current objective" hint="When set, this replaces Memoprism's guess at the objective. Shared with AI apps that can read this project." minRows={2} />
      ) : own ? (
        <div className="overview-objective">
          <p>{own}</p>
          <small>{provenanceLabel("user_authored")}</small>
          <SaveStatus editor={editor} />
        </div>
      ) : inferred ? (
        <div className="overview-objective">
          <ul className="overview-list"><Claim item={inferred} onChanged={onCorrected} /></ul>
          <SaveStatus editor={editor} />
        </div>
      ) : (
        <p className="projects-empty">No objective yet. Set one so Memoprism and your AI apps know what you're aiming for.</p>
      )}
    </Section>
  );
}

function StillOpen({ project, understanding, onChanged }: { project: ProjectRecord; understanding?: ProjectUnderstanding; onChanged: () => Promise<void> }) {
  const [adding, setAdding] = useState(false);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const now = useNow(60_000);
  const open = understanding?.open ?? [];
  const stale = understanding?.stale ?? [];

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
      {open.length + stale.length > 0 ? (
        <ShowMore
          items={[...open.map((item): { item: UnderstandingItem; note?: string } => ({ item })), ...stale.map((item) => ({ item, note: `not seen since ${relativeSeconds(item.lastSupportedAt, now)}` }))]}
          limit={CLAIM_LIMIT}
          render={({ item, note }) => <Claim key={item.id} item={item} onChanged={onChanged} note={note} />}
        />
      ) : !adding && <p className="projects-empty">Nothing open. Add a question or blocker to keep track of it.</p>}
    </Section>
  );
}
