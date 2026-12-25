import { ChevronRight, Plus, Search } from "lucide-react";
import { ReactNode, useMemo, useState } from "react";
import { Button } from "@/components/ui/button";
import { TextField } from "@/components/ui/text-field";
import { MergeDialog } from "../components/projects/MergeDialog";
import { byRecency, lastActiveLabel, requestCreateProject } from "../components/projects/projectShared";
import { errorMessage, PageHeader, ResourceState, Segmented } from "../components/ui";
import { useNow } from "../lib/activityDetails";
import { api } from "../lib/api";
import { projectHref } from "../lib/routes";
import { useAppStatus } from "../state/AppStatus";
import type { ProjectRecord } from "../types";
import "./projects.css";

type Filter = "all" | "active" | "suggested" | "archived";

function matches(project: ProjectRecord, query: string): boolean {
  const terms = query.toLocaleLowerCase().split(/\s+/).filter(Boolean);
  if (!terms.length) return true;
  const haystack = [project.name, project.description, project.latestHeadline, ...project.aliases].join(" ").toLocaleLowerCase();
  return terms.every((term) => haystack.includes(term));
}

/**
 * Every project in one calm list: pinned, active, suggestions to review,
 * archived (folded), then work Memoprism couldn't place in a project.
 */
export function ProjectsPage({ unassigned }: { unassigned?: ReactNode }) {
  const { projects } = useAppStatus();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const [showArchived, setShowArchived] = useState(false);
  const [merging, setMerging] = useState<ProjectRecord>();
  const [busyId, setBusyId] = useState<string>();
  const [message, setMessage] = useState<{ tone: "ok" | "error"; text: string }>();

  const list = useMemo(() => (projects.data ?? []).filter((project) => matches(project, query)), [projects.data, query]);
  const pinned = list.filter((project) => project.status === "active" && project.pinned).sort(byRecency);
  const active = list.filter((project) => project.status === "active" && !project.pinned).sort(byRecency);
  const suggested = list.filter((project) => project.status === "suggested").sort(byRecency);
  const archived = list.filter((project) => project.status === "archived").sort((a, b) => (b.archivedAt ?? b.updatedAt) - (a.archivedAt ?? a.updatedAt));
  const show = (section: Filter) => filter === "all" || filter === section;
  const searching = query.trim().length > 0;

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
        description="Everything Memoprism keeps is organized by project. Open one to pick up where you left off, or review what Memoprism noticed."
        actions={<Button variant="primary" icon={<Plus size={16} />} onClick={requestCreateProject}>New project</Button>}
      />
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
      </div>
      {message && <p className={message.tone === "ok" ? "refresh-status" : "notice error"} role={message.tone === "ok" ? "status" : "alert"}>{message.text}</p>}

      <ResourceState {...projects}>
        {() => (
          <>
            {show("active") && pinned.length > 0 && (
              <ProjectSection id="pinned" title="Pinned">
                {pinned.map((project) => <ProjectRow key={project.id} project={project} />)}
              </ProjectSection>
            )}
            {show("active") && (
              <ProjectSection id="active" title="Active">
                {active.length
                  ? active.map((project) => <ProjectRow key={project.id} project={project} />)
                  : <p className="projects-empty">{searching ? "No active project matches." : pinned.length ? "Every active project is pinned." : "No projects yet. Create one, or add a suggestion below."}</p>}
              </ProjectSection>
            )}
            {show("suggested") && (suggested.length > 0 || filter === "suggested") && (
              <ProjectSection id="suggested" title="Suggested" detail="Work Memoprism noticed that may be a project. Nothing is shared with AI apps until you add it.">
                {suggested.length ? suggested.map((project) => (
                  <ProjectRow key={project.id} project={project} reason={project.suggestionReason}>
                    <Button size="sm" variant="secondary" disabled={busyId === project.id} onClick={() => void act(project, () => api.acceptProjectSuggestion(project.id), `Added ${project.name}.`)}>Add project</Button>
                    <Button size="sm" variant="ghost" disabled={busyId === project.id} onClick={() => setMerging(project)}>Merge with…</Button>
                    <Button size="sm" variant="ghost" disabled={busyId === project.id} onClick={() => void act(project, () => api.ignoreProjectSuggestion(project.id), `Ignored ${project.name}. Memoprism won't suggest it again.`)}>Ignore</Button>
                  </ProjectRow>
                )) : <p className="projects-empty">{searching ? "No suggested project matches." : "No suggestions right now."}</p>}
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
                      <ProjectRow key={project.id} project={project}>
                        <Button size="sm" variant="secondary" disabled={busyId === project.id} onClick={() => void act(project, () => api.setProjectStatus(project.id, "active"), `Restored ${project.name}.`)}>Restore</Button>
                      </ProjectRow>
                    )) : <p className="projects-empty">{searching ? "No archived project matches." : "Nothing archived."}</p>}
                  </ul>
                )}
              </section>
            )}
          </>
        )}
      </ResourceState>

      {filter === "all" && !searching && unassigned}

      {merging && (
        <MergeDialog
          source={merging}
          candidates={projects.data ?? []}
          onClose={() => setMerging(undefined)}
          onMerged={(target) => {
            setMessage({ tone: "ok", text: `Merged ${merging.name} into ${target.name}.` });
            setMerging(undefined);
          }}
        />
      )}
    </div>
  );
}

function ProjectSection({ id, title, detail, children }: { id: string; title: string; detail?: string; children: ReactNode }) {
  return (
    <section className="projects-section" aria-labelledby={`projects-${id}-title`}>
      <div className="projects-section-head">
        <div>
          <h2 id={`projects-${id}-title`}>{title}</h2>
          {detail && <p>{detail}</p>}
        </div>
      </div>
      <ul className="project-rows">{children}</ul>
    </section>
  );
}

/** One project: name (to its workspace), what it is, the latest thing that happened and when. */
function ProjectRow({ project, reason, children }: { project: ProjectRecord; reason?: string; children?: ReactNode }) {
  const now = useNow(60_000);
  const linkable = project.status !== "suggested";
  return (
    <li className={`project-row${children ? " has-actions" : ""}`}>
      <div className="project-row-main">
        <div className="project-row-title">
          {linkable
            ? <a href={projectHref(project.id)} title={project.name}>{project.name}</a>
            : <strong title={project.name}>{project.name}</strong>}
          <small>{lastActiveLabel(project, now)}</small>
        </div>
        {project.description && <p className="project-row-description">{project.description}</p>}
        {reason
          ? <p className="project-row-reason">{reason}</p>
          : project.latestHeadline && <p className="project-row-headline">{project.latestHeadline}</p>}
      </div>
      {children && <div className="project-row-actions">{children}</div>}
    </li>
  );
}
