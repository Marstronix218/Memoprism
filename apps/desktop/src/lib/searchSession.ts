/**
 * What Search shows. Like Now's conversation it lives in memory for the app
 * session: it survives leaving Search (results and an answer that arrive
 * meanwhile are kept), never reaches web storage, and is dropped when a privacy
 * change alters what Memoprism may show.
 */
import { useSyncExternalStore } from "react";
import { onResourceCacheClear } from "../hooks/useResource";
import type { WorkSearchResult } from "../types";
import { cancelDropped, type AnswerState } from "./askModel";
import { PRIVACY_COMMANDS } from "./privacyEvents";

/** The scope that covers every project. */
export const ALL_WORK = "all";

export interface Searched {
  id: string;
  query: string;
  pending: boolean;
  result?: WorkSearchResult;
  error?: string;
}

export interface Turn extends AnswerState {
  id: string;
  question: string;
  /** What Search found for this question. */
  search?: WorkSearchResult;
}

export interface SearchSession {
  /** A project id, or ALL_WORK. */
  scope: string;
  draft: string;
  searched?: Searched;
  turns: Turn[];
}

const EMPTY: SearchSession = { scope: ALL_WORK, draft: "", turns: [] };
let session = EMPTY;
const listeners = new Set<() => void>();

export function getSearchSession(): SearchSession {
  return session;
}

export function updateSearchSession(patch: Partial<SearchSession>) {
  const previous = session;
  session = { ...session, ...patch };
  cancelDropped(previous.turns, session.turns);
  listeners.forEach((listener) => listener());
}

/** Clears Search (tests, and privacy-relevant changes). */
export function resetSearchSession() {
  updateSearchSession({ ...EMPTY, searched: undefined });
}

onResourceCacheClear((command) => {
  if (command && PRIVACY_COMMANDS.has(command)) resetSearchSession();
});

export function useSearchSession(): SearchSession {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getSearchSession,
  );
}
