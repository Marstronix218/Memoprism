import { useCallback, useEffect, useRef, useState } from "react";
import { errorMessage } from "../lib/errors";

/** A cached result younger than this is shown without refetching on remount. */
export const RESOURCE_FRESH_MS = 10_000;

interface CacheEntry {
  data: unknown;
  at: number;
}

/**
 * Last result per cache key, kept for the app session so a page shows its last
 * data instantly when revisited while a background request refreshes it.
 * In memory only: activity data is never copied into web storage, where
 * exclusions and purges could not reach it.
 */
const resourceCache = new Map<string, CacheEntry>();
/** Bumped by every clear; a response from a request that started before a clear predates the change. */
let cacheEpoch = 0;

const clearListeners = new Set<(command?: string) => void>();

/** Runs `listener` on every clear, with the command behind it, for other in-memory views of activity. */
export function onResourceCacheClear(listener: (command?: string) => void): () => void {
  clearListeners.add(listener);
  return () => clearListeners.delete(listener);
}

/** Drops every cached result, e.g. after settings, exclusions or a purge change what views may show. */
export function clearResourceCache(command?: string) {
  resourceCache.clear();
  cacheEpoch += 1;
  clearListeners.forEach((listener) => listener(command));
}

/**
 * Loads `loader` and reloads it when `dependencies` change. With a `cacheKey`,
 * the last result for that key renders immediately (stale-while-revalidate) and
 * a remount within {@link RESOURCE_FRESH_MS} reuses it without a new request.
 * The key must encode every argument the loader depends on.
 */
export function useResource<T>(loader: () => Promise<T>, dependencies: unknown[] = [], cacheKey?: string) {
  const cached = cacheKey === undefined ? undefined : resourceCache.get(cacheKey);
  const [data, setDataState] = useState<T | undefined>(cached?.data as T | undefined);
  const [error, setError] = useState<string>();
  const [loading, setLoading] = useState(!cached);
  const requestGeneration = useRef(0);
  const keyRef = useRef(cacheKey);
  keyRef.current = cacheKey;
  /** Epoch of this hook's latest request: data set later is only cached when no clear happened since. */
  const epochRef = useRef(cacheEpoch);

  const reload = useCallback(async () => {
    const generation = ++requestGeneration.current;
    const epoch = cacheEpoch;
    epochRef.current = epoch;
    setLoading(true);
    setError(undefined);
    try {
      const next = await loader();
      if (generation === requestGeneration.current) {
        if (cacheKey !== undefined && epoch !== cacheEpoch) {
          // Settings or data changed while this was in flight: the response may
          // show what was just excluded or purged, so drop it and ask again.
          void reload();
          return;
        }
        setDataState(next);
        if (cacheKey !== undefined) resourceCache.set(cacheKey, { data: next, at: Date.now() });
      }
    } catch (cause) {
      if (generation === requestGeneration.current) {
        setError(errorMessage(cause));
      }
    } finally {
      if (generation === requestGeneration.current) setLoading(false);
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...dependencies, cacheKey]);

  useEffect(() => {
    const entry = cacheKey === undefined ? undefined : resourceCache.get(cacheKey);
    if (entry) {
      // A dependency change can land on a key that was cached earlier.
      setDataState(entry.data as T);
      if (Date.now() - entry.at < RESOURCE_FRESH_MS) {
        setLoading(false);
        return () => { requestGeneration.current += 1; };
      }
    }
    void reload();
    return () => { requestGeneration.current += 1; };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reload]);

  const setData = useCallback((value: T | undefined | ((previous: T | undefined) => T | undefined)) => {
    setDataState((previous) => {
      const next = typeof value === "function"
        ? (value as (previous: T | undefined) => T | undefined)(previous)
        : value;
      const key = keyRef.current;
      if (key !== undefined) {
        if (next === undefined || epochRef.current !== cacheEpoch) resourceCache.delete(key);
        // Caller-supplied data may come from a request this hook cannot date, so
        // it is kept for instant display but the next mount still revalidates.
        else resourceCache.set(key, { data: next, at: 0 });
      }
      return next;
    });
  }, []);

  return { data, error, loading, reload, setData };
}
