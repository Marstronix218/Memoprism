import { Pencil, Plus, Trash2 } from "lucide-react";
import { FormEvent, ReactNode, Ref, useEffect, useRef, useState } from "react";
import { AlertDialog } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { TextField } from "@/components/ui/text-field";
import { activityHref } from "../lib/routes";
import { errorMessage } from "./ui";
import { useResource } from "../hooks/useResource";
import { api, isDesktopRuntime } from "../lib/api";
import { offerUndo } from "../lib/undo";
import { useModelStatus } from "../hooks/useModelStatus";
import { useAppStatus } from "../state/AppStatus";
import type { DecisionDetails, PersonalFact, PersonalFactAction, PersonalFactCategory, PersonalFactDropReason, PersonalFactEvidence, PersonalFacts } from "../types";

/** Longest wording a fact can be given. */
const FACT_MAX_CHARS = 120;
/** Longest reason or ruled-out text. */
const DETAIL_MAX_CHARS = 300;
/** Facts Now asks about at once; the rest wait under About you. */
const NOW_LIMIT = 3;

const CATEGORY_WORDS: Record<PersonalFactCategory, string> = {
  interest: "Interest", preference: "Preference", plan: "Plan", skill: "Skill", routine: "Routine", decision: "Decision",
};

/** Kinds that are usually a choice, so a Yes is followed by asking why. */
const ASKS_WHY = new Set<PersonalFactCategory>(["plan", "preference"]);

/** Kinds that can be a choice, so editing one offers a reason. Interests and routines rarely are. */
const CHOICES = new Set<PersonalFactCategory>(["plan", "preference", "skill", "decision"]);

const isDecision = (fact: PersonalFact) => fact.category === "decision" || Boolean(fact.reason || fact.ruledOut);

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
  const act: Act = (fact, action, text, details) => {
    const answer = queue.current.then(async () => {
      try {
        const next = await (details ? api.personalFactAction(fact.id, action, text, details) : api.personalFactAction(fact.id, action, text));
        resource.setData(next);
        offerUndo(next.undoId, `You said No to “${fact.text}”.`, resource.reload);
        return true;
      } catch (cause) {
        // Expired, excluded or answered meanwhile: show what is there now.
        const latest = await api.personalFacts().catch(() => null);
        const present = !latest || [...latest.suggested, ...latest.needsReview, ...latest.confirmed, ...latest.earlier].some((item) => item.id === fact.id);
        if (latest) resource.setData(latest);
        if (present) throw cause;
        return false;
      }
    });
    queue.current = answer.catch(() => undefined);
    return answer;
  };
  const add = (choice: string, details: DecisionDetails) => {
    const added = queue.current.then(async () => resource.setData(await api.addPersonalDecision(choice, details)));
    queue.current = added.catch(() => undefined);
    return added;
  };
  return { ...resource, act, add };
}

type Act = (fact: PersonalFact, action: PersonalFactAction, text?: string, details?: DecisionDetails) => Promise<boolean>;

