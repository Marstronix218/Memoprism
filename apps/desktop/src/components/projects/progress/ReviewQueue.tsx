import { Check, CircleHelp, Clock, RotateCcw, X } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { TextField } from "@/components/ui/text-field";
import { useFocusAfterChange } from "../../../hooks/useProjectProgress";
import { api } from "../../../lib/api";
import { count, dayLabel, momentLabel } from "../../../lib/progressFormat";
import type { ReviewAnswer, ReviewCandidate, ReviewDecision } from "../../../types";
import { EvidenceLinks } from "../../ProjectMemory";
import { errorMessage } from "../../ui";
import "./progress.css";

const SHOWN = 3;

const CONFIRM_LABELS: Record<ReviewCandidate["kind"], string> = { finished: "Yes, it's finished", guessed: "Yes, that's right", recheck: "Yes, it still holds" };

/** What was asked, for answers without words of their own. In memory only: the stored answer keeps none. */
const questions = new Map<string, string>();

function decisionText(decision: ReviewDecision): string {
  const question = questions.get(decision.id);
  if (question && decision.decision !== "confirmed") return `${decision.decision === "still_working" ? "Still in progress" : "Dismissed"}: “${question}”`;
  if (decision.decision === "confirmed") return decision.text ? `You confirmed “${decision.text}”` : "You confirmed an update";
  return decision.decision === "still_working" ? "You said it's still in progress" : "You dismissed a suggestion";
}

/**
 * Updates Memoprism can't settle by itself, for one project or all of them.
 * Nothing counts as confirmed until the user says so, and answers can be undone.
 */
export function ReviewQueue({ reviews, decisions, projectNames, onChanged }: {
  reviews: ReviewCandidate[];
  decisions: ReviewDecision[];
  /** Names the project of each question; leave out where there is only one. */
  projectNames?: ReadonlyMap<string, string>;
  onChanged?: () => unknown;
}) {
  const [openId, setOpenId] = useState<string>();
  const [all, setAll] = useState(false);
  const [showAnswers, setShowAnswers] = useState(false);
  /** Answers given here stay in view with their Undo; older ones fold away. */
  const [recent, setRecent] = useState<string[]>([]);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [undoing, setUndoing] = useState<string>();
  const root = useRef<HTMLDivElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const answersId = useId();
  const titleId = useId();
  const changed = useFocusAfterChange(reviews.length || decisions.length ? heading : root, reviews);

  const answered = async (decision: ReviewDecision, message: string, question: string) => {
    questions.set(decision.id, question);
    setOpenId(undefined);
    setRecent((ids) => [decision.id, ...ids]);
    setStatus(message);
    changed();
    await onChanged?.();
  };
  const undo = async (decision: ReviewDecision) => {
    setUndoing(decision.id);
    setError("");
    try {
      await api.undoProgressReview(decision.id);
      setRecent((ids) => ids.filter((id) => id !== decision.id));
      setStatus("Undone. The question is open again.");
      changed();
      await onChanged?.();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setUndoing(undefined);
    }
  };

  const shown = all ? reviews : reviews.slice(0, SHOWN);
  const fresh = decisions.filter((decision) => recent.includes(decision.id));
  const older = decisions.filter((decision) => !recent.includes(decision.id));
  const answer = (decision: ReviewDecision) => {
    const text = decisionText(decision);
    // Without its question, only the project and the time tell an answer from the next.
    const about = [projectNames?.get(decision.projectId), decision.text || questions.has(decision.id) ? dayLabel(decision.decidedAt) : momentLabel(decision.decidedAt)].filter(Boolean).join(" · ");
    return (
    <li key={decision.id} className="review-answer">
      {decision.decision === "confirmed" ? <Check size={15} aria-hidden="true" /> : decision.decision === "still_working" ? <Clock size={15} aria-hidden="true" /> : <X size={15} aria-hidden="true" />}
      <span>
        {text}
        <small>{about}</small>
      </span>
      <Button size="sm" variant="ghost" icon={<RotateCcw size={14} />} disabled={undoing === decision.id} aria-label={`Undo: ${text}, ${about}`} onClick={() => void undo(decision)}>Undo</Button>
    </li>
    );
  };

  return (
    // The status stays mounted, so an answer is announced even when the queue empties.
    <div ref={root} tabIndex={-1} className="review-queue-root">
      <p className="sr-only" role="status">{status}</p>
      {(reviews.length > 0 || decisions.length > 0) && (
        <section className={`review-queue${reviews.length || fresh.length ? "" : " is-quiet"}`} aria-labelledby={titleId}>
          {/* A single question already says what the heading would. */}
          <h2 ref={heading} id={titleId} tabIndex={-1} className={reviews.length === 1 ? "sr-only" : undefined}>
            {reviews.length ? `${count(reviews.length, "update needs", "updates need")} your answer` : "Your recent answers"}
          </h2>
          {reviews.length > 0 && (
            <ul className="review-list">
              {shown.map((review) => (
                <ReviewItem
                  key={review.id}
                  review={review}
                  projectName={projectNames?.get(review.projectId)}
                  open={openId === review.id}
                  onToggle={() => setOpenId((id) => (id === review.id ? undefined : review.id))}
                  onAnswered={answered}
                />
              ))}
            </ul>
          )}
          {reviews.length > SHOWN && (
            <button type="button" className="now-link" aria-expanded={all} onClick={() => setAll((value) => !value)}>{all ? "Show fewer" : `Show ${reviews.length - SHOWN} more`}</button>
          )}
          {fresh.length > 0 && (
            <>
              <ul className="review-answers">{fresh.map(answer)}</ul>
              <p className="progress-quiet">This changed Memoprism only. No other tool was updated.</p>
            </>
          )}
          {older.length > 0 && (
            <>
              <button type="button" className="now-link review-older" aria-expanded={showAnswers} aria-controls={showAnswers ? answersId : undefined} onClick={() => setShowAnswers((value) => !value)}>
                {showAnswers ? "Hide earlier answers" : `Show ${count(older.length, "earlier answer")}`}
              </button>
              {showAnswers && <ul id={answersId} className="review-answers">{older.map(answer)}</ul>}
            </>
          )}
          {error && <p className="error-message" role="alert">{error}</p>}
        </section>
      )}
    </div>
  );
}

