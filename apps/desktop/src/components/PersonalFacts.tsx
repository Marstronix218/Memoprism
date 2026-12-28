import { AppWindow, CalendarDays, Check, ChevronRight, EyeOff, Globe, GraduationCap, Heart, History, type LucideIcon, MessageCircleQuestion, Pencil, Plus, Repeat, Search, SlidersHorizontal, Split, Trash2, X } from "lucide-react";
import { FormEvent, ReactNode, Ref, useEffect, useId, useRef, useState } from "react";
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
import "./facts.css";

/** Longest wording a fact can be given. */
const FACT_MAX_CHARS = 120;
/** Longest reason or ruled-out text. */
const DETAIL_MAX_CHARS = 300;
/** Facts Now asks about at once; the rest wait under About you. */
const NOW_LIMIT = 3;

const CATEGORY_WORDS: Record<PersonalFactCategory, string> = {
  interest: "Interest", preference: "Preference", plan: "Plan", skill: "Skill", routine: "Routine", decision: "Decision",
};

const CATEGORY_ICONS: Record<PersonalFactCategory, LucideIcon> = {
  interest: Heart, preference: SlidersHorizontal, plan: CalendarDays, skill: GraduationCap, routine: Repeat, decision: Split,
};

/** The profile's rows, in order: what is going on now first, then what holds for longer. Decisions have their own row. */
const KINDS: [PersonalFactCategory, string][] = [
  ["plan", "Plans"], ["preference", "Preferences"], ["interest", "Interests"], ["skill", "Skills"], ["routine", "Routines"],
];

/** How suggested facts usually open. Under a heading that already says the kind, this part is quieter than the subject. */
const LEAD_IN = /^(?:interested in|planning(?: (?:to|an?|the))?|learning(?: (?:to|about|how to))?|prefers(?: to)?)\s+(?=\S)/i;

/** Kinds that are usually a choice, so a Yes is followed by asking why. */
const ASKS_WHY = new Set<PersonalFactCategory>(["plan", "preference"]);

/** Kinds that can be a choice, so editing one offers a reason. Interests and routines rarely are. */
const CHOICES = new Set<PersonalFactCategory>(["plan", "preference", "skill", "decision"]);

const isDecision = (fact: PersonalFact) => fact.category === "decision" || Boolean(fact.reason || fact.ruledOut);

const SOURCE_WORDS: Record<PersonalFactEvidence["source"], string> = { app: "app use", page: "page visit", search: "search" };
const SOURCE_ICONS: Record<PersonalFactEvidence["source"], LucideIcon> = { app: AppWindow, page: Globe, search: Search };
/** Sites and apps a card names before it counts the rest. */
const SOURCE_LIMIT = 2;
/** The day strip covers at least a week; past this it would be unreadable, so only the words are shown. */
const STRIP_MIN_DAYS = 7;
const STRIP_MAX_DAYS = 35;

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
const yearFormat = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year: "numeric" });
/** "YYYY-MM-DD" as a local day, with its year when that isn't this one. */
function calendarDay(date: string): string {
  const [year, month, dayOfMonth] = date.split("-").map(Number);
  return (year === new Date().getFullYear() ? dayFormat : yearFormat).format(new Date(year, month - 1, dayOfMonth));
}
/** Today as "YYYY-MM-DD", on this Mac's calendar. */
function today(): string {
  const now = new Date();
  return [now.getFullYear(), now.getMonth() + 1, now.getDate()].map((part) => String(part).padStart(2, "0")).join("-");
}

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

function CategoryTile({ category }: { category: PersonalFactCategory }) {
  const Icon = CATEGORY_ICONS[category];
  return <span className="fact-tile" aria-hidden="true"><Icon size={17} /></span>;
}

const startOfDay = (seconds: number) => new Date(new Date(seconds * 1000).setHours(0, 0, 0, 0));

