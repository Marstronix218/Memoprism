import { ArrowUp, ArrowUpRight, Check, ChevronDown, ChevronRight, ClipboardList, Copy, FileCode2, Folder, Globe, History, Layers, Mail, Search, RotateCcw, SquarePen } from "lucide-react";
import { FormEvent, KeyboardEvent as ReactKeyboardEvent, ReactNode, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Spinner } from "@/components/ui/spinner";
import { ActivityLogo } from "../components/ActivityLogo";
import { CapturePauseControls, useCaptureSummary } from "../components/CaptureControls";
import { MarkdownMessage } from "../components/MarkdownMessage";
import { PredictionSection } from "../components/PredictionSection";
import { claimMark, MemoryActions, relativeSeconds } from "../components/ProjectMemory";
import { errorMessage, ResourceState } from "../components/ui";
import { useModelStatus } from "../hooks/useModelStatus";
import { useResource } from "../hooks/useResource";
import { makeThreadContext, reopenableWebUrl, useNow } from "../lib/activityDetails";
import { api, isDesktopRuntime } from "../lib/api";
import { domainFromUrl, formatRelativeTime, formatTime } from "../lib/format";
import {
  DEFAULT_BRIEF_SECTIONS,
  awayGap,
  buildBrief,
  buildRecap,
  cleanTitle,
  confirmedNotes,
  displayUrl,
  goalForThread,
  recapIsThin,
  unresolvedForThread,
  type BriefSections,
  type WorkRecap,
} from "../lib/workRecap";
import { setConversation, useConversation, type BriefDraft, type Exchange } from "../lib/nowConversation";
import { useAppStatus } from "../state/AppStatus";
import type {
  BriefSectionId,
  ChatMessage,
  DashboardData,
  ModelStatus,
  ProjectBrief,
  ProjectResource,
  ProjectUnderstanding,
  ScreenSegment,
  UnderstandingItem,
  WorkSearchHit,
  WorkSearchResult,
  WorkThread,
} from "../types";

/** Fired by the command menu so "Ask" lands in Now's input. */
export const FOCUS_ASK_EVENT = "memoprism:focus-ask";
export { resetNowConversation } from "../lib/nowConversation";

const SELECTED_THREAD_KEY = "memoprism.selected-thread";
const MAX_SEARCH_CHARS = 500;
/** Projects shown in the switcher at the top; the rest are one click away in Threads. */
const SWITCHER_LIMIT = 5;
/** Rows a Files, Pages, Email or Searches list shows before "Show N more". */
const LIST_LIMIT = 5;
const HITS_LIMIT = 5;

let focusAskPending = false;

/** Focuses Now's input: immediately when it is mounted, otherwise as soon as it mounts. */
export function requestAskFocus() {
  focusAskPending = true;
  window.dispatchEvent(new Event(FOCUS_ASK_EVENT));
}

/**
 * Now answers one question: what does Memoprism understand about my work right now,
 * and how do I use it? Projects to switch between sit under the header; ask or
 * search next; then where you left off and a brief to hand to an AI. While a
 * conversation is open it takes the page and the project summary folds away.
 */
export function NowPage() {
  const today = useResource(() => api.dashboard("today"), [], "dashboard:today");
  const activeToday = today.data?.threads.some((thread) => thread.status !== "discovered");
  // Back after more than a week: today's threads are empty, so look further back.
  const needsLonger = today.data !== undefined && !activeToday;
  const longer = useResource(() => (needsLonger ? api.dashboard("30d") : Promise.resolve(undefined)), [needsLonger], needsLonger ? "dashboard:30d" : undefined);
  const data = activeToday ? today.data : longer.data ?? today.data;
  const threads = useMemo(() => (data?.threads ?? []).filter((thread) => thread.status !== "discovered"), [data]);
  const [selectedId, setSelectedId] = useState(() => localStorage.getItem(SELECTED_THREAD_KEY) ?? undefined);
  const selected = threads.find((thread) => thread.id === selectedId) ?? threads[0];
  const screen = useResource(() => api.screenContext("7d"), [], "screen:7d");
  const segments = screen.data?.segments;
  const { settings } = useAppStatus();
  const capture = useCaptureSummary();
  const excludedApps = settings.data?.excludedApps;
  const excludedDomains = settings.data?.excludedDomains;
  const includeWorkspaceChanges = capture.mode === "capturing";
  const recap = useMemo(
    () => (selected ? buildRecap(selected, segments, { excludedApps, excludedDomains, includeWorkspaceChanges }) : undefined),
    [selected, segments, excludedApps, excludedDomains, includeWorkspaceChanges],
  );
  const understanding = useUnderstanding(selected);
  // Corrections bump this so the brief is rebuilt from the changed memory.
  const [revision, setRevision] = useState(0);
  const corrected = useCallback(async () => {
    setRevision((value) => value + 1);
    await understanding.reload();
  }, [understanding.reload]);
  const chatting = useConversation().length > 0;
  const [showSummary, setShowSummary] = useState(false);

  // Each new conversation starts with the project summary folded away.
  useEffect(() => {
    if (!chatting) setShowSummary(false);
  }, [chatting]);

  useEffect(() => {
    if (selectedId && threads.length && !threads.some((thread) => thread.id === selectedId)) {
      localStorage.removeItem(SELECTED_THREAD_KEY);
      setSelectedId(undefined);
    }
  }, [selectedId, threads]);

  const selectThread = (id: string) => {
    setSelectedId(id);
    localStorage.setItem(SELECTED_THREAD_KEY, id);
  };

  const dashboard = (
    <ResourceState {...today}>
      {() => (needsLonger && !longer.data && !longer.error
        ? <p className="now-quiet" role="status"><Spinner size={14} /> Looking further back…</p>
        : needsLonger && longer.error && !recap
          ? <p className="now-error" role="alert">Couldn't load older work: {longer.error}</p>
        : recap
          ? <>
              {understanding.data
                ? <ProjectLeftOff key={recap.thread.id} recap={recap} understanding={understanding.data} onCorrected={corrected} />
                : <LeftOff key={recap.thread.id} recap={recap} />}
              <BriefSection recap={recap} revision={revision} />
            </>
          : <FirstRun />)}
    </ResourceState>
  );

  return (
    <div className={`page now-page${chatting ? " is-chatting" : ""}`}>
      <header className="now-header">
        <h1>Now</h1>
        <TrustLine data={data} />
      </header>
      {selected
        ? <ProjectSwitcher threads={threads} selected={selected} onSelect={selectThread} />
        : today.loading && <div className="now-projects-placeholder" aria-hidden="true" />}
      <AskPanel thread={selected} recap={recap} />
      {chatting && recap && (
        <button
          type="button"
          className="now-summary-toggle"
          aria-expanded={showSummary}
          aria-controls="now-dashboard"
          onClick={() => setShowSummary((open) => !open)}
        >
          <ChevronDown size={15} aria-hidden="true" />
          <span>{showSummary ? "Hide" : "Show"} where you left off</span>{" "}
          <strong>{recap.thread.title}</strong>
        </button>
      )}
      {/* One container in one place, so folding it for a chat never remounts the brief, lists or predictions. */}
      <div id="now-dashboard" hidden={chatting && Boolean(recap) && !showSummary}>
        {dashboard}
        <LabsPrediction threads={threads} onSelect={selectThread} />
      </div>
    </div>
  );
}

