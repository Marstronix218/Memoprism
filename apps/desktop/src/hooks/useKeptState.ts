import { useCallback, useEffect, useRef, useState } from "react";
import { onResourceCacheClear } from "./useResource";

/** What views that are not on screen left behind, by key. In memory only. */
const kept = new Map<string, unknown>();
const shown = new Map<string, Set<(value: unknown) => void>>();

// No command means everything is reset.
onResourceCacheClear((command) => { if (command === undefined || command === "delete_all_data") kept.clear(); });

/**
 * State for a row that goes away while its list loads again, as every list does
 * when something is taken out of view: text the user is typing, or why their
 * change failed. The same row finds it when it returns, also when it was set
 * meanwhile. Setting `initial` again leaves nothing behind. `key` names the row
 * and must not change while it is mounted. Never for text that was only loaded.
 */
export function useKeptState<T>(key: string, initial: T): [T, (value: T) => void] {
  const [value, setValue] = useState<T>(() => (kept.has(key) ? kept.get(key) as T : initial));
  const latest = useRef(value);
  const mounted = useRef(false);
  const start = useRef(initial);

  useEffect(() => {
    const show = (next: unknown) => { latest.current = next as T; setValue(next as T); };
    // Set between the first render and now.
    if (kept.has(key)) show(kept.get(key));
    kept.delete(key);
    const views = shown.get(key) ?? new Set();
    shown.set(key, views.add(show));
    mounted.current = true;
    return () => {
      mounted.current = false;
      views.delete(show);
      if (!views.size) shown.delete(key);
      if (latest.current !== start.current) kept.set(key, latest.current);
    };
  }, [key]);

  const set = useCallback((next: T) => {
    latest.current = next;
    if (mounted.current) { setValue(next); return; }
    const views = shown.get(key);
    if (views) views.forEach((show) => show(next));
    else if (next === start.current) kept.delete(key);
    else kept.set(key, next);
  }, [key]);

  return [value, set];
}