/** The calendar days evidence was seen on, among the days around them. Local days, so a clock change never shifts one. */
function dayStrip(evidence: PersonalFactEvidence[]) {
  const cited = new Map(evidence.map((item) => [startOfDay(item.at).getTime(), item.at]));
  const times = [...cited.keys()].sort((a, b) => a - b);
  const seen = times.map((time) => day(cited.get(time)!));
  const cells: { time: number; cited: boolean }[] = [];
  const cursor = new Date(times[times.length - 1]);
  while (cells.length < STRIP_MAX_DAYS && (cells.length < STRIP_MIN_DAYS || cursor.getTime() >= times[0])) {
    cells.unshift({ time: cursor.getTime(), cited: cited.has(cursor.getTime()) });
    cursor.setDate(cursor.getDate() - 1);
  }
  return { cells: cells[0].time <= times[0] ? cells : [], seen };
}

/** The days a fact was seen on, as a strip and in words. */
function SeenDays({ fact }: { fact: PersonalFact }) {
  // The app sends only the newest items, so days are counted only when they reach back to the first one.
  const complete = evidenceIsComplete(fact);
  const { cells, seen } = dayStrip(fact.evidence);
  return (
    <>
      {complete && cells.length > 0 && (
        <div className="fact-days" role="img" aria-label={`Seen on ${seen.join(", ")}`}>
          {cells.map((cell) => <i key={cell.time} className={cell.cited ? "is-cited" : undefined} />)}
        </div>
      )}
      <p>{!complete ? `Seen from ${supportedDays(fact)}` : seen.length === 1 ? `Seen on ${seen[0]}` : `Seen on ${seen.length} days, ${seen[0]} to ${seen[seen.length - 1]}`}</p>
    </>
  );
}

const evidenceIsComplete = (fact: PersonalFact) =>
  startOfDay(fact.firstSupportedAt).getTime() >= Math.min(...fact.evidence.map((item) => startOfDay(item.at).getTime()));

/** What a suggestion rests on, at a glance: the days and the sites or apps it cites. Only what is still there and allowed. */
function EvidenceGlance({ fact }: { fact: PersonalFact }) {
  if (!fact.evidence.length) {
    return (
      <p className="fact-glance-note">
        {fact.evidenceHidden && !fact.evidenceExpired && <EyeOff size={14} aria-hidden="true" />}
        {fact.evidenceExpired ? `From ${supportedDays(fact)}. That activity has since been deleted.` : fact.evidenceHidden ? "Its activity is hidden by your exclusions." : `From ${supportedDays(fact)}`}
      </p>
    );
  }
  const complete = evidenceIsComplete(fact);
  const sources = new Map(fact.evidence.map((item) => [item.site || item.app, item.site && item.source === "app" ? "page" as const : item.source]));
  const more = sources.size - SOURCE_LIMIT;
  return (
    <div className="fact-glance">
      <SeenDays fact={fact} />
      <ul className="fact-sources" aria-label="Sites and apps">
        {[...sources].slice(0, SOURCE_LIMIT).map(([name, source]) => {
          const Icon = SOURCE_ICONS[source];
          return <li key={name} title={name}><Icon size={13} aria-hidden="true" /><span>{name}</span></li>;
        })}
        {more > 0 && <li>{complete ? `${more} more` : "and more"}</li>}
      </ul>
    </div>
  );
}

function EvidenceRow({ item }: { item: PersonalFactEvidence }) {
  const Icon = SOURCE_ICONS[item.source];
  return (
    <li>
      <Icon size={14} aria-hidden="true" />
      <div>
        <span>{item.title || item.site || item.app}</span>
        <small>
          {[item.app, item.title ? item.site : null, SOURCE_WORDS[item.source]].filter(Boolean).join(" · ")}
          {" · "}<a className="now-link" href={activityHref(new Date(item.at * 1000).toISOString())} title="See in Activity"><time dateTime={new Date(item.at * 1000).toISOString()}>{momentFormat.format(new Date(item.at * 1000))}</time></a>
        </small>
      </div>
    </li>
  );
}

