import { useCallback, useEffect, useRef, useState } from "react";
import { errorMessage } from "../lib/errors";
import { withdraws } from "../lib/privacyEvents";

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
/** The last epoch that began with a change that may take something out of view. */
let withdrawnEpoch = 0;

type ClearListener = (command: string | undefined, landed: boolean) => void;
const clearListeners = new Set<ClearListener>();

/**
 * Runs `listener` on every clear, with the command behind it, for other in-memory views of activity.
 * A command clears before it runs and again once it has `landed`; only then is there something new to load.
 */
export function onResourceCacheClear(listener: ClearListener): () => void {
  clearListeners.add(listener);
  return () => clearListeners.delete(listener);
}

/** Drops every cached result, e.g. after settings, exclusions or a purge change what views may show. */
export function clearResourceCache(command?: string, landed = true) {
  resourceCache.clear();
  cacheEpoch += 1;
  if (withdraws(command)) withdrawnEpoch = cacheEpoch;
  clearListeners.forEach((listener) => listener(command, landed));
}

/**
 * Loads `loader` and reloads it when `dependencies` change. With a `cacheKey`,
 * the last result for that key renders immediately (stale-while-revalidate) and
 * a remount within {@link RESOURCE_FRESH_MS} reuses it without a new request.
 * The key must encode every argument the loader depends on.
 *
 * `error` is the last failure while nothing is loading; `failure` stays until a
 * request succeeds, for a warning that must not come and go with each retry.
 * With `dropWithdrawn`, a failure also drops data from before a change that may
 * have taken something out of view, instead of leaving it on screen.
 */
export function useResource<T>(loader: () => Promise<T>, dependencies: unknown[] = [], cacheKey?: string, { dropWithdrawn = false } = {}) {
  const cached = cacheKey === undefined ? undefined : resourceCache.get(cacheKey);
  const [data, setDataState] = useState<T | undefined>(cached?.data as T | undefined);
  const [failure, setFailure] = useState<string>();
  const [loading, setLoading] = useState(!cached);
  const requestGeneration = useRef(0);
  const keyRef = useRef(cacheKey);
  keyRef.current = cacheKey;
  /** Epoch of this hook's latest request: data set later is only cached when no clear happened since. */
  const epochRef = useRef(cacheEpoch);
  /** Epoch of the data on screen. */
  const dataEpoch = useRef(cacheEpoch);
  const pending = useRef<{ epoch: number; done: Promise<void> }>(undefined);

  const request = useCallback(async () => {
    const generation = ++requestGeneration.current;
    const epoch = cacheEpoch;
    epochRef.current = epoch;
    setLoading(true);
    try {
      const next = await loader();
      if (generation === requestGeneration.current) {
        if (epoch !== cacheEpoch) {
          // Settings or data changed while this was in flight: the response may
          // show what was just excluded or purged, so drop it and ask again.
          await reload();
          return;
        }
        dataEpoch.current = epoch;
        setDataState(next);
        setFailure(undefined);
        if (cacheKey !== undefined) resourceCache.set(cacheKey, { data: next, at: Date.now() });
      }
    } catch (cause) {
      if (generation === requestGeneration.current) {
        if (dropWithdrawn && dataEpoch.current < withdrawnEpoch) setDataState(undefined);
        setFailure(errorMessage(cause));
      }
    } finally {
      if (generation === requestGeneration.current) setLoading(false);
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...dependencies, cacheKey]);

  const reload = useCallback((): Promise<void> => {
    const epoch = cacheEpoch;
    const done = request();
    pending.current = { epoch, done };
    void done.then(() => { if (pending.current?.done === done) pending.current = undefined; });
    return done;
  }, [request]);

  /** Like `reload`, but joins a request already on its way when nothing changed since it started. */
  const refresh = useCallback(() => (pending.current?.epoch === cacheEpoch ? pending.current.done : reload()), [reload]);

  useEffect(() => {
    // A failure belongs to what was asked for then.
    setFailure(undefined);
    const stop = () => {
      requestGeneration.current += 1;
      pending.current = undefined;
    };
    const entry = cacheKey === undefined ? undefined : resourceCache.get(cacheKey);
    if (entry) {
      // A dependency change can land on a key that was cached earlier.
      dataEpoch.current = cacheEpoch;
      setDataState(entry.data as T);
      if (Date.now() - entry.at < RESOURCE_FRESH_MS) {
        setLoading(false);
        return stop;
      }
    }
    void reload();
    return stop;
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reload]);

  const setData = useCallback((value: T | undefined | ((previous: T | undefined) => T | undefined)) => {
    dataEpoch.current = epochRef.current;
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

  return { data, error: loading ? undefined : failure, failure, loading, reload, refresh, setData };
}
