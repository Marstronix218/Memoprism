import {
  AppWindow, ArrowUp, ArrowUpRight, Bot, Check, ChevronDown, ChevronRight, CircleCheck, CircleHelp, ClipboardCheck, Copy, Eye, FileText, Folder, FolderPlus, GitCompareArrows, Globe,
  Heart, History, Inbox, KeyRound, Lightbulb, Link2, OctagonAlert, Paperclip, Pin, Plus, RotateCcw, Ruler, ScanText, Search, Signpost, SquarePen, StickyNote, Target,
  UserCheck, X, type LucideIcon,
} from "lucide-react";
import { FormEvent, KeyboardEvent as ReactKeyboardEvent, ReactNode, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Spinner } from "@/components/ui/spinner";
import { Answer, AnswerProgress, NoAnswerNote } from "../components/AnswerProgress";
import { CapturePauseControls, useCaptureSummary } from "../components/CaptureControls";
import { FactsToReview, FirstFactsNote } from "../components/PersonalFacts";
import { conflictOf, decisionLabel } from "../components/ProjectMemory";
import { PredictionSection } from "../components/PredictionSection";
import { provenanceWords, relativeSeconds } from "../components/ProjectMemory";
import { RefreshProblem } from "../components/projects/progress/RefreshProblem";
import { ProjectMark } from "../components/projects/ProjectMark";
import { requestCreateProject } from "../components/projects/projectShared";
import { errorMessage } from "../components/ui";
import { useModelStatus } from "../hooks/useModelStatus";
import { useProjectsProgress } from "../hooks/useProjectProgress";
import { useResource } from "../hooks/useResource";
import { useReviewOffer } from "../hooks/useReviewOffer";
import { useWithdrawn } from "../hooks/useWithdrawn";
import { reopenableWebUrl, useNow } from "../lib/activityDetails";
import { api, isDesktopRuntime } from "../lib/api";
import { asksAboutDecisions, cancelAnswer, isLookup, newAttempt, prepareAnswer, requestAnswer, STOPPED, waitsFor, type AnswerState } from "../lib/askModel";
import { domainFromUrl, formatRelativeTime } from "../lib/format";
import { dayLabel, reviewConsequence } from "../lib/progressFormat";
import {
  DEFAULT_BRIEF_SECTIONS,
  buildBrief,
  buildRecap,
  confirmedNotes,
  displayUrl,
  goalForThread,
  unresolvedForThread,
  type BriefSections,
  type WorkRecap,
} from "../lib/workRecap";
import { getConversation, setConversation, useConversation, type Exchange } from "../lib/nowConversation";
import { activityHref, projectHref, searchHref } from "../lib/routes";
import { useAppStatus } from "../state/AppStatus";
import { clientDisplayLabel } from "./AgentsPage";
import { RecentWork, recallExamples, useNowActivity } from "./RecentWork";
import type {
  AgentProjectReport,
  BriefSectionId,
  ChatMessage,
  McpRequest,
  MemoryKind,
  MemoryProvenance,
  ModelStatus,
  NowActivity,
  PredictionDashboard,
  ProjectBrief,
  ProjectMemory,
  ProjectMemoryItem,
  ProjectRecord,
  ProjectsProgress,
  ReviewCandidate,
  WorkSearchHit,
  WorkSearchResult,
  WorkThread,
} from "../types";
import "../components/facts.css";
import "./home.css";
import "./search.css";

/** Fired by the command menu so "Ask" lands in Now's input. */
export const FOCUS_ASK_EVENT = "memoprism:focus-ask";
export { resetNowConversation } from "../lib/nowConversation";

const MAX_SEARCH_CHARS = 500;
const HITS_LIMIT = 5;
/** Projects under "Continue working". */
const CONTINUE_LIMIT = 4;
/** Items under "Recently remembered", from the last 30 days. */
const REMEMBERED_LIMIT = 4;
const REMEMBERED_WINDOW_SECONDS = 30 * 86_400;
/** Agent updates count as new for a week. */
const AGENT_UPDATE_WINDOW_SECONDS = 7 * 86_400;

let focusAskPending = false;

/** Focuses Now's input: immediately when it is mounted, otherwise as soon as it mounts. */
export function requestAskFocus() {
  focusAskPending = true;
  window.dispatchEvent(new Event(FOCUS_ASK_EVENT));
}

/**
 * Now starts with recall across all work, even without a project or a model.
 * A project's objective and decisions live on its Overview.
 */
export function NowPage() {
  const chatting = useConversation().length > 0;
  const activity = useNowActivity();
  const { data, failure, retry } = useProjectsProgress("7d");
  // Pending work and questions are about the present: without a check, older ones are not shown.
  const progress = failure ? undefined : data;
  return (
    <div className={`page now-page home-page${chatting ? " is-chatting" : ""}`}>
      <header className="now-header">
        <h1>Now</h1>
        <TrustLine latest={activity.data?.lastRecordedAt ?? 0} />
      </header>
      <div className="now-main">
        <AskPanel activity={activity.data} />
        {!chatting && <RecentWork activity={activity} />}
        <ContinueWorking showingRecent={!chatting && !activity.hidden && Boolean(activity.data?.recent.length)} progress={progress} failure={failure} onRetry={retry} />
        {!chatting && <FactsToReview />}
        {!chatting && <FirstFactsNote />}
      </div>
      <HomeMemory reviews={progress?.reviews} />
      <LabsPrediction />
    </div>
  );
}

/* Projects --------------------------------------------------------------- */

const nameKey = (name: string) => name.trim().toLowerCase().replace(/\s+/g, " ");

/** The registry project an older, name-keyed record (memory, agent report) belongs to. */
function projectNamed(projects: ProjectRecord[], ...names: (string | undefined)[]): ProjectRecord | undefined {
  const wanted = new Set(names.filter((name): name is string => Boolean(name)).map(nameKey));
  return projects.find((project) => [project.name, ...project.aliases].some((name) => wanted.has(nameKey(name))));
}

/** Active projects, most recently active first; pinning orders All projects, not this list. */
export function continueWorking(projects: ProjectRecord[]): ProjectRecord[] {
  return projects
    .filter((project) => project.status === "active")
    .sort((a, b) => (b.lastActiveAt ?? 0) - (a.lastActiveAt ?? 0) || b.updatedAt - a.updatedAt)
    .slice(0, CONTINUE_LIMIT);
}