function EvidenceList({ fact }: { fact: PersonalFact }) {
  return (
    <>
      {fact.evidence.length > 0 && (
        <ul>{fact.evidence.map((item) => <EvidenceRow key={item.eventId} item={item} />)}</ul>
      )}
      {fact.evidenceExpired
        ? <p>Based on activity from {supportedDays(fact)}. That activity has been deleted, because Memoprism keeps detailed activity for 30 days.</p>
        : fact.evidenceHidden
          ? <p>The activity behind this is hidden by your exclusions.</p>
          : fact.evidence.length === 0 && <p>You confirmed this yourself. No activity is linked to it.</p>}
    </>
  );
}

function WhyThis({ fact }: { fact: PersonalFact }) {
  return (
    <details className="fact-drawer">
      <summary aria-label={`Why this? ${fact.text}`}><ChevronRight size={14} aria-hidden="true" />Why this?</summary>
      <EvidenceList fact={fact} />
    </details>
  );
}

/** A fact's exact words, its usual opening quieter than its subject. */
function FactWords({ text }: { text: string }) {
  const lead = LEAD_IN.exec(text)?.[0] ?? "";
  return <span className="fact-line-text">{lead && <span className="fact-line-lead">{lead}</span>}{text.slice(lead.length)}</span>;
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
 * What only the user can say about a choice, and for a plan (`endsOn` is set)
 * its last day. `asking` puts the first
 * as a question and holds the second back until there is a reason.
 */
export function DetailFields({ details, onChange, autoFocus = false, asking = false }: { details: DecisionDetails; onChange: (details: DecisionDetails) => void; autoFocus?: boolean; asking?: boolean }) {
  return (
    <>
      {details.endsOn !== undefined && (
        <TextField size="sm" type="date" label={asking ? "When does it end? (optional)" : "Ends (optional)"} hint="AI apps stop getting it the day after." min={today()} value={details.endsOn} onChange={(event) => onChange({ ...details, endsOn: event.target.value })} />
      )}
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
    if (draft.trim()) onSubmit(draft.trim(), details && { ...details, reason: details.reason.trim(), ruledOut: details.ruledOut.trim() });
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

/** A decision at a glance: what was chosen against what was ruled out, and why in the user's own words. */
function DecisionBody({ fact, earlier = false }: { fact: PersonalFact; earlier?: boolean }) {
  return (
    <>
      <div className={`decision-sides${fact.ruledOut ? " has-both" : ""}`}>
        <div className="decision-side is-chosen">
          <span className="decision-mark" aria-hidden="true">{earlier ? <History size={15} /> : <Check size={15} />}</span>
          <div>
            <small>{earlier ? "Chosen before" : "Chosen"}</small>
            <span className="decision-text">{fact.text}</span>
          </div>
        </div>
        {fact.ruledOut && (
          <div className="decision-side is-ruled-out">
            <span className="decision-mark" aria-hidden="true"><X size={15} /></span>
            <div><small>Ruled out: </small><s className="decision-text">{fact.ruledOut}</s></div>
          </div>
        )}
      </div>
      {fact.reason && <p className="decision-reason"><small>Why: </small><q>{fact.reason}</q></p>}
    </>
  );
}

type OnDone = (outcome: PersonalFactAction | "gone", fact: PersonalFact) => void;

/** A suggestion (Yes, Edit, No), or a plan that ended or a fact gone quiet (Still true? Yes, No). */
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
    <li className={`fact-card${stale ? " is-stale" : ""}${editing ? " is-editing" : ""}`}>
      <div className="fact-card-body">
        <div className="fact-card-claim">
          <div className="fact-card-head">
            <CategoryTile category={fact.category} />
            <div>
              <strong>{CATEGORY_WORDS[fact.category]}</strong>
              <small>{stale ? "You approved it" : "Memoprism's guess"}</small>
            </div>
            {stale && <span className="fact-stale-tag"><History size={13} aria-hidden="true" />Still true?</span>}
          </div>
          <p className="fact-card-text">{fact.text}</p>
          {/* Yes shares these too, so they are shown before the answer. */}
          {(fact.reason || fact.ruledOut) && (
            <p className="fact-card-details">
              {fact.reason && <span>Why: {fact.reason}</span>}
              {fact.ruledOut && <span>Ruled out: {fact.ruledOut}</span>}
            </p>
          )}
        </div>
        {!editing && (stale
          ? <p className="fact-glance-note">{fact.ended && fact.endsOn
            ? `It ended on ${calendarDay(fact.endsOn)}, so AI apps no longer get it. Yes shares it again with no end.`
            : `Nothing since ${day(Math.max(fact.lastSupportedAt, fact.confirmedAt ?? 0))}, so AI apps no longer get it.`}</p>
          : <EvidenceGlance fact={fact} />)}
        {editing && <FactForm label="Edit the wording" initial={{ text: fact.text }} submitLabel="Save and approve" busy={busy} onSubmit={(text) => void run("approve", text)} onCancel={stopEditing} />}
      </div>
      {!editing && (
        <div className="fact-card-actions" role="group" aria-label={stale ? `Still true? ${fact.text}` : fact.text}>
          <Button className="fact-yes" size="sm" variant="secondary" icon={<Check size={15} />} disabled={busy} onClick={() => void run(stale ? "still_true" : "approve")}>Yes</Button>
          {!stale && <Button ref={editButton} size="sm" variant="ghost" disabled={busy} onClick={() => setEditing(true)}>Edit</Button>}
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => void run(stale ? "no_longer_true" : "reject")}>No</Button>
        </div>
      )}
      <div className="fact-card-foot">
        {error && <p className="now-error" role="alert">{error}</p>}
        <WhyThis fact={fact} />
      </div>
    </li>
  );
}

