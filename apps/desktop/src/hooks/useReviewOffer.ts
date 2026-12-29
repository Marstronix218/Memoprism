import { useCallback, useSyncExternalStore } from "react";
import { api } from "../lib/api";
import { withdraws } from "../lib/privacyEvents";
import { onResourceCacheClear } from "./useResource";

/**
 * The one review question that may be shown unasked. Every view shares it, so
 * Now and Projects ask the same thing and the app is asked once for all of them.
 */
let reviewId: string | null = null;
let asked = false;
let generation = 0;
/** The local day of the last answer: each day may have its own. */
let day = "";
let timer: number | undefined;
const DAY_CHECK_MS = 60_000;
const listeners = new Set<() => void>();

function show(next: string | null) {
  if (next === reviewId) return;
  reviewId = next;
  listeners.forEach((listener) => listener());
}

async function ask() {
  asked = true;
  const current = ++generation;
  const today = new Date().toDateString();
  try {
    const offer = await api.offerProgressReview();
    day = today;
    if (current === generation) show(offer?.reviewId ?? null);
  } catch {
    // Without an answer nothing is asked; the full list is still there.
    if (current === generation) { asked = false; show(null); }
  }
}

onResourceCacheClear((command, landed) => {
  // An answer on its way predates the change.
  generation += 1;
  asked = false;
  if (withdraws(command)) show(null);
  if (landed && listeners.size) void ask();
});

/** What happened while the user was away can change what may be asked. */
const onFocus = () => void ask();
const onTick = () => { if (new Date().toDateString() !== day) void ask(); };

const unready = () => () => {};

function subscribe(listener: () => void) {
  if (!listeners.size) {
    window.addEventListener("focus", onFocus);
    timer = window.setInterval(onTick, DAY_CHECK_MS);
  }
  listeners.add(listener);
  if (!asked) void ask();
  return () => {
    listeners.delete(listener);
    if (listeners.size) return;
    window.removeEventListener("focus", onFocus);
    window.clearInterval(timer);
  };
}

/**
 * `hide` is "Not now": the question goes at once. It rejects when that couldn't
 * be saved, and the question may then be offered again. Not `ready` while the
 * page can't show a question yet: one counts towards the day's two once offered.
 */
export function useReviewOffer(ready = true): { reviewId: string | null; hide: (id: string) => Promise<void> } {
  const current = useSyncExternalStore(ready ? subscribe : unready, () => (ready ? reviewId : null));
  const hide = useCallback(async (id: string) => {
    generation += 1;
    if (reviewId === id) show(null);
    try {
      await api.hideProgressReview(id);
    } finally {
      await ask();
    }
  }, []);
  return { reviewId: current, hide };
}