/** A named project's id, for the backend's project-scoped commands; topics have none. */
function projectRef(thread?: WorkThread): string | undefined {
  return thread?.origin === "project" ? thread.id : undefined;
}

function hasContent(understanding: ProjectUnderstanding): boolean {
  return Boolean(understanding.recap || understanding.narrative || understanding.objective
    || understanding.decisions.length || understanding.open.length || understanding.stale.length || understanding.resources.length);
}

/**
 * Memoprism's shared understanding of the selected project (the same one agents get).
 * `data` is set only once it belongs to this project and says something; until
 * then, and for topics or projects with no sessions yet, Now shows the local recap.
 */
function useUnderstanding(thread?: WorkThread) {
  const project = projectRef(thread);
  const resource = useResource(
    () => (project ? api.projectUnderstanding(project) : Promise.resolve(null)),
    [project],
    project ? `understanding:${project}` : undefined,
  );
  const current = resource.data && resource.data.project.id === project && hasContent(resource.data) ? resource.data : undefined;
  return { data: current, reload: resource.reload };
}

/* Trust: capture, freshness, agents ---------------------------------------- */

function TrustLine({ data }: { data?: DashboardData }) {
  const capture = useCaptureSummary();
  const { mcp, setCapturePause } = useAppStatus();
  const now = useNow(60_000);
  const latest = [data?.recentActivity[0]?.startedAt, data?.threads[0]?.lastActiveAt]
    .filter((value): value is string => Boolean(value))
    .sort((a, b) => Date.parse(b) - Date.parse(a))[0];
  const agents = (mcp.data?.clients ?? []).filter((client) => client.status === "approved");
  const names = agents.map((client) => client.reportedName || client.label);
  const pending = mcp.data?.pending.length ?? 0;

  return (
    <div className="now-trust" aria-label="Memoprism status">
      <span className={`now-trust-capture ${capture.mode}`}>
        <i aria-hidden="true" />{capture.mode === "capturing" ? "Capturing on this Mac" : capture.label}
        {capture.mode === "paused" && <button type="button" className="now-link" onClick={() => void setCapturePause("resume")}>Resume</button>}
        {capture.mode === "off" && <a className="now-link" href="#/settings">Turn on</a>}
      </span>
      {latest && <span>Context from {formatRelativeTime(latest, now)}</span>}
      <span>
        {mcp.data?.sharingPaused
          ? "Agent sharing paused"
          : names.length
            ? `${listNames(names)} can use your context`
            : "No agents connected"}
        {" "}<a className="now-link" href="#/agents">{names.length ? "Review access" : "Connect one"}</a>
      </span>
      {pending > 0 && <a className="now-trust-pending" href="#/agents">{pending} agent request{pending === 1 ? "" : "s"} waiting</a>}
    </div>
  );
}

function listNames(names: string[]): string {
  if (names.length <= 2) return names.join(" and ");
  return `${names.slice(0, 2).join(", ")} and ${names.length - 2} more`;
}

/** "now", "12m", "3h", "2d": recency that fits beside a project name. */
function shortAgo(value: string, now: Date): string {
  const minutes = Math.max(0, Math.round((now.getTime() - Date.parse(value)) / 60_000));
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.round(hours / 24);
  return days < 14 ? `${days}d` : `${Math.round(days / 7)}w`;
}

/* Switching project -------------------------------------------------------- */

function ProjectSwitcher({ threads, selected, onSelect }: { threads: WorkThread[]; selected: WorkThread; onSelect: (id: string) => void }) {
  const now = useNow(60_000);
  const recent = threads.slice(0, SWITCHER_LIMIT);
  // A project picked from Threads may be older than the newest few; keep it visible.
  const shown = recent.some((thread) => thread.id === selected.id) ? recent : [...recent.slice(0, SWITCHER_LIMIT - 1), selected];
  return (
    <nav className="now-projects" aria-label="Recent work">
      <ul>
        {shown.map((thread) => {
          const current = thread.id === selected.id;
          return (
            <li key={thread.id}>
              <button
                type="button"
                aria-current={current ? "true" : undefined}
                title={thread.lastActiveAt ? `${thread.title} · last active ${formatRelativeTime(thread.lastActiveAt, now)}` : thread.title}
                onClick={() => onSelect(thread.id)}
              >
                <span className="now-project-name">{thread.title}</span>
                {thread.lastActiveAt && <small aria-hidden="true">{shortAgo(thread.lastActiveAt, now)}</small>}
              </button>
            </li>
          );
        })}
      </ul>
      <a className="now-link now-projects-all" href="#/threads">All threads <ChevronRight size={14} aria-hidden="true" /></a>
      <p className="sr-only" role="status" aria-live="polite">Showing {selected.title}</p>
    </nav>
  );
}

/* Ask and search ---------------------------------------------------------- */

/** Requests for a brief, phrased as commands: "Prepare context for a new Claude Code session", "Draft a brief for…". */
const BRIEF_INTENT = /^(please\s+)?(prepare|make|build|draft|write|create|copy|get)\s+(me\s+)?((a|the|my|some)\s+)?(context|brief|context brief)\b/i;