/**
 * An approved fact or decision: edit it, or delete it after confirming. A fact
 * is one line that opens to why it is there and what can be done with it. A
 * decision can also be changed, which keeps the old one as history.
 */
function ConfirmedFact({ fact, act, onDone }: { fact: PersonalFact; act: Act; onDone: OnDone }) {
  const [open, setOpen] = useState(false);
  const [form, setForm] = useState<"edit" | "change">();
  const [deleting, setDeleting] = useState(false);
  const { busy, error, run } = useRowAction(fact, act, onDone);
  const editButton = useRef<HTMLButtonElement>(null);
  const detailId = useId();
  const decision = isDecision(fact);
  const noun = decision ? "decision" : "fact";
  const details: DecisionDetails = { reason: fact.reason ?? "", ruledOut: fact.ruledOut ?? "", ...(fact.category === "plan" && { endsOn: fact.endsOn ?? "" }) };
  const close = () => {
    setForm(undefined);
    setTimeout(() => editButton.current?.focus(), 0);
  };
  const edit = (text: string, next?: DecisionDetails) => {
    if (text === fact.text && (!next || (next.reason === details.reason && next.ruledOut === details.ruledOut && next.endsOn === details.endsOn))) return close();
    void run("edit", text, next).then((saved) => { if (saved) close(); });
  };
  const provenance = [
    decision && fact.category !== "decision" ? CATEGORY_WORDS[fact.category] : undefined,
    fact.confirmedAt ? `You ${decision ? "decided" : "approved"} it ${day(fact.confirmedAt)}` : "You approved it",
    fact.userEdited ? "edited by you" : undefined,
    decision && fact.endsOn ? `ends ${calendarDay(fact.endsOn)}` : undefined,
  ].filter(Boolean).join(" · ");
  const forms = (
    <>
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
    </>
  );
  const deleteDialog = <DeleteDialog fact={fact} noun={noun} open={deleting} onOpenChange={setDeleting} onConfirm={() => run("delete").then(() => undefined)} />;
  if (decision) {
    return (
      <li className="decision-card">
        <DecisionBody fact={fact} />
        <div className="decision-foot">
          <small>{provenance}</small>
          {!form && (
            <div className="fact-tools">
              <Button size="sm" variant="ghost" aria-label={`Changed my mind: ${fact.text}`} disabled={busy} onClick={() => setForm("change")}>Changed my mind</Button>
              <IconButton ref={editButton} variant="ghost" size="sm" label={`Edit decision: ${fact.text}`} title="Edit" icon={<Pencil size={15} />} disabled={busy} onClick={() => setForm("edit")} />
              <IconButton variant="ghost" size="sm" label={`Delete decision: ${fact.text}`} title="Delete" icon={<Trash2 size={15} />} disabled={busy} onClick={() => setDeleting(true)} />
            </div>
          )}
        </div>
        <div className="fact-card-foot">
          {forms}
          {fact.category !== "decision" && <WhyThis fact={fact} />}
        </div>
        {deleteDialog}
      </li>
    );
  }
  return (
    <li className={`fact-line${open ? " is-open" : ""}`}>
      <button type="button" className="fact-line-toggle" aria-expanded={open} aria-controls={open ? detailId : undefined} onClick={() => { setOpen(!open); setForm(undefined); }}>
        <FactWords text={fact.text} />
        {fact.endsOn && <small>ends {calendarDay(fact.endsOn)}</small>}
        <ChevronRight size={15} aria-hidden="true" />
      </button>
      {open && (
        <div className="fact-line-detail" id={detailId}>
          {!form && (
            <div className="fact-drawer">
              <strong>Why this?</strong>
              {fact.evidence.length > 0 && <div className="fact-glance"><SeenDays fact={fact} /></div>}
              <EvidenceList fact={fact} />
            </div>
          )}
          {forms}
          {!form && (
            <div className="fact-line-foot">
              <small>{provenance}</small>
              <div className="fact-tools">
                <Button ref={editButton} size="sm" variant="ghost" icon={<Pencil size={14} />} aria-label={`Edit fact: ${fact.text}`} disabled={busy} onClick={() => setForm("edit")}>{!CHOICES.has(fact.category) ? "Edit" : fact.category === "plan" ? "Edit, or add its end or why" : "Edit, or add why"}</Button>
                <Button size="sm" variant="ghost" icon={<Trash2 size={14} />} aria-label={`Delete fact: ${fact.text}`} disabled={busy} onClick={() => setDeleting(true)}>Delete</Button>
              </div>
            </div>
          )}
        </div>
      )}
      {deleteDialog}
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
    <li className="decision-card is-earlier">
      <DecisionBody fact={fact} earlier />
      <div className="decision-foot">
        <small>{fact.replacedAt ? `You changed it ${day(fact.replacedAt)}` : "You changed it"}</small>
        <div className="fact-tools">
          <IconButton variant="ghost" size="sm" label={`Delete earlier decision: ${fact.text}`} title="Delete" icon={<Trash2 size={15} />} disabled={busy} onClick={() => setDeleting(true)} />
        </div>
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
  const [details, setDetails] = useState<DecisionDetails>({ reason: "", ruledOut: "", ...(fact.category === "plan" && { endsOn: "" }) });
  const { busy, error, run } = useRowAction(fact, act, onSaved);
  const empty = !details.reason.trim() && !details.ruledOut.trim() && !details.endsOn;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!empty) void run("edit", fact.text, { ...details, reason: details.reason.trim(), ruledOut: details.ruledOut.trim() });
  };
  return (
    <form className="fact-followup" aria-label="Why you chose this" onSubmit={submit}>
      <div className="fact-followup-head"><CategoryTile category={fact.category} /><p>“{fact.text}”</p></div>
      <div className="fact-edit has-details">
        <DetailFields asking details={details} onChange={setDetails} />
        <div className="fact-form-actions">
          <Button type="submit" size="sm" variant="primary" disabled={busy || empty}>Save</Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={onSkip}>Skip</Button>
        </div>
      </div>
      <p className="memory-section-note">AI apps you let read your profile get your reason with this fact, so their suggestions can fit it. Memoprism never guesses it.</p>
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
      onSaved={(outcome, fact) => { setMessage(outcome === "gone" ? doneMessage("gone", fact) : "Saved with what you added."); stopAsking(); }}
      onSkip={() => { setMessage(asking.category === "plan" ? "Skipped. You can add its end or why under About you at any time." : "Skipped. You can add why under About you at any time."); stopAsking(); }}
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
        <p>Memoprism will suggest short facts here, such as “Planning a trip to Tokyo”. You say yes or no, and only a yes is shared with AI apps you let read your profile.</p>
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

/** Facts to re-check, then new suggestions, at most three. */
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
      <ul className="fact-cards">
        {waiting.slice(0, NOW_LIMIT).map((fact) => <FactQuestion key={fact.id} fact={fact} act={act} onDone={onDone} />)}
      </ul>
      <p className="fact-status" role="status">{message}</p>
      {question}
    </section>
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
    <SheetRow
      icon={Split}
      heading={<h3 ref={headingRef} tabIndex={-1}>Decisions</h3>}
      action={!adding && <Button ref={addButton} size="sm" variant="ghost" icon={<Plus size={14} />} onClick={() => setAdding(true)}>Add decision</Button>}
    >
      <ul className="decision-cards">
        {adding && (
          <li className="decision-card">
            <FactForm label="What did you decide?" initial={{ text: "", details: { reason: "", ruledOut: "" } }} submitLabel="Save decision" busy={busy} onSubmit={(text, details) => void save(text, details)} onCancel={close} />
            {error && <p className="now-error" role="alert">{error}</p>}
          </li>
        )}
        {current.map((fact) => <ConfirmedFact key={fact.id} fact={fact} act={act} onDone={onDone} />)}
      </ul>
      {!current.length && !adding && <p className="sheet-empty">No decisions yet. Add one, or say why when you approve a fact.</p>}
      <p className="sheet-note">Apps can get what you chose, why, and what you ruled out, so they don't suggest it again. A project's own decisions stay on its page in Projects.</p>
    </SheetRow>
  );
}

