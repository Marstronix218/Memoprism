import { ChevronDown, Plus } from "lucide-react";
import { useState } from "react";
import { useAppStatus } from "../../state/AppStatus";
import { parseProjectRoute, projectHref } from "../../lib/routes";
import { byRecency, requestCreateProject } from "./projectShared";

/** How many projects the sidebar lists; All projects has the rest. */
export const SIDEBAR_PROJECT_LIMIT = 6;
const EXPANDED_KEY = "memoprism.sidebar.projects-expanded";

/**
 * What stands beside the sidebar's Projects link: a button that shows the active
 * projects under it, and one that creates a project. The list starts closed.
 */
export function SidebarProjects({ route }: { route: string }) {
  const { projects } = useAppStatus();
  const [expanded, setExpanded] = useState(() => localStorage.getItem(EXPANDED_KEY) === "true");
  const current = parseProjectRoute(route)?.projectId;
  const active = (projects.data ?? [])
    .filter((project) => project.status === "active")
    .sort((a, b) => Number(b.pinned) - Number(a.pinned) || byRecency(a, b));
  let shown = active.slice(0, SIDEBAR_PROJECT_LIMIT);
  // The open project stays in the list even when it is older than the newest few.
  const open = active.find((project) => project.id === current);
  if (open && !shown.includes(open)) shown = [...shown.slice(0, -1), open];
  const hidden = active.length - shown.length;

  const toggle = () => {
    setExpanded(!expanded);
    localStorage.setItem(EXPANDED_KEY, String(!expanded));
  };
  const label = expanded ? "Hide projects" : "Show projects";

  return (
    <>
      {active.length > 0 && (
        <button type="button" className="sidebar-projects-button sidebar-projects-toggle" aria-label={label} title={label} aria-expanded={expanded} aria-controls="sidebar-project-list" onClick={toggle}>
          <ChevronDown size={15} aria-hidden="true" />
        </button>
      )}
      <button type="button" className="sidebar-projects-button" aria-label="Create project" title="Create project" onClick={requestCreateProject}>
        <Plus size={15} aria-hidden="true" />
      </button>
      {expanded && active.length > 0 && (
        <ul id="sidebar-project-list" className="sidebar-project-list" aria-label="Active projects">
          {shown.map((project) => (
            <li key={project.id}>
              <a href={projectHref(project.id)} className={`sidebar-project${project === open ? " active" : ""}`} aria-current={project === open ? "page" : undefined} title={project.name}>
                {project.name}
              </a>
            </li>
          ))}
          {hidden > 0 && <li><a href="#/projects" className="sidebar-project sidebar-project-more" aria-label={`${hidden} more in All projects`}>{hidden} more</a></li>}
        </ul>
      )}
    </>
  );
}