function ContinueWorking({ showingRecent, progress, failure, onRetry }: { showingRecent: boolean; progress?: ProjectsProgress; failure?: string; onRetry: () => Promise<unknown> }) {
  const { projects } = useAppStatus();
  const capture = useCaptureSummary();
  const now = useNow(60_000);
  const [briefFor, setBriefFor] = useState<string>();
  const briefId = useId();
  const cardsRef = useRef<HTMLUListElement>(null);
  const all = projects.data ?? [];
  const list = continueWorking(all);
  const suggested = all.filter((project) => project.status === "suggested").length;
  const briefed = list.find((project) => project.id === briefFor);

  // The panel sits below the cards, away from its button: closing it returns there.
  const closeBrief = () => {
    cardsRef.current?.querySelector<HTMLButtonElement>('button[aria-expanded="true"]')?.focus();
    setBriefFor(undefined);
  };

  return (
    <section tabIndex={-1} className="home-block refresh-home" aria-labelledby="home-continue-title">
      <div className="home-block-head">
        <h2 id="home-continue-title">Continue working</h2>
        {list.length > 0 && <a className="now-link" href="#/projects">All projects <ChevronRight size={14} aria-hidden="true" /></a>}
      </div>
      {projects.loading && !projects.data ? (
        <p className="now-quiet" role="status"><Spinner size={14} /> Loading your projects…</p>
      ) : projects.error && !projects.data ? (
        <p className="now-error" role="alert">Couldn't load your projects: {projects.error} <Button variant="secondary" size="sm" onClick={() => void projects.reload()}>Try again</Button></p>
      ) : list.length === 0 ? (
        <div className="home-blank">
          <p>No projects yet. Create one for work you want Memoprism to keep together{suggested > 0 ? ", or review the ones it noticed" : ""}.</p>
          <div className="home-blank-actions">
            <Button variant="primary" size="sm" icon={<Plus size={15} />} onClick={requestCreateProject}>Create project</Button>
            {suggested > 0 && <a className="ghost-button" href="#/projects">Review {suggested} suggested project{suggested === 1 ? "" : "s"}</a>}
          </div>
          <CaptureNote />
        </div>
      ) : (
        <>
          {failure && <RefreshProblem className="now-error" what="Couldn't check for pending work and updates to review" error={failure} onRetry={onRetry} />}
          <ul ref={cardsRef} className="home-cards" data-count={list.length}>
            {list.map((project, index) => {
              const next = progress?.projects.find((row) => row.projectId === project.id)?.next;
              return (
              <li key={project.id} className={`home-card${index === 0 ? " is-featured" : ""}`}>
                <ProjectMark project={project} size={index === 0 ? "lg" : "md"} />
                <div className="home-card-title">
                  <a className="card-link" href={projectHref(project.id)} title={project.name}>{project.name}</a>
                  <small>{project.lastActiveAt ? relativeSeconds(project.lastActiveAt, now) : "No activity linked yet"}</small>
                </div>
                {(project.latestHeadline || next) && (
                  <div className="home-card-latest">
                    {project.latestHeadline && <p title={project.latestHeadline}>{project.latestHeadline}</p>}
                    {next && <p className="home-card-next" title={next.text}><small>Pending: </small><span>{next.text}</span> <small>{next.sourceLabel} · {dayLabel(next.at, now)}</small></p>}
                  </div>
                )}
                <button
                  type="button"
                  className="home-card-brief"
                  aria-expanded={briefFor === project.id}
                  aria-controls={briefFor === project.id ? briefId : undefined}
                  aria-label={`Prepare an AI brief for ${project.name}`}
                  onClick={() => setBriefFor((current) => (current === project.id ? undefined : project.id))}
                >
                  <Copy size={14} aria-hidden="true" />Prepare an AI brief
                </button>
              </li>
              );
            })}
          </ul>
          {briefed && (
            <div id={briefId} className="home-brief" role="group" aria-labelledby={`${briefId}-title`}>
              <h3 id={`${briefId}-title`}>AI brief for {briefed.name}</h3>
              <ProjectBriefPanel projectId={briefed.id} name={briefed.name} onClose={closeBrief} />
            </div>
          )}
          {!list.some((project) => project.lastActiveAt) && (!showingRecent || capture.mode !== "capturing") && (
            <div className="home-blank">
              <p>No activity on your projects yet. As you work, Memoprism links what it sees to them.</p>
              <CaptureNote />
            </div>
          )}
        </>
      )}
    </section>
  );
}

/** Why there may be nothing new: capture paused or off (with the controls), else where to look. */
function CaptureNote() {
  const capture = useCaptureSummary();
  const { settings } = useAppStatus();
  if (capture.mode === "capturing" || capture.mode === "excluded") {
    return <p className="now-muted"><a className="now-link" href="#/activity">See what's been recorded</a></p>;
  }
  return (
    <>
      <p className="now-muted">{capture.label}. {capture.detail} Memoprism can only recall work it has seen.</p>
      {settings.data && <CapturePauseControls compact />}
    </>
  );
}

/* Needs your attention and Recently remembered ----------------------------- */

type AttentionKind = "request" | "progress" | "suggestion" | "conflict" | "update";

const ATTENTION_ICONS: Record<AttentionKind, LucideIcon> = { request: KeyRound, progress: ClipboardCheck, suggestion: FolderPlus, conflict: GitCompareArrows, update: Inbox };

interface AttentionItem {
  id: string;
  kind: AttentionKind;
  text: string;
  href: string;
  action: string;
  /** What acting on it changes. */
  detail?: string;
  /** The question it asks, which can be put off. */
  reviewId?: string;
}

function count(value: number, one: string, many = `${one}s`): string {
  return `${value} ${value === 1 ? one : many}`;
}

/**
 * Only what the user can act on: agent requests to approve, the one question on
 * offer (`offeredId`), suggested projects to review, memory that conflicts, and agent updates from the last week. Agent
 * reports carry no reviewed state, so they count as new for seven days.
 */
export function attentionItems({ projects, pending, reports, memory, reviews = [], offeredId = null, nowSeconds }: {
  projects: ProjectRecord[];
  pending: McpRequest[];
  reports: AgentProjectReport[];
  memory: ProjectMemory[];
  reviews?: ReviewCandidate[];
  offeredId?: string | null;
  nowSeconds: number;
}): AttentionItem[] {
  const items: AttentionItem[] = [];
  if (pending.length) {
    items.push({ id: "agent-requests", kind: "request", text: `${count(pending.length, "AI app request")} waiting for your approval`, href: "#/agents", action: "Review" });
  }
  const active = projects.filter((project) => project.status === "active");
  // The page and the list of projects load apart, so a question may name one that just left.
  const review = reviews.find((item) => item.id === offeredId);
  const about = active.find((project) => project.id === review?.projectId);
  if (review && about) {
    items.push({ id: "progress", kind: "progress", text: `${about.name}: ${review.question}`, detail: reviewConsequence(review), reviewId: review.id, href: projectHref(about.id), action: "Review" });
  }
  const suggested = projects.filter((project) => project.status === "suggested").length;
  if (suggested) {
    items.push({ id: "suggestions", kind: "suggestion", text: `Memoprism noticed ${count(suggested, "possible project")}`, href: "#/projects", action: "Review" });
  }
  for (const entry of memory) {
    const project = projectNamed(active, entry.project.name, ...entry.project.aliases);
    const current = entry.items.filter((item) => !item.retired);
    const conflicts = current.filter((item) => conflictOf(item, current) && ["current", "open"].includes(item.status)).length;
    if (project && conflicts) {
      items.push({ id: `conflicts-${project.id}`, kind: "conflict", text: `${count(conflicts, "memory item")} in ${project.name} ${conflicts === 1 ? "conflicts" : "conflict"} with another`, href: projectHref(project.id, "context"), action: "Resolve" });
    }
  }
  const updates = new Map<string, { project: ProjectRecord; count: number }>();
  for (const report of reports) {
    if (nowSeconds - report.receivedAt > AGENT_UPDATE_WINDOW_SECONDS) continue;
    const project = projectNamed(active, report.projectName, report.projectKey);
    if (!project) continue;
    updates.set(project.id, { project, count: (updates.get(project.id)?.count ?? 0) + 1 });
  }
  for (const { project, count: value } of updates.values()) {
    items.push({ id: `updates-${project.id}`, kind: "update", text: `${count(value, "new update")} from your AI apps on ${project.name} in the last 7 days`, href: projectHref(project.id, "context"), action: "Review" });
  }
  return items;
}

interface Remembered {
  item: ProjectMemoryItem;
  project: ProjectRecord;
}

/** Decisions and things the user confirmed, newest change first, from active projects. */
export function recentlyRemembered(memory: ProjectMemory[], projects: ProjectRecord[], nowSeconds: number): Remembered[] {
  const active = projects.filter((project) => project.status === "active");
  return memory
    .flatMap((entry) => {
      const project = projectNamed(active, entry.project.name, ...entry.project.aliases);
      if (!project) return [];
      return entry.items
        .filter((item) => !item.retired && (item.provenance === "user_confirmed" || item.kind === "decision")
          && ["current", "open", "recorded"].includes(item.status)
          && nowSeconds - item.updatedAt <= REMEMBERED_WINDOW_SECONDS)
        .map((item) => ({ item, project }));
    })
    .sort((a, b) => b.item.updatedAt - a.item.updatedAt)
    .slice(0, REMEMBERED_LIMIT);
}

const REMEMBERED_KINDS: Record<MemoryKind, { label: string; icon: LucideIcon }> = {
  objective: { label: "Objective", icon: Target },
  decision: { label: "Decision", icon: Signpost },
  blocker: { label: "Blocker", icon: OctagonAlert },
  open_question: { label: "Pending", icon: CircleHelp },
  completed: { label: "Done", icon: CircleCheck },
  finding: { label: "Finding", icon: Lightbulb },
  constraint: { label: "Constraint", icon: Ruler },
  preference: { label: "Preference", icon: Heart },
  fact: { label: "Fact", icon: Pin },
};

const PROVENANCE_ICONS: Record<MemoryProvenance, LucideIcon> = { user_confirmed: UserCheck, agent_reported: Bot, observed: Eye, inferred: Lightbulb };

