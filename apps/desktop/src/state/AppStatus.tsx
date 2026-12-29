import { createContext, ReactNode, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { useAutoRefresh } from "../hooks/useAutoRefresh";
import { onResourceCacheClear, readGuard, useResource } from "../hooks/useResource";
import { api, PROJECT_COMMAND } from "../lib/api";
import type { ContextOverview, CaptureState, McpOverview, PauseRequest, ProjectRecord, SettingsData } from "../types";

const CONTEXT_REFRESH_MS = 30_000;
const CAPTURE_REFRESH_MS = 30_000;
const PROJECTS_REFRESH_MS = 30_000;

interface AppStatus {
  settings: ReturnType<typeof useResource<SettingsData>>;
  context: ReturnType<typeof useResource<ContextOverview>>;
  setCollectionEnabled: (enabled: boolean) => Promise<void>;
  /** Live capture state (menu bar, pauses, excluded time windows). */
  capture?: CaptureState;
  setCapturePause: (request: PauseRequest) => Promise<void>;
  refreshContext: () => Promise<void>;
  mcp: ReturnType<typeof useResource<McpOverview>>;
  /** Every project, archived and suggested included; reloads after any registry change and periodically. */
  projects: ReturnType<typeof useResource<ProjectRecord[]>>;
}

/** What a project is stays; what was seen in its activity may have been taken out. */
const withoutActivity = (projects: ProjectRecord[]) => projects.map((project) => ({ ...project, latestHeadline: undefined, suggestionReason: undefined }));

const AppStatusContext = createContext<AppStatus | undefined>(undefined);

/**
 * Shared collection and context state across pages.
 */
export function AppStatusProvider({ children }: { children: ReactNode }) {
  const settings = useResource(() => api.settings(), []);
  const mcp = useResource(() => api.mcpOverview(), []);
  const context = useResource(() => api.contextOverview(), [], "context");
  // The records stay on screen, because the open project, with what is typed in it, hangs on them.
  const projects = useResource(() => api.listProjects(true), [], undefined, { dropWithdrawn: withoutActivity });
  const { reload: reloadProjects, refresh: refreshProjects } = projects;

  useEffect(() => onResourceCacheClear((command, landed) => {
    if (landed && command && PROJECT_COMMAND.test(command)) void refreshProjects();
  }), [refreshProjects]);
  // Activity reaches projects in the background, with no command to react to.
  useAutoRefresh(() => void reloadProjects(), PROJECTS_REFRESH_MS);
  const { setData: setSettings } = settings;
  const { setData: setContext, refresh: loadContext } = context;
  const hasContext = useRef(false);
  hasContext.current = context.data !== undefined;

  const refreshContext = useCallback(async () => {
    if (!hasContext.current) return loadContext();
    const current = readGuard();
    try {
      const next = await api.contextOverview();
      if (current()) setContext(next);
    } catch {
      // Keep the last known state; the next refresh will retry.
    }
  }, [setContext, loadContext]);

  useEffect(() => {
    const interval = window.setInterval(() => void refreshContext(), CONTEXT_REFRESH_MS);
    const onFocus = () => void refreshContext();
    window.addEventListener("focus", onFocus);
    return () => {
      window.clearInterval(interval);
      window.removeEventListener("focus", onFocus);
    };
  }, [refreshContext]);

  useEffect(() => {
    let active = true;
    let stop: (() => void) | undefined;
    const refresh = () => { void mcp.reload().catch(() => undefined); };
    const interval = window.setInterval(refresh, 5_000);
    api.onMcpRequest(refresh).then((unlisten) => {
      if (active) stop = unlisten; else unlisten();
    }).catch(() => undefined);
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      stop?.();
      window.clearInterval(interval);
      window.removeEventListener("focus", refresh);
    };
  }, [mcp.reload]);

  const [capture, setCapture] = useState<CaptureState>();
  const refreshCapture = useCallback(async () => {
    try {
      setCapture(await api.captureState());
    } catch {
      // Keep the last known state; the next event or refresh will correct it.
    }
  }, []);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void refreshCapture();
    api.onCaptureState((next) => {
      if (active) setCapture(next);
    }).then((stop) => {
      if (active) unlisten = stop;
      else stop();
    }).catch(() => undefined);
    const interval = window.setInterval(() => void refreshCapture(), CAPTURE_REFRESH_MS);
    const onFocus = () => void refreshCapture();
    window.addEventListener("focus", onFocus);
    return () => {
      active = false;
      unlisten?.();
      window.clearInterval(interval);
      window.removeEventListener("focus", onFocus);
    };
  }, [refreshCapture]);

  const setCollectionEnabled = useCallback(async (enabled: boolean) => {
    const next = await api.setCollectionEnabled(enabled);
    setSettings(next);
    if (next.captureState) setCapture(next.captureState);
    else await refreshCapture();
  }, [setSettings, refreshCapture]);

  const setCapturePause = useCallback(async (request: PauseRequest) => {
    setCapture(await api.setCapturePause(request));
  }, []);

  const value = useMemo(
    () => ({ settings, context, mcp, projects, setCollectionEnabled, capture, setCapturePause, refreshContext }),
    [settings, context, mcp, projects, setCollectionEnabled, capture, setCapturePause, refreshContext],
  );
  return <AppStatusContext.Provider value={value}>{children}</AppStatusContext.Provider>;
}

export function useAppStatus(): AppStatus {
  const value = useContext(AppStatusContext);
  if (!value) throw new Error("useAppStatus must be used inside AppStatusProvider");
  return value;
}
