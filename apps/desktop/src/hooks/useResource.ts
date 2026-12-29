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
/** Such changes that have begun but not landed, by command. What is read meanwhile may still hold what they take out. */
const underway = new Map<string, number>();
let landing: (() => void)[] = [];

const landed = () => (underway.size ? new Promise<void>((resolve) => { landing.push(resolve); }) : Promise.resolve());

/**
 * For a read outside `useResource`: call it before the read, and the function
 * it returns afterwards. False when something may have been taken out of view
 * since, so the answer must not be shown.
 */
export function readGuard(): () => boolean {
  const epoch = cacheEpoch;
  const clean = !underway.size;
  return () => clean && withdrawnEpoch <= epoch;
}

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
export function clearResourceCache(command?: string, hasLanded = true) {
  resourceCache.clear();
  cacheEpoch += 1;
  if (withdraws(command)) withdrawnEpoch = cacheEpoch;
  if (command === undefined) underway.clear();
  else if (!hasLanded && withdraws(command)) underway.set(command, (underway.get(command) ?? 0) + 1);
  else if (hasLanded && underway.has(command)) {
    const left = underway.get(command)! - 1;
    if (left) underway.set(command, left);
    else underway.delete(command);
  }
  if (!underway.size) {
    landing.forEach((resolve) => resolve());
    landing = [];
  }
  clearListeners.forEach((listener) => listener(command, hasLanded));
}

interface ResourceOptions<T> {
  /**
   * Whether a change that may take something out of view clears the data at
   * once, visible or not, until it is loaded again. A function keeps what it
   * returns instead. On by default for cached data: that is what is derived
   * from activity and shared between views. The exception is facts about the
   * user, whose rows hold text being typed and whose every answer is a new list.
   */
  dropWithdrawn?: boolean | ((data: T) => T);
  /** Loads dropped data again once the change landed. Off for a caller that does so itself. */
  reloadDropped?: boolean;
}

const dropsByDefault = (cacheKey?: string) => cacheKey !== undefined && cacheKey !== "personal-facts";

/**
 * Loads `loader` and reloads it when `dependencies` change. With a `cacheKey`,
 * the last result for that key renders immediately (stale-while-revalidate) and
 * a remount within {@link RESOURCE_FRESH_MS} reuses it without a new request.
 * The key must encode every argument the loader depends on.
 *
 * `error` is the last failure while nothing is loading; `failure` stays until a
 * request succeeds, for a warning that must not come and go with each retry.
 * Dropped data (see `dropWithdrawn`) is `undefined` with `loading` set: not yet
 * known, which is not the same as empty.
 */
export function useResource<T>(
  loader: () => Promise<T>,
  dependencies: unknown[] = [],
  cacheKey?: string,
  { dropWithdrawn = dropsByDefault(cacheKey), reloadDropped = true }: ResourceOptions<T> = {},
) {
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
  const drop = useRef(dropWithdrawn);
  drop.current = dropWithdrawn;

  const request = useCallback(async () => {
    const generation = ++requestGeneration.current;
    const epoch = cacheEpoch;
    epochRef.current = epoch;
    setLoading(true);
    try {
      const next = await loader();
      if (drop.current && underway.size) await landed();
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
        if (cacheKey !== undefined && !underway.size) resourceCache.set(cacheKey, { data: next, at: Date.now() });
      }
    } catch (cause) {
      if (generation === requestGeneration.current) setFailure(errorMessage(cause));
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

  useEffect(() => onResourceCacheClear((command, hasLanded) => {
    const keep = drop.current;
    if (!keep || !withdraws(command)) return;
    requestGeneration.current += 1;
    pending.current = undefined;
    setDataState((previous) => (typeof keep === "function" && previous !== undefined ? keep(previous) : undefined));
    setFailure(undefined);
    setLoading(true);
    if (hasLanded && reloadDropped) void reload();
  }), [reload, reloadDropped]);

  const setData = useCallback((value: T | undefined | ((previous: T | undefined) => T | undefined)) => {
    // It can't be told whether this was read before something was taken out; the reload under way settles it.
    if (drop.current && value !== undefined && (underway.size || dataEpoch.current < withdrawnEpoch)) return;
    dataEpoch.current = epochRef.current;
    setDataState((previous) => {
      const next = typeof value === "function"
        ? (value as (previous: T | undefined) => T | undefined)(previous)
        : value;
      const key = keyRef.current;
      if (key !== undefined) {
        if (next === undefined || underway.size || epochRef.current !== cacheEpoch) resourceCache.delete(key);
        // Caller-supplied data may come from a request this hook cannot date, so
        // it is kept for instant display but the next mount still revalidates.
        else resourceCache.set(key, { data: next, at: 0 });
      }
      return next;
    });
  }, []);

  return { data, error: loading ? undefined : failure, failure, loading, reload, refresh, setData };
}
