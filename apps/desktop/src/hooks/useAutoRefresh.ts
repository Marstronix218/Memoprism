import { useEffect, useRef } from "react";

/**
 * Calls `refresh` every `intervalMs` while the window is visible, and again
 * when the window regains focus or becomes visible. Pass `enabled: false` to
 * pause it, for example while a view that does not use the data is shown.
 */
export function useAutoRefresh(refresh: () => void, intervalMs: number, enabled = true) {
  const latest = useRef(refresh);
  latest.current = refresh;

  useEffect(() => {
    if (!enabled) return;
    const run = () => {
      if (!document.hidden) latest.current();
    };
    const timer = window.setInterval(run, intervalMs);
    window.addEventListener("focus", run);
    document.addEventListener("visibilitychange", run);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", run);
      document.removeEventListener("visibilitychange", run);
    };
  }, [intervalMs, enabled]);
}
