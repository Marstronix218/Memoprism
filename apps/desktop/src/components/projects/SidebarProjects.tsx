import { ChevronDown, Plus } from "lucide-react";
import { KeyboardEvent as ReactKeyboardEvent, useRef, useState } from "react";
import { useAppStatus } from "../../state/AppStatus";
import { parseProjectRoute, projectHref } from "../../lib/routes";
import { requestCreateProject, sidebarProjects } from "./projectShared";
import "../../pages/projects.css";

/** How many projects the sidebar lists before "View all projects". */
export const SIDEBAR_PROJECT_LIMIT = 6;
const COLLAPSED_KEY = "memoprism.sidebar-projects-collapsed";

/**
 * The sidebar's Projects group: pinned projects first, then recently active,
 * at most {@link SIDEBAR_PROJECT_LIMIT}. Arrow keys move between them.
 */
export function SidebarProjects({ route }: { route: string }) {
  const { projects } = useAppStatus();
  const [collapsed, setCollapsed] = useState(() => localStorage.getItem(COLLAPSED_KEY) === "true");
  const listRef = useRef<HTMLUListElement>(null);
  const current = parseProjectRoute(route)?.projectId;
  const all = sidebarProjects(projects.data ?? []);
  let shown = all.slice(0, SIDEBAR_PROJECT_LIMIT);
  // The open project stays visible even when it is older than the newest few.
  const open = all.find((project) => project.id === current);
  if (open && !shown.includes(open)) shown = [...shown.slice(0, SIDEBAR_PROJECT_LIMIT - 1), open];

  const hidden = all.length - shown.length;

  const toggle = () => {
    setCollapsed((value) => {
      localStorage.setItem(COLLAPSED_KEY, String(!value));
      return !value;
    });
  };

  const onKeyDown = (event: ReactKeyboardEvent<HTMLUListElement>) => {
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    const links = [...(listRef.current?.querySelectorAll<HTMLAnchorElement>("a") ?? [])];
    const index = links.indexOf(document.activeElement as HTMLAnchorElement);
    if (index < 0 || !links.length) return;
    event.preventDefault();
    const next = event.key === "Home" ? 0
      : event.key === "End" ? links.length - 1
      : (index + (event.key === "ArrowDown" ? 1 : -1) + links.length) % links.length;
    links[next].focus();
  };

  return (
    <div className="nav-group sidebar-projects">
      <div className="sidebar-projects-head">
        <button
          type="button"
          className="sidebar-projects-toggle"
          aria-expanded={!collapsed}
          aria-controls="sidebar-project-list"
          onClick={toggle}
        >
          <ChevronDown size={13} aria-hidden="true" className={collapsed ? "is-collapsed" : undefined} />
          <span>Projects</span>
        </button>
        <button type="button" className="sidebar-projects-add" aria-label="Create project" title="Create project" onClick={requestCreateProject}>
          <Plus size={15} aria-hidden="true" />
        </button>
      </div>
      {!collapsed && (
        <>
          <ul id="sidebar-project-list" className="sidebar-project-list" aria-label="Projects" onKeyDown={onKeyDown} ref={listRef}>
            {shown.map((project) => {
              const selected = project.id === current;
              return (
                <li key={project.id}>
                  <a
                    href={projectHref(project.id)}
                    className={`sidebar-project${selected ? " active" : ""}`}
                    aria-current={selected ? "page" : undefined}
                    title={project.name}
                  >
                    <span className="sidebar-project-name">{project.name}</span>
                    {project.pinned && <span className="sidebar-project-pin" aria-label="Pinned" />}
                  </a>
                </li>
              );
            })}
          </ul>
          {projects.data && !all.length && <p className="sidebar-projects-empty">No projects yet.</p>}
          <a href="#/projects" title={hidden > 0 ? `${hidden} more` : undefined} className={`sidebar-projects-all${hidden > 0 ? " has-more" : ""}${route === "/projects" ? " active" : ""}`} aria-current={route === "/projects" ? "page" : undefined}>
            View all projects{hidden > 0 && <span className="sidebar-projects-more" aria-hidden="true">{hidden} more</span>}
          </a>
        </>
      )}
    </div>
  );
}
