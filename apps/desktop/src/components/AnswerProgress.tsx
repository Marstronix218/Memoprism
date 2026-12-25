import { Spinner } from "@/components/ui/spinner";
import { useNow } from "../lib/activityDetails";

function elapsed(seconds: number): string {
  return seconds < 60 ? `${seconds} s` : `${Math.floor(seconds / 60)} min ${seconds % 60} s`;
}

/** An answer on its way: how long it has taken so far, what to expect, and Stop. */
export function AnswerProgress({ since, label, onStop }: { since: number; label: string; onStop: () => void }) {
  const now = useNow(1000);
  return (
    <div className="answer-progress">
      <p className="now-muted now-thinking">
        <Spinner size={13} /> <span>{label}</span>
        <span role="timer" aria-live="off">{elapsed(Math.max(0, Math.floor((now.getTime() - since) / 1000)))}</span>
        <button type="button" className="now-link" aria-label="Stop answering" onClick={onStop}>Stop</button>
      </p>
      <p className="now-muted">Answers are written on this Mac. They often take up to a minute, sometimes longer.</p>
    </div>
  );
}

/** Why there is no answer: the user stopped it, or nothing matched and the model wasn't asked. */
export function NoAnswerNote({ stopped, skipped, onAnswer }: { stopped?: boolean; skipped?: boolean; onAnswer: () => void }) {
  if (stopped) return <p className="now-muted">You stopped this answer.</p>;
  if (!skipped) return null;
  return (
    <p className="now-muted">
      No answer was written, because nothing in your activity or memory matched.{" "}
      <button type="button" className="now-link" onClick={onAnswer}>Answer anyway</button>
    </p>
  );
}