function EvidenceRow({ item }: { item: PersonalFactEvidence }) {
  return (
    <li>
      <span>{item.title || item.site || item.app}</span>
      <small>
        {[item.app, item.title ? item.site : null, SOURCE_WORDS[item.source]].filter(Boolean).join(" · ")}
        {" · "}<a className="now-link" href={activityHref(new Date(item.at * 1000).toISOString())} title="See in Activity"><time dateTime={new Date(item.at * 1000).toISOString()}>{momentFormat.format(new Date(item.at * 1000))}</time></a>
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
  const run = async (action: PersonalFactAction, text?: string, details?: DecisionDetails): Promise<boolean> => {
    setBusy(true);
    setError("");
    try {
      const done = await act(fact, action, text, details);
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

/**
 * The two things only the user can say about a choice. `asking` puts the first
 * as a question and holds the second back until there is a reason.
 */
export function DetailFields({ details, onChange, autoFocus = false, asking = false }: { details: DecisionDetails; onChange: (details: DecisionDetails) => void; autoFocus?: boolean; asking?: boolean }) {
  return (
    <>
      <TextField size="sm" label={asking ? "Why did you choose this? (optional)" : "Why (optional)"} autoFocus={autoFocus} maxLength={DETAIL_MAX_CHARS} value={details.reason} onChange={(event) => onChange({ ...details, reason: event.target.value })} />
      {(!asking || details.reason.trim() || details.ruledOut) && (
        <TextField size="sm" label={asking ? "What did you decide against? (optional)" : "Decided against (optional)"} hint="For example, another tool or place you considered." maxLength={DETAIL_MAX_CHARS} value={details.ruledOut} onChange={(event) => onChange({ ...details, ruledOut: event.target.value })} />
      )}
    </>
  );
}

/** Edits a wording and, with `initial.details`, why it was chosen and what was ruled out. */
export function FactForm({ label, initial, submitLabel, busy, onSubmit, onCancel }: {
  label: string;
  initial: { text: string; details?: DecisionDetails };
  submitLabel: string;
  busy: boolean;
  onSubmit: (text: string, details?: DecisionDetails) => void;
  onCancel: () => void;
}) {
  const [draft, setDraft] = useState(initial.text);
  const [details, setDetails] = useState(initial.details);
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (draft.trim()) onSubmit(draft.trim(), details && { reason: details.reason.trim(), ruledOut: details.ruledOut.trim() });
  };
  return (
    <form className={`fact-edit${details ? " has-details" : ""}`} onSubmit={submit} onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); onCancel(); } }}>
      <TextField
        size="sm"
        label={label}
        autoFocus
        required
        maxLength={Math.max(FACT_MAX_CHARS, initial.text.length)}
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
      />
      {details && <DetailFields details={details} onChange={setDetails} />}
      <div className="fact-form-actions">
        <Button type="submit" size="sm" variant="primary" disabled={busy || !draft.trim()}>{submitLabel}</Button>
        <Button size="sm" variant="ghost" disabled={busy} onClick={onCancel}>Cancel</Button>
      </div>
    </form>
  );
}

