import { Check, CircleHelp, Clock, RotateCcw, X } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { TextField } from "@/components/ui/text-field";
import { useFocusAfterChange } from "../../../hooks/useProjectProgress";
import { onResourceCacheClear } from "../../../hooks/useResource";
import { api } from "../../../lib/api";
import { count, dayLabel, exactMomentLabel, momentLabel } from "../../../lib/progressFormat";
import type { ReviewAnswer, ReviewCandidate, ReviewDecision } from "../../../types";
import { EvidenceLinks } from "../../ProjectMemory";
import { errorMessage } from "../../ui";
import "./progress.css";

const SHOWN = 3;

const CONFIRM_LABELS: Record<ReviewCandidate["kind"], string> = { finished: "Yes, it's finished", guessed: "Yes, that's right", recheck: "Yes, it still holds" };

/** `question` is what was asked, while it may still be shown; the stored answer keeps no words of its own. */
function decisionText(decision: ReviewDecision, question?: string): string {
  if (question && decision.decision !== "confirmed") return `${decision.decision === "still_working" ? "Still in progress" : "Dismissed"}: “${question}”`;
  if (decision.decision === "confirmed") return decision.text ? `You confirmed “${decision.text}”` : "You confirmed an update";
  return decision.decision === "still_working" ? "You said it's still in progress" : "You dismissed a suggestion";
}

/**
 * Updates Memoprism can't settle by itself, for one project or all of them.
 * Nothing counts as confirmed until the user says so, and answers can be undone.
 */
