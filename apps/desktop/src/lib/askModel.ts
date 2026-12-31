/**
 * Asking the on-device model, shared by Now, Search and a project's ask:
 * showing it while it is written, stopping a request, and not asking when a search already shows there is
 * nothing to answer from.
 */
import type { ChatMessage, WorkSearchResult } from "../types";
import { api } from "./api";
import { errorMessage } from "./errors";

export interface AnswerState {
  answer?: ChatMessage;
  /** The answer so far, while it is being written, or as far as it got when the user stopped it. Never part of the conversation the model sees. */
  partial?: string;
  answerError?: string;
  /** Unix milliseconds; set only while an answer is on its way. */
  answeringSince?: number;
  /** The latest attempt at an answer; each one has its own id, so stopping one never touches the next. */
  requestId?: string;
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
/** The range searched when the question states none (Rust `DEFAULT_QUERY_RANGE_LABEL`). */
const DEFAULT_RANGE_LABEL = "the last 30 days";

/** Whether a question only looks something up; `keywords` also counts a few plain words, as typed into Search. */
export function isLookup(question: string, keywords = false): boolean {
  const text = question.trim();
  if (NOT_RECALL.test(text)) return false;
  return RECALL.test(text) || (keywords && text.split(/\s+/).length <= MAX_KEYWORDS && !NOT_KEYWORDS.test(text));
}

/** About what happened, not what is going on ("what am I busy with?"), which an approved fact can answer. */
function asksAboutPast(question: string): boolean {
  return /\b(?:did|was|were|had|have|went)\b|['’]ve\b/i.test(question) && !/\b(?:am|is|are)\b|['’]m\b/i.test(question);
}

/** Whether the search covered memory too: it doesn't when the question states a time. */
function searchedMemory(question: string, found: WorkSearchResult): boolean {
  return found.rangeLabel === DEFAULT_RANGE_LABEL && !/\bmonths?\b|\b30 days\b/i.test(question);
}

/** Asks what was decided, which only saved decisions can answer. */
export function asksAboutDecisions(question: string): boolean {
  return /\b(?:decisions?|decided?)\b/i.test(question);
}

const LABEL = "confirmed|inferred|reported by [^\\[\\]\\n]{1,80}";
/** A label that leads a line, after any bullet, number or bold mark. */
const LEADING_LABEL = new RegExp(`^([ \\t]*(?:(?:[-*+•]|\\d+[.)])[ \\t]+)?(?:\\*\\*)?)\\[(${LABEL})\\](?!\\()[ \\t]*:?[ \\t]*`, "gim");
const OTHER_LABEL = new RegExp(`[ \\t]*\\[(${LABEL})\\](?!\\()`, "gi");
const BOLD_LABEL = new RegExp(`\\*\\*\\[(${LABEL})\\]:?\\*\\*`, "gi");
/** The start of a label whose end isn't written yet. */
const UNFINISHED_LABEL = /[ \t]*\[(?:c[a-z]*|i[a-z]*|r[a-z]*|reported [^[\]\n]{0,83})?$/i;

/** What a label says, for the reader; nothing for what the user confirmed. */
function labelWords(label: string): string {
  if (/^confirmed$/i.test(label)) return "";
  return /^inferred$/i.test(label) ? "Memoprism's guess" : `Reported by ${label.slice("reported by ".length)}`;
}

/**
 * The model's notes on where a line came from ("[confirmed] "), which it
 * sometimes copies, in words. A guess or a report still reads as one.
 */
export function withoutLabels(text: string, writing = false): string {
  return (writing ? text.replace(UNFINISHED_LABEL, "") : text)
    // Bold around only the label goes with it.
    .replace(BOLD_LABEL, "[$1]")
    .replace(LEADING_LABEL, (_, lead: string, label: string) => {
      const words = labelWords(label);
      return words ? `${lead}${words}: ` : lead;
    })
    .replace(OTHER_LABEL, (_, label: string) => {
      const words = labelWords(label);
      return words ? ` (${words})` : "";
    });
}

/**
 * An answer as the user reads it: with the addresses the model never saw. One
 * inside a link is left out, so a link can't carry it anywhere.
 */
export function withAddresses(text: string, addresses: Record<string, string> = {}): string {
  return text.replace(/(?<![\w/=?&%#.@:+-])email-address-\d+(?![\w/=?&%#@-])/gi, (standIn) => addresses[standIn.toLowerCase()] ?? "(email address)");
}

/** A new attempt at an answer. */
export function newAttempt() {
  return { requestId: crypto.randomUUID(), answeringSince: Date.now(), partial: undefined, skipped: false, stopped: false };
}

/** Whether the model has been told to get ready since the last question. */
let prepared = false;

/**
 * Call when the user types a question. The first time after each question the
 * model reads what every question shares, so that this one is answered sooner.
 */
export function prepareAnswer() {
  if (prepared) return;
  prepared = true;
  void api.prepareChat().catch(() => undefined);
}

/** Whether `item` still waits for the attempt `requestId`. */
export function waitsFor(item: AnswerState | undefined, requestId: string): boolean {
  return item?.requestId === requestId && item.answeringSince !== undefined;
}

/**
 * Gets one answer. `search`, for a first question about all work, lets the
 * model be skipped when there is nothing to answer from: a `lookup` waits for
 * it and needs a match, unless memory went unsearched and might hold one; any
 * other question is asked at once, and stopped only if it was about what
 * happened in a whole period that turns out empty, or in a time whose activity
 * has been deleted. `waiting` says whether the answer is still
 * wanted: one that was stopped or dropped is never asked for or shown.
 */
export async function requestAnswer({ requestId, messages, project, search, lookup = false, waiting, patch }: {
  requestId: string;
  messages: ChatMessage[];
  project?: string;
  /** Resolves to undefined when the search failed. */
  search?: Promise<WorkSearchResult | undefined>;
  lookup?: boolean;
  waiting: () => boolean;
  patch: (state: AnswerState) => void;
}): Promise<void> {
  prepared = false;
  const skip = () => patch({ answeringSince: undefined, partial: undefined, skipped: true });
  const question = messages[messages.length - 1].content;
  // Decisions saved in a time can be listed without its activity; the search shows them itself.
  const emptyPeriod = (found?: WorkSearchResult) => Boolean(
    found && !found.hits.some((hit) => hit.kind !== "memory") && (found.deleted?.all || (found.wholePeriod && asksAboutPast(question))),
  );
  if (search && lookup) {
    const found = await search;
    if (!waiting()) return;
    // Without words to look for, finding nothing says nothing.
    if (emptyPeriod(found) || (found && !found.hits.length && found.terms.length && searchedMemory(question, found))) return skip();
  } else if (search) {
    void search.then((found) => {
      if (!emptyPeriod(found) || !waiting()) return;
      cancelAnswer(requestId);
      skip();
    });
  }
  try {
    let partial = "";
    const { message } = await api.chat(messages, "optimized", undefined, project, requestId, (piece) => {
      partial += piece;
      const shown = withoutLabels(partial, true);
      if (shown.trim() && waiting()) patch({ partial: shown });
    });
    if (waiting()) patch({ answeringSince: undefined, partial: undefined, answer: { ...message, content: withoutLabels(message.content) } });
  } catch (cause) {
    if (waiting()) patch({ answeringSince: undefined, partial: undefined, answerError: errorMessage(cause) });
  }
}

/** Tells the model to stop working on one attempt. */
export function cancelAnswer(requestId: string) {
  void api.cancelChat(requestId).catch(() => undefined);
}

/** Stops the model for every answer that `next` no longer waits for: stopped by the user, or gone with its conversation. */
export function cancelDropped(previous: ({ id: string } & AnswerState)[], next: ({ id: string } & AnswerState)[]) {
  for (const item of previous) {
    if (item.answeringSince === undefined || !item.requestId) continue;
    const kept = next.find(({ id }) => id === item.id);
    if (!kept || kept.stopped || kept.requestId !== item.requestId) cancelAnswer(item.requestId);
  }
}

/** The state of an answer the user stopped. */
export const STOPPED: AnswerState = { answeringSince: undefined, stopped: true };
