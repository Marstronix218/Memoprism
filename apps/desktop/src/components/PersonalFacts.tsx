import { Pencil, Trash2 } from "lucide-react";
import { FormEvent, ReactNode, useEffect, useRef, useState } from "react";
import { AlertDialog } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { TextField } from "@/components/ui/text-field";
import { errorMessage } from "./ui";
import { useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import type { PersonalFact, PersonalFactAction, PersonalFactCategory, PersonalFactDropReason, PersonalFactEvidence, PersonalFacts } from "../types";

/** Longest wording a fact can be given. */
const FACT_MAX_CHARS = 120;
/** Facts Now asks about at once; the rest wait in Memory. */
const NOW_LIMIT = 3;

const CATEGORY_WORDS: Record<PersonalFactCategory, string> = {
  interest: "Interest", preference: "Preference", plan: "Plan", skill: "Skill", routine: "Routine",
};

const SOURCE_WORDS: Record<PersonalFactEvidence["source"], string> = { app: "app use", page: "page visit", search: "search" };

const DROP_REASONS: [PersonalFactDropReason, string][] = [
  ["evidence", "Not seen on at least two different days"],
  ["relevance", "The activity it cited didn't clearly match"],
  ["sensitive", "Touched a sensitive topic"],
  ["duplicate", "Repeated a fact you already have or said No to"],
  ["limit", "Over the limit for one day or for waiting suggestions"],
  ["wording", "Wasn't one short, careful sentence"],
];

const dayFormat = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });
const momentFormat = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
const day = (seconds: number) => dayFormat.format(new Date(seconds * 1000));

function supportedDays(fact: PersonalFact): string {
  const [first, last] = [day(fact.firstSupportedAt), day(fact.lastSupportedAt)];
  return first === last ? first : `${first} to ${last}`;
}

/**
 * The facts, and one way to act on them that shows the backend's new list.
 * `act` answers false when the fact was already gone and nothing changed.
 */
export function usePersonalFacts() {
  const resource = useResource(() => api.personalFacts(), [], "personal-facts");
  // One answer at a time, so an older reply never replaces a newer list.
  const queue = useRef<Promise<unknown>>(Promise.resolve());
  const act = (fact: PersonalFact, action: PersonalFactAction, text?: string) => {
    const answer = queue.current.then(async () => {
      try {
        resource.setData(await api.personalFactAction(fact.id, action, text));
        return true;
      } catch (cause) {
        // Expired, excluded or answered meanwhile: show what is there now.
        const latest = await api.personalFacts().catch(() => null);
        const present = !latest || [...latest.suggested, ...latest.needsReview, ...latest.confirmed].some((item) => item.id === fact.id);
        if (latest) resource.setData(latest);
        if (present) throw cause;
        return false;
      }
    });
    queue.current = answer.catch(() => undefined);
    return answer;
  };
  return { ...resource, act };
}

type Act = (fact: PersonalFact, action: PersonalFactAction, text?: string) => Promise<boolean>;

function EvidenceRow({ item }: { item: PersonalFactEvidence }) {
  return (
    <li>
      <span>{item.title || item.site || item.app}</span>
      <small>
        {[item.app, item.title ? item.site : null, SOURCE_WORDS[item.source]].filter(Boolean).join(" · ")}
        {" · "}<time dateTime={new Date(item.at * 1000).toISOString()}>{momentFormat.format(new Date(item.at * 1000))}</time>
      </small>
    </li>
  );
}

function WhyThis({ fact }: { fact: PersonalFact }) {
  return (
    <details className="fact-why">
      <summary aria-label={`Why this? ${fact.text}`}>Why this?</summary>
      {fact.evidence.length > 0 && (
        <ul>{fact.evidence.map((item) => <EvidenceRow key={item.eventId} item={item} />)}</ul>
      )}
      {fact.evidenceExpired
        ? <p>Based on activity from {supportedDays(fact)}. That activity has been deleted, because Memoprism keeps detailed activity for 30 days.</p>
        : fact.evidenceHidden
          ? <p>The activity behind this is hidden by your exclusions.</p>
          : fact.evidence.length === 0 && <p>You confirmed this yourself. No activity is linked to it.</p>}
    </details>
  );
}

/** Runs one row's actions, keeping its busy and error state. */
function useRowAction(fact: PersonalFact, act: Act, onDone: OnDone) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const run = async (action: PersonalFactAction, text?: string): Promise<boolean> => {
    setBusy(true);
    setError("");
    try {
      const done = await act(fact, action, text);
      onDone(done ? action : "gone", fact);
      return done;
    } catch (cause) {
      setError(errorMessage(cause));
      return false;
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, run };
}

function FactEditForm({ fact, submitLabel, busy, onSubmit, onCancel }: {
  fact: PersonalFact;
  submitLabel: string;
  busy: boolean;
  onSubmit: (text: string) => void;
  onCancel: () => void;
}) {
  const [draft, setDraft] = useState(fact.text);
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (draft.trim()) onSubmit(draft.trim());
  };
  return (
    <form className="fact-edit" onSubmit={submit}>
      <TextField
        size="sm"
        label="Edit the wording"
        autoFocus
        required
        maxLength={Math.max(FACT_MAX_CHARS, fact.text.length)}
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); onCancel(); } }}
      />
      <Button type="submit" size="sm" variant="primary" disabled={busy || !draft.trim()}>{submitLabel}</Button>
      <Button size="sm" variant="ghost" disabled={busy} onClick={onCancel}>Cancel</Button>
    </form>
  );
}

