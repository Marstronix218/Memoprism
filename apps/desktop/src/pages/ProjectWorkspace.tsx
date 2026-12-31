import { Archive, Lightbulb, MoreHorizontal, Pencil, Pin, PinOff } from "lucide-react";
import { FormEvent, KeyboardEvent as ReactKeyboardEvent, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { IconButton } from "@/components/ui/icon-button";
import { TextField } from "@/components/ui/text-field";
import { MergeDialog } from "../components/projects/MergeDialog";
import { ProjectContextTab } from "../components/projects/ProjectContextTab";
import { ProjectHistoryTab } from "../components/projects/ProjectHistoryTab";
import { ProjectAgentsTab, ProjectWorkflowsTab } from "../components/projects/ProjectLinkedTabs";
import { ProjectMark } from "../components/projects/ProjectMark";
import { ProjectOverview } from "../components/projects/ProjectOverview";
import { PROJECT_NAME_LIMIT } from "../components/projects/projectShared";
import { EmptyState, errorMessage, Modal } from "../components/ui";
import { onResourceCacheClear, useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import { PROJECT_TABS, projectHref, type ProjectTab } from "../lib/routes";
import { useAppStatus } from "../state/AppStatus";
import type { ProjectContext, ProjectRecord } from "../types";
import "./projects.css";
import "../components/projects/overview.css";

const TAB_LABELS: Record<ProjectTab, string> = {
  overview: "Overview",
  context: "About",
  history: "History",
  agents: "AI apps",
  workflows: "Workflows",
};
const DESCRIPTION_LIMIT = 280;
const withoutConfirmed = (context: ProjectContext): ProjectContext => ({ ...context, confirmedObjective: undefined });

/**
 * One project: its header (rename, describe, pin, more actions) and its
 * sections as nested routes. Sections stay mounted once opened, so switching
 * keeps their state (drafts, expanded lists, history pages).
 */
export function ProjectWorkspace({ projectId, tab }: { projectId: string; tab: ProjectTab }) {
  const { projects, settings } = useAppStatus();
  // Workflows is a Labs feature. A saved link to its tab still opens it.
  const tabs = PROJECT_TABS.filter((value) => value !== "workflows" || value === tab || settings.data?.labsEnabled);
  const listed = projects.data?.find((project) => project.id === projectId);
  // Not in the list (e.g. just created elsewhere): ask for it directly.
  const fetched = useResource(() => (listed ? Promise.resolve(listed) : api.getProject(projectId)), [projectId, Boolean(listed)]);
  const project = listed ?? fetched.data;
  // What the user wrote stays; an objective confirmed in memory goes with the memory.
  const context = useResource(() => api.projectUserContext(projectId), [projectId], undefined, { dropWithdrawn: withoutConfirmed });
  const { refresh: refreshContext } = context;
  useEffect(() => onResourceCacheClear((command, landed) => { if (landed && command === "project_memory_action") void refreshContext(); }), [refreshContext]);
  const [visited, setVisited] = useState<Set<ProjectTab>>(() => new Set([tab]));
  // A review, an import or a saved decision can change what is listed while About and History stay mounted.
  const [activityRevision, setActivityRevision] = useState(0);

  useEffect(() => {
    setVisited((current) => (current.has(tab) ? current : new Set(current).add(tab)));
  }, [tab]);

  if (!project) {
    if (fetched.error && (projects.data || !projects.loading)) {
      return (
        <div className="page project-page">
          <EmptyState title="This project isn't here" detail="It may have been deleted or merged into another project." action={<a className="now-link" href="#/projects">Open All projects</a>} />
        </div>
      );
    }
    return <div className="page project-page"><p className="field-hint" role="status">Loading project…</p></div>;
  }

  return (
    <div className="page project-page project-workspace">
      <ProjectHeader project={project} />
      <nav className="project-tabs" aria-label="Project sections">
        {tabs.map((value) => (
          <a key={value} href={projectHref(project.id, value)} aria-current={value === tab ? "page" : undefined} className={value === tab ? "active" : undefined}>
            {TAB_LABELS[value]}
          </a>
        ))}
      </nav>
      {PROJECT_TABS.filter((value) => visited.has(value)).map((value) => (
        <div key={value} className="project-tab-panel" hidden={value !== tab} aria-label={TAB_LABELS[value]} role="region">
          {value === "overview" && <ProjectOverview project={project} context={context} visible={tab === value} onActivityChange={() => setActivityRevision((revision) => revision + 1)} />}
          {value === "context" && <ProjectContextTab project={project} context={context} activityRevision={activityRevision} onImported={() => setActivityRevision((revision) => revision + 1)} />}
          {value === "history" && <ProjectHistoryTab key={activityRevision} project={project} />}
          {value === "agents" && <ProjectAgentsTab project={project} />}
          {value === "workflows" && <ProjectWorkflowsTab project={project} />}
        </div>
      ))}
    </div>
  );
}

/* Header --------------------------------------------------------------------- */

function ProjectHeader({ project }: { project: ProjectRecord }) {
  const { projects } = useAppStatus();
  const [renaming, setRenaming] = useState(false);
  const [describing, setDescribing] = useState(false);
  const [dialog, setDialog] = useState<"merge" | "delete">();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  const run = async (work: () => Promise<unknown>, done?: string) => {
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await work();
      if (done) setNotice(done);
      return true;
    } catch (cause) {
      setError(errorMessage(cause));
      return false;
    } finally {
      setBusy(false);
    }
  };

  const togglePin = () => void run(() => api.updateProject(project.id, { pinned: !project.pinned }));
  const setArchived = (archived: boolean) => void run(
    () => api.setProjectStatus(project.id, archived ? "archived" : "active"),
    archived ? `Archived ${project.name}. AI apps can't open it as a project until you restore it.` : `Restored ${project.name}.`,
  );

  return (
    <header className={`project-header is-${project.status}`}>
      <div className="project-identity">
        <ProjectMark project={project} size="lg" provisional={project.status === "suggested"} />
        <div className="project-identity-body">
          <div className="project-header-top">
            <span className="project-eyebrow">
              {project.status === "archived" ? "Archived project" : project.status === "suggested" ? "Suggested project" : "Project"}
            </span>
            <div className="project-header-actions">
              {project.status === "active" && (
                <IconButton
                  variant="ghost"
                  size="sm"
                  label={project.pinned ? "Unpin project" : "Pin project"}
                  title={project.pinned ? "Unpin" : "Pin to the top of Projects"}
                  aria-pressed={project.pinned}
                  disabled={busy}
                  icon={project.pinned ? <PinOff size={16} /> : <Pin size={16} />}
                  onClick={togglePin}
                />
              )}
              <ProjectMenu
                items={[
                  { label: "Rename", run: () => setRenaming(true) },
                  ...(project.status === "active" ? [{ label: project.pinned ? "Unpin" : "Pin", run: togglePin }] : []),
                  ...(project.status === "archived" ? [{ label: "Restore", run: () => setArchived(false) }] : project.status === "active" ? [{ label: "Archive", run: () => setArchived(true) }] : []),
                  { label: "Merge into…", run: () => setDialog("merge") },
                  { label: "Delete…", run: () => setDialog("delete"), danger: true },
                ]}
              />
            </div>
          </div>

          {renaming
            ? <InlineEdit
                label="Project name"
                initial={project.name}
                maxLength={PROJECT_NAME_LIMIT}
                required
                onCancel={() => setRenaming(false)}
                onSave={async (name) => { if (await run(() => api.updateProject(project.id, { name }))) setRenaming(false); }}
              />
            : (
              <h1 className="project-title">
                <button type="button" className="project-title-button" title="Rename" onClick={() => setRenaming(true)}>
                  <span>{project.name}</span>
                  <Pencil size={15} aria-hidden="true" className="project-title-pencil" />
                </button>
              </h1>
            )}

          {describing
            ? <InlineEdit
                label="Short description"
                initial={project.description}
                maxLength={DESCRIPTION_LIMIT}
                onCancel={() => setDescribing(false)}
                onSave={async (description) => { if (await run(() => api.updateProject(project.id, { description }))) setDescribing(false); }}
              />
            : (
              <button type="button" className={`project-description${project.description ? "" : " is-empty"}`} onClick={() => setDescribing(true)} aria-label={project.description ? `Edit description: ${project.description}` : "Add a short description"}>
                {project.description || <><Pencil size={14} aria-hidden="true" /> Add a short description</>}
              </button>
            )}

          {project.aliases.length > 0 && <p className="project-aliases">Also called {project.aliases.join(", ")}</p>}
        </div>
      </div>

      {project.status === "archived" && (
        <div className="project-banner is-archived" role="note">
          <span className="project-banner-icon" aria-hidden="true"><Archive size={17} /></span>
          <span>Archived. Memoprism keeps its history. Until you restore it, AI apps can't read what Memoprism knows about this project or report on it. Apps you allow to read all your activity can still see activity from it.</span>
          <Button size="sm" variant="secondary" disabled={busy} onClick={() => setArchived(false)}>Restore</Button>
        </div>
      )}
      {project.status === "suggested" && (
        <div className="project-banner is-suggested" role="note">
          <span className="project-banner-icon" aria-hidden="true"><Lightbulb size={17} /></span>
          <span>{project.suggestionReason ?? "Memoprism noticed this work and suggests it as a project."} It isn't shared with AI apps until you add it.</span>
          <Button size="sm" variant="secondary" disabled={busy} onClick={() => void run(() => api.acceptProjectSuggestion(project.id), `Added ${project.name}.`)}>Add project</Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => void run(async () => { await api.ignoreProjectSuggestion(project.id); window.location.hash = "#/projects"; })}>Ignore</Button>
        </div>
      )}
      {notice && <p className="refresh-status" role="status">{notice}</p>}
      {error && <p className="notice error" role="alert">{error}</p>}

      {dialog === "merge" && (
        <MergeDialog
          source={project}
          candidates={projects.data ?? []}
          onClose={() => setDialog(undefined)}
          onMerged={(target) => { setDialog(undefined); window.location.hash = projectHref(target.id); }}
        />
      )}
      {dialog === "delete" && <DeleteProjectDialog project={project} onClose={() => setDialog(undefined)} />}
    </header>
  );
}

