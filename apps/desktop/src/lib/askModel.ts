/**
 * Asking the on-device model, shared by Now, Search and a project's ask:
 * stopping a request, and not asking when a search already shows there is
 * nothing to answer from.
 */
import type { ChatMessage, WorkSearchResult } from "../types";
import { api } from "./api";
import { errorMessage } from "./errors";

export interface AnswerState {
  answer?: ChatMessage;
  answerError?: string;
  /** Unix milliseconds; set only while an answer is on its way. */
  answeringSince?: number;
  /** The user stopped the answer. */
  stopped?: boolean;
  /** The model wasn't asked, because the search found nothing to answer from. */
  skipped?: boolean;
}

/** Looking for something seen: "when did I read…", "find…". */
const RECALL = /^(?:find|locate|look for|search for)\b|\b(?:did|have|had) i\b.*\b(?:see|seen|read|open(?:ed)?|visit(?:ed)?|view(?:ed)?|watch(?:ed)?|search(?:ed)?|look(?:ed)? (?:at|for|up))\b/i;
/** Answerable from totals or changed files, which search doesn't list. */
const NOT_RECALL = /\bhow (?:many|much|long|often)\b|\bfiles?\b/i;
/** Words that make a short query a question, a request, or about the user. */
const NOT_KEYWORDS = /[?？]|\b(?:what|who|whom|whose|why|how|when|where|which|is|are|was|were|do|does|did|can|could|should|would|will|i|im|me|my|mine|myself|we|our|you|your|about|profile|interests?|skills?|preferences?|habits?|patterns?|explain|describe|define|write|draft|summari[sz]e|compare|translate|list|tell|show|give|help|suggest|make|create|plan|continue)\b/i;
const MAX_KEYWORDS = 4;

/** Whether a question only looks something up; `keywords` also counts a few plain words, as typed into Search. */
export function isLookup(question: string, keywords = false): boolean {
  const text = question.trim();
  if (NOT_RECALL.test(text)) return false;
  return RECALL.test(text) || (keywords && text.split(/\s+/).length <= MAX_KEYWORDS && !NOT_KEYWORDS.test(text));
}

/**
 * Gets one answer. `search`, for a first question about all work, lets the
 * model be skipped when there is nothing to answer from: a `lookup` waits for
 * it and needs a match; any other question is asked at once, and stopped only
 * if it was about a whole period that turns out empty (the answer would be
 * built from that same period). `waiting` says whether the answer is still
 * wanted: one that was stopped or dropped is never asked for or shown.
 */
export async function requestAnswer({ id, messages, project, search, lookup = false, waiting, patch }: {
  id: string;
  messages: ChatMessage[];
  project?: string;
  /** Resolves to undefined when the search failed. */
  search?: Promise<WorkSearchResult | undefined>;
  lookup?: boolean;
  waiting: () => boolean;
  patch: (state: AnswerState) => void;
}): Promise<void> {
  const skip = () => patch({ answeringSince: undefined, skipped: true });
  const emptyPeriod = (found?: WorkSearchResult) => Boolean(found?.wholePeriod && !found.hits.length);
  if (search && lookup) {
    const found = await search;
    if (!waiting()) return;
    // Without words to look for, finding nothing says nothing.
    if (emptyPeriod(found) || (found && !found.hits.length && found.terms.length)) return skip();
  } else if (search) {
    void search.then((found) => {
      if (!emptyPeriod(found) || !waiting()) return;
      cancelAnswer(id);
      skip();
    });
  }
  try {
    const { message } = await api.chat(messages, "optimized", undefined, project, id);
    if (waiting()) patch({ answeringSince: undefined, answer: message });
  } catch (cause) {
    if (waiting()) patch({ answeringSince: undefined, answerError: errorMessage(cause) });
  }
}

/** Tells the model to stop working on `id`. */
export function cancelAnswer(id: string) {
  void api.cancelChat(id).catch(() => undefined);
}

/** Stops the model for every answer that `next` no longer waits for: stopped by the user, or gone with its conversation. */
export function cancelDropped(previous: ({ id: string } & AnswerState)[], next: ({ id: string } & AnswerState)[]) {
  for (const item of previous) {
    if (item.answeringSince === undefined) continue;
    const kept = next.find(({ id }) => id === item.id);
    if (!kept || kept.stopped) cancelAnswer(item.id);
  }
}

/** The state of an answer the user stopped. */
export const STOPPED: AnswerState = { answeringSince: undefined, stopped: true };
