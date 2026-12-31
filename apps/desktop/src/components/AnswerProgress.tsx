import { Spinner } from "@/components/ui/spinner";
import { useNow } from "../lib/activityDetails";
import { withAddresses, type AnswerState } from "../lib/askModel";
import type { WorkSearchResult } from "../types";
import { MarkdownMessage } from "./MarkdownMessage";

function elapsed(seconds: number): string {
  return seconds < 60 ? `${seconds} s` : `${Math.floor(seconds / 60)} min ${seconds % 60} s`;
}

/** The answer, or as much of it as is written. Screen readers hear when it is ready, not every word on the way. */
export function Answer({ answer, partial }: Pick<AnswerState, "answer" | "partial">) {
  const text = answer?.content ?? partial;
  if (!text) return null;
  return <div key={answer ? "whole" : "partial"} className="now-answer" aria-live={answer ? undefined : "off"}><MarkdownMessage>{withAddresses(text, answer?.addresses)}</MarkdownMessage></div>;
}

/** An answer on its way: how long it has taken so far, what to expect until its first words show, and Stop. */
export function AnswerProgress({ since, label, partial, onStop }: { since: number; label: string; partial?: string; onStop: () => void }) {
  const now = useNow(1000);
  return (
    <div className="answer-progress">
      <p className="now-muted now-thinking">
        <Spinner size={13} /> <span>{partial ? "Writing the answer…" : label}</span>
        <span role="timer" aria-live="off">{elapsed(Math.max(0, Math.floor((now.getTime() - since) / 1000)))}</span>
        <button type="button" className="now-link" aria-label="Stop answering" onClick={onStop}>Stop</button>
      </p>
      {!partial && <p className="now-muted">Answers are written on this Mac. They often take up to a minute, sometimes longer.</p>}
    </div>
  );
}

/** Why there is no answer: the user stopped it, or nothing matched and the model wasn't asked. */
export function NoAnswerNote({ stopped, skipped, search, onAnswer }: { stopped?: boolean; skipped?: boolean; search?: WorkSearchResult; onAnswer: () => void }) {
  if (stopped) return <p className="now-muted">You stopped this answer.</p>;
  if (!skipped) return null;
  return (
    <p className="now-muted">
      {search?.deleted?.all
        ? "No answer was written, because that activity is no longer on this Mac."
        : search?.wholePeriod
        ? `No answer was written, because Memoprism has no activity to show from ${search.rangeLabel}. What it remembers about you wasn't checked.`
        : "No answer was written, because nothing in your activity or memory matched."}{" "}
      <button type="button" className="now-link" onClick={onAnswer}>Answer anyway</button>
    </p>
  );
}
