import { AppWindow, ChevronRight, Folder, History, Info, Paperclip, ScanText, Search, SquarePen, StickyNote, Target, UserCheck, type LucideIcon } from "lucide-react";
import { FormEvent, useLayoutEffect } from "react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select-clean";
import { Spinner } from "@/components/ui/spinner";
import { Answer, AnswerProgress, NoAnswerNote } from "../components/AnswerProgress";
import { ProjectMark } from "../components/projects/ProjectMark";
import { errorMessage, PageHeader } from "../components/ui";
import { useModelStatus } from "../hooks/useModelStatus";
import { api, isDesktopRuntime } from "../lib/api";
import { isLookup, newAttempt, prepareAnswer, requestAnswer, STOPPED, waitsFor } from "../lib/askModel";
import { projectHref } from "../lib/routes";
import { ALL_WORK, getSearchSession, updateSearchSession, useSearchSession, type Searched, type Turn } from "../lib/searchSession";
import { useAppStatus } from "../state/AppStatus";
import type { ChatMessage, ProjectRecord, WorkSearchResult } from "../types";
import { emptySearchText, isAppSwitchSearch, SAVED_THEN, searchedText, modelUnavailable, SearchHits, SOURCES_NOTE } from "./NowPage";
import "./projects.css";
import "./home.css";
import "./search.css";

const INPUT_ID = "search-page-input";
const MAX_SEARCH_CHARS = 500;
const PROJECT_MATCH_LIMIT = 6;

/** Projects whose name, other names or description contain every word of the query. */
function matchingProjects(projects: ProjectRecord[], query: string): ProjectRecord[] {
  const terms = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!terms.length) return [];
  return projects
    .filter((project) => {
      const text = [project.name, ...project.aliases, project.description].join(" ").toLowerCase();
      return terms.every((term) => text.includes(term));
    })
    .slice(0, PROJECT_MATCH_LIMIT);
}

/** Runs a search in the current scope; a newer search, another scope or a privacy change drops its result. */
async function runSearch(text: string): Promise<WorkSearchResult | undefined> {
  const query = text.trim();
  if (!query) return undefined;
  const { scope } = getSearchSession();
  const id = crypto.randomUUID();
  const finish = (outcome: Pick<Searched, "result" | "error">) => {
    if (getSearchSession().searched?.id === id) updateSearchSession({ searched: { id, query, pending: false, ...outcome } });
  };
  updateSearchSession({ searched: { id, query, pending: true } });
  try {
    const result = await api.searchWork(query.slice(0, MAX_SEARCH_CHARS), scope === ALL_WORK ? undefined : scope);
    finish({ result });
    return result;
  } catch (cause) {
    finish({ error: errorMessage(cause) });
    return undefined;
  }
}

function patchTurn(id: string, patch: Partial<Turn>) {
  updateSearchSession({ turns: getSearchSession().turns.map((turn) => (turn.id === id ? { ...turn, ...patch } : turn)) });
}

/** Answers one turn, with the answered ones before it as history. `search` lets a lookup that found nothing skip the model. */
function answerTurn(id: string, requestId: string, text: string, search?: Promise<WorkSearchResult | undefined>) {
  const { turns, scope } = getSearchSession();
  const history: ChatMessage[] = turns
    .slice(0, turns.findIndex((turn) => turn.id === id))
    .filter((turn) => turn.answer)
    .slice(-3)
    .flatMap((turn) => [{ id: `${turn.id}-q`, role: "user" as const, content: turn.question, createdAt: turn.answer!.createdAt }, turn.answer!]);
  const message: ChatMessage = { id: `${id}-q`, role: "user", content: text, createdAt: new Date().toISOString() };
  return requestAnswer({
    requestId,
    messages: [...history, message],
    project: scope === ALL_WORK ? undefined : scope,
    // A project's own context can answer what search doesn't find, so only a question across all work is skipped.
    search: scope === ALL_WORK && !history.length ? search : undefined,
    lookup: isLookup(text, true),
    waiting: () => waitsFor(getSearchSession().turns.find((turn) => turn.id === id), requestId),
    patch: (state) => patchTurn(id, state),
  });
}

/** Marks history entries whose link was opened; new on every load, when the session is gone too. */
const OPENED = crypto.randomUUID();

/** Whether this history entry's link still has to be opened. Going back to one that was keeps what Search shows now. */
function openLinkOnce(): boolean {
  if (window.history.state?.searchOpened === OPENED) return false;
  window.history.replaceState({ searchOpened: OPENED }, "");
  return true;
}