export function ReviewQueue({ reviews, decisions, projectNames, paused = false, onChanged }: {
  reviews: ReviewCandidate[];
  decisions: ReviewDecision[];
  /** Names the project of each question; leave out where there is only one. */
  projectNames?: ReadonlyMap<string, string>;
  /** The latest activity couldn't be checked, so a question may be settled already: it can be read, not answered. */
  paused?: boolean;
  onChanged?: () => unknown;
}) {
  const [openId, setOpenId] = useState<string>();
  const [all, setAll] = useState(false);
  const [showAnswers, setShowAnswers] = useState(false);
  /** Answers given here stay in view with their Undo; older ones fold away. */
  const [recent, setRecent] = useState<string[]>([]);
  /** Undone here, though a list that can't refresh still has them. */
  const [undone, setUndone] = useState<string[]>([]);
  /** What was asked, by answer. Only until anything else changes: the wording may come from a list or activity that is then gone. */
  const [questions, setQuestions] = useState<ReadonlyMap<string, string>>(new Map());
  const wipes = useRef(0);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [undoing, setUndoing] = useState<string>();
  const root = useRef<HTMLDivElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const answersId = useId();
  const titleId = useId();
  const changed = useFocusAfterChange(reviews.length || decisions.length ? heading : root, reviews);

  useEffect(() => onResourceCacheClear((command) => {
    if (command === "answer_progress_review" || command === "undo_progress_review") return;
    wipes.current += 1;
    setQuestions(new Map());
    setStatus("");
  }), []);

  const answerReview = async (review: ReviewCandidate, given: ReviewAnswer, message: string) => {
    const before = wipes.current;
    const decision = await api.answerProgressReview(review.id, given);
    const worded = before === wipes.current;
    if (worded && given.decision !== "confirmed") setQuestions((all) => new Map(all).set(decision.id, review.question));
    setOpenId(undefined);
    setRecent((ids) => [decision.id, ...ids]);
    setStatus(worded ? message : "Your answer is saved.");
    changed();
    await onChanged?.();
  };
  const undo = async (decision: ReviewDecision) => {
    setUndoing(decision.id);
    setError("");
    try {
      await api.undoProgressReview(decision.id);
      setRecent((ids) => ids.filter((id) => id !== decision.id));
      setUndone((ids) => [...ids, decision.id]);
      setQuestions((all) => new Map([...all].filter(([id]) => id !== decision.id)));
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
  const answers = decisions.filter((decision) => !undone.includes(decision.id));
  const fresh = answers.filter((decision) => recent.includes(decision.id));
  const older = answers.filter((decision) => !recent.includes(decision.id));
  const describe = (decision: ReviewDecision) => {
    const project = projectNames?.get(decision.projectId);
    const question = questions.get(decision.id);
    // Without its question, only the project and the time tell an answer from the next.
    const when = decision.text || question ? dayLabel(decision.decidedAt) : momentLabel(decision.decidedAt);
    return { text: decisionText(decision, question), project, when };
  };
  const answer = (decision: ReviewDecision) => {
    const { text, project, when } = describe(decision);
    const alike = answers.filter((other) => { const it = describe(other); return it.text === text && it.project === project && it.when === when; });
    const about = [project, alike.length > 1 ? exactMomentLabel(decision.decidedAt) : when].filter(Boolean).join(" · ");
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
      {(reviews.length > 0 || answers.length > 0) && (
        <section className={`review-queue${reviews.length || fresh.length ? "" : " is-quiet"}`} aria-labelledby={titleId}>
          {/* A single question already says what the heading would. */}
          <h2 ref={heading} id={titleId} tabIndex={-1} className={reviews.length === 1 ? "sr-only" : undefined}>
            {reviews.length ? `${count(reviews.length, "update needs", "updates need")} your answer` : "Your recent answers"}
          </h2>
          {paused && reviews.length > 0 && <p className="progress-quiet">You can answer once Memoprism can check your latest activity.</p>}
          {reviews.length > 0 && (
            <ul className="review-list">
              {shown.map((review) => (
                <ReviewItem
                  key={review.id}
                  review={review}
                  projectName={projectNames?.get(review.projectId)}
                  open={openId === review.id}
                  onToggle={() => setOpenId((id) => (id === review.id ? undefined : review.id))}
                  paused={paused}
                  onAnswer={(given, message) => answerReview(review, given, message)}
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

function ReviewItem({ review, projectName, open, paused, onToggle, onAnswer }: {
  review: ReviewCandidate;
  projectName?: string;
  open: boolean;
  paused: boolean;
  onToggle: () => void;
  onAnswer: (answer: ReviewAnswer, message: string) => Promise<void>;
}) {
  /** The user's own wording and ticks. Until they change something, the suggestion's present ones apply. */
  const [ownText, setOwnText] = useState<string>();
  const [ticks, setTicks] = useState<Record<string, boolean>>({});
  const text = ownText ?? review.text;
  // Only the task the evidence is about. Approval and delivery are separate, so the user ticks them.
  // "It still holds" is about that very task: there it follows from the answer, so it is no choice.
  const settled = review.kind === "recheck" ? review.closes.filter((item) => item.sameTask) : [];
  const choices = review.closes.filter((item) => !settled.includes(item));
  const closing = review.closes.filter((item) => settled.includes(item) || (ticks[item.id] ?? item.sameTask)).map((item) => item.id);
  const [busy, setBusy] = useState<ReviewAnswer["decision"]>();
  const [error, setError] = useState("");
  const panelId = useId();
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => { if (open) field.current?.focus({ preventScroll: true }); }, [open]);
  const staying = review.closes.filter((item) => !closing.includes(item.id));

  const blocked = paused || Boolean(busy);
  const send = async (answer: ReviewAnswer, message: string) => {
    setBusy(answer.decision);
    setError("");
    try {
      await onAnswer(answer, message);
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
        <form id={panelId} className="review-panel" onSubmit={(event) => { event.preventDefault(); if (text.trim() && !blocked) void confirm(); }}>
          <EvidenceLinks sources={review.evidence} />
          <TextField ref={field} label="Record it as" value={text} maxLength={300} onChange={(event) => setOwnText(event.target.value)} />
          {settled.length > 0 && <p className="progress-quiet">If it still holds, this counts as done: {settled.map((item) => item.text).join(", ")}.</p>}
          {choices.length > 0 && (
            <fieldset className="review-closes">
              <legend>Also mark as done</legend>
              {choices.map((item) => (
                <Checkbox
                  key={item.id}
                  label={item.text}
                  checked={closing.includes(item.id)}
                  onChange={(event) => { const { checked } = event.target; setTicks((all) => ({ ...all, [item.id]: checked })); }}
                />
              ))}
              <p className="progress-quiet">Anything you leave unticked stays open.</p>
            </fieldset>
          )}
          {error && <p className="error-message" role="alert">{error}</p>}
          <div className="review-actions">
            <Button type="submit" size="sm" variant="primary" disabled={blocked || !text.trim()} loading={busy === "confirmed"}>{CONFIRM_LABELS[review.kind]}</Button>
            <Button size="sm" variant="secondary" disabled={blocked} onClick={() => void send({ decision: "still_working" }, "Noted: still in progress.")}>Still working</Button>
            <Button size="sm" variant="ghost" disabled={blocked} onClick={() => void send({ decision: "dismissed" }, "Suggestion dismissed.")}>Dismiss</Button>
          </div>
        </form>
      )}
    </li>
  );
}