/** One row of the profile: what kind of thing on the left, the things themselves on the right. */
export function SheetRow({ icon: Icon, heading, action, children }: { icon: LucideIcon; heading: ReactNode; action?: ReactNode; children: ReactNode }) {
  return (
    <div className="sheet-row memory-group">
      <div className="sheet-label">
        <div><Icon size={17} aria-hidden="true" />{heading}</div>
        {action}
      </div>
      <div className="sheet-body">{children}</div>
    </div>
  );
}

/** Approved facts by kind, one row each. Kinds without a fact are left out. */
function FactKinds({ facts, act, onDone }: { facts: PersonalFact[]; act: Act; onDone: OnDone }) {
  return KINDS.map(([category, title]) => {
    const list = facts.filter((fact) => fact.category === category);
    return list.length > 0 && (
      <SheetRow key={category} icon={CATEGORY_ICONS[category]} heading={<h4>{title}</h4>}>
        <ul className="fact-lines-list">{list.map((fact) => <ConfirmedFact key={fact.id} fact={fact} act={act} onDone={onDone} />)}</ul>
      </SheetRow>
    );
  });
}

type Facts = ReturnType<typeof usePersonalFacts>;

/** About you, part one: every question Memoprism has, "Still true?" first. Nothing here is shared. */
export function WaitingFacts({ facts }: { facts: Facts }) {
  const { data, error, act } = facts;
  const { heading, message, onDone, question } = useAnswerFeedback(data, act);
  const waiting = data ? [...data.needsReview, ...data.suggested] : [];
  return (
    <section className="about-part" aria-labelledby="profile-waiting-title">
      <div className="about-part-head">
        <span className="about-part-icon is-waiting" aria-hidden="true"><MessageCircleQuestion size={20} /></span>
        <div>
          <h2 id="profile-waiting-title" ref={heading} tabIndex={-1}>Waiting for you</h2>
          <p>AI apps don't get these. Yes moves a fact to the shared list below.</p>
        </div>
      </div>
      <p className="fact-status" role="status">{message}</p>
      {question}
      {error && <p className="now-error" role="alert">{error}</p>}
      {waiting.length > 0 && <ul className="fact-cards">{waiting.map((fact) => <FactQuestion key={fact.id} fact={fact} act={act} onDone={onDone} />)}</ul>}
      {data && !waiting.length && <p className="fact-empty">Nothing right now. Memoprism suggests a fact when related activity shows up on different days.</p>}
    </section>
  );
}

