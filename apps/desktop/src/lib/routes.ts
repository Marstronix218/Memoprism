/* Hash routes for project workspaces: #/projects/:id and its sections. */

export const PROJECT_TABS = ["overview", "context", "history", "agents", "workflows"] as const;
export type ProjectTab = (typeof PROJECT_TABS)[number];

const PROJECT_ROUTE = /^\/projects\/([^/]+)(?:\/(context|history|agents|workflows))?$/;

export interface ProjectRoute {
  projectId: string;
  tab: ProjectTab;
}

/** The project and section a route names, or undefined for any other route. */
export function parseProjectRoute(route: string): ProjectRoute | undefined {
  const match = PROJECT_ROUTE.exec(route);
  if (!match) return undefined;
  let projectId: string;
  try {
    projectId = decodeURIComponent(match[1]);
  } catch {
    return undefined;
  }
  return { projectId, tab: (match[2] as ProjectTab | undefined) ?? "overview" };
}

/** `#/projects/:id` (Overview) or `#/projects/:id/:tab`. */
export function projectHref(projectId: string, tab: ProjectTab = "overview"): string {
  const base = `#/projects/${encodeURIComponent(projectId)}`;
  return tab === "overview" ? base : `${base}/${tab}`;
}

export function isProjectRoute(route: string): boolean {
  return PROJECT_ROUTE.test(route);
}

/* Search: #/search?q=…&project=… -------------------------------------------- */

export interface SearchRoute {
  query: string;
  /** A project id; absent means all work. */
  projectId?: string;
}

/** `#/search`, optionally with a query to run and a project to search within. */
export function searchHref({ query, projectId }: Partial<SearchRoute> = {}): string {
  const params = new URLSearchParams();
  if (query) params.set("q", query);
  if (projectId) params.set("project", projectId);
  const search = params.toString();
  return search ? `#/search?${search}` : "#/search";
}

/** The query and project a search route names, or undefined for any other route. */
export function parseSearchRoute(route: string): SearchRoute | undefined {
  const [path, search = ""] = route.split("?", 2);
  if (path !== "/search") return undefined;
  const params = new URLSearchParams(search);
  return { query: params.get("q") ?? "", projectId: params.get("project") || undefined };
}

/* Activity: #/activity?at=<ISO timestamp> ---------------------------------- */

/** `#/activity`, opened on the local day of an ISO timestamp and scrolled to the nearest row. */
export function activityHref(at: string): string {
  return `#/activity?at=${encodeURIComponent(at)}`;
}

/** The moment an activity route names, if any; undefined for any other route. */
export function parseActivityRoute(route: string): { at?: string } | undefined {
  const [path, search = ""] = route.split("?", 2);
  if (path !== "/activity") return undefined;
  return { at: new URLSearchParams(search).get("at") ?? undefined };
}

/* Unsaved-change guard ----------------------------------------------------- */

export interface NavigationGuard {
  /** Whether leaving now would lose edits. */
  dirty: () => boolean;
  /** Drops the edits once the user chose to leave. */
  discard: () => void;
}

const guards = new Set<NavigationGuard>();

/** Registers a guard the router consults before any in-app route change; returns the unregister function. */
export function registerNavigationGuard(guard: NavigationGuard): () => void {
  guards.add(guard);
  return () => { guards.delete(guard); };
}

export function hasUnsavedChanges(): boolean {
  return [...guards].some((guard) => guard.dirty());
}

export function discardUnsavedChanges() {
  guards.forEach((guard) => { if (guard.dirty()) guard.discard(); });
}
