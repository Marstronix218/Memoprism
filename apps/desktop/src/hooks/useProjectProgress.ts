import { useEffect, useRef, useSyncExternalStore, type RefObject } from "react";
import { api } from "../lib/api";
import { withdraws } from "../lib/privacyEvents";
import type { ProgressMode, ProgressSort } from "../lib/progressFormat";
import type { ProgressRange } from "../types";
import { onResourceCacheClear, useResource } from "./useResource";

const REFRESH_MS = 60_000;
/** Focus, the window showing again and a change often come together; one reload covers them. */
const SETTLE_MS = 40;

interface ProgressView {
  refresh: () => Promise<void>;
  drop: () => void;
}

/** Every mounted view of recorded time. They reload together, so the app can measure once for all of them. */
const views = new Set<ProgressView>();
let settling: number | undefined;
let stopRefreshing: (() => void) | undefined;

const refreshViews = async () => { await Promise.all([...views].map((view) => view.refresh())); };

/** Reloads after any stored change, on focus, when the window shows again and every minute. A hidden window, which a covered one is too, only follows changes. */
function startRefreshing() {
  let changed = false;
  const run = () => {
    window.clearTimeout(settling);
    settling = window.setTimeout(() => {
      if (document.hidden && !changed) return;
      changed = false;
      void refreshViews();
    }, SETTLE_MS);
  };
  const timer = window.setInterval(run, REFRESH_MS);
  window.addEventListener("focus", run);
  document.addEventListener("visibilitychange", run);
  const stopClears = onResourceCacheClear((command, landed) => {
    // Timers may stand still until the window shows again, and it must not open on what was taken out meanwhile.
    if (document.hidden && withdraws(command)) views.forEach((view) => view.drop());
    if (!landed) return;
    changed = true;
    run();
  });
  return () => {
    window.clearTimeout(settling);
    window.clearInterval(timer);
    window.removeEventListener("focus", run);
    document.removeEventListener("visibilitychange", run);
    stopClears();
  };
}

/** Recorded time and what follows from it, kept current. `retry` is for a failure: the views share its cause, so all of them try again. */
function useProgressResource<T>(load: () => Promise<T>, key: string) {
  const resource = useResource(load, [key], key, { dropWithdrawn: true });
  const { refresh, setData } = resource;
  useEffect(() => {
    const view: ProgressView = { refresh, drop: () => setData(undefined) };
    views.add(view);
    stopRefreshing ??= startRefreshing();
    return () => {
      views.delete(view);
      if (views.size) return;
      stopRefreshing?.();
      stopRefreshing = undefined;
    };
  }, [refresh, setData]);
  return { ...resource, retry: refreshViews };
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
  return useProgressResource(async () => ({ range, blocks: await api.unassignedTime(range), at: Math.floor(Date.now() / 1000) }), `unassigned-time:${range}`);
}

/**
 * A text prepared from recorded work, for a dialog. It is prepared again when
 * the choices or the stored data change, but not by the clock: the user is
 * reading it. What was prepared before something was taken out goes at once.
 */
export function usePreparedText<T>(load: () => Promise<T>, choices: unknown[]) {
  const resource = useResource(load, choices, undefined, { dropWithdrawn: true });
  const { refresh, setData } = resource;
  useEffect(() => onResourceCacheClear((command) => {
    if (withdraws(command)) setData(undefined);
    void refresh();
  }), [refresh, setData]);
  return resource;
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