function InlineEdit({ label, initial, maxLength, required = false, onSave, onCancel }: {
  label: string;
  initial: string;
  maxLength: number;
  required?: boolean;
  onSave: (value: string) => Promise<void>;
  onCancel: () => void;
}) {
  const [value, setValue] = useState(initial);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    const next = value.trim();
    if (required && !next) { setError("Give the project a name."); return; }
    if (next === initial.trim()) { onCancel(); return; }
    setSaving(true);
    await onSave(next);
    setSaving(false);
  };
  return (
    <form className="project-inline-edit" onSubmit={(event) => void submit(event)} onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); onCancel(); } }}>
      <TextField label={label} autoFocus maxLength={maxLength} value={value} error={error || undefined} onChange={(event) => { setValue(event.target.value); setError(""); }} />
      <Button type="submit" size="sm" variant="primary" disabled={saving} loading={saving}>Save</Button>
      <Button size="sm" variant="ghost" disabled={saving} onClick={onCancel}>Cancel</Button>
    </form>
  );
}

interface MenuItem { label: string; run: () => void; danger?: boolean }

/** "•••": a small menu button; arrow keys move, Escape closes and returns focus. */
function ProjectMenu({ items }: { items: MenuItem[] }) {
  const [open, setOpen] = useState(false);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLUListElement>(null);

  useEffect(() => {
    if (!open) return;
    menuRef.current?.querySelector<HTMLButtonElement>("button")?.focus();
    const close = (event: MouseEvent) => {
      if (!menuRef.current?.contains(event.target as Node) && !buttonRef.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", close);
    return () => document.removeEventListener("mousedown", close);
  }, [open]);

  const onKeyDown = (event: ReactKeyboardEvent<HTMLUListElement>) => {
    const buttons = [...(menuRef.current?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "Escape" || event.key === "Tab") {
      if (event.key === "Escape") event.preventDefault();
      setOpen(false);
      buttonRef.current?.focus();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      buttons[(index + (event.key === "ArrowDown" ? 1 : -1) + buttons.length) % buttons.length]?.focus();
    } else if (event.key === "Home" || event.key === "End") {
      event.preventDefault();
      buttons[event.key === "Home" ? 0 : buttons.length - 1]?.focus();
    }
  };

  return (
    <div className="project-menu">
      <button
        ref={buttonRef}
        type="button"
        className="project-menu-button"
        aria-label="More project actions"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((value) => !value)}
      >
        <MoreHorizontal size={17} aria-hidden="true" />
      </button>
      {open && (
        <ul ref={menuRef} className="project-menu-list" role="menu" aria-label="Project actions" onKeyDown={onKeyDown}>
          {items.map((item) => (
            <li key={item.label} role="none">
              <button
                type="button"
                role="menuitem"
                className={item.danger ? "is-danger" : undefined}
                onClick={() => { setOpen(false); buttonRef.current?.focus(); item.run(); }}
              >
                {item.label}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** Delete with typed confirmation: what goes, what stays, and learned memory only when ticked. */
function DeleteProjectDialog({ project, onClose }: { project: ProjectRecord; onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const [forgetLearned, setForgetLearned] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const confirmed = typed.trim() === project.name.trim();

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!confirmed) return;
    setBusy(true);
    setError("");
    try {
      await api.deleteProject(project.id, forgetLearned);
      onClose();
      window.location.hash = "#/projects";
    } catch (cause) {
      setError(errorMessage(cause));
      setBusy(false);
    }
  };

  return (
    <Modal title={`Delete “${project.name}”?`} onClose={() => { if (!busy) onClose(); }}>
      <form className="stack-form delete-project" onSubmit={(event) => void submit(event)}>
        <div className="delete-project-scope">
          <p><strong>Deleted:</strong> the project, its other names, what you wrote on its About tab, its attached resources and links, and its place in every AI app's project list.</p>
          <p><strong>Kept:</strong> your raw activity. Memoprism never deletes it here; its work sessions become unassigned and expire with the rest of your activity.</p>
        </div>
        <Checkbox
          label="Also delete what Memoprism learned about this project"
          description="Objectives, decisions, pending work and updates from AI apps. Leave unticked to keep them."
          checked={forgetLearned}
          onChange={(event) => setForgetLearned(event.target.checked)}
        />
        <TextField
          label={<>Type <strong>{project.name}</strong> to confirm</>}
          autoComplete="off"
          spellCheck={false}
          value={typed}
          onChange={(event) => setTyped(event.target.value)}
        />
        {error && <p className="error-message" role="alert">{error}</p>}
        <div className="modal-actions">
          <Button variant="secondary" disabled={busy} onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="destructive" disabled={!confirmed || busy} loading={busy}>Delete project</Button>
        </div>
      </form>
    </Modal>
  );
}