/** Both read project memory, so they share one request. */
function HomeMemory({ reviews }: { /** Missing until they are known. */ reviews?: ReviewCandidate[] }) {
  const { projects, mcp } = useAppStatus();
  const memory = useResource(() => api.projectMemory(), [], "project-memory");
  const reports = useResource(() => api.agentReports(), [], "agent-reports");
  const offer = useReviewOffer(reviews !== undefined);
  const [error, setError] = useState("");
  const heading = useRef<HTMLHeadingElement>(null);
  const now = useNow(60_000);
  const nowSeconds = Math.floor(now.getTime() / 1000);
  const all = projects.data ?? [];
  const attention = attentionItems({
    projects: all,
    pending: mcp.data?.pending ?? [],
    reports: reports.data ?? [],
    memory: memory.data ?? [],
    reviews,
    offeredId: offer.reviewId,
    nowSeconds,
  });
  const notNow = async (id: string) => {
    setError("");
    heading.current?.focus({ preventScroll: true });
    await offer.hide(id).catch((cause) => setError(errorMessage(cause)));
    // The whole section goes when that was all it had.
    if (document.activeElement === document.body) document.getElementById("home-continue-title")?.closest("section")?.focus({ preventScroll: true });
  };
  const remembered = recentlyRemembered(memory.data ?? [], all, nowSeconds);

  if (!attention.length && !remembered.length && !error) {
    // Hold the right column until it is known to be empty, so the page doesn't change width and back.
    const unknown = [projects, memory, reports].some((resource) => resource.loading && !resource.data);
    return unknown ? <div className="home-pair" /> : null;
  }
  return (
    <div className="home-pair">
      {(attention.length > 0 || error) && (
        <section className="home-block" aria-labelledby="home-attention-title">
          <div className="home-block-head"><h2 ref={heading} tabIndex={-1} id="home-attention-title">Needs your attention</h2></div>
          <ul className="home-tasks">
            {attention.map((item) => {
              const Icon = ATTENTION_ICONS[item.kind];
              return (
                <li key={item.id} className={`home-task is-${item.kind}`}>
                  <div className="home-task-what">
                    <span className="home-task-icon" aria-hidden="true"><Icon size={17} /></span>
                    <span>{item.text}{item.detail && <small>{item.detail}</small>}</span>
                  </div>
                  {item.reviewId && <button type="button" className="now-link" aria-label={`Not now: ${item.text}`} onClick={() => void notNow(item.reviewId!)}>Not now</button>}
                  <a className="home-task-action" href={item.href} aria-label={`${item.action}: ${item.text}`}>{item.action}</a>
                </li>
              );
            })}
          </ul>
          {error && <p className="now-error" role="alert">{error}</p>}
        </section>
      )}
      {remembered.length > 0 && (
        <section className="home-block" aria-labelledby="home-remembered-title">
          <div className="home-block-head"><h2 id="home-remembered-title">Recently remembered</h2></div>
          <ol className="home-trail">
            {remembered.map(({ item, project }) => {
              const { label, icon: Icon } = REMEMBERED_KINDS[item.kind];
              const Source = PROVENANCE_ICONS[item.provenance];
              return (
                <li key={item.id} className="home-memo">
                  <span className="home-memo-icon" aria-hidden="true"><Icon size={16} /></span>
                  <div>
                    <p className="home-memo-kind">
                      <strong>{label}</strong><span aria-hidden="true"> · </span>
                      <span className={`home-memo-source is-${item.provenance}`}><Source size={13} aria-hidden="true" />{provenanceWords(item.provenance, item.sourceAgentName)}</span>
                    </p>
                    <p className="home-memo-text">{item.text}</p>
                    <small><a href={projectHref(project.id, "context")} title={project.name}>{project.name}</a><span>{relativeSeconds(item.updatedAt, now)}</span></small>
                  </div>
                </li>
              );
            })}
          </ol>
        </section>
      )}
    </div>
  );
}

/* Trust: capture, freshness, agents ---------------------------------------- */

function TrustLine({ latest }: { latest: number }) {
  const capture = useCaptureSummary();
  const { mcp, setCapturePause } = useAppStatus();
  const now = useNow(60_000);
  const agents = (mcp.data?.clients ?? []).filter((client) => client.status === "approved");
  const names = agents.map(clientDisplayLabel);

  return (
    <div className="now-trust" aria-label="Memoprism status">
      <span className={`now-trust-capture ${capture.mode}`}>
        <i aria-hidden="true" />{capture.mode === "capturing" ? "Capturing on this Mac" : capture.label}
        {capture.mode === "paused" && <button type="button" className="now-link" onClick={() => void setCapturePause("resume")}>Resume</button>}
        {capture.mode === "off" && <a className="now-link" href="#/settings">Turn on</a>}
      </span>
      {latest > 0 && <span>Last recorded {relativeSeconds(latest, now)}</span>}
      <span>
        {mcp.data?.sharingPaused
          ? "Sharing with AI apps paused"
          : names.length
            ? `${listNames(names)} can use your context`
            : "No AI apps connected"}
        {" "}<a className="now-link" href="#/agents">{names.length ? "Review access" : "Connect one"}</a>
      </span>
    </div>
  );
}

function listNames(names: string[]): string {
  if (names.length <= 2) return names.join(" and ");
  return `${names.slice(0, 2).join(", ")} and ${names.length - 2} more`;
}

/* Ask and search ---------------------------------------------------------- */

export function modelUnavailable(status?: ModelStatus, error?: string): string {
  if (error) return "The on-device model isn't available, so here is what Memoprism found.";
  switch (status?.state) {
    case "downloading": return `The on-device model is downloading (${Math.floor(status.detail.progress * 100)}%). Until it's ready, here is what Memoprism found.`;
    case "verifying":
    case "starting": return "The on-device model is starting. Here is what Memoprism found meanwhile.";
    case "error": return "The on-device model isn't running, so here is what Memoprism found.";
    default: return "Answers need the on-device model, which isn't set up. Here is what Memoprism found.";
  }
}

function resizeComposer(element: HTMLTextAreaElement | null) {
  if (!element) return;
  element.style.height = "auto";
  if (element.value) element.style.height = `${Math.min(element.scrollHeight, 180)}px`;
}