/** A short screen-reader summary of the newest answer, instead of reading it aloud. */
function announcement(turn?: Turn): string {
  if (!turn) return "";
  if (turn.answeringSince !== undefined) return "Writing an answer…";
  if (turn.answer) return "Answer ready.";
  if (turn.stopped) return "Answer stopped.";
  return turn.skipped ? "No answer written." : "";
}

/** A query as a label: long questions are cut. */
function shortQuery(query: string): string {
  return query.length > 120 ? `${query.slice(0, 120).trimEnd()}…` : query;
}

/** Questions Memoprism can always look up: they name a time and no topic. */
const YESTERDAY = { icon: History, label: "Yesterday’s work", question: "What was I working on yesterday?" };
const ALL_EXAMPLES = [YESTERDAY, { icon: Search, label: "This week’s research", question: "What have I been researching this week?" }];
/** A project search looks for "researching" as a word, so its second example leaves that out. */
const PROJECT_EXAMPLES = [YESTERDAY, { icon: Search, label: "This week’s work", question: "What did I work on this week?" }];

interface Source { icon: LucideIcon; tone?: "mint" | "rose"; name: string; detail: string }
const SCREEN_SOURCE: Source = { icon: ScanText, tone: "mint", name: "On-screen summaries", detail: "Written by the on-device model while Screen context is on." };
/** What Search looks through. A project search leaves out what belongs to no project, and adds that project's own memory. */
const ALL_SOURCES: Source[] = [
  { icon: AppWindow, name: "Pages, windows and files", detail: "By title, file name or what you searched for." },
  SCREEN_SOURCE,
  { icon: UserCheck, tone: "rose", name: "About you", detail: "Facts and decisions you approved, with why and what you ruled out." },
  { icon: StickyNote, name: "Your notes and Memoprism's guesses", detail: "A guess is always marked as one." },
  { icon: Paperclip, name: "Attached resources", detail: "Notes, files and links you attached to projects." },
  { icon: Folder, name: "Projects", detail: "By name, other names or description." },
];
const PROJECT_SOURCES: Source[] = [
  { icon: History, name: "Work sessions, pages and files", detail: "What Memoprism matched to this project." },
  SCREEN_SOURCE,
  { icon: Target, name: "Project memory", detail: "Decisions, pending work and notes, with who said so." },
  { icon: Paperclip, name: "Attached resources", detail: "Notes, files and links you attached to this project." },
];

/** Before the first search: what the box covers, and two questions that need no name to look for. */
function SearchIntro({ project, onExample }: { project: boolean; onExample: (question: string) => void }) {
  return (
    <>
      <div className="now-examples" role="group" aria-label="Example questions">
        {(project ? PROJECT_EXAMPLES : ALL_EXAMPLES).map(({ icon: Icon, label, question }) => (
          <button type="button" key={label} title={question} onClick={() => onExample(question)}><Icon size={15} aria-hidden="true" />{label}</button>
        ))}
      </div>
      <section className="search-sources" aria-labelledby="search-sources-title">
        <h2 id="search-sources-title">What Search looks through</h2>
        <ul>
          {(project ? PROJECT_SOURCES : ALL_SOURCES).map(({ icon: Icon, tone, name, detail }) => (
            <li key={name}>
              <span className={`hit-icon${tone ? ` is-${tone}` : ""}`} aria-hidden="true"><Icon size={17} /></span>
              <div><strong>{name}</strong><p>{detail}</p></div>
            </li>
          ))}
        </ul>
        <p>{project
          ? "Work sessions go back up to 60 days, and project memory has no time limit. Pages, files and on-screen summaries are kept for 30 days, and usually only those from this project's recent sessions are searched."
          : "Activity and on-screen summaries go back up to 30 days. If you name today, yesterday, this or last week, or a clock time, Search looks only at what was seen then, not at About you, notes or attached resources."}</p>
      </section>
    </>
  );
}

/**
 * One box over past work, across everything or within one project: it lists
 * what matches and, when the local model is ready, answers in the same scope. The scope never widens on its own: a project
 * search stays in that project until the user picks All work. Changing scope
 * starts a new conversation, and answers still on their way are stopped.
 * Everything shown lives in the search session, so it is still here on return.
 */