type OnDone = (outcome: PersonalFactAction | "gone", fact: PersonalFact) => void;

/** A suggestion (Yes, Edit, No) or a plan gone quiet (Still true? Yes, No). */
function FactQuestion({ fact, act, onDone }: { fact: PersonalFact; act: Act; onDone: OnDone }) {
  const [editing, setEditing] = useState(false);
  const { busy, error, run } = useRowAction(fact, act, onDone);
  const editButton = useRef<HTMLButtonElement>(null);
  const stale = fact.status === "expired";
  const stopEditing = () => {
    setEditing(false);
    // The Edit button returns with the next render.
    setTimeout(() => editButton.current?.focus(), 0);
  };
  return (
    <li className="fact-row">
      <div className="fact-body">
        <span className="fact-text">{fact.text}</span>
        <small>
          {stale
            ? `Still true? Nothing since ${day(fact.lastSupportedAt)}, so agents no longer see it`
            : `${CATEGORY_WORDS[fact.category]} · Memoprism's guess from ${supportedDays(fact)}`}
        </small>
      </div>
      {!editing && (
        <div className="fact-actions" role="group" aria-label={stale ? `Still true? ${fact.text}` : fact.text}>
          <Button size="sm" variant="secondary" disabled={busy} onClick={() => void run(stale ? "still_true" : "approve")}>Yes</Button>
          {!stale && <Button ref={editButton} size="sm" variant="ghost" disabled={busy} onClick={() => setEditing(true)}>Edit</Button>}
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => void run(stale ? "no_longer_true" : "reject")}>No</Button>
        </div>
      )}
      {editing && <FactEditForm fact={fact} submitLabel="Save and approve" busy={busy} onSubmit={(text) => void run("approve", text)} onCancel={stopEditing} />}
      {error && <p className="now-error" role="alert">{error}</p>}
      <WhyThis fact={fact} />
    </li>
  );
}

/** An approved fact: edit it, or delete it after confirming. */
function ConfirmedFact({ fact, act, onDone }: { fact: PersonalFact; act: Act; onDone: OnDone }) {
  const [editing, setEditing] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const { busy, error, run } = useRowAction(fact, act, onDone);
  const editButton = useRef<HTMLButtonElement>(null);
  const stopEditing = () => {
    setEditing(false);
    setTimeout(() => editButton.current?.focus(), 0);
  };
  return (
    <li className="fact-row">
      <div className="fact-body">
        <span className="fact-text">{fact.text}</span>
        <small>
          {[CATEGORY_WORDS[fact.category], fact.confirmedAt ? `You approved it ${day(fact.confirmedAt)}` : "You approved it", fact.userEdited ? "edited by you" : undefined, fact.shared ? undefined : "not shared with agents: it names something you exclude"].filter(Boolean).join(" · ")}
        </small>
      </div>
      {!editing && (
        <div className="row-actions">
          <IconButton ref={editButton} variant="secondary" size="sm" label={`Edit fact: ${fact.text}`} title="Edit" icon={<Pencil size={15} />} disabled={busy} onClick={() => setEditing(true)} />
          <IconButton variant="secondary" size="sm" label={`Delete fact: ${fact.text}`} title="Delete" icon={<Trash2 size={15} />} disabled={busy} onClick={() => setDeleting(true)} />
        </div>
      )}
      {editing && (
        <FactEditForm
          fact={fact}
          submitLabel="Save"
          busy={busy}
          onSubmit={(text) => { if (text === fact.text) stopEditing(); else void run("edit", text).then((saved) => { if (saved) stopEditing(); }); }}
          onCancel={stopEditing}
        />
      )}
      {error && <p className="now-error" role="alert">{error}</p>}
      <WhyThis fact={fact} />
      <AlertDialog
        open={deleting}
        onOpenChange={setDeleting}
        title="Delete this fact?"
        description={`“${fact.text}” is removed from Memoprism, agents stop seeing it, and it won't be suggested again. Agents that already read it may keep a copy.`}
        confirmLabel="Delete fact"
        danger
        onConfirm={() => run("delete").then(() => undefined)}
      />
    </li>
  );
}

function doneMessage(outcome: PersonalFactAction | "gone", fact: PersonalFact): string {
  switch (outcome) {
    case "gone": return `“${fact.text}” is no longer available, so nothing was changed.`;
    case "approve": return "Added to Facts about you. Agents allowed to read your profile can now see it.";
    case "still_true": return `Kept “${fact.text}”. Agents allowed to read your profile can see it again.`;
    case "reject": return "Got it. Memoprism won't suggest that again.";
    case "no_longer_true": return `Removed “${fact.text}”.`;
    case "edit": return "Saved your wording.";
    case "delete": return "Fact deleted.";
  }
}