/** About you, part two, as one sheet: approved facts by kind, then decisions, then what the page adds. */
export function SharedFacts({ facts, children }: { facts: Facts; children?: ReactNode }) {
  const { data, act, add } = facts;
  const { heading, decisionsHeading, message, setMessage, onDone } = useAnswerFeedback(data, act);
  const shared = data?.confirmed.filter((fact) => fact.shared) ?? [];
  const plain = shared.filter((fact) => !isDecision(fact));
  return (
    <>
      <p className="fact-status" role="status">{message}</p>
      <div className="profile-sheet">
        {data && (
          <>
            <div className="memory-group sheet-facts">
              <h3 ref={heading} tabIndex={-1} className="facts-sr">Facts</h3>
              <FactKinds facts={plain} act={act} onDone={onDone} />
              {!plain.length && <p className="sheet-empty">No facts yet. The ones you say Yes to appear here, grouped into plans, preferences, interests, skills and routines.</p>}
            </div>
            <Decisions headingRef={decisionsHeading as Ref<HTMLHeadingElement>} current={shared.filter(isDecision)} act={act} add={add} onDone={onDone} onAdded={() => setMessage("Decision saved. AI apps you let read your profile get it when it fits what they ask.")} />
          </>
        )}
        {children}
      </div>
    </>
  );
}