export function SearchPage({ query: routeQuery = "", projectId: routeProject }: { query?: string; projectId?: string }) {
  const { projects } = useAppStatus();
  const { scope, draft, searched, turns } = useSearchSession();
  const model = useModelStatus();
  const modelReady = !isDesktopRuntime() || model.status?.state === "ready";

  const all = projects.data ?? [];
  const scoped = scope === ALL_WORK ? undefined : all.find((project) => project.id === scope);
  const scopeName = scope === ALL_WORK ? "all your work" : scoped?.name ?? (projects.data ? "a project that no longer exists" : "this project");

  // A link to another query or project starts over there; plain Search, or a link to what is already shown, keeps it.
  useLayoutEffect(() => {
    const query = routeQuery.trim();
    if ((!query && !routeProject) || !openLinkOnce()) return;
    const next = routeProject ?? ALL_WORK;
    const shown = getSearchSession();
    if (shown.scope === next && (!query || shown.searched?.query === query)) return;
    updateSearchSession({ scope: next, draft: routeQuery, searched: undefined, turns: [] });
    if (query) void api.recordProductEvent("search_run").catch(() => undefined);
    void runSearch(query);
  }, [routeQuery, routeProject]);

  const changeScope = (next: string) => {
    if (next === scope) return;
    updateSearchSession({ scope: next, turns: [], searched: undefined });
    if (searched?.query) void runSearch(searched.query);
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    ask(draft.trim());
  };

  const ask = (text: string) => {
    // A double click asks once: this question is already being answered.
    const { turns: asked, searched: last } = getSearchSession();
    if (!text || asked.some((turn) => turn.answeringSince !== undefined && turn.question === text)) return;
    // Without a model there is no answer to wait for, only the search itself.
    if (!modelReady && last?.pending && last.query === text) return;
    void api.recordProductEvent("search_run").catch(() => undefined);
    const search = runSearch(text);
    if (!modelReady) return;
    const id = crypto.randomUUID();
    const attempt = newAttempt();
    // A new question stops one still waiting for its answer.
    updateSearchSession({ turns: [
      ...asked.map((turn) => (turn.answeringSince === undefined ? turn : { ...turn, ...STOPPED })),
      { id, question: text, ...attempt },
    ] });
    void search.then((result) => { if (result) patchTurn(id, { search: result }); });
    void answerTurn(id, attempt.requestId, text, search);
  };

  const askExample = (question: string) => {
    updateSearchSession({ draft: question });
    // The button goes away; keep the keyboard on the page.
    document.getElementById(INPUT_ID)?.focus();
    ask(question);
  };

  const stop = (id: string) => {
    patchTurn(id, STOPPED);
    document.getElementById(INPUT_ID)?.focus();
  };

  const answerAnyway = (turn: Turn) => {
    const attempt = newAttempt();
    updateSearchSession({ turns: turns.map((other) => {
      if (other.id === turn.id) return { ...other, ...attempt };
      return other.answeringSince === undefined ? other : { ...other, ...STOPPED };
    }) });
    void answerTurn(turn.id, attempt.requestId, turn.question);
    // The button goes away; keep the keyboard on the page.
    document.getElementById(INPUT_ID)?.focus();
  };

  const options = [
    { value: ALL_WORK, label: "All work" },
    ...all.filter((project) => project.status === "active" || project.id === scope).map((project) => ({ value: project.id, label: project.name })),
    ...(scope !== ALL_WORK && !scoped ? [{ value: scope, label: projects.data ? "Missing project" : "Loading…" }] : []),
  ];

  const result = searched?.result;
  const projectHits = scope === ALL_WORK && searched && !searched.pending ? matchingProjects(all, searched.query) : [];
  const memoryHits = result?.hits.filter((hit) => hit.kind === "memory") ?? [];
  const workHits = result?.hits.filter((hit) => hit.kind !== "memory") ?? [];
  const lastTurn = turns[turns.length - 1];
  const answered = Boolean(lastTurn?.answer) && lastTurn.question === searched?.query;
  const edited = Boolean(searched && draft.trim() && draft.trim() !== searched.query);
  const nothing = Boolean(result) && !projectHits.length && !memoryHits.length && !workHits.length;

  return (
    <div className="page project-page search-page">
      <PageHeader eyebrow="Find past work" title="Search" description="Window and page titles, files, searches, on-screen summaries, and what Memoprism knows about you. Nothing leaves this Mac." />
      <form className="search-box" role="search" onSubmit={submit}>
        <div className="search-box-input">
          <Search size={20} aria-hidden="true" />
          <input
            id={INPUT_ID}
            type="text"
            aria-label="Search or ask about your work"
            autoComplete="off"
            spellCheck={false}
            maxLength={4000}
            value={draft}
            onChange={(event) => { updateSearchSession({ draft: event.target.value }); if (modelReady) prepareAnswer(); }}
            placeholder="A page, a file, a decision, or a question…"
          />
        </div>
        <div className="search-box-bar">
          <Select className="search-scope" aria-label="Search in" options={options} value={scope} onChange={(value) => changeScope(value)} />
          <Button type="submit" variant="primary" disabled={!draft.trim()}>Search</Button>
        </div>
      </form>
      <p className="search-scope-line" role="status">
        {scope === ALL_WORK
          ? "Search covers all your work."
          : <>Search covers only <strong>{scopeName}</strong>. Other projects are left out. <button type="button" className="now-link" onClick={() => changeScope(ALL_WORK)}>Search all work instead</button></>}
      </p>
      {!modelReady && !model.loading && (
        <p className="search-model-note"><Info size={16} aria-hidden="true" /><span>{modelUnavailable(model.status, model.error)} <a className="now-link" href="#/settings">Model status</a></span></p>
      )}
      {!searched && !turns.length && <SearchIntro project={scope !== ALL_WORK} onExample={askExample} />}

      <p className="sr-only" role="status" aria-live="polite">{announcement(lastTurn)}</p>
      {turns.length > 0 && (
        <section className="search-answer" aria-labelledby="search-answer-title">
          <div className="search-answer-head">
            <h2 id="search-answer-title">Answer</h2>
            <button type="button" className="now-chat-new" onClick={() => updateSearchSession({ turns: [] })}><SquarePen size={14} aria-hidden="true" />New conversation</button>
          </div>
          {turns.map((turn) => (
            <article key={turn.id} className="search-exchange" aria-label={turn.question}>
              <p className="search-question">{turn.question}</p>
              <Answer answer={turn.answer} partial={turn.partial} />
              {turn.answeringSince !== undefined && <AnswerProgress since={turn.answeringSince} partial={turn.partial} label={`Thinking about ${scopeName}…`} onStop={() => stop(turn.id)} />}
              <NoAnswerNote stopped={turn.stopped} skipped={turn.skipped} search={turn.search} onAnswer={() => answerAnyway(turn)} />
              {turn.answerError && <p className="now-error" role="alert">Couldn't answer: {turn.answerError}</p>}
              {/* The results listed below already belong to the newest question. */}
              {!(turn === lastTurn && turn.question === searched?.query) && Boolean(turn.search?.hits.length) && (
                <details className="search-found">
                  <summary>What Search found for this question</summary>
                  <SearchHits result={turn.search!} answered={Boolean(turn.answer)} />
                </details>
              )}
            </article>
          ))}
        </section>
      )}

      {searched?.pending && !result && <p className="now-quiet search-pending" role="status"><Spinner size={14} /> Searching {scopeName}…</p>}
      {searched?.result && (
        <p className="search-for" role="status">
          Results for “{shortQuery(searched.query)}”{edited ? ". You changed the words since; press Search to update." : ""}
        </p>
      )}
      {answered && !nothing && <p className="now-muted now-sources-note">{SOURCES_NOTE}</p>}
      {searched?.error && <p className="error-message" role="alert">Couldn't search: {searched.error}</p>}
      {searched && nothing && (
        <p className="search-nothing" role="status">
          {result && (result.wholePeriod || result.deleted || isAppSwitchSearch(result))
            ? emptySearchText(result)
            : <>Nothing in {scopeName} matched “{searched.query}”. {searchedText(result)}</>}
        </p>
      )}
      {searched && !nothing && (projectHits.length > 0 || result) && (
        <div className="search-results">
          {result?.deleted && <p className="now-muted" role="status">{result.deleted.note}</p>}
          {projectHits.length > 0 && (
            <section className="search-group" aria-labelledby="search-projects-title">
              <h2 id="search-projects-title">Projects</h2>
              <ul className="search-project-cards">
                {projectHits.map((project) => (
                  <li key={project.id}>
                    <ProjectMark project={project} provisional={project.status === "suggested"} />
                    <div>
                      <a className="card-link" href={projectHref(project.id)}>{project.name}</a>
                      {project.status !== "active" && <small>{project.status === "archived" ? "Archived" : "Suggested"}</small>}
                      {project.description && <p>{project.description}</p>}
                    </div>
                    <ChevronRight size={16} aria-hidden="true" />
                  </li>
                ))}
              </ul>
            </section>
          )}
          {result && memoryHits.length > 0 && (
            <section className="search-group" aria-label="Memory and project knowledge">
              <SearchHits result={{ ...result, hits: memoryHits }} title={result.deleted?.all ? SAVED_THEN : "Memory and project knowledge"} />
            </section>
          )}
          {result && workHits.length > 0 && (
            <section className="search-group" aria-label="Work sessions and activity">
              <SearchHits result={{ ...result, hits: workHits }} title={`Work sessions and activity, ${result.rangeLabel}`} />
            </section>
          )}
        </div>
      )}
    </div>
  );
}