/** Why the user chose it and what they ruled out, when they said so. */
function Details({ fact }: { fact: PersonalFact }) {
  if (!fact.reason && !fact.ruledOut) return null;
  return (
    <p className="fact-details">
      {fact.reason && <span>Why: {fact.reason}</span>}
      {fact.ruledOut && <span>Ruled out: {fact.ruledOut}</span>}
    </p>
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
        <Details fact={fact} />
        <small>
          {stale
            ? `Still true? Nothing since ${day(fact.lastSupportedAt)}, so AI apps no longer get it`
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
      {editing && <FactForm label="Edit the wording" initial={{ text: fact.text }} submitLabel="Save and approve" busy={busy} onSubmit={(text) => void run("approve", text)} onCancel={stopEditing} />}
      {error && <p className="now-error" role="alert">{error}</p>}
      <WhyThis fact={fact} />
    </li>
  );
}

/**
 * An approved fact or decision: edit it, or delete it after confirming. A
 * decision can also be changed, which keeps the old one as history.
 */
function ConfirmedFact({ fact, act, onDone }: { fact: PersonalFact; act: Act; onDone: OnDone }) {
  const [form, setForm] = useState<"edit" | "change">();
  const [deleting, setDeleting] = useState(false);
  const { busy, error, run } = useRowAction(fact, act, onDone);
  const editButton = useRef<HTMLButtonElement>(null);
  const decision = isDecision(fact);
  const noun = decision ? "decision" : "fact";
  const details: DecisionDetails = { reason: fact.reason ?? "", ruledOut: fact.ruledOut ?? "" };
  const close = () => {
    setForm(undefined);
    setTimeout(() => editButton.current?.focus(), 0);
  };
  const edit = (text: string, next?: DecisionDetails) => {
    if (text === fact.text && (!next || (next.reason === details.reason && next.ruledOut === details.ruledOut))) return close();
    void run("edit", text, next).then((saved) => { if (saved) close(); });
  };
  return (
    <li className="fact-row">
      <div className="fact-body">
        <span className="fact-text">{fact.text}</span>
        <Details fact={fact} />
        <small>
          {[CATEGORY_WORDS[fact.category], fact.confirmedAt ? `You ${decision ? "decided" : "approved"} it ${day(fact.confirmedAt)}` : "You approved it", fact.userEdited ? "edited by you" : undefined].filter(Boolean).join(" · ")}
        </small>
      </div>
      {!form && (
        <div className="row-actions">
          {decision && <Button size="sm" variant="ghost" aria-label={`Changed my mind: ${fact.text}`} disabled={busy} onClick={() => setForm("change")}>Changed my mind</Button>}
          <IconButton ref={editButton} variant="secondary" size="sm" label={`Edit ${noun}: ${fact.text}`} title={decision || !CHOICES.has(fact.category) ? "Edit" : "Edit, or add why"} icon={<Pencil size={15} />} disabled={busy} onClick={() => setForm("edit")} />
          <IconButton variant="secondary" size="sm" label={`Delete ${noun}: ${fact.text}`} title="Delete" icon={<Trash2 size={15} />} disabled={busy} onClick={() => setDeleting(true)} />
        </div>
      )}
      {form === "edit" && (
        <FactForm
          label="Edit the wording"
          initial={{ text: fact.text, details: decision || CHOICES.has(fact.category) ? details : undefined }}
          submitLabel="Save"
          busy={busy}
          onSubmit={edit}
          onCancel={close}
        />
      )}
      {form === "change" && (
        <FactForm
          label="What did you decide instead?"
          initial={{ text: "", details: { reason: "", ruledOut: "" } }}
          submitLabel="Save new decision"
          busy={busy}
          onSubmit={(text, next) => void run("change", text, next)}
          onCancel={close}
        />
      )}
      {error && <p className="now-error" role="alert">{error}</p>}
      {fact.category !== "decision" && <WhyThis fact={fact} />}
      <DeleteDialog fact={fact} noun={noun} open={deleting} onOpenChange={setDeleting} onConfirm={() => run("delete").then(() => undefined)} />
    </li>
  );
}

function DeleteDialog({ fact, noun, open, onOpenChange, onConfirm }: { fact: PersonalFact; noun: string; open: boolean; onOpenChange: (open: boolean) => void; onConfirm: () => Promise<void> }) {
  return (
    <AlertDialog
      open={open}
      onOpenChange={onOpenChange}
      title={`Delete this ${noun}?`}
      description={fact.status === "replaced"
        ? `“${fact.text}” is removed from Memoprism. An app that read it while it was current may keep a copy.`
        : `“${fact.text}” is removed from Memoprism, AI apps stop getting it, and it won't be suggested again. An app that already read it may keep a copy.`}
      confirmLabel={`Delete ${noun}`}
      danger
      onConfirm={onConfirm}
    />
  );
}

/** A decision the user has changed: history only. */
function EarlierDecision({ fact, act, onDone }: { fact: PersonalFact; act: Act; onDone: OnDone }) {
  const [deleting, setDeleting] = useState(false);
  const { busy, error, run } = useRowAction(fact, act, onDone);
  return (
    <li className="fact-row">
      <div className="fact-body">
        <span className="fact-text">{fact.text}</span>
        <Details fact={fact} />
        <small>{fact.replacedAt ? `You changed it ${day(fact.replacedAt)}` : "You changed it"}</small>
      </div>
      <div className="row-actions">
        <IconButton variant="secondary" size="sm" label={`Delete earlier decision: ${fact.text}`} title="Delete" icon={<Trash2 size={15} />} disabled={busy} onClick={() => setDeleting(true)} />
      </div>
      {error && <p className="now-error" role="alert">{error}</p>}
      <DeleteDialog fact={fact} noun="decision" open={deleting} onOpenChange={setDeleting} onConfirm={() => run("delete").then(() => undefined)} />
    </li>
  );
}

/**
 * One optional question after a Yes. Activity can show what someone compared,
 * never why they chose, so Memoprism asks and guesses nothing.
 */
function WhyQuestion({ fact, act, onSaved, onSkip }: { fact: PersonalFact; act: Act; onSaved: OnDone; onSkip: () => void }) {
  const [details, setDetails] = useState<DecisionDetails>({ reason: "", ruledOut: "" });
  const { busy, error, run } = useRowAction(fact, act, onSaved);
  const empty = !details.reason.trim() && !details.ruledOut.trim();
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!empty) void run("edit", fact.text, { reason: details.reason.trim(), ruledOut: details.ruledOut.trim() });
  };
  return (
    <form className="fact-ask" aria-label="Why you chose this" onSubmit={submit}>
      <p className="fact-text">“{fact.text}”</p>
      <div className="fact-edit has-details">
        <DetailFields asking details={details} onChange={setDetails} />
        <div className="fact-form-actions">
          <Button type="submit" size="sm" variant="primary" disabled={busy || empty}>Save</Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={onSkip}>Skip</Button>
        </div>
      </div>
      <p className="memory-section-note">AI apps you let read your profile get your answer with this fact, so their suggestions can fit it. Memoprism never guesses it.</p>
      {error && <p className="now-error" role="alert">{error}</p>}
    </form>
  );
}