/** Ask or search across all work; a project's own ask lives on its Overview. */
function AskPanel({ activity }: { activity?: NowActivity }) {
  const [draft, setDraft] = useState("");
  /** The user pressed Enter while an answer was on its way. */
  const [heldBack, setHeldBack] = useState(false);
  const exchanges = useConversation();
  const setExchanges = setConversation;
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const transcriptRef = useRef<HTMLDivElement>(null);
  const model = useModelStatus();
  const modelReady = !isDesktopRuntime() || model.status?.state === "ready";
  const busy = exchanges.some((exchange) => exchange.pending);
  const chatting = exchanges.length > 0;
  const last = exchanges[exchanges.length - 1];

  useEffect(() => {
    const focus = () => {
      focusAskPending = false;
      inputRef.current?.focus();
    };
    if (focusAskPending) focus();
    window.addEventListener(FOCUS_ASK_EVENT, focus);
    return () => window.removeEventListener(FOCUS_ASK_EVENT, focus);
  }, []);

  // Bring the newest exchange into view: its question at the top, clamped to the end.
  useLayoutEffect(() => {
    const transcript = transcriptRef.current;
    const newest = transcript?.lastElementChild as HTMLElement | null | undefined;
    if (transcript && newest) transcript.scrollTop = Math.max(0, newest.offsetTop - 12);
  }, [exchanges.length, last?.pending]);

  useEffect(() => {
    if (!busy) setHeldBack(false);
  }, [busy]);

  const update = (id: string, patch: Partial<Exchange>) =>
    setExchanges((current) => current.map((exchange) => (exchange.id === id ? { ...exchange, ...patch } : exchange)));

  const ask = async (question: string, fromDraft = false) => {
    const text = question.trim();
    if (!text) return;
    if (busy) {
      setHeldBack(true);
      return;
    }
    if (fromDraft) {
      setDraft("");
      if (inputRef.current) inputRef.current.style.height = "auto";
    }
    const id = crypto.randomUUID();
    const attempt = modelReady ? newAttempt() : undefined;
    setExchanges((current) => [...current, {
      id,
      question: text,
      kind: "ask",
      modelNote: modelReady ? undefined : modelUnavailable(model.status, model.error),
      pending: true,
      ...attempt,
    }]);

    void api.recordProductEvent("question_asked").catch(() => undefined);
    const search = api.searchWork(text.slice(0, MAX_SEARCH_CHARS))
      .then((result) => { update(id, { search: result }); return result; })
      .catch((cause) => { update(id, { searchError: errorMessage(cause) }); return undefined; });
    await Promise.all([search, attempt && answer(id, attempt.requestId, text, search)]);
    finish(id, attempt?.requestId);
  };

  /** Ends an attempt, unless a newer one has started. */
  const finish = (id: string, requestId?: string) => {
    if (getConversation().find((exchange) => exchange.id === id)?.requestId === requestId) update(id, { pending: false });
  };

  /** Answers one exchange, with the answered ones before it as history. `search` lets a lookup that found nothing skip the model. */
  const answer = (id: string, requestId: string, text: string, search?: Promise<WorkSearchResult | undefined>) => {
    const current = getConversation();
    const history: ChatMessage[] = current
      .slice(0, current.findIndex((exchange) => exchange.id === id))
      .filter((exchange) => exchange.kind === "ask" && exchange.answer)
      .slice(-3)
      .flatMap((exchange) => [
        { id: `${exchange.id}-q`, role: "user" as const, content: exchange.question, createdAt: exchange.answer!.createdAt },
        exchange.answer!,
      ]);
    const message: ChatMessage = { id: `${id}-q`, role: "user", content: text, createdAt: new Date().toISOString() };
    return requestAnswer({
      requestId,
      messages: [...history, message],
      search: history.length ? undefined : search,
      lookup: isLookup(text),
      waiting: () => waitsFor(getConversation().find((exchange) => exchange.id === id), requestId),
      // A skipped answer has nothing left to wait for, even if the stopped request never reports back.
      patch: (state) => update(id, state.skipped ? { ...state, pending: false } : state),
    });
  };

  const stop = (id: string) => {
    update(id, { ...STOPPED, pending: false });
    inputRef.current?.focus();
  };

  const answerAnyway = async (exchange: Exchange) => {
    if (busy) return;
    inputRef.current?.focus();
    const attempt = newAttempt();
    update(exchange.id, { ...attempt, pending: true });
    await answer(exchange.id, attempt.requestId, exchange.question);
    finish(exchange.id, attempt.requestId);
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    void ask(draft, true);
  };

  const startOver = () => {
    setExchanges(() => []);
    inputRef.current?.focus();
  };

  const examples = recallExamples(activity);

  return (
    <section className={`now-ask${chatting ? " is-chatting" : ""}`} aria-label="Ask about your work">
      {chatting && (
        <div className="now-chat-head" data-now-chat="">
          <span className="now-eyebrow">Conversation</span>
          <button type="button" className="now-chat-new" onClick={startOver}>
            <SquarePen size={14} aria-hidden="true" />New chat
          </button>
        </div>
      )}
      {chatting && (
        <div ref={transcriptRef} className="now-transcript" role="region" aria-label="Conversation" tabIndex={0} data-now-chat="">
          {exchanges.map((exchange) => <ExchangeView key={exchange.id} exchange={exchange} onStop={() => stop(exchange.id)} onAnswer={() => void answerAnyway(exchange)} />)}
        </div>
      )}
      <form className="now-ask-form" onSubmit={submit}>
        <label htmlFor="now-ask-input" className="sr-only">Ask about your work</label>
        <textarea
          id="now-ask-input"
          ref={inputRef}
          rows={1}
          maxLength={4000}
          value={draft}
          aria-describedby="now-ask-keys"
          placeholder={chatting ? "Ask a follow-up…" : "Ask about your work or find a page, file or decision…"}
          onChange={(event) => {
            setDraft(event.target.value);
            if (modelReady) prepareAnswer();
            resizeComposer(event.currentTarget);
          }}
          onKeyDown={(event: ReactKeyboardEvent<HTMLTextAreaElement>) => {
            if (event.nativeEvent.isComposing) return;
            if (event.key === "Enter" && !event.shiftKey) {
              event.preventDefault();
              event.currentTarget.form?.requestSubmit();
            } else if (event.key === "Escape") {
              if (draft) {
                event.preventDefault();
                setDraft("");
                event.currentTarget.style.height = "auto";
              }
            }
          }}
        />
        <span id="now-ask-keys" className="sr-only">Enter sends. Shift+Enter adds a line. Escape clears the question.</span>
        <div className="now-ask-bar">
          <span className="now-muted now-ask-scope"><Search size={14} aria-hidden="true" /> All your work</span>
          <button type="submit" className="now-ask-send" disabled={!draft.trim() || busy} aria-label="Ask">
            {busy ? <Spinner size={15} /> : <ArrowUp size={17} />}
          </button>
        </div>
      </form>
      {heldBack && busy && <HeldBackNote />}
      {!modelReady && !model.loading && (
        <p className="now-ask-note" role="status">
          {model.status?.state === "downloading" ? `On-device answers are downloading (${Math.floor(model.status.detail.progress * 100)}%).` : "On-device answers aren't ready yet."}
          {" "}Search still works. <a className="now-link" href="#/settings">Model status</a>
        </p>
      )}
      {!chatting && activity?.lastRecordedAt === null && (
        <p className="now-ask-note">No activity yet. You can search notes and decisions you add in <a className="now-link" href="#/profile">About you</a>.</p>
      )}
      {!chatting && examples.length > 0 && (
        <div className="now-examples" aria-label="Example questions">
          {examples.map(({ icon: Icon, label, question }) => (
            <button
              type="button"
              key={label}
              title={question}
              onClick={() => {
                // The button goes away once the chat opens; keep the keyboard in the composer.
                inputRef.current?.focus();
                void ask(question);
              }}
            >
              <Icon size={15} aria-hidden="true" />{label}
            </button>
          ))}
        </div>
      )}
      <p className="sr-only" role="status" aria-live="polite">{announcement(last)}</p>
    </section>
  );
}

/** A short screen-reader summary of the latest exchange, instead of reading whole answers aloud. */
function announcement(exchange?: Exchange): string {
  if (!exchange) return "";
  if (exchange.pending) return "Looking through your activity…";
  const found = exchange.search ? `${exchange.search.hits.length} result${exchange.search.hits.length === 1 ? "" : "s"} found.` : "";
  return [exchange.answer ? "Answer ready." : exchange.stopped ? "Answer stopped." : exchange.skipped ? "No answer written." : "", found].filter(Boolean).join(" ");
}

/** Shown when Enter is pressed too early: the text stays in the box. */
function HeldBackNote() {
  return <p className="now-ask-note" role="status">Not sent yet: Memoprism is still answering. Your question stays here. Send it once the answer is done, or stop the answer.</p>;
}

