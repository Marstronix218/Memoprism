import { ChevronRight, CircleHelp, FileText, Pin, Plus, Search } from "lucide-react";
import { ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select-clean";
import { TextField } from "@/components/ui/text-field";
import { MergeDialog } from "../components/projects/MergeDialog";
import { ComparisonModes, ComparisonSummary, type Shown } from "../components/projects/progress/ProjectComparison";
import { ProjectComparisonRow, type Comparison } from "../components/projects/progress/ProjectComparisonRow";
import { ReviewQueue } from "../components/projects/progress/ReviewQueue";
import { WeeklyReviewDialog } from "../components/projects/progress/WeeklyReviewDialog";
import { ProjectMark } from "../components/projects/ProjectMark";
import { byRecency, lastActiveLabel, requestCreateProject } from "../components/projects/projectShared";
import { errorMessage, PageHeader, ResourceState, Segmented } from "../components/ui";
import { updateProjectsView, useProjectsProgress, useProjectsView } from "../hooks/useProjectProgress";
import { useNow } from "../lib/activityDetails";
import { api } from "../lib/api";
import { comparisonShown, pastOnly, periodDates, previousDates, readableDuration, REVIEW_TITLES, shownMode, type ProgressSort } from "../lib/progressFormat";
import { projectHref } from "../lib/routes";
import { useAppStatus } from "../state/AppStatus";
import type { ProjectRecord } from "../types";
import "./projects.css";
import "./home.css";

type Filter = "all" | "active" | "suggested" | "archived";

function matches(project: ProjectRecord, query: string): boolean {
  const terms = query.toLocaleLowerCase().split(/\s+/).filter(Boolean);
  if (!terms.length) return true;
  const haystack = [project.name, project.description, project.latestHeadline, ...project.aliases].join(" ").toLocaleLowerCase();
  return terms.every((term) => haystack.includes(term));
}

const SORT_OPTIONS: { value: ProgressSort; label: string }[] = [
  { value: "time", label: "Most time" },
  { value: "recent", label: "Most recent" },
];

/**
 * Every project compared over one range: where the time went, what changed and
 * where each stands. Then suggestions to review as outlined drafts, archived
 * ones (folded). Work outside any project is assigned from the total; only
 * without an active project is it grouped by topic instead.
 */
export function ProjectsPage({ unassigned }: { unassigned?: ReactNode }) {
  const { projects } = useAppStatus();
  const { range, mode: chosenMode, sort, expanded } = useProjectsView();
  const time = useProjectsProgress(range);
  const [reviewing, setReviewing] = useState(false);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const [showArchived, setShowArchived] = useState(false);
  const [merging, setMerging] = useState<{ source: ProjectRecord; targetId?: string }>();
  const [busyId, setBusyId] = useState<string>();
  const [message, setMessage] = useState<{ tone: "ok" | "error"; text: string }>();

  // Opening the page refreshes the list, except while the app's first load is still on its way.
  const { reload } = projects;
  const loadedBefore = useRef(projects.data !== undefined || projects.error !== undefined);
  useEffect(() => {
    if (loadedBefore.current) void reload();
  }, [reload]);

  const list = useMemo(() => (projects.data ?? []).filter((project) => matches(project, query)), [projects.data, query]);
  // While another range loads, the last one stays with its own dates; after a failure it doesn't.
  const latest = time.data && (time.data.period.range === range || !time.failure) ? time.data : undefined;
  const outdated = Boolean(time.failure);
  const progress = useMemo(() => (latest && outdated ? { ...latest, projects: latest.projects.map(pastOnly) } : latest), [latest, outdated]);
  const mode = shownMode(chosenMode, progress?.period.range ?? range);
  const switching = progress !== undefined && progress.period.range !== range;
  const rows = useMemo(() => new Map(progress?.projects.map((row) => [row.projectId, row])), [progress]);
  const names = useMemo(() => new Map(projects.data?.map((project) => [project.id, project.name])), [projects.data]);
  const seconds = (project: ProjectRecord) => rows.get(project.id)?.seconds ?? 0;
  const order = (a: ProjectRecord, b: ProjectRecord) => (sort === "time" ? seconds(b) - seconds(a) : 0) || byRecency(a, b);
  const pinned = list.filter((project) => project.status === "active" && project.pinned).sort(order);
  const active = list.filter((project) => project.status === "active" && !project.pinned).sort(order);
  const suggested = list.filter((project) => project.status === "suggested").sort(byRecency);
  const archived = list.filter((project) => project.status === "archived").sort((a, b) => (b.archivedAt ?? b.updatedAt) - (a.archivedAt ?? a.updatedAt));
  const show = (section: Filter) => filter === "all" || filter === section;
  const searching = query.trim().length > 0;

  const comparing = show("active");
  const visible = comparing ? [...pinned, ...active].flatMap((project) => rows.get(project.id) ?? []) : [];
  const kind = filter === "suggested" || filter === "archived" ? filter : "active";
  const covered = list.filter((project) => project.status === kind).map((project) => rows.get(project.id));
  const shown: Shown = {
    kind,
    rows: covered.length,
    of: (projects.data ?? []).filter((project) => project.status === kind).length,
    seconds: covered.reduce((sum, row) => sum + (row?.seconds ?? 0), 0),
    previousSeconds: covered.reduce((sum, row) => sum + (row?.previousSeconds ?? 0), 0),
  };
  const comparison: Comparison | undefined = progress && {
    mode,
    scale: Math.max(1, ...visible.map((row) => (mode === "compare" && progress.coverage.comparison !== "unavailable" ? Math.max(row.seconds, row.previousSeconds) : row.seconds))),
    dates: periodDates(progress.period),
    previousDates: previousDates(progress.period),
    comparable: comparisonShown(progress.coverage),
    previousKnown: progress.coverage.comparison !== "unavailable",
    outdated,
  };
  const deliverablesOf = (projectId: string) => rows.get(projectId)?.deliverables ?? [];
  const compared = (project: ProjectRecord) => (
    <ProjectComparisonRow
      key={project.id}
      project={project}
      progress={rows.get(project.id)}
      comparison={comparison}
      loading={time.loading && !time.failure}
      expanded={expanded.includes(project.id)}
      onExpand={(open) => updateProjectsView({ expanded: open ? [...expanded, project.id] : expanded.filter((id) => id !== project.id) })}
      deliverablesOf={deliverablesOf}
    />
  );

  const act = async (project: ProjectRecord, work: () => Promise<unknown>, done: string) => {
    setBusyId(project.id);
    setMessage(undefined);
    try {
      await work();
      setMessage({ tone: "ok", text: done });
    } catch (cause) {
      setMessage({ tone: "error", text: errorMessage(cause) });
    } finally {
      setBusyId(undefined);
    }
  };

  return (
    <div className="page project-page projects-page">
      <PageHeader
        eyebrow="Your work"
        title="Projects"
        description="Everything Memoprism keeps is organized by project."
        actions={(
          <>
            <Button variant="secondary" icon={<FileText size={16} />} aria-haspopup="dialog" onClick={() => setReviewing(true)}>{REVIEW_TITLES[range]}</Button>
            <Button variant="primary" icon={<Plus size={16} />} onClick={requestCreateProject}>New project</Button>
          </>
        )}
      />
      {projects.data && projects.data.length > 0 && (
        <ComparisonSummary progress={progress} shown={shown} failure={time.failure} onRetry={time.retry} deliverablesOf={deliverablesOf} />
      )}
      <div className="projects-toolbar">
        <TextField
          className="search-field"
          prefix={<Search size={16} aria-hidden="true" />}
          aria-label="Find a project"
          autoComplete="off"
          spellCheck={false}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder="Find a project"
        />
        <Segmented
          label="Show"
          value={filter}
          onChange={setFilter}
          options={[
            { value: "all", label: "All" },
            { value: "active", label: "Active" },
            { value: "suggested", label: "Suggested" },
            { value: "archived", label: "Archived" },
          ]}
        />
        {comparing && <Select className="projects-sort" aria-label="Sort projects" options={SORT_OPTIONS} value={sort} onChange={(value) => updateProjectsView({ sort: value as ProgressSort })} />}
      </div>
      {projects.data && projects.data.length > 0 && <ComparisonModes progress={progress} rows={visible} comparing={comparing && pinned.length + active.length > 0} />}
      {message && <p className={message.tone === "ok" ? "refresh-status" : "notice error"} role={message.tone === "ok" ? "status" : "alert"}>{message.text}</p>}

      <ResourceState {...projects}>
        {() => (
          <>
            {comparing && (
              <div className="compare" aria-busy={switching || undefined}>
                {/* On the first section's line. Each cell says what it is where the columns don't fit. */}
                {pinned.length + active.length > 0 && <div className="compare-columns" aria-hidden="true"><span /><span>{mode === "deliverable" ? "Project total" : "Recorded time"}</span><span>Recent work</span><span>Where it stands</span></div>}
                {pinned.length > 0 && (
                  <ProjectSection id="pinned" title="Pinned" icon={<Pin size={13} aria-hidden="true" />}>
                    <ul className="compare-rows">{pinned.map(compared)}</ul>
                  </ProjectSection>
                )}
                <ProjectSection id="active" title="Active">
                  {active.length
                    ? <ul className="compare-rows">{active.map(compared)}</ul>
                    : <p className="projects-empty">{searching ? "No active project matches." : pinned.length ? "Every active project is pinned." : "No projects yet. Create one, or add a suggestion below."}</p>}
                </ProjectSection>
                {visible.length > 0 && <p className="compare-foot">Time comes from what Memoprism recorded on this Mac. Work types and deliverables are estimates you can correct in a project's details.</p>}
              </div>
            )}
            {show("suggested") && (suggested.length > 0 || filter === "suggested") && (
              <ProjectSection id="suggested" title="Suggested" detail="Work Memoprism noticed that may be a project. Nothing is shared with AI apps until you add it.">
                {suggested.length ? (
                  <ul className="project-drafts">
                    {suggested.map((project) => {
                      const variant = project.variantOf;
                      const add = <Button size="sm" variant="secondary" disabled={busyId === project.id} onClick={() => void act(project, () => api.acceptProjectSuggestion(project.id), `Added ${project.name}.`)}>Add project</Button>;
                      return (
                        <ProjectDraft key={project.id} project={project} seconds={rows.get(project.id)?.seconds}>
                          {variant ? (
                            <>
                              <Button size="sm" variant="primary" disabled={busyId === project.id} onClick={() => setMerging({ source: project, targetId: variant.id })}>{`Merge with ${variant.name}`}</Button>
                              {add}
                            </>
                          ) : (
                            <>
                              {add}
                              <Button size="sm" variant="ghost" disabled={busyId === project.id} onClick={() => setMerging({ source: project })}>Merge with…</Button>
                            </>
                          )}
                          <Button size="sm" variant="ghost" disabled={busyId === project.id} onClick={() => void act(project, () => api.ignoreProjectSuggestion(project.id), `Ignored ${project.name}. Memoprism won't suggest it again.`)}>Ignore</Button>
                        </ProjectDraft>
                      );
                    })}
                  </ul>
                ) : <p className="projects-empty">{searching ? "No suggested project matches." : "No suggestions right now."}</p>}
              </ProjectSection>
            )}
            {show("archived") && (archived.length > 0 || filter === "archived") && (
              <section className="projects-section" aria-labelledby="projects-archived-title">
                <div className="projects-section-head">
                  <h2 id="projects-archived-title">
                    <button type="button" className="projects-disclosure" aria-expanded={showArchived || filter === "archived" || searching} aria-controls="projects-archived-list" onClick={() => setShowArchived((open) => !open)}>
                      <ChevronRight size={15} aria-hidden="true" />Archived <span className="projects-count">{archived.length}</span>
                    </button>
                  </h2>
                </div>
                {(showArchived || filter === "archived" || searching) && (
                  <ul id="projects-archived-list" className="project-rows">
                    {archived.length ? archived.map((project) => (
                      <ArchivedRow key={project.id} project={project} seconds={rows.get(project.id)?.seconds}>
                        <Button size="sm" variant="secondary" disabled={busyId === project.id} onClick={() => void act(project, () => api.setProjectStatus(project.id, "active"), `Restored ${project.name}.`)}>Restore</Button>
                      </ArchivedRow>
                    )) : <p className="projects-empty">{searching ? "No archived project matches." : "Nothing archived."}</p>}
                  </ul>
                )}
              </section>
            )}
          </>
        )}
      </ResourceState>

      {/* Below the comparison: a question is optional, the projects are what the user came for. */}
      {progress && <ReviewQueue reviews={progress.reviews} decisions={progress.decisions} projectNames={names} paused={outdated} />}
      {filter === "all" && !searching && projects.data?.every((project) => project.status !== "active") && unassigned}

      {reviewing && <WeeklyReviewDialog range={range} onClose={() => setReviewing(false)} />}
      {merging && (
        <MergeDialog
          source={merging.source}
          initialTargetId={merging.targetId}
          candidates={projects.data ?? []}
          onClose={() => setMerging(undefined)}
          onMerged={(target) => {
            setMessage({ tone: "ok", text: `Merged ${merging.source.name} into ${target.name}.` });
            setMerging(undefined);
          }}
        />
      )}
    </div>
  );
}

function ProjectSection({ id, title, icon, detail, children }: { id: string; title: string; icon?: ReactNode; detail?: string; children: ReactNode }) {
  return (
    <section className="projects-section" aria-labelledby={`projects-${id}-title`}>
      <div className="projects-section-head">
        <div>
          <h2 id={`projects-${id}-title`}>{icon}{title}</h2>
          {detail && <p>{detail}</p>}
        </div>
      </div>
      {children}
    </section>
  );
}

/** Time of a project the total leaves out, said on the project itself. */
function apart(seconds?: number): string {
  return seconds ? ` · ${readableDuration(seconds)} recorded in this range` : "";
}

/** Work that may be a project: why Memoprism thinks so, and what to do with it. */
function ProjectDraft({ project, seconds, children }: { project: ProjectRecord; seconds?: number; children: ReactNode }) {
  const now = useNow(60_000);
  const reason = project.variantOf ? `Looks like the same project as ${project.variantOf.name}.` : project.suggestionReason;
  const why = reason ?? project.latestHeadline;
  return (
    <li className="project-draft">
      <ProjectMark project={project} provisional />
      <div className="project-draft-main">
        <strong title={project.name}>{project.name}</strong>
        <small>{lastActiveLabel(project, now)}{apart(seconds)}</small>
        {project.description && <p>{project.description}</p>}
        {why && <p className="project-draft-why">{reason && <CircleHelp size={14} aria-hidden="true" />}<span>{why}</span></p>}
      </div>
      <div className="project-draft-actions">{children}</div>
    </li>
  );
}

/** An archived project, kept to a quiet row. */
function ArchivedRow({ project, seconds, children }: { project: ProjectRecord; seconds?: number; children: ReactNode }) {
  const now = useNow(60_000);
  return (
    <li className="project-row has-actions">
      <div className="project-row-main">
        <div className="project-row-title">
          <a href={projectHref(project.id)} title={project.name}>{project.name}</a>
          <small>{lastActiveLabel(project, now)}{apart(seconds)}</small>
        </div>
        {project.description && <p className="project-row-description">{project.description}</p>}
        {project.latestHeadline && <p className="project-row-headline">{project.latestHeadline}</p>}
      </div>
      <div className="project-row-actions">{children}</div>
    </li>
  );
}