function doneMessage(outcome: PersonalFactAction | "gone", fact: PersonalFact): string {
  switch (outcome) {
    case "gone": return `“${fact.text}” is no longer available, so nothing was changed.`;
    case "approve": return "Added to About you. AI apps you let read your profile get it when it fits what they ask.";
    case "still_true": return `Kept “${fact.text}”. AI apps you let read your profile can get it again.`;
    case "reject": return "Got it. Memoprism deleted that suggestion and won't make it again.";
    case "no_longer_true": return `Removed “${fact.text}”.`;
    case "edit": return "Saved.";
    case "change": return `Saved. AI apps no longer get “${fact.text}”; it's under Earlier decisions.`;
    case "delete": return isDecision(fact) ? "Decision deleted." : "Fact deleted.";
  }
}

/**
 * Says what an answer did, asks why after a Yes, and keeps the keyboard in the
 * section: the row the focus was in is gone by then.
 */
function useAnswerFeedback(data: PersonalFacts | undefined, act: Act) {
  const heading = useRef<HTMLHeadingElement>(null);
  /** The list decisions are in, when it isn't the one under `heading`. */
  const decisionsHeading = useRef<HTMLElement>(null);
  const decisionAnswered = useRef(false);
  const [message, setMessage] = useState("");
  const [answers, setAnswers] = useState(0);
  const [askingId, setAskingId] = useState<string>();
  useEffect(() => {
    if (answers && (document.activeElement === document.body || !document.activeElement)) {
      const target = (decisionAnswered.current && decisionsHeading.current) || heading.current;
      target?.focus({ preventScroll: true });
    }
  }, [answers]);
  const onDone: OnDone = (action, fact) => {
    setMessage(doneMessage(action, fact));
    decisionAnswered.current = isDecision(fact);
    // An edited fact stays in place, and so does its focus.
    if (action !== "edit") setAnswers((value) => value + 1);
    if (action === "approve") setAskingId(ASKS_WHY.has(fact.category) ? fact.id : undefined);
  };
  const stopAsking = () => {
    setAskingId(undefined);
    setAnswers((value) => value + 1);
  };
  // As approved, so an edited wording is the one asked about.
  const asking = data?.confirmed.find((fact) => fact.id === askingId && !isDecision(fact));
  const question = asking && (
    <WhyQuestion
      key={asking.id}
      fact={asking}
      act={act}
      onSaved={(outcome, fact) => { setMessage(outcome === "gone" ? doneMessage("gone", fact) : "Saved with why you chose it."); stopAsking(); }}
      onSkip={() => { setMessage("Skipped. You can add why under About you at any time."); stopAsking(); }}
    />
  );
  return { heading, decisionsHeading, message, setMessage, onDone, question };
}

/** Nothing suggested, approved or turned down so far. */
function noFactsYet(facts: PersonalFacts): boolean {
  const { counts } = facts;
  return ![facts.suggested, facts.needsReview, facts.confirmed, facts.earlier].some((list) => list.length)
    && counts.approvedUnchanged + counts.approvedEdited + counts.rejected === 0;
}