function modelUnavailable(status?: ModelStatus, error?: string): string {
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

function AskPanel({ thread, recap }: { thread?: WorkThread; recap?: WorkRecap }) {
  const [draft, setDraft] = useState("");
  const [scope, setScope] = useState<"project" | "all">("all");
  const exchanges = useConversation();
  const setExchanges = setConversation;
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const transcriptRef = useRef<HTMLDivElement>(null);
  const { mcp } = useAppStatus();
  const model = useModelStatus();
  const modelReady = !isDesktopRuntime() || model.status?.state === "ready";
  const busy = exchanges.some((exchange) => exchange.pending);
  const projectScope = scope === "project" && thread ? thread : undefined;
  const chatting = exchanges.length > 0;
  const last = exchanges[exchanges.length - 1];
  const latestBriefId = [...exchanges].reverse().find((exchange) => exchange.kind === "brief")?.id;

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

  const update = (id: string, patch: Partial<Exchange>) =>
    setExchanges((current) => current.map((exchange) => (exchange.id === id ? { ...exchange, ...patch } : exchange)));

  const ask = async (question: string, fromDraft = false) => {
    const text = question.trim();
    if (!text || busy) return;
    if (fromDraft) {
      setDraft("");
      if (inputRef.current) inputRef.current.style.height = "auto";
    }
    const id = crypto.randomUUID();

    if (thread && BRIEF_INTENT.test(text)) {
      setExchanges((current) => [...current, { id, question: text, kind: "brief", threadId: thread.id, threadTitle: thread.title, pending: false }]);
      return;
    }

    const history: ChatMessage[] = exchanges
      .filter((exchange) => exchange.kind === "ask" && exchange.answer)
      .slice(-3)
      .flatMap((exchange) => [
        { id: `${exchange.id}-q`, role: "user" as const, content: exchange.question, createdAt: exchange.answer!.createdAt },
        exchange.answer!,
      ]);
    const message: ChatMessage = { id: `${id}-q`, role: "user", content: text, createdAt: new Date().toISOString() };
    setExchanges((current) => [...current, {
      id,
      question: text,
      kind: "ask",
      scopeLabel: projectScope?.title,
      modelNote: modelReady ? undefined : modelUnavailable(model.status, model.error),
      pending: true,
    }]);

    // A named project scopes search and answer to it; a topic only adds its activity to the answer.
    const project = projectRef(projectScope);
    const search = api.searchWork(text.slice(0, MAX_SEARCH_CHARS), project)
      .then((result) => update(id, { search: result }))
      .catch((cause) => update(id, { searchError: errorMessage(cause) }));
    const answer = modelReady
      ? api.chat([...history, message], "optimized", projectScope ? makeThreadContext(projectScope) : undefined, project)
        .then((result) => update(id, { answer: result.message }))
        .catch((cause) => update(id, { answerError: errorMessage(cause) }))
      : Promise.resolve();
    await Promise.all([search, answer]);
    update(id, { pending: false });
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    void ask(draft, true);
  };

  const startOver = () => {
    setExchanges(() => []);
    inputRef.current?.focus();
  };

  const examples = [
    { icon: History, label: thread ? "Where I left off" : "Yesterday’s work", question: thread ? `Where did I leave off with ${thread.title}?` : "What was I working on yesterday?" },
    { icon: Search, label: "This week’s research", question: "What have I been researching this week?" },
    ...(thread ? [{ icon: ClipboardList, label: "Prepare AI brief", question: "Prepare a brief for this project" }] : []),
  ];
  const connected = (mcp.data?.sharingPaused ? [] : mcp.data?.clients ?? []).filter((client) => client.status === "approved").map((client) => client.reportedName || client.label);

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
          {exchanges.map((exchange) => (
            <ExchangeView
              key={exchange.id}
              exchange={exchange}
              connected={connected}
              recap={recap}
              latest={exchange.id === latestBriefId}
              onBriefChange={(brief) => update(exchange.id, { brief })}
            />
          ))}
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
          placeholder={chatting ? "Ask a follow-up…" : "Ask about your work, or find something you saw…"}
          onChange={(event) => {
            setDraft(event.target.value);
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
          {thread ? (
            <div className="now-scope" role="group" aria-label="Answer context">
              <button type="button" aria-pressed={scope === "all"} onClick={() => setScope("all")}><Layers size={14} aria-hidden="true" />All my work</button>
              <button type="button" aria-pressed={scope === "project"} onClick={() => setScope("project")} title={projectRef(thread) ? `Answer and search within ${thread.title}.` : `Include ${thread.title} in the answer. Search covers all work.`}>
                <Folder size={14} aria-hidden="true" /><span className="now-scope-name">{thread.title}</span>
              </button>
            </div>
          ) : <span />}
          <button type="submit" className="now-ask-send" disabled={!draft.trim() || busy} aria-label="Ask">
            {busy ? <Spinner size={15} /> : <ArrowUp size={17} />}
          </button>
        </div>
      </form>
      {!modelReady && !model.loading && (
        <p className="now-ask-note" role="status">
          {model.status?.state === "downloading" ? `On-device answers are downloading (${Math.floor(model.status.detail.progress * 100)}%).` : "On-device answers aren't ready yet."}
          {" "}Search still works. <a className="now-link" href="#/settings">Model status</a>
        </p>
      )}
      {!chatting && (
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
  if (exchange.kind === "brief") return `Opened the brief for ${exchange.threadTitle ?? "this project"}.`;
  if (exchange.pending) return "Looking through your activity…";
  const found = exchange.search ? `${exchange.search.hits.length} result${exchange.search.hits.length === 1 ? "" : "s"} found.` : "";
  return [exchange.answer ? "Answer ready." : "", found].filter(Boolean).join(" ");
}

function ExchangeView({ exchange, connected, recap, latest, onBriefChange }: {
  exchange: Exchange;
  connected: string[];
  recap?: WorkRecap;
  latest: boolean;
  onBriefChange: (brief: BriefDraft) => void;
}) {
  // Only the newest brief stays editable, and only while its project is selected.
  const briefRecap = exchange.kind === "brief" && latest && recap?.thread.id === exchange.threadId ? recap : undefined;
  return (
    <article className="now-exchange" aria-label={exchange.question}>
      <div className="now-msg user">
        <p className="now-question">{exchange.question}</p>
        {exchange.scopeLabel && <small>about {exchange.scopeLabel}</small>}
      </div>
      <div className={`now-msg assistant${exchange.pending ? " is-pending" : ""}`}>
        {exchange.kind === "brief" ? (
          <>
            <p className="now-answer-text">
              {briefRecap
                ? <>Here is the brief for <strong>{exchange.threadTitle}</strong>. Remove anything private, then copy it into the new session.</>
                : latest
                  ? <>Prepared a brief for <strong>{exchange.threadTitle}</strong>. Select {exchange.threadTitle} in Recent work to see it again.</>
                  : <>Prepared a brief for <strong>{exchange.threadTitle}</strong>. A newer brief is further down.</>}
              {briefRecap && connected.length > 0 && projectRef(briefRecap.thread) && <> {listNames(connected)} can also fetch it with <code>get_project_context</code> if you've given {connected.length === 1 ? "it" : "them"} access to your projects.</>}
            </p>
            {briefRecap && <BriefEditor recap={briefRecap} revision={0} saved={exchange.brief} onChange={onBriefChange} />}
          </>
        ) : (
          <>
            {exchange.answer && <div className="now-answer"><MarkdownMessage>{exchange.answer.content}</MarkdownMessage></div>}
            {exchange.answerError && <p className="now-error" role="alert">Couldn't answer: {exchange.answerError}</p>}
            {exchange.modelNote && <p className="now-muted">{exchange.modelNote}</p>}
            {exchange.pending && !exchange.answer && !exchange.search && <p className="now-muted now-thinking"><Spinner size={13} /> Looking through your activity…</p>}
            {exchange.searchError && <p className="now-error" role="alert">Couldn't search your activity: {exchange.searchError}</p>}
            {exchange.scopeLabel && exchange.search && !exchange.search.project && <p className="now-muted">Search results include all projects.</p>}
            {exchange.search && <SearchHits result={exchange.search} />}
          </>
        )}
      </div>
    </article>
  );
}

const HIT_KIND: Record<WorkSearchHit["kind"], string> = { activity: "Seen", screen: "On screen", memory: "Memory" };

function SearchHits({ result }: { result: WorkSearchResult }) {
  const now = new Date();
  if (!result.hits.length) {
    return (
      <p className="now-muted">
        Nothing from {result.rangeLabel} matched{result.terms.length ? ` “${result.terms.join(" ")}”` : ""}. Memoprism searches window and page titles, files, searches and on-screen summaries; try other words.
      </p>
    );
  }
  return (
    <div className="now-hits">
      <h3>Found in {result.rangeLabel}</h3>
      <CappedList
        items={result.hits}
        limit={HITS_LIMIT}
        render={(hit, index) => {
          const url = reopenableWebUrl(hit.url);
          const where = [
            hit.kind === "memory" ? (hit.userConfirmed ? "You wrote this" : "Inferred by Memoprism") : url ? domainFromUrl(url) : hit.appName,
            hit.lastSeenAt && formatRelativeTime(hit.lastSeenAt, now),
            hit.occurrences && hit.occurrences > 1 ? `seen ${hit.occurrences} times` : undefined,
          ].filter(Boolean).join(" · ");
          return (
            <li key={`${hit.kind}-${hit.title}-${index}`} className={`now-hit ${hit.kind}`}>
              <span className="now-hit-kind">{HIT_KIND[hit.kind]}</span>
              <div>
                <strong>{hit.title}</strong>
                {hit.detail && <p>{hit.detail}</p>}
                {where && <small>{where}</small>}
              </div>
              {url && <OpenButton url={url} label={hit.title} />}
            </li>
          );
        }}
      />
    </div>
  );
}

function OpenButton({ url, label, children }: { url: string; label: string; children?: ReactNode }) {
  const [state, setState] = useState<"idle" | "error">("idle");
  return (
    <button
      type="button"
      className="now-open"
      aria-label={`Open ${label} in your browser`}
      title={state === "error" ? "Couldn't open this link" : displayUrl(url)}
      onClick={() => {
        setState("idle");
        void api.openResource(url).catch(() => setState("error"));
      }}
    >
      {children}{state === "error" ? <span className="now-open-error">Couldn't open</span> : <ArrowUpRight size={15} aria-hidden="true" />}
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

/* Where you left off ------------------------------------------------------ */

function parentPath(path: string, name: string): string {
  return path === name ? "" : path.slice(0, -name.length).replace(/[\\/]$/, "");
}

function LeftOff({ recap }: { recap: WorkRecap }) {
  const now = useNow(60_000);
  const { context } = useAppStatus();
  const state = context.data?.state;
  const { thread } = recap;
  const away = awayGap(recap.lastActiveAt, now);
  const saved = recap.files.find((file) => file.kind === "saved");
  const page = recap.pages[0];
  const search = recap.searches[0];
  const thin = recapIsThin(recap);
  const goal = goalForThread(state, thread);
  const unresolved = unresolvedForThread(state, thread);

  return (
    <section className="now-section now-leftoff" aria-labelledby="leftoff-title">
      <div className="now-section-head">
        <span className="now-eyebrow">{away ? "Welcome back" : "Where you left off"}</span>
        {recap.lastActiveAt && <small>Last active {away?.label ?? formatRelativeTime(recap.lastActiveAt, now)}</small>}
      </div>

      <h2 id="leftoff-title" tabIndex={-1}>{thread.title}</h2>
      {!goal && !recap.screen.length && (
        <p className="now-lede">
          {search ? <>You searched for “<strong>{search.query}</strong>”{page && <> and visited {page.domain}</>}.</>
            : saved ? <>You saved <strong>{saved.name}</strong>{page && <> and visited <strong>{page.title}</strong></>}.</>
            : page ? <>You visited <strong>{page.title}</strong> on {page.domain}.</>
            : recap.apps.length ? <>Recent apps include {listNames(recap.apps.slice(0, 3))}.</> : "No recent activity."}
        </p>
      )}

      {goal && <GoalLine goal={goal} />}

      {recap.screen.length > 0 && (
        <div className="now-screen">
          <CappedList
            items={recap.screen}
            limit={1}
            moreLabel={(count) => `Show ${count} earlier on-screen summar${count === 1 ? "y" : "ies"}`}
            render={(segment) => <li key={segment.id}><ScreenNote segment={segment} /></li>}
          />
        </div>
      )}

      {thin ? (
        <p className="now-muted">
          Memoprism has only seen which apps you used for this, not specific files, pages or searches.
          {thread.origin === "topic" && <> It's grouped by topic because it doesn't match a named project; <a className="now-link" href="#/profile">name your projects in Memory</a> to sharpen this.</>}
        </p>
      ) : (
        <div className="now-recap">
          {recap.files.length > 0 && (
            <RecapGroup icon={<FileCode2 size={15} aria-hidden="true" />} title="Files" count={recap.files.length}>
              <CappedList
                items={recap.files}
                limit={LIST_LIMIT}
                render={(file) => {
                  const when = file.kind === "saved" ? `saved ${formatRelativeTime(file.lastAt, now)}` : "uncommitted change";
                  const folder = parentPath(file.path, file.name);
                  return (
                    <li key={file.path} className="now-row" title={`${file.path} · ${when}`}>
                      <code title={file.path}>{file.name}</code>
                      <span className="now-path">{folder}</span>
                      <small>{when}</small>
                    </li>
                  );
                }}
              />
            </RecapGroup>
          )}
          {recap.pages.length > 0 && (
            <RecapGroup icon={<Globe size={15} aria-hidden="true" />} title="Pages" count={recap.pages.length}>
              <CappedList items={recap.pages} limit={LIST_LIMIT} render={(page) => <LinkRow key={page.url} item={page} now={now} />} />
            </RecapGroup>
          )}
          {recap.emails.length > 0 && (
            <RecapGroup icon={<Mail size={15} aria-hidden="true" />} title="Email" count={recap.emails.length}>
              <CappedList items={recap.emails} limit={LIST_LIMIT} render={(email) => <LinkRow key={email.url + email.title} item={email} now={now} />} />
            </RecapGroup>
          )}
          {recap.searches.length > 0 && (
            <RecapGroup icon={<Search size={15} aria-hidden="true" />} title="Searches" count={recap.searches.length}>
              <CappedList
                items={recap.searches}
                limit={LIST_LIMIT}
                render={(search) => (
                  <li key={search.query} className="now-row" title={search.query}>
                    <span className="now-row-main">“{search.query}”</span>
                    <small>{formatRelativeTime(search.lastAt, now)}</small>
                  </li>
                )}
              />
            </RecapGroup>
          )}
        </div>
      )}

      {unresolved.length > 0 && (
        <div className="now-open-items">
          <h3>Still open</h3>
          <ul>{unresolved.slice(0, 3).map((item) => <li key={`${item.kind}-${item.title}`}><strong>{item.title}</strong>{item.detail && <span> · {item.detail}</span>}</li>)}</ul>
        </div>
      )}

      <Evidence thread={thread} apps={recap.apps} />
    </section>
  );
}

const PROGRESS_LIMIT = 3;
const CLAIM_LIMIT = 5;

/**
 * Where you left off, from Memoprism's shared project understanding: what you were
 * doing (observed, then Memoprism's likely reading), why, what was decided, what is
 * still open and the files and pages involved. Only parts with data render.
 */
function ProjectLeftOff({ recap, understanding, onCorrected }: {
  recap: WorkRecap;
  understanding: ProjectUnderstanding;
  onCorrected: () => Promise<void>;
}) {
  const now = useNow(60_000);
  const { context } = useAppStatus();
  const { thread } = recap;
  const lastActiveAt = understanding.lastActiveAt ? new Date(understanding.lastActiveAt * 1000).toISOString() : recap.lastActiveAt;
  const away = awayGap(lastActiveAt, now);
  // Memoprism's goal from the context overview only stands in when the project has no objective.
  const goal = understanding.objective ? undefined : goalForThread(context.data?.state, thread);
  const progress = understanding.progress
    .filter((item) => item.text !== understanding.recap?.text && !understanding.recap?.text.startsWith(item.text))
    .slice(0, PROGRESS_LIMIT);
  const files = understanding.resources.filter((resource) => resource.kind === "file");
  const pages = understanding.resources.filter((resource) => resource.kind !== "file");
  const stillOpen = understanding.open.length + understanding.stale.length;

  return (
    <section className="now-section now-leftoff" aria-labelledby="leftoff-title">
      <div className="now-section-head">
        <span className="now-eyebrow">{away ? "Welcome back" : "Where you left off"}</span>
        {lastActiveAt && <small>Last active {away?.label ?? formatRelativeTime(lastActiveAt, now)}</small>}
      </div>

      <h2 id="leftoff-title" tabIndex={-1}>{thread.title}</h2>
      {understanding.recap && <p className="now-lede">{understanding.recap.text}</p>}
      {understanding.narrative && (
        <p className="now-likely"><span className="now-likely-label">Likely:</span> {understanding.narrative.text}</p>
      )}

      {understanding.objective && <ObjectiveLine item={understanding.objective} onCorrected={onCorrected} />}
      {goal && <GoalLine goal={goal} />}

      {recap.screen.length > 0 && (
        <div className="now-screen">
          <CappedList
            items={recap.screen}
            limit={1}
            moreLabel={(count) => `Show ${count} earlier on-screen summar${count === 1 ? "y" : "ies"}`}
            render={(segment) => <li key={segment.id}><ScreenNote segment={segment} /></li>}
          />
        </div>
      )}

      {understanding.decisions.length > 0 && (
        <div className="now-claims">
          <h3>Recent decisions</h3>
          <CappedList
            items={understanding.decisions}
            limit={CLAIM_LIMIT}
            render={(item) => <ClaimRow key={item.id} item={item} onCorrected={onCorrected} />}
          />
        </div>
      )}

      {stillOpen > 0 && (
        <div className="now-claims">
          <h3>Still open</h3>
          <ul>
            {understanding.open.map((item) => <ClaimRow key={item.id} item={item} onCorrected={onCorrected} />)}
            {understanding.stale.map((item) => (
              <ClaimRow key={item.id} item={item} onCorrected={onCorrected} note={`not seen since ${relativeSeconds(item.lastSupportedAt, now)}`} />
            ))}
          </ul>
        </div>
      )}

      {progress.length > 0 && (
        <div className="now-claims">
          <h3>Recent progress</h3>
          <ul>
            {progress.map((item) => {
              const mark = claimMark(item.provenance, item.sourceAgentName);
              return (
                <li key={`${item.itemId ?? item.sessionId ?? item.text}-${item.at}`} className="now-claim">
                  <div className="now-claim-body">
                    <span>{item.text}</span>
                    <small>{[relativeSeconds(item.at, now), mark].filter(Boolean).join(" · ")}</small>
                  </div>
                </li>
              );
            })}
          </ul>
        </div>
      )}

      {(files.length > 0 || pages.length > 0) && (
        <div className="now-resources" role="group" aria-labelledby="leftoff-resources">
          <h3 id="leftoff-resources">Relevant resources</h3>
          <div className="now-recap">
            {files.length > 0 && (
              <RecapGroup icon={<FileCode2 size={15} aria-hidden="true" />} title="Files" count={files.length}>
                <CappedList items={files} limit={LIST_LIMIT} render={(file) => <ResourceRow key={`${file.detail ?? file.label}`} resource={file} now={now} />} />
              </RecapGroup>
            )}
            {pages.length > 0 && (
              <RecapGroup icon={<Globe size={15} aria-hidden="true" />} title="Pages" count={pages.length}>
                <CappedList items={pages} limit={LIST_LIMIT} render={(page) => <ResourceRow key={`${page.url ?? page.label}`} resource={page} now={now} />} />
              </RecapGroup>
            )}
          </div>
        </div>
      )}

      <UnderstandingEvidence understanding={understanding} apps={recap.apps} />
    </section>
  );
}

/** The project's objective, with the quick yes/no Now always offered for a goal. */
function ObjectiveLine({ item, onCorrected }: { item: UnderstandingItem; onCorrected: () => Promise<void> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const confirmed = item.provenance === "user_confirmed";
  const mark = claimMark(item.provenance, item.sourceAgentName);
  const review = async (action: "confirm" | "dispute") => {
    setBusy(true);
    setError("");
    try {
      await api.projectMemoryAction(item.id, action);
      await onCorrected();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="now-goal" role="group" aria-label="Objective">
      <span className="now-goal-label">Objective</span>
      <strong>{item.text}</strong>
      {confirmed
        ? <small className="confirmed"><Check size={13} aria-hidden="true" /> Confirmed by you</small>
        : <>
            {mark && <small>{mark}</small>}
            <button type="button" className="now-link" disabled={busy} onClick={() => void review("confirm")}>That's right</button>
            <button type="button" className="now-link" disabled={busy} onClick={() => void review("dispute")}>Not right</button>
          </>}
      <MemoryActions item={item} onChanged={onCorrected} hide={["confirm", "dispute"]} />
      {error && <p className="now-error" role="alert">{error}</p>}
    </div>
  );
}

/** One decision or open item: its text, a mark only for guesses and agent reports, and corrections. */
function ClaimRow({ item, onCorrected, note }: { item: UnderstandingItem; onCorrected: () => Promise<void>; note?: string }) {
  const mark = claimMark(item.provenance, item.sourceAgentName);
  const meta = [item.kind === "blocker" ? "blocker" : undefined, mark, note].filter(Boolean).join(" · ");
  return (
    <li className={`now-claim${note ? " is-stale" : ""}`}>
      <div className="now-claim-body">
        <span title={item.reasoning ? `Because ${item.reasoning.replace(/^because\s+/i, "")}` : undefined}>{item.text}</span>
        {meta && <small>{meta}</small>}
      </div>
      <MemoryActions item={item} onChanged={onCorrected} />
    </li>
  );
}

function ResourceRow({ resource, now }: { resource: ProjectResource; now: Date }) {
  const when = relativeSeconds(resource.lastAt, now);
  const url = reopenableWebUrl(resource.url);
  if (resource.kind !== "file" && url) {
    return (
      <li className="with-action">
        <OpenButton url={url} label={resource.label}>
          <span className="now-page-title" title={resource.label}>{resource.label}</span>
          <span className="now-path">{resource.detail ?? domainFromUrl(url)}</span>
          <small>{when}</small>
        </OpenButton>
      </li>
    );
  }
  const folder = resource.kind === "file" && resource.detail ? parentPath(resource.detail, resource.label) : resource.detail ?? "";
  return (
    <li className="now-row" title={resource.detail ?? resource.label}>
      {resource.kind === "file" ? <code>{resource.label}</code> : <span>{resource.label}</span>}
      <span className="now-path">{folder}</span>
      <small>{when}</small>
    </li>
  );
}

function plural(count: number, one: string, many = `${one}s`): string {
  return `${count} ${count === 1 ? one : many}`;
}

/** "What this is based on" for the understanding: counts, a few sample labels, and what's uncertain. */
function UnderstandingEvidence({ understanding, apps }: { understanding: ProjectUnderstanding; apps: string[] }) {
  const basis = understanding.basedOn;
  const seen = [
    basis.files && plural(basis.files, "file"),
    basis.pages && plural(basis.pages, "page"),
    basis.searches && plural(basis.searches, "search", "searches"),
    basis.screenSummaries && plural(basis.screenSummaries, "on-screen summary", "on-screen summaries"),
  ].filter(Boolean) as string[];
  const kept = [
    basis.memoryItems && plural(basis.memoryItems, "remembered item"),
    basis.agentReports && plural(basis.agentReports, "agent report"),
  ].filter(Boolean) as string[];
  const lines = [
    basis.sessions ? `${plural(basis.sessions, "work session")} on this project${seen.length ? `, involving ${sentenceList(seen)}` : ""}.` : undefined,
    kept.length ? `${sentenceList(kept)}.` : undefined,
  ].filter(Boolean) as string[];
  if (!lines.length && !basis.samples.length && !understanding.uncertainties.length) return null;
  return (
    <details className="now-evidence">
      <summary>What this is based on</summary>
      {lines.map((line) => <p key={line} className="now-muted">{line}</p>)}
      {apps.length > 0 && <p className="now-muted">Activity in {listNames(apps)}.</p>}
      {basis.samples.length > 0 && <ul className="now-basis">{basis.samples.map((sample) => <li key={sample}>{sample}</li>)}</ul>}
      {understanding.uncertainties.length > 0 && (
        <>
          <h3 className="now-basis-head">Not certain</h3>
          <ul className="now-basis">{understanding.uncertainties.map((line) => <li key={line}>{line}</li>)}</ul>
        </>
      )}
      <p className="now-muted">Window titles, page addresses and file-save times observed on this Mac. <a className="now-link" href="#/activity">See the full timeline</a></p>
    </details>
  );
}

function RecapGroup({ icon, title, count, children }: { icon: ReactNode; title: string; count: number; children: ReactNode }) {
  return (
    <div className="now-recap-group">
      <h3>{icon}{title}{count > LIST_LIMIT && <span className="now-count" aria-hidden="true">{count}</span>}</h3>
      {children}
    </div>
  );
}

function LinkRow({ item, now }: { item: WorkRecap["pages"][number]; now: Date }) {
  return (
    <li className="with-action">
      <OpenButton url={item.url} label={item.title}>
        <span className="now-page-title" title={item.title}>{item.title}</span>
        <span className="now-path">{item.domain}</span>
        <small>{formatRelativeTime(item.lastAt, now)}</small>
      </OpenButton>
    </li>
  );
}

function ScreenNote({ segment }: { segment: ScreenSegment }) {
  const ended = new Date(segment.endedAt * 1000);
  const at = ended.toDateString() === new Date().toDateString()
    ? `around ${formatTime(ended.toISOString())}`
    : formatRelativeTime(ended.toISOString());
  return (
    <figure>
      <blockquote><strong>{segment.title}.</strong> {segment.summary}</blockquote>
      <figcaption>On screen {at} · summarized on this Mac from visible text, may be imprecise</figcaption>
    </figure>
  );
}

function GoalLine({ goal }: { goal: import("../types").Goal }) {
  const { refreshContext } = useAppStatus();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const review = async (status: "confirmed" | "dismissed") => {
    setBusy(true);
    setError("");
    try { await api.reviewGoal(goal.id, status); await refreshContext(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  return (
    <div className="now-goal" role="group" aria-label="Current goal">
      <span className="now-goal-label">Goal</span>
      <strong>{goal.title}</strong>
      {goal.status === "confirmed"
        ? <small className="confirmed"><Check size={13} aria-hidden="true" /> Confirmed by you</small>
        : <>
            <small>Memoprism's guess</small>
            <button type="button" className="now-link" disabled={busy} onClick={() => void review("confirmed")}>That's right</button>
            <button type="button" className="now-link" disabled={busy} onClick={() => void review("dismissed")}>Not a goal</button>
          </>}
      {goal.evidence.length > 0 && (
        <details>
          <summary>Why</summary>
          <ul>{goal.evidence.map((line) => <li key={line}>{line}</li>)}</ul>
        </details>
      )}
      {error && <p className="now-error" role="alert">{error}</p>}
    </div>
  );
}

function Evidence({ thread, apps }: { thread: WorkThread; apps: string[] }) {
  if (!thread.events.length) return null;
  return (
    <details className="now-evidence">
      <summary>What this is based on</summary>
      {apps.length > 0 && <p className="now-muted">Activity in {listNames(apps)}.</p>}
      <ul>
        {thread.events.slice(0, 8).map((event) => (
          <li key={event.id}>
            <ActivityLogo event={event} />
            <span>{cleanTitle(event.pageTitle || event.windowTitle || event.appName)}</span>
            <small>{domainFromUrl(event.url) || event.appName} · {formatTime(event.startedAt)}</small>
          </li>
        ))}
      </ul>
      <p className="now-muted">Window titles, page addresses and file-save times observed on this Mac. <a className="now-link" href="#/activity">See the full timeline</a></p>
    </details>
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
  open: "Still open",
};

const SECTION_PHRASES: Record<keyof BriefSections, string> = {
  objective: "the goal",
  notes: "what you've told Memoprism",
  files: "files",
  pages: "pages",
  emails: "email subjects",
  searches: "searches",
  screen: "what was on screen",
  open: "what's still open",
};

function sentenceList(items: string[]): string {
  return items.length <= 1 ? items.join("") : `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`;
}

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
  objective: "Objective",
  current_work: "Where you left off",
  recent_progress: "Recent progress",
  decisions: "Decisions",
  outstanding: "Still open",
  resources: "Files and sources",
  uncertainties: "What's uncertain",
};

const PROJECT_SECTION_PHRASES: Record<BriefSectionId, string> = {
  project: "the project",
  objective: "the objective",
  current_work: "where you left off",
  recent_progress: "recent progress",
  decisions: "decisions",
  outstanding: "what's still open",
  resources: "files and sources",
  uncertainties: "what's uncertain",
};

/** Sections the user can leave out; the project header always stays. */
function optionalSections(brief: ProjectBrief) {
  return brief.sections.filter((section) => section.available && section.id !== "project");
}

/**
 * Memoprism's brief for a named project (the same one agents get), or null when
 * Memoprism has none, e.g. for a topic or a project without sessions yet.
 */
function useProjectBrief(thread: WorkThread, picked: BriefSectionId[] | undefined, revision: number) {
  const project = projectRef(thread);
  const key = picked ? picked.join(",") : "default";
  return useResource<ProjectBrief | null>(
    () => (project ? api.projectBrief(project, picked) : Promise.resolve(null)),
    [project, key, revision],
    project ? `brief:${project}:${key}` : undefined,
  );
}

function BriefSection({ recap, revision }: { recap: WorkRecap; revision: number }) {
  const [open, setOpen] = useState(false);
  // Focus the text only when the user opens the editor, not when a project switch remounts it.
  const [focusFor, setFocusFor] = useState<string>();
  const { included } = useBriefInputs(recap);
  const brief = useProjectBrief(recap.thread, undefined, revision);
  const covered = brief.data
    ? optionalSections(brief.data).map((section) => PROJECT_SECTION_PHRASES[section.id])
    : included.filter((key) => DEFAULT_BRIEF_SECTIONS[key]).map((key) => SECTION_PHRASES[key]);

  return (
    <section id="now-brief" className="now-section now-brief" aria-labelledby="brief-title">
      <div className="now-brief-head">
        <div>
          <h2 id="brief-title">Context for your AI</h2>
          <p className="now-lede">
            {covered.length ? <>Review {sentenceList(covered)} from <strong>{recap.thread.title}</strong>.</> : <>Prepare a brief for <strong>{recap.thread.title}</strong>.</>}
          </p>
        </div>
        {!open && <Button icon={<Copy size={15} />} onClick={() => { setFocusFor(recap.thread.id); setOpen(true); }}>Review and copy brief</Button>}
      </div>
      {open && <BriefEditor key={recap.thread.id} recap={recap} revision={revision} autoFocus={focusFor === recap.thread.id} onFocused={() => setFocusFor(undefined)} onClose={() => setOpen(false)} />}
    </section>
  );
}

/**
 * Section checkboxes, editable text, Copy and Undo edits. Used on the page and inside a chat reply.
 * The text is Memoprism's project brief; the local recap builds it only when Memoprism has none.
 * Nothing is sent anywhere: the user copies what they choose.
 */
function BriefEditor({ recap, revision, autoFocus = false, onFocused, onClose, saved, onChange }: {
  recap: WorkRecap;
  /** Bumped after a memory correction, so the brief reflects it. */
  revision: number;
  autoFocus?: boolean;
  onFocused?: () => void;
  onClose?: () => void;
  /** Where a chat reply keeps the draft, so it survives switching project and back. */
  saved?: BriefDraft;
  onChange?: (draft: BriefDraft) => void;
}) {
  const { mcp } = useAppStatus();
  const { goal, unresolved, profile, included } = useBriefInputs(recap);
  const [sections, setSections] = useState<BriefSections>(saved?.sections ?? DEFAULT_BRIEF_SECTIONS);
  const [picked, setPicked] = useState<BriefSectionId[] | undefined>(saved?.picked);
  const [edited, setEdited] = useState<string | undefined>(saved?.edited);
  const remote = useProjectBrief(recap.thread, picked, revision);
  // The local recap stands in only when Memoprism has no brief (or couldn't build one).
  const local = remote.data === null || (remote.data === undefined && Boolean(remote.error));
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  const firstRender = useRef(true);

  useEffect(() => {
    if (firstRender.current) { firstRender.current = false; return; }
    onChangeRef.current?.({ sections, picked, edited });
  }, [sections, picked, edited]);
  const [status, setStatus] = useState<"idle" | "copied" | "error">("idle");
  const textId = useId();
  const textRef = useRef<HTMLTextAreaElement>(null);
  const generated = useMemo(
    () => (remote.data ? remote.data.markdown : local ? buildBrief({ recap, goal, profile, unresolved, sections }) : ""),
    [remote.data, local, recap, goal, unresolved, profile, sections],
  );
  const text = edited ?? generated;
  const preparing = !remote.data && !local;
  const remoteSections = remote.data ? optionalSections(remote.data) : [];
  const togglePicked = (id: BriefSectionId, checked: boolean) => {
    const current = picked ?? remoteSections.map((section) => section.id);
    const next = checked ? [...new Set([...current, id])] : current.filter((value) => value !== id);
    setPicked(["project", ...next.filter((value) => value !== "project")]);
    setEdited(undefined);
    setStatus("idle");
  };
  const agents = (mcp.data?.clients ?? []).filter((client) => client.status === "approved").map((client) => client.reportedName || client.label);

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
          {mcp.data?.sharingPaused ? "Agent sharing is paused." : agents.length
            ? remote.data
              ? <>{listNames(agents)} can also fetch this with <code>get_project_context</code> if you've given {agents.length === 1 ? "it" : "them"} access to your projects.</>
              : <>{listNames(agents)} can request context within the access you approved.</>
            : <a className="now-link" href="#/agents">Connect an agent</a>}
        </p>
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
      {preparing && <p className="now-quiet" role="status"><Spinner size={14} /> Preparing the brief…</p>}
      <label htmlFor={textId} className="sr-only">Context brief</label>
      <textarea
        id={textId}
        ref={textRef}
        className="now-brief-text"
        value={text}
        spellCheck={false}
        rows={Math.min(onClose ? 18 : 12, Math.max(6, text.split("\n").length + 1))}
        onChange={(event) => { setEdited(event.target.value); setStatus("idle"); }}
      />
      <div className="now-brief-actions">
        <Button variant="primary" icon={status === "copied" ? <Check size={15} /> : <Copy size={15} />} disabled={!text.trim()} onClick={() => void copy()}>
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
    </div>
  );
}

/* States ------------------------------------------------------------------ */

function FirstRun() {
  const capture = useCaptureSummary();
  const { settings } = useAppStatus();
  return (
    <section className="now-section now-first-run" aria-labelledby="first-run-title">
      <span className="now-eyebrow">Where you left off</span>
      <h2 id="first-run-title">Nothing to pick up yet</h2>
      {capture.mode === "capturing" || capture.mode === "excluded" ? (
        <p className="now-lede">
          Keep working as usual. Once Memoprism has seen enough to recognise what you're working on, this page shows the files,
          pages and searches involved, and a brief you can hand to an AI. Activity stays on this Mac.
          {" "}<a className="now-link" href="#/activity">See what's been recorded</a>
        </p>
      ) : (
        <>
          <p className="now-lede">{capture.label}. {capture.detail} Memoprism can only recall work it has seen.</p>
          {settings.data && <CapturePauseControls compact />}
        </>
      )}
    </section>
  );
}

function LabsPrediction({ threads, onSelect }: { threads: WorkThread[]; onSelect: (id: string) => void }) {
  const { settings } = useAppStatus();
  const labs = settings.data?.labsEnabled ?? false;
  const predictions = useResource(() => (labs ? api.predictionsDashboard() : Promise.resolve(undefined)), [labs]);
  if (!labs) return null;
  return (
    <PredictionSection
      resource={predictions as ReturnType<typeof useResource<import("../types").PredictionDashboard>>}
      threads={threads}
      onSelectThread={onSelect}
    />
  );
}