function ReviewItem({ review, projectName, open, onToggle, onAnswered }: {
  review: ReviewCandidate;
  projectName?: string;
  open: boolean;
  onToggle: () => void;
  onAnswered: (decision: ReviewDecision, message: string, question: string) => Promise<void>;
}) {
  const [text, setText] = useState(review.text);
  // Only the task the evidence is about. Approval and delivery are separate, so the user ticks them.
  const [closing, setClosing] = useState(() => review.closes.filter((item) => item.sameTask).map((item) => item.id));
  const [busy, setBusy] = useState<ReviewAnswer["decision"]>();
  const [error, setError] = useState("");
  const panelId = useId();
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => { if (open) field.current?.focus({ preventScroll: true }); }, [open]);
  const staying = review.closes.filter((item) => !closing.includes(item.id));

  const send = async (answer: ReviewAnswer, message: string) => {
    setBusy(answer.decision);
    setError("");
    try {
      await onAnswered(await api.answerProgressReview(review.id, answer), message, review.question);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(undefined);
    }
  };
  const confirm = () => send(
    { decision: "confirmed", text: text.trim(), close: closing },
    `Confirmed: ${text.trim()}.${staying.length ? ` Still open: ${staying.map((item) => item.text).join(", ")}.` : ""}`,
  );

  return (
    <li className={`review-item${open ? " is-open" : ""}`}>
      <div className="review-item-head">
        <CircleHelp size={18} aria-hidden="true" />
        <div>
          <strong>{review.question}</strong>
          <small>{projectName && <b>{projectName} · </b>}{review.why}</small>
        </div>
        <Button size="sm" variant="secondary" aria-expanded={open} aria-controls={open ? panelId : undefined} aria-label={`${open ? "Close" : "Review"}: ${projectName ? `${projectName}: ` : ""}${review.question}`} onClick={onToggle}>{open ? "Close" : "Review"}</Button>
      </div>
      {open && (
        <form id={panelId} className="review-panel" onSubmit={(event) => { event.preventDefault(); if (text.trim() && !busy) void confirm(); }}>
          <EvidenceLinks sources={review.evidence} />
          <TextField ref={field} label="Record it as" value={text} maxLength={300} onChange={(event) => setText(event.target.value)} />
          {review.closes.length > 0 && (
            <fieldset className="review-closes">
              <legend>Also mark as done</legend>
              {review.closes.map((item) => (
                <Checkbox
                  key={item.id}
                  label={item.text}
                  checked={closing.includes(item.id)}
                  onChange={(event) => setClosing((ids) => (event.target.checked ? [...ids, item.id] : ids.filter((id) => id !== item.id)))}
                />
              ))}
              <p className="progress-quiet">Anything you leave unticked stays open.</p>
            </fieldset>
          )}
          {error && <p className="error-message" role="alert">{error}</p>}
          <div className="review-actions">
            <Button type="submit" size="sm" variant="primary" disabled={Boolean(busy) || !text.trim()} loading={busy === "confirmed"}>{CONFIRM_LABELS[review.kind]}</Button>
            <Button size="sm" variant="secondary" disabled={Boolean(busy)} onClick={() => void send({ decision: "still_working" }, "Noted: still in progress.")}>Still working</Button>
            <Button size="sm" variant="ghost" disabled={Boolean(busy)} onClick={() => void send({ decision: "dismissed" }, "Suggestion dismissed.")}>Dismiss</Button>
          </div>
        </form>
      )}
    </li>
  );
}