/** Now, before the first fact: what will appear, when, and what it depends on. */
export function FirstFactsNote() {
  const { data } = usePersonalFacts();
  const { settings } = useAppStatus();
  const model = useModelStatus();
  if (!settings.data || !data || !noFactsYet(data)) return null;
  const titles = settings.data.collectionStatus.accessibilityGranted;
  const history = settings.data.selectedBrowserProfileIds.length > 0;
  const waitingForModel = isDesktopRuntime() && !model.loading && model.status?.state !== "ready";
  return (
    <section className="home-section" aria-labelledby="home-facts-title">
      <div className="home-section-head"><h2 id="home-facts-title">Facts about you</h2></div>
      <div className="home-empty">
        <p>Memoprism will suggest short facts about you at the top of this page, such as “Planning a trip to Tokyo”. You say yes or no, and only a yes is shared with AI apps you let read your profile.</p>
        <p className="now-muted">
          The first ones can appear once related activity shows up on two different days{history ? ", and the browser history you imported counts" : ""}. Memoprism looks once a day.
          {waitingForModel && " It also needs the on-device model, which isn't ready yet."}
        </p>
        {!titles && !history && (
          <p className="now-muted">Most facts come from window titles and browser history, and both are off. <a className="now-link" href="#/settings">Turn one on in Settings</a></p>
        )}
      </div>
    </section>
  );
}

/** First on Now while something waits: plans to re-check, then new suggestions, at most three. */
export function FactsToReview() {
  const { data, error, act } = usePersonalFacts();
  const { heading, message, onDone, question } = useAnswerFeedback(data, act);
  const waiting = data ? [...data.needsReview, ...data.suggested] : [];
  const failed = !data && error;
  if (!waiting.length && !message && !failed) return null;
  const more = waiting.length - NOW_LIMIT;
  return (
    <section className="home-section" aria-labelledby="home-facts-title">
      <div className="home-section-head">
        <h2 id="home-facts-title" ref={heading} tabIndex={-1}>Is this right about you?</h2>
        {more > 0 && <a className="now-link" href="#/profile">{more} more under About you</a>}
      </div>
      {failed && <p className="now-error" role="alert">{error}</p>}
      {waiting.length > 0 && <p className="memory-section-note">AI apps don't get these. Yes shares that fact with every app you let read your profile.</p>}
      <ul className="fact-list">
        {waiting.slice(0, NOW_LIMIT).map((fact) => <FactQuestion key={fact.id} fact={fact} act={act} onDone={onDone} />)}
      </ul>
      <p className="fact-status" role="status">{message}</p>
      {question}
    </section>
  );
}

function FactGroup({ title, headingRef, note, action, children }: { title: string; headingRef?: Ref<HTMLHeadingElement>; note?: string; action?: ReactNode; children: ReactNode }) {
  return (
    <div className="memory-group">
      {action ? <div className="fact-group-head"><h3 ref={headingRef} tabIndex={headingRef ? -1 : undefined}>{title}</h3>{action}</div> : <h3>{title}</h3>}
      {note && <p className="memory-section-note">{note}</p>}
      <ul className="fact-list">{children}</ul>
    </div>
  );
}

export function FactCounts({ facts }: { facts: PersonalFacts }) {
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
      <p className="memory-section-note">These counts are never part of the report, and hold no fact text.</p>
    </div>
  );
}

