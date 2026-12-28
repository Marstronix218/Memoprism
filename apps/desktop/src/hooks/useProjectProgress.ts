import { useEffect, useRef, useSyncExternalStore, type RefObject } from "react";
import { api } from "../lib/api";
import type { ProgressMode, ProgressSort } from "../lib/progressFormat";
import type { ProgressRange } from "../types";
import { useAutoRefresh } from "./useAutoRefresh";
import { onResourceCacheClear, useResource } from "./useResource";

const REFRESH_MS = 60_000;
/** A change clears the cache before and after it lands; one reload covers both. */
const SETTLE_MS = 40;

/** Recorded time and what follows from it: reloads after any stored change, on focus and every minute. */
function useProgressResource<T>(load: () => Promise<T>, key: string) {
  const resource = useResource(load, [key], key);
  const { reload } = resource;
  useEffect(() => {
    let timer: number | undefined;
    const stop = onResourceCacheClear(() => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => void reload(), SETTLE_MS);
    });
    return () => {
      window.clearTimeout(timer);
      stop();
    };
  }, [reload]);
  useAutoRefresh(() => void reload(), REFRESH_MS);
  return resource;
}

/** Every project over one range, in one request. */
export function useProjectsProgress(range: ProgressRange) {
  return useProgressResource(() => api.projectsProgress(range), `projects-progress:${range}`);
}

/** One project in full. Only for a project the user opened. */
export function useProjectProgress(projectId: string, range: ProgressRange) {
  return useProgressResource(() => api.projectProgress(projectId, range), `project-progress:${projectId}:${range}`);
}

export function useUnassignedTime(range: ProgressRange) {
  return useProgressResource(async () => ({ range, blocks: await api.unassignedTime(range) }), `unassigned-time:${range}`);
}

/* What Projects shows -------------------------------------------------------- */

export interface ProjectsView {
  range: ProgressRange;
  mode: ProgressMode;
  sort: ProgressSort;
  /** Ids of the expanded projects. */
  expanded: string[];
}

const DEFAULT_VIEW: ProjectsView = { range: "7d", mode: "workType", sort: "time", expanded: [] };
/** In memory for the app session, like Search: it survives leaving the page, not quitting. */
let view = DEFAULT_VIEW;
const listeners = new Set<() => void>();

export function updateProjectsView(patch: Partial<ProjectsView>) {
  view = { ...view, ...patch };
  listeners.forEach((listener) => listener());
}

export function resetProjectsView() {
  updateProjectsView(DEFAULT_VIEW);
}

export function useProjectsView(): ProjectsView {
  return useSyncExternalStore((listener) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  }, () => view);
}

/**
 * For a change that takes away the control it was made with. Call the returned
 * function once the change is saved: when `shown` next updates and the focus
 * went with the row, it moves to `target` instead of the top of the page.
 */
export function useFocusAfterChange(target: RefObject<HTMLElement | null>, shown: unknown): () => void {
  const armed = useRef(false);
  useEffect(() => {
    if (!armed.current) return;
    armed.current = false;
    if (!document.activeElement || document.activeElement === document.body) target.current?.focus({ preventScroll: true });
  }, [shown, target]);
  return () => { armed.current = true; };
}