function ExchangeView({ exchange, onStop, onAnswer }: { exchange: Exchange; onStop: () => void; onAnswer: () => void }) {
  return (
    <article className="now-exchange" aria-label={exchange.question}>
      <div className="now-msg user">
        <p className="now-question">{exchange.question}</p>
      </div>
      <div className={`now-msg assistant${exchange.pending ? " is-pending" : ""}`}>
        <Answer answer={exchange.answer} partial={exchange.partial} />
        {exchange.answerError && <p className="now-error" role="alert">Couldn't answer: {exchange.answerError}</p>}
        {exchange.modelNote && <p className="now-muted">{exchange.modelNote}</p>}
        {exchange.answeringSince !== undefined
          ? <AnswerProgress since={exchange.answeringSince} partial={exchange.partial} label={exchange.search ? "Preparing an answer…" : "Looking through your activity…"} onStop={onStop} />
          : exchange.pending && !exchange.answer && !exchange.search && <p className="now-muted now-thinking"><Spinner size={13} /> Looking through your activity…</p>}
        <NoAnswerNote stopped={exchange.stopped} skipped={exchange.skipped} search={exchange.search} onAnswer={onAnswer} />
        {exchange.searchError && <p className="now-error" role="alert">Couldn't search your activity: {exchange.searchError}</p>}
        {exchange.search && <SearchHits result={exchange.search} answered={Boolean(exchange.answer)} />}
        {!exchange.pending && (
          <p className="now-muted"><a className="now-link" href={searchHref({ query: exchange.question.slice(0, MAX_SEARCH_CHARS) })}>See all results in Search</a></p>
        )}
      </div>
    </article>
  );
}

/** Why a search came back empty: an empty period, nothing to look for, or no match. */
/** "Which app was I in before this?" checks app switches only; no other search across all work has this range. */
export function isAppSwitchSearch(result: WorkSearchResult): boolean {
  return !result.project && result.rangeLabel === "the last 24 hours";
}

/** What a search that found nothing looked through. Naming a time leaves out more, so the text says so. */
export function searchedText(result?: WorkSearchResult): string {
  if (result?.project) {
    return "What Memoprism searches in a project depends on the question: a clock time covers only the project's activity then, and a day or week leaves out older sessions and memory. Try other words, or no time.";
  }
  return result && result.rangeLabel !== "the last 30 days"
    ? `Memoprism looked only at window and page titles, files, searches and on-screen summaries from ${result.rangeLabel}. To include the facts, decisions and notes you gave it, search without naming a time.`
    : "Memoprism searches window and page titles, files, searches, on-screen summaries, and the facts, decisions and notes you gave it; try other words.";
}

export function emptySearchText(result: WorkSearchResult): string {
  if (result.deleted) return result.deleted.all ? result.deleted.note : `${result.deleted.note} ${emptySearchText({ ...result, deleted: undefined })}`;
  if (result.wholePeriod) {
    return `Memoprism has nothing to show from ${result.rangeLabel}. Apps and sites you excluded, and times when capture was paused, don't appear here.`;
  }
  if (isAppSwitchSearch(result)) return "Memoprism found no other app in front in the last 24 hours.";
  if (!result.terms.length && !result.project) {
    return "The words in that question are too short or too common to search for. Try a page title, file name or subject.";
  }
  return `Nothing from ${result.rangeLabel} matched${result.terms.length ? ` “${result.terms.join(" ")}”` : ""}. ${searchedText(result)}`;
}

/** A range as it reads after a verb: "yesterday", "on December 3", "in September". */
function duringRange(label: string): string {
  const day = "(?:January|February|March|April|May|June|July|August|September|October|November|December) \\d{1,2}(?:, \\d{4})?";
  if (new RegExp(`^(?:[A-Z][a-z]+day, )?${day}$`).test(label)) return `on ${label}`;
  if (new RegExp(`^${day} to ${day}$`).test(label)) return `from ${label}`;
  // "the last 7 days", "September 2025", "Q3", "2025"; not "yesterday" or "this week".
  return /^(?:the\b|[A-Z]|\d)/.test(label) ? `in ${label}` : label;
}

/** Heads what is left of a time whose activity has been deleted. */
export const SAVED_THEN = "What you saved then";

/** What search hits are to an answer: chat doesn't report what it used, so don't say it used these. */
export const SOURCES_NOTE = "Check the answer against these. Memoprism found them with a separate search, so the answer may not have used all of them.";

/** A longer detail starts folded. */
const DETAIL_PREVIEW_CHARS = 220;

function HitDetail({ text }: { text: string }) {
  const [expanded, setExpanded] = useState(false);
  if (text.length <= DETAIL_PREVIEW_CHARS) return <p>{text}</p>;
  const cut = text.slice(0, DETAIL_PREVIEW_CHARS + 1);
  const space = cut.search(/\s\S*$/);
  return (
    <p>
      {expanded ? text : `${cut.slice(0, space > 0 ? space : DETAIL_PREVIEW_CHARS)}…`}{" "}
      <button type="button" className="now-link" aria-expanded={expanded} onClick={() => setExpanded((open) => !open)}>{expanded ? "Show less" : "Show all"}</button>
    </p>
  );
}

/** When something was seen, in local time, linked to that place in Activity. */
function SeenAt({ at }: { at: string }) {
  const time = new Date(at);
  if (Number.isNaN(time.getTime())) return null;
  return <a className="hit-when" href={activityHref(at)} aria-label={`See ${formatDateTime(time)} in Activity`}>{formatDateTime(time)}</a>;
}

function formatDateTime(time: Date): string {
  return new Intl.DateTimeFormat(undefined, { year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }).format(time);
}

/** Why the user chose something and what they ruled out, as search words them; undefined when the words can't be told apart. */
function parseChoice(text = ""): { reason?: string; ruledOut?: string } | undefined {
  if (!text) return {};
  if (/^ruled out: /i.test(text)) return { ruledOut: text.slice("ruled out: ".length) };
  if (!/^reason: /i.test(text)) return undefined;
  const parts = text.slice("reason: ".length).split("; ruled out: ");
  return parts.length > 2 ? undefined : { reason: parts[0], ruledOut: parts[1] };
}

const MEMORY_NOUNS: Record<string, MemoryKind> = {
  objective: "objective", decision: "decision", blocker: "blocker", "open question": "open_question", "completed item": "completed",
  finding: "finding", constraint: "constraint", preference: "preference", fact: "fact",
};
/** Statuses that change how an item reads. The rest are what its kind already says. */
const PAST_STATUS: Record<string, string> = { superseded: "Superseded", historical: "No longer current", resolved: "Resolved", stale: "Not seen recently" };
const MEMORY_DETAIL = /^([a-z ]+) · ([a-z]+) · (confirmed|observed|inferred|reported by .+?)(?: · (because |(?=reason: |ruled out: ))([\s\S]+))?$/;

interface MemoryDetail { kind: MemoryKind; past?: string; provenance: MemoryProvenance; who: string; words?: string; own: boolean }

/** A project memory item's kind, state and source, which search sends as one line. Undefined for any other text. */
function parseMemoryDetail(text?: string): MemoryDetail | undefined {
  const [, noun, status, source, lead, words] = MEMORY_DETAIL.exec(text ?? "") ?? [];
  const kind = MEMORY_NOUNS[noun];
  if (!kind) return undefined;
  const agent = source.startsWith("reported by ") ? source.slice("reported by ".length) : undefined;
  const provenance: MemoryProvenance = agent ? "agent_reported" : source === "confirmed" ? "user_confirmed" : (source as MemoryProvenance);
  const note = words === "you wrote it in a note";
  return { kind, past: PAST_STATUS[status], provenance, who: note ? "You wrote this" : provenanceWords(provenance, agent), words: note ? undefined : words, own: lead === "" };
}

/** An attached resource's detail starts with what it is: "Link attached to Atlas · …". */
const RESOURCE_ICONS: Record<string, LucideIcon> = { Note: StickyNote, Text: FileText, File: FileText, Folder, Link: Link2 };

type HitForm = "session" | "seen" | "screen" | "resource" | "decision" | "fact" | "memory";

function hitForm(hit: WorkSearchHit, memory?: MemoryDetail): HitForm {
  if (hit.kind === "screen") return "screen";
  if (hit.kind === "activity") return hit.source === "session" ? "session" : "seen";
  // Attached resources come back as memory hits marked by their source.
  if (hit.source === "resource") return "resource";
  if (hit.source === "decision" || memory?.kind === "decision") return "decision";
  return hit.source === "fact" ? "fact" : "memory";
}

/** One search hit. Each kind has its own form; the title leads, and where it is from and when stay quiet below it. */
function SearchHit({ hit, now }: { hit: WorkSearchHit; now: Date }) {
  const url = reopenableWebUrl(hit.url);
  const memory = hit.kind === "memory" && hit.source !== "resource" ? parseMemoryDetail(hit.detail) : undefined;
  const form = hitForm(hit, memory);
  const choice = form === "decision" || memory?.own ? parseChoice(memory ? (memory.own ? memory.words : "") : hit.detail) : undefined;
  // A decision whose words can't be taken apart is shown as one text, never guessed at.
  const sides = form === "decision" && choice;
  const kinds: Record<HitForm, { label: string; icon: LucideIcon }> = {
    session: { label: "Work session", icon: History },
    seen: { label: "Seen", icon: url ? Globe : AppWindow },
    screen: { label: "On screen", icon: ScanText },
    resource: { label: "Attached knowledge", icon: RESOURCE_ICONS[/^\w+/.exec(hit.detail ?? "")?.[0] ?? ""] ?? Paperclip },
    decision: { label: memory ? "Decision" : "Your decision", icon: Signpost },
    fact: { label: "About you", icon: UserCheck },
    memory: memory ? REMEMBERED_KINDS[memory.kind] : { label: "Remembered", icon: hit.userConfirmed ? StickyNote : Lightbulb },
  };
  const { label, icon: Icon } = kinds[form];
  const where = [
    form === "resource" ? "You attached this" : form === "fact" || (form === "decision" && !memory) ? "You approved this" : memory ? memory.who
      : hit.kind === "memory" ? (hit.userConfirmed ? "You wrote this" : "Memoprism's guess") : url ? domainFromUrl(url) : hit.appName,
    memory?.past,
    hit.lastSeenAt && formatRelativeTime(hit.lastSeenAt, now),
    hit.occurrences && hit.occurrences > 1 ? `seen ${hit.occurrences} times` : undefined,
  ].filter(Boolean).join(" · ");
  const detail = memory ? (memory.own && choice ? undefined : memory.words) : sides ? undefined : hit.detail;
  const open = url && <OpenButton url={url} label={hit.title} />;
  const meta = (
    <p className="hit-meta">
      <span className="hit-kind">{label}</span>
      {where && <small>{where}</small>}
      {hit.kind !== "memory" && hit.lastSeenAt && <SeenAt at={hit.lastSeenAt} />}
    </p>
  );
  const why = choice?.reason ? <p className="hit-why"><small>Why: </small><q>{choice.reason}</q></p> : null;
  // Only the user's own reason is quoted.
  const reasoning = memory && detail && !memory.own ? <p className="hit-why"><small>Why: </small>{detail}</p> : null;
  if (sides) {
    const settled = !memory || memory.provenance === "user_confirmed";
    const past = memory?.past;
    return (
      <li className={`hit is-decision${past ? " is-earlier" : ""}`}>
        <div className={`decision-sides${sides.ruledOut ? " has-both" : ""}`}>
          <div className={`decision-side is-chosen${settled ? "" : " is-unconfirmed"}`}>
            <span className="decision-mark" aria-hidden="true">{past ? <History size={15} /> : settled ? <Check size={15} /> : <Signpost size={14} />}</span>
            <div><small>{settled && past ? "Chosen before" : decisionLabel(memory?.provenance ?? "user_confirmed")} </small><strong className="decision-text">{hit.title}</strong></div>
          </div>
          {sides.ruledOut && (
            <div className="decision-side is-ruled-out">
              <span className="decision-mark" aria-hidden="true"><X size={15} /></span>
              <div><small>Ruled out: </small><s className="decision-text">{sides.ruledOut}</s></div>
            </div>
          )}
        </div>
        {why ?? reasoning}
        {meta}
      </li>
    );
  }
  return (
    <li className={`hit is-${form}${hit.kind === "memory" && (memory ? memory.provenance === "inferred" : !hit.userConfirmed) ? " is-guess" : ""}`}>
      <span className="hit-icon" aria-hidden="true"><Icon size={17} /></span>
      <div className="hit-body">
        <strong>{hit.title}</strong>
        {form === "screen" && detail
          ? <div className="hit-summary"><small>Summary written by the on-device model</small><HitDetail text={detail} /></div>
          : reasoning ?? (detail && <HitDetail text={detail} />)}
        {why}
        {choice?.ruledOut && <p className="hit-why"><small>Ruled out: </small><s>{choice.ruledOut}</s></p>}
        {meta}
      </div>
      {open}
    </li>
  );
}

/** Hits from one search; `title` replaces "Found in …" when Search groups them. `answered`: an answer is shown with them. */
export function SearchHits({ result, title, answered }: { result: WorkSearchResult; title?: string; answered?: boolean }) {
  const now = new Date();
  if (!result.hits.length) {
    return <p className="now-muted">{emptySearchText(result)}</p>;
  }
  return (
    <div className="now-hits">
      {!title && result.deleted && <p className="now-muted">{result.deleted.note}</p>}
      <h3>{title ?? (result.deleted?.all ? SAVED_THEN : result.wholePeriod ? `What Memoprism saw ${duringRange(result.rangeLabel)}` : `Found in ${result.rangeLabel}`)}</h3>
      {answered && <p className="now-muted now-sources-note">{SOURCES_NOTE}</p>}
      <CappedList
        className="hits"
        items={result.hits}
        limit={HITS_LIMIT}
        render={(hit, index) => <SearchHit key={`${hit.kind}-${hit.title}-${index}`} hit={hit} now={now} />}
      />
    </div>
  );
}

function OpenButton({ url, label }: { url: string; label: string }) {
  const [state, setState] = useState<"idle" | "error">("idle");
  return (
    <button
      type="button"
      className="hit-open"
      aria-label={`Open ${label} in your browser`}
      title={state === "error" ? "Couldn't open this link" : displayUrl(url)}
      onClick={() => {
        setState("idle");
        void api.openResource(url).catch(() => setState("error"));
      }}
    >
      {state === "error" ? <span className="now-open-error">Couldn't open</span> : <>Open<ArrowUpRight size={15} aria-hidden="true" /></>}
    </button>
  );
}

/** A list that shows its first few rows and expands in place for the rest. */
function CappedList<T>({ items, limit, render, moreLabel = (count) => `Show ${count} more`, className }: {
  items: T[];
  limit: number;
  render: (item: T, index: number) => ReactNode;
  moreLabel?: (count: number) => string;
  className?: string;
}) {
  const [expanded, setExpanded] = useState(false);
  const listId = useId();
  const hidden = items.length - limit;
  const shown = expanded || hidden <= 0 ? items : items.slice(0, limit);
  return (
    <>
      <ul id={listId} className={className}>{shown.map(render)}</ul>
      {hidden > 0 && (
        <button type="button" className="now-more" aria-expanded={expanded} aria-controls={listId} onClick={() => setExpanded((open) => !open)}>
          <ChevronDown size={14} aria-hidden="true" />{expanded ? "Show fewer" : moreLabel(hidden)}
        </button>
      )}
    </>
  );
}

/* Context for an AI ------------------------------------------------------- */

const SECTION_LABELS: Record<keyof BriefSections, string> = {
  objective: "Goal",
  notes: "What you've told Memoprism",
  files: "Files",
  pages: "Pages",
  emails: "Email subjects",
  searches: "Searches",
  screen: "On-screen summaries",
  open: "Pending work",
};

/** The sections a brief for this recap can include, given what Memoprism has seen. */
function useBriefInputs(recap: WorkRecap) {
  const { context } = useAppStatus();
  const profile = useResource(() => api.profile(), [], "profile");
  const state = context.data?.state;
  const goal = goalForThread(state, recap.thread);
  const unresolved = useMemo(() => unresolvedForThread(state, recap.thread), [state, recap.thread]);
  const notes = confirmedNotes(profile.data, recap.thread.title);
  const available: Record<keyof BriefSections, boolean> = {
    objective: Boolean(goal),
    notes: notes.length > 0,
    files: recap.files.length > 0,
    pages: recap.pages.length > 0,
    emails: recap.emails.length > 0,
    searches: recap.searches.length > 0,
    screen: recap.screen.length > 0,
    open: unresolved.length > 0,
  };
  const included = (Object.keys(available) as (keyof BriefSections)[]).filter((key) => available[key]);
  return { goal, unresolved, profile: profile.data, included };
}

/** Memoprism's project brief sections, as the checkboxes and the lede name them. */
const PROJECT_SECTION_LABELS: Record<BriefSectionId, string> = {
  project: "Project",
  instructions: "Project instructions",
  about: "About",
  knowledge: "Attached knowledge",
  objective: "Objective",
  current_work: "Where you left off",
  recent_progress: "Recent progress",
  decisions: "Decisions",
  outstanding: "Pending work",
  resources: "Files and sources",
  uncertainties: "What's uncertain",
};

/** Sections the user can leave out; the project header always stays. */
function optionalSections(brief: ProjectBrief) {
  return brief.sections.filter((section) => section.available && section.id !== "project");
}

/** Token budgets for the two brief lengths. */
const BRIEF_BUDGETS = { compact: 600, detailed: 3_000 } as const;
type BriefDetail = keyof typeof BRIEF_BUDGETS;

/**
 * Memoprism's brief for a named project (built from the same understanding agents get), or null when
 * Memoprism has none, e.g. for a topic or a project without sessions yet. `resourceIds` are the
 * attached resources the user picked (the pinned ones until they pick).
 */
function useProjectBrief(thread: WorkThread, picked: BriefSectionId[] | undefined, detail: BriefDetail, resourceIds: string[] | undefined, revision: number) {
  const project = thread.origin === "project" ? thread.id : undefined;
  const key = `${picked ? picked.join(",") : "default"}:${detail}:${resourceIds ? resourceIds.join(",") : "pinned"}`;
  return useResource<ProjectBrief | null>(
    () => (project ? api.projectBrief(project, picked, BRIEF_BUDGETS[detail], resourceIds) : Promise.resolve(null)),
    [project, key, revision],
    project ? `brief:${project}:${key}` : undefined,
  );
}

/**
 * Section checkboxes, editable text, Copy and Undo edits. Used wherever a project's brief is prepared.
 * The text is Memoprism's project brief; the local recap builds it only when Memoprism has none.
 * Nothing is sent anywhere: the user copies what they choose.
 */
function BriefEditor({ recap, revision, autoFocus = false, onFocused, onClose }: {
  recap: WorkRecap;
  /** Bumped after a memory correction, so the brief reflects it. */
  revision: number;
  autoFocus?: boolean;
  onFocused?: () => void;
  onClose?: () => void;
}) {
  const { mcp, projects } = useAppStatus();
  const { goal, unresolved, profile, included } = useBriefInputs(recap);
  const [sections, setSections] = useState<BriefSections>(DEFAULT_BRIEF_SECTIONS);
  const [picked, setPicked] = useState<BriefSectionId[] | undefined>();
  const [detail, setDetail] = useState<BriefDetail>("detailed");
  const [resourceIds, setResourceIds] = useState<string[] | undefined>();
  const [edited, setEdited] = useState<string | undefined>();
  /** Something was taken out of view after the edited text was prepared. */
  const [withdrawn, setWithdrawn] = useState(false);
  const projectId = recap.thread.origin === "project" ? recap.thread.id : undefined;
  const projectStatus = projects.data?.find((project) => project.id === projectId)?.status;
  const remote = useProjectBrief(recap.thread, picked, detail, resourceIds, revision);
  const attached = useResource(
    () => (projectId ? api.listProjectResources(projectId) : Promise.resolve([])),
    [projectId, revision],
    undefined,
    { dropWithdrawn: true },
  );
  // The local recap stands in only when Memoprism has no brief (or couldn't build one).
  const local = remote.data === null || (remote.data === undefined && Boolean(remote.error));
  const [status, setStatus] = useState<"idle" | "copied" | "error">("idle");
  const textId = useId();
  const textRef = useRef<HTMLTextAreaElement>(null);
  const generated = useMemo(
    () => (remote.data ? remote.data.markdown : local ? buildBrief({ recap, goal, profile, unresolved, sections }) : ""),
    [remote.data, local, recap, goal, unresolved, profile, sections],
  );
  const text = edited ?? generated;
  const preparing = !remote.data && !local;
  // Until the new choice arrives, the text still holds what was just unticked.
  const updating = remote.loading && Boolean(projectId) && edited === undefined;
  const remoteSections = remote.data ? optionalSections(remote.data) : [];
  const togglePicked = (id: BriefSectionId, checked: boolean) => {
    const current = picked ?? remoteSections.map((section) => section.id);
    const next = checked ? [...new Set([...current, id])] : current.filter((value) => value !== id);
    setPicked(["project", ...next.filter((value) => value !== "project")]);
    setEdited(undefined);
    setStatus("idle");
  };
  const resources = attached.data ?? [];
  const chosen = resourceIds ?? resources.filter((resource) => resource.pinned).map((resource) => resource.id);
  const toggleResource = (id: string, checked: boolean) => {
    setResourceIds(checked ? [...new Set([...chosen, id])] : chosen.filter((value) => value !== id));
    // Picking a resource asks for the knowledge section, even if it was left out before.
    if (checked && picked && !picked.includes("knowledge")) setPicked([...picked, "knowledge"]);
    setEdited(undefined);
    setStatus("idle");
  };
  const agents = (mcp.data?.clients ?? []).filter((client) => client.status === "approved").map(clientDisplayLabel);

  // The prepared text goes with its data; only the user's own edits are left.
  useWithdrawn(() => {
    setWithdrawn(edited !== undefined);
    setStatus("idle");
  });
  useEffect(() => { if (edited === undefined) setWithdrawn(false); }, [edited]);

  useEffect(() => {
    if (!autoFocus) return;
    textRef.current?.focus();
    onFocused?.();
    // Once, when asked; onFocused clears the request.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [autoFocus]);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setStatus("copied");
      void api.recordProductEvent("thread_brief_copied", recap.thread.id).catch(() => undefined);
    } catch {
      setStatus("error");
    }
  };

  return (
    <div className="now-brief-editor">
      {onClose && (
        <p className="now-agent-note">
          {projectStatus === "archived" ? "This project is archived, so AI apps can't read this brief until you restore it."
            : projectStatus === "suggested" ? "This project is only a suggestion, so AI apps can't read this brief until you add it."
            : mcp.data?.sharingPaused ? "Sharing with AI apps is paused." : agents.length
            ? remote.data
              ? <>{listNames(agents)} can also read this if you've given {agents.length === 1 ? "it" : "them"} access to your projects.</>
              : <>{listNames(agents)} can ask Memoprism for this within the access you approved.</>
            : <a className="now-link" href="#/agents">Connect an AI app</a>}
        </p>
      )}
      {remote.data && (
        <fieldset className="now-brief-sections">
          <legend>Length</legend>
          {(["compact", "detailed"] as const).map((value) => (
            <label key={value} className="now-brief-choice">
              <input
                type="radio"
                name={`${textId}-detail`}
                value={value}
                checked={detail === value}
                onChange={() => { setDetail(value); setEdited(undefined); setStatus("idle"); }}
              />
              {value === "compact" ? "Compact" : "Detailed"}
            </label>
          ))}
        </fieldset>
      )}
      {remote.data ? remoteSections.length > 1 && (
        <fieldset className="now-brief-sections">
          <legend>Include</legend>
          {remoteSections.map((section) => (
            <Checkbox
              key={section.id}
              label={PROJECT_SECTION_LABELS[section.id]}
              checked={picked ? picked.includes(section.id) : true}
              onChange={(event) => togglePicked(section.id, event.target.checked)}
            />
          ))}
        </fieldset>
      ) : local && included.length > 1 && (
        <fieldset className="now-brief-sections">
          <legend>Include</legend>
          {included.map((key) => (
            <Checkbox
              key={key}
              label={SECTION_LABELS[key]}
              checked={sections[key]}
              onChange={(event) => {
                const checked = event.target.checked;
                setSections((current) => ({ ...current, [key]: checked }));
                setEdited(undefined);
                setStatus("idle");
              }}
            />
          ))}
        </fieldset>
      )}
      {remote.data && resources.length > 0 && (
        <fieldset className="now-brief-sections">
          <legend>Resources</legend>
          {resources.map((resource) => (
            <Checkbox
              key={resource.id}
              label={resource.label}
              description={resources.some((other) => other.id !== resource.id && other.label === resource.label) ? resource.kind === "url" ? displayUrl(resource.location ?? "") : resource.location ?? resource.preview : undefined}
              checked={chosen.includes(resource.id)}
              onChange={(event) => toggleResource(resource.id, event.target.checked)}
            />
          ))}
        </fieldset>
      )}
      {preparing && <p className="now-quiet" role="status"><Spinner size={14} /> Preparing the brief…</p>}
      <label htmlFor={textId} className="sr-only">Brief for your AI</label>
      <textarea
        id={textId}
        ref={textRef}
        className="now-brief-text"
        value={text}
        spellCheck={false}
        rows={Math.min(onClose ? 18 : 12, Math.max(6, text.split("\n").length + 1))}
        onChange={(event) => { setEdited(event.target.value); setStatus("idle"); }}
      />
      {withdrawn && <p className="now-error" role="status">Something changed after this text was prepared. Check that your edited text holds nothing you have since removed or excluded.</p>}
      <div className="now-brief-actions">
        <Button variant="primary" icon={status === "copied" ? <Check size={15} /> : <Copy size={15} />} disabled={!text.trim() || updating} onClick={() => void copy()}>
          {status === "copied" ? "Copied" : "Copy brief"}
        </Button>
        {edited !== undefined && <Button variant="ghost" icon={<RotateCcw size={15} />} onClick={() => { setEdited(undefined); setStatus("idle"); }}>Undo edits</Button>}
        {onClose && <Button variant="ghost" onClick={onClose}>Close</Button>}
        <small role="status">
          {status === "error"
            ? "Couldn't copy automatically. Select the text and press ⌘C."
            : status === "copied" ? "On your clipboard. Nothing was sent anywhere." : "Edit freely; changes only affect this copy."}
        </small>
      </div>
      {projectId && (
        <p className="now-muted now-brief-local">
          Prepared locally. Nothing has been sent anywhere. Briefs can include your private pinned resources, so review before pasting.{" "}
          <a className="now-link" href={projectHref(projectId, "agents")}>See what an AI app can access</a>
        </p>
      )}
    </div>
  );
}

/* Project workspace: the same brief and ask, scoped to one project ---------- */

/** The brief editor for a registry project, built from Memoprism's project brief (or an empty local recap). */
export function ProjectBriefPanel({ projectId, name, revision = 0, onClose }: { projectId: string; name: string; revision?: number; onClose: () => void }) {
  const thread = useMemo<WorkThread>(() => ({
    id: projectId, title: name, summary: "", nextMove: "", status: "active", origin: "project",
    events: [], signalCount: 0, totalSeconds: 0, editorSaves: 0,
  }), [projectId, name]);
  const recap = useMemo(() => buildRecap(thread), [thread]);
  return <BriefEditor key={projectId} recap={recap} revision={revision} autoFocus onClose={onClose} />;
}

interface ProjectAnswer extends AnswerState {
  id: string;
  question: string;
  pending: boolean;
  search?: WorkSearchResult;
  searchError?: string;
  modelNote?: string;
}

/** Ask or search within one project: search always runs; an answer comes when the on-device model is ready. */
export function ProjectAsk({ projectId, name, onAddDecision }: {
  projectId: string;
  name: string;
  /** Opens the form for a new decision; absent when the project takes none. */
  onAddDecision?: () => void;
}) {
  const [draft, setDraft] = useState("");
  const [result, setResult] = useState<ProjectAnswer>();
  const model = useModelStatus();
  const modelReady = !isDesktopRuntime() || model.status?.state === "ready";
  const inputId = useId();
  const busy = Boolean(result?.pending);
  const [heldBack, setHeldBack] = useState(false);
  const [withdrawn, setWithdrawn] = useState(false);
  // The question whose results may land here; a new project retires it, so a late answer never does.
  const current = useRef<string | undefined>(undefined);
  /** The question the model is working on. */
  const answering = useRef<string | undefined>(undefined);

  const cancel = () => {
    if (answering.current) cancelAnswer(answering.current);
    answering.current = undefined;
  };
  // What was found may be what was just taken out.
  useWithdrawn(() => {
    if (!result) return;
    current.current = undefined;
    cancel();
    setResult(undefined);
    setWithdrawn(true);
  });

  useEffect(() => {
    setResult(undefined);
    setDraft("");
    setHeldBack(false);
    setWithdrawn(false);
    return () => {
      current.current = undefined;
      cancel();
    };
  }, [projectId]);

  const ask = async (event: FormEvent) => {
    event.preventDefault();
    const text = draft.trim();
    if (!text) return;
    if (busy) {
      setHeldBack(true);
      return;
    }
    setHeldBack(false);
    setWithdrawn(false);
    const id = crypto.randomUUID();
    current.current = id;
    const update = (patch: Partial<ProjectAnswer>) => {
      if (current.current === id) setResult((shown) => (shown ? { ...shown, ...patch } : shown));
    };
    if (modelReady) answering.current = id;
    setResult({ id, question: text, pending: true, answeringSince: modelReady ? Date.now() : undefined, modelNote: modelReady ? undefined : modelUnavailable(model.status, model.error) });
    const message: ChatMessage = { id: `${id}-q`, role: "user", content: text, createdAt: new Date().toISOString() };
    void api.recordProductEvent("question_asked").catch(() => undefined);
    const search = api.searchWork(text.slice(0, MAX_SEARCH_CHARS), projectId)
      .then((value) => update({ search: value }))
      .catch((cause) => update({ searchError: errorMessage(cause) }));
    // What Memoprism knows about the project can answer a question that search finds nothing for, so the model is always asked.
    const answer = modelReady
      ? requestAnswer({
        requestId: id,
        messages: [message],
        project: projectId,
        waiting: () => answering.current === id,
        patch: (state) => { if (!state.partial) answering.current = undefined; update(state); },
      })
      : undefined;
    await Promise.all([search, answer]);
    update({ pending: false });
  };

  const stop = () => {
    cancel();
    setResult((shown) => (shown ? { ...shown, ...STOPPED, pending: false } : shown));
    document.getElementById(inputId)?.focus();
  };

  return (
    <section className="now-ask project-ask" aria-label={`Ask about ${name}`}>
      <form className="now-ask-form" onSubmit={(event) => void ask(event)}>
        <label htmlFor={inputId} className="sr-only">Ask about {name}</label>
        <textarea
          id={inputId}
          rows={1}
          maxLength={4000}
          value={draft}
          placeholder="Ask about this project, or find something you saw…"
          onChange={(event) => { setDraft(event.target.value); if (modelReady) prepareAnswer(); resizeComposer(event.currentTarget); }}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            if (event.key === "Enter" && !event.shiftKey) {
              event.preventDefault();
              event.currentTarget.form?.requestSubmit();
            }
          }}
        />
        <div className="now-ask-bar">
          <button type="submit" className="now-ask-send" disabled={!draft.trim() || busy} aria-label="Ask">
            {busy ? <Spinner size={15} /> : <ArrowUp size={17} />}
          </button>
        </div>
      </form>
      {heldBack && busy && <HeldBackNote />}
      {withdrawn && <p className="now-ask-note" role="status">You removed or excluded something, so this answer was cleared. Ask again to search what is left.</p>}
      {result && (
        <div className="project-ask-result" aria-live="polite">
          <p className="project-ask-question">{result.question}</p>
          <Answer answer={result.answer} partial={result.partial} />
          {result.answeringSince !== undefined
            ? <AnswerProgress since={result.answeringSince} partial={result.partial} label={result.search ? "Preparing an answer…" : "Looking through this project…"} onStop={stop} />
            : result.pending && !result.answer && !result.search && <p className="now-quiet" role="status"><Spinner size={14} /> Looking through this project…</p>}
          {result.stopped && <p className="now-muted">You stopped this answer.</p>}
          {result.modelNote && <p className="now-muted">{result.modelNote}</p>}
          {result.answerError && <p className="now-error" role="alert">Couldn't answer: {result.answerError}</p>}
          {result.searchError && <p className="now-error" role="alert">Couldn't search: {result.searchError}</p>}
          {!result.pending && onAddDecision && asksAboutDecisions(result.question) && (
            <p className="now-muted">
              Memoprism answers from the decisions saved in this project. Is one missing?{" "}
              <button type="button" className="now-link" onClick={onAddDecision}>Add a decision</button>
            </p>
          )}
          {result.search && <SearchHits result={result.search} answered={Boolean(result.answer)} />}
        </div>
      )}
    </section>
  );
}

/* Labs -------------------------------------------------------------------- */

/** Likely next (Labs only). Picking a predicted thread opens its project when there is one. */
function LabsPrediction() {
  const { settings, projects } = useAppStatus();
  const labs = settings.data?.labsEnabled ?? false;
  const predictions = useResource(() => (labs ? api.predictionsDashboard() : Promise.resolve(undefined)), [labs]);
  const today = useResource(() => (labs ? api.dashboard("today") : Promise.resolve(undefined)), [labs], labs ? "dashboard:today" : undefined);
  const threads = useMemo(() => (today.data?.threads ?? []).filter((thread: WorkThread) => thread.status !== "discovered"), [today.data]);
  if (!labs) return null;
  const open = (id: string) => {
    const thread = threads.find((item) => item.id === id);
    const project = thread && projectNamed(projects.data ?? [], thread.title);
    window.location.hash = project ? projectHref(project.id) : "#/projects";
  };
  return (
    <PredictionSection
      resource={predictions as ReturnType<typeof useResource<PredictionDashboard>>}
      threads={threads}
      onSelectThread={open}
    />
  );
}