/** What the user chose, why and what they ruled out. */
function Decisions({ headingRef, current, act, add, onDone, onAdded }: { headingRef: Ref<HTMLHeadingElement>; current: PersonalFact[]; act: Act; add: Facts["add"]; onDone: OnDone; onAdded: () => void }) {
  const [adding, setAdding] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const addButton = useRef<HTMLButtonElement>(null);
  const close = () => {
    setAdding(false);
    setError("");
    setTimeout(() => addButton.current?.focus(), 0);
  };
  const save = async (choice: string, details?: DecisionDetails) => {
    setBusy(true);
    setError("");
    try {
      await add(choice, details ?? { reason: "", ruledOut: "" });
      close();
      onAdded();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <FactGroup
        title="Decisions"
        headingRef={headingRef}
        note="What you chose, why, and what you ruled out, so an app doesn't suggest it again. A project's own decisions stay on its page in Projects."
        action={!adding && <Button ref={addButton} size="sm" variant="ghost" icon={<Plus size={14} />} onClick={() => setAdding(true)}>Add decision</Button>}
      >
        {adding && (
          <li className="fact-row">
            <FactForm label="What did you decide?" initial={{ text: "", details: { reason: "", ruledOut: "" } }} submitLabel="Save decision" busy={busy} onSubmit={(text, details) => void save(text, details)} onCancel={close} />
            {error && <p className="now-error" role="alert">{error}</p>}
          </li>
        )}
        {current.map((fact) => <ConfirmedFact key={fact.id} fact={fact} act={act} onDone={onDone} />)}
      </FactGroup>
      {!current.length && !adding && <p className="field-hint">No decisions yet. Add one, or say why when you approve a fact.</p>}
    </>
  );
}

type Facts = ReturnType<typeof usePersonalFacts>;

/** About you, part one: every question Memoprism has, plans gone quiet first. Nothing here is shared. */
export function WaitingFacts({ facts }: { facts: Facts }) {
  const { data, error, act } = facts;
  const { heading, message, onDone, question } = useAnswerFeedback(data, act);
  const waiting = data ? [...data.needsReview, ...data.suggested] : [];
  return (
    <section className="memory-section" aria-labelledby="profile-waiting-title">
      <div className="memory-section-head">
        <h2 id="profile-waiting-title" ref={heading} tabIndex={-1}>Waiting for you</h2>
      </div>
      <p className="memory-section-note">AI apps don't get these. Yes moves a fact to the shared list below.</p>
      <p className="fact-status" role="status">{message}</p>
      {question}
      {error && <p className="now-error" role="alert">{error}</p>}
      {waiting.length > 0 && <ul className="fact-list">{waiting.map((fact) => <FactQuestion key={fact.id} fact={fact} act={act} onDone={onDone} />)}</ul>}
      {data && !waiting.length && <p className="field-hint">Nothing right now. Memoprism suggests a fact when related activity shows up on different days.</p>}
    </section>
  );
}

/** About you, part two: approved facts, then decisions. */
export function SharedFacts({ facts }: { facts: Facts }) {
  const { data, act, add } = facts;
  const { heading, decisionsHeading, message, setMessage, onDone } = useAnswerFeedback(data, act);
  if (!data) return null;
  const shared = data.confirmed.filter((fact) => fact.shared);
  const plain = shared.filter((fact) => !isDecision(fact));
  return (
    <>
      <p className="fact-status" role="status">{message}</p>
      <div className="memory-group">
        <h3 ref={heading} tabIndex={-1}>Facts</h3>
        {plain.length > 0
          ? <ul className="fact-list">{plain.map((fact) => <ConfirmedFact key={fact.id} fact={fact} act={act} onDone={onDone} />)}</ul>
          : <p className="field-hint">No facts yet. The ones you say Yes to appear here.</p>}
      </div>
      <Decisions headingRef={decisionsHeading as Ref<HTMLHeadingElement>} current={shared.filter(isDecision)} act={act} add={add} onDone={onDone} onAdded={() => setMessage("Decision saved. AI apps you let read your profile get it when it fits what they ask.")} />
    </>
  );
}

/** Approved, but kept from AI apps because it names something the user excludes. */
export function UnsharedFacts({ facts }: { facts: Facts }) {
  const { data, act } = facts;
  const { heading, message, onDone } = useAnswerFeedback(data, act);
  const unshared = data?.confirmed.filter((fact) => !fact.shared) ?? [];
  if (!unshared.length && !message) return null;
  return (
    <div className="memory-group">
      <h3 ref={heading} tabIndex={-1}>Approved, but not shared</h3>
      <p className="memory-section-note">These name an app or site you exclude.</p>
      <p className="fact-status" role="status">{message}</p>
      <ul className="fact-list">{unshared.map((fact) => <ConfirmedFact key={fact.id} fact={fact} act={act} onDone={onDone} />)}</ul>
    </div>
  );
}

/** Decisions the user has changed since: history only, folded. */
export function EarlierDecisions({ facts }: { facts: Facts }) {
  const { data, act } = facts;
  const { decisionsHeading, message, onDone } = useAnswerFeedback(data, act);
  if (!data?.earlier.length && !message) return null;
  return (
    <div className="memory-group">
      <p className="fact-status" role="status">{message}</p>
      {data && data.earlier.length > 0 && (
        <details className="fact-why">
          <summary ref={decisionsHeading}>Earlier decisions ({data.earlier.length})</summary>
          <p>You changed your mind about these.</p>
          <ul className="fact-list">{data.earlier.map((fact) => <EarlierDecision key={fact.id} fact={fact} act={act} onDone={onDone} />)}</ul>
        </details>
      )}
    </div>
  );
}