/**
 * Says what an answer did and keeps the keyboard in the section: the row the
 * focus was in is gone by then.
 */
function useAnswerFeedback() {
  const heading = useRef<HTMLHeadingElement>(null);
  const [message, setMessage] = useState("");
  const [answers, setAnswers] = useState(0);
  useEffect(() => {
    if (answers && (document.activeElement === document.body || !document.activeElement)) heading.current?.focus();
  }, [answers]);
  const onDone: OnDone = (action, fact) => {
    setMessage(doneMessage(action, fact));
    // An edited fact stays in place, and so does its focus.
    if (action !== "edit") setAnswers((value) => value + 1);
  };
  return { heading, message, onDone };
}

/** Now's card: plans to re-check first, then new suggestions, at most three. */
export function FactsToReview() {
  const { data, error, act } = usePersonalFacts();
  const { heading, message, onDone } = useAnswerFeedback();
  const waiting = data ? [...data.needsReview, ...data.suggested] : [];
  const failed = !data && error;
  if (!waiting.length && !message && !failed) return null;
  const more = waiting.length - NOW_LIMIT;
  return (
    <section className="home-section" aria-labelledby="home-facts-title">
      <div className="home-section-head">
        <h2 id="home-facts-title" ref={heading} tabIndex={-1}>Is this right about you?</h2>
        {more > 0 && <a className="now-link" href="#/profile">{more} more in Memory</a>}
      </div>
      {failed && <p className="now-error" role="alert">{error}</p>}
      {waiting.length > 0 && <p className="memory-section-note">These aren't shared with agents. Yes shares that fact with every agent you allow to read your profile.</p>}
      <ul className="fact-list">
        {waiting.slice(0, NOW_LIMIT).map((fact) => <FactQuestion key={fact.id} fact={fact} act={act} onDone={onDone} />)}
      </ul>
      <p className="fact-status" role="status">{message}</p>
    </section>
  );
}

function FactGroup({ title, note, children }: { title: string; note?: string; children: ReactNode }) {
  return (
    <div className="memory-group">
      <h3>{title}</h3>
      {note && <p className="memory-section-note">{note}</p>}
      <ul className="fact-list">{children}</ul>
    </div>
  );
}

function FactCounts({ facts }: { facts: PersonalFacts }) {
  const { counts, dropped } = facts;
  const total = DROP_REASONS.reduce((sum, [reason]) => sum + dropped[reason], 0);
  return (
    <div className="memory-group fact-counts">
      <h3>How the suggestions are doing</h3>
      <dl>
        <div><dt>Approved unchanged</dt><dd>{counts.approvedUnchanged}</dd></div>
        <div><dt>Approved after editing</dt><dd>{counts.approvedEdited}</dd></div>
        <div><dt>Rejected</dt><dd>{counts.rejected}</dd></div>
      </dl>
      <details className="fact-why">
        <summary>{total} dropped before you saw {total === 1 ? "it" : "them"}</summary>
        <dl>{DROP_REASONS.map(([reason, words]) => <div key={reason}><dt>{words}</dt><dd>{dropped[reason]}</dd></div>)}</dl>
      </details>
      <p className="memory-section-note">These counts stay on this Mac and hold no fact text.</p>
    </div>
  );
}

/** Memory's section: what waits for an answer, what agents can read, and the local counts. */
export function PersonalFactsSection({ facts }: { facts: ReturnType<typeof usePersonalFacts> }) {
  const { data, error, act } = facts;
  const { heading, message, onDone } = useAnswerFeedback();
  return (
    <section className="memory-section" aria-labelledby="memory-facts-title">
      <div className="memory-section-head">
        <h2 id="memory-facts-title" ref={heading} tabIndex={-1}>Facts about you</h2>
      </div>
      <p className="memory-section-note">Agents you allow to read your profile see only the facts you approve here and the notes you wrote.</p>
      <p className="fact-status" role="status">{message}</p>
      {error && <p className="now-error" role="alert">{error}</p>}
      {data && (
        <>
          {data.needsReview.length > 0 && (
            <FactGroup title="Plans gone quiet" note="These plans had no matching activity for 30 days. Agents don't see them until you say Yes.">
              {data.needsReview.map((fact) => <FactQuestion key={fact.id} fact={fact} act={act} onDone={onDone} />)}
            </FactGroup>
          )}
          {data.suggested.length > 0 && (
            <FactGroup title="Waiting for your answer" note="Not shared. Yes shares that fact with every agent you allow to read your profile.">
              {data.suggested.map((fact) => <FactQuestion key={fact.id} fact={fact} act={act} onDone={onDone} />)}
            </FactGroup>
          )}
          {data.confirmed.length > 0 && (
            <FactGroup title="Approved by you">
              {data.confirmed.map((fact) => <ConfirmedFact key={fact.id} fact={fact} act={act} onDone={onDone} />)}
            </FactGroup>
          )}
          {!data.needsReview.length && !data.suggested.length && !data.confirmed.length && (
            <p className="field-hint">No facts yet. Memoprism suggests one when related activity shows up on different days.</p>
          )}
          <FactCounts facts={data} />
        </>
      )}
    </section>
  );
}
