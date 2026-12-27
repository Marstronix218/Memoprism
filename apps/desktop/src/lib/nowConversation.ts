/**
 * Now's conversation. It lives in memory for the app session, like the
 * resource cache: it survives leaving Now (an answer that arrives meanwhile is
 * kept) but never reaches web storage, and it is dropped when a privacy change
 * alters what Memoprism may show. Kept apart from the page so tests can reset it
 * without loading the page.
 */
import { useSyncExternalStore } from "react";
import { onResourceCacheClear } from "../hooks/useResource";
import type { BriefSectionId, WorkSearchResult } from "../types";
import type { BriefSections } from "./workRecap";
import { cancelDropped, type AnswerState } from "./askModel";
import { PRIVACY_COMMANDS } from "./privacyEvents";

export interface BriefDraft {
  /** Sections of the local (fallback) brief. */
  sections: BriefSections;
  /** Sections asked of Memoprism's project brief; all available ones when unset. */
  picked?: BriefSectionId[];
  edited?: string;
}

export interface Exchange extends AnswerState {
  id: string;
  question: string;
  scopeLabel?: string;
  kind: "ask" | "brief";
  /** Brief exchanges: the thread whose brief was prepared. */
  threadId?: string;
  threadTitle?: string;
  /** Brief exchanges: section choices and hand edits, kept while the chat lasts. */
  brief?: BriefDraft;
  search?: WorkSearchResult;
  searchError?: string;
  /** Why no model answer was attempted. */
  modelNote?: string;
  pending: boolean;
}

let conversation: Exchange[] = [];
const conversationListeners = new Set<() => void>();

export function getConversation(): Exchange[] {
  return conversation;
}

export function setConversation(next: (current: Exchange[]) => Exchange[]) {
  const previous = conversation;
  conversation = next(previous);
  cancelDropped(previous, conversation);
  conversationListeners.forEach((listener) => listener());
}

/** Clears the conversation (tests, and privacy-relevant changes). */
export function resetNowConversation() {
  setConversation(() => []);
}

onResourceCacheClear((command) => {
  if (!command || !PRIVACY_COMMANDS.has(command) || !conversation.length) return;
  // The chat is about to disappear; keep the keyboard in the composer rather than dropping it on the page.
  const focusWasInChat = document.activeElement instanceof Element && document.activeElement.closest("[data-now-chat]") !== null;
  resetNowConversation();
  if (focusWasInChat) document.getElementById("now-ask-input")?.focus();
});

export function useConversation(): Exchange[] {
  return useSyncExternalStore(
    (listener) => {
      conversationListeners.add(listener);
      return () => conversationListeners.delete(listener);
    },
    getConversation,
  );
}