/** Approved, but kept from AI apps because it names something the user excludes. */
export function UnsharedFacts({ facts }: { facts: Facts }) {
  const { data, act } = facts;
  const { heading, message, onDone } = useAnswerFeedback(data, act);
  const unshared = data?.confirmed.filter((fact) => !fact.shared) ?? [];
  if (!unshared.length && !message) return null;
  const plain = unshared.filter((fact) => !isDecision(fact));
  const decisions = unshared.filter(isDecision);
  return (
    <div className="memory-group fact-group">
      <h3 ref={heading} tabIndex={-1}>Approved, but not shared</h3>
      <p className="fact-group-note">These name an app or site you exclude.</p>
      <p className="fact-status" role="status">{message}</p>
      {unshared.length > 0 && (
        <div className="profile-sheet">
          <FactKinds facts={plain} act={act} onDone={onDone} />
          {decisions.length > 0 && (
            <SheetRow icon={Split} heading={<h4>Decisions</h4>}>
              <ul className="decision-cards">{decisions.map((fact) => <ConfirmedFact key={fact.id} fact={fact} act={act} onDone={onDone} />)}</ul>
            </SheetRow>
          )}
        </div>
      )}
    </div>
  );
}

/** Decisions the user has changed since: history only, folded. */
export function EarlierDecisions({ facts }: { facts: Facts }) {
  const { data, act } = facts;
  const { decisionsHeading, message, onDone } = useAnswerFeedback(data, act);
  if (!data?.earlier.length && !message) return null;
  return (
    <div className="memory-group fact-group">
      <p className="fact-status" role="status">{message}</p>
      {data && data.earlier.length > 0 && (
        <details className="fact-drawer earlier-decisions">
          <summary ref={decisionsHeading}><ChevronRight size={14} aria-hidden="true" />Earlier decisions ({data.earlier.length})</summary>
          <p>You changed your mind about these.</p>
          <ul className="decision-cards">{data.earlier.map((fact) => <EarlierDecision key={fact.id} fact={fact} act={act} onDone={onDone} />)}</ul>
        </details>
      )}
    </div>
  );
}
