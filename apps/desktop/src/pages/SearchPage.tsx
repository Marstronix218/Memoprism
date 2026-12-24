import { ArrowUpRight, MessageSquare, Search, SquarePen } from "lucide-react";
import { FormEvent, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select-clean";
import { Spinner } from "@/components/ui/spinner";
import { TextField } from "@/components/ui/text-field";
import { MarkdownMessage } from "../components/MarkdownMessage";
import { errorMessage, PageHeader } from "../components/ui";
import { useModelStatus } from "../hooks/useModelStatus";
import { api, isDesktopRuntime } from "../lib/api";
import { projectHref } from "../lib/routes";
import { useAppStatus } from "../state/AppStatus";
import type { ChatMessage, ProjectRecord, WorkSearchResult } from "../types";
import { modelUnavailable, SearchHits } from "./NowPage";
import "./projects.css";

const ALL = "all";
const MAX_SEARCH_CHARS = 500;
const PROJECT_MATCH_LIMIT = 6;

interface Searched {
  query: string;
  pending: boolean;
  result?: WorkSearchResult;
  error?: string;
}

interface Turn {
  id: string;
  question: string;
  pending: boolean;
  answer?: ChatMessage;
  error?: string;
  modelNote?: string;
}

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

/**
 * Search past work, across everything or within one project, and ask for an
 * answer in the same scope. The scope never widens on its own: a project
 * search stays in that project until the user picks All work. Changing scope
 * starts a new conversation, and answers still on their way are dropped.
 */
export function SearchPage({ query: routeQuery = "", projectId: routeProject }: { query?: string; projectId?: string }) {
  const { projects } = useAppStatus();
  const [scope, setScope] = useState(routeProject ?? ALL);
  const [draft, setDraft] = useState(routeQuery);
  const [searched, setSearched] = useState<Searched>();
  const [turns, setTurns] = useState<Turn[]>([]);
  const model = useModelStatus();
  const modelReady = !isDesktopRuntime() || model.status?.state === "ready";
  // `epoch` changes with the scope or a new conversation; `searchSeq` with each search. Late replies from an old one are ignored.
  const epoch = useRef(0);
  const searchSeq = useRef(0);

  const all = projects.data ?? [];
  const scoped = scope === ALL ? undefined : all.find((project) => project.id === scope);
  const scopeName = scope === ALL ? "all your work" : scoped?.name ?? (projects.data ? "a project that no longer exists" : "this project");
  const asking = turns.some((turn) => turn.pending);

  const runSearch = async (text: string, within: string) => {
    const query = text.trim();
    if (!query) return;
    const mine = epoch.current;
    const seq = ++searchSeq.current;
    const current = () => epoch.current === mine && searchSeq.current === seq;
    setSearched({ query, pending: true });
    try {
      const result = await api.searchWork(query.slice(0, MAX_SEARCH_CHARS), within === ALL ? undefined : within);
      if (current()) setSearched({ query, pending: false, result });
    } catch (cause) {
      if (current()) setSearched({ query, pending: false, error: errorMessage(cause) });
    }
  };

  // Opening Search with another query or project starts over there.
  useEffect(() => {
    epoch.current += 1;
    const next = routeProject ?? ALL;
    setScope(next);
    setTurns([]);
    setDraft(routeQuery);
    setSearched(undefined);
    if (routeQuery.trim()) void runSearch(routeQuery, next);
    // runSearch reads only refs and setters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [routeQuery, routeProject]);

  const changeScope = (next: string) => {
    if (next === scope) return;
    epoch.current += 1;
    setScope(next);
    setTurns([]);
    setSearched(undefined);
    if (searched?.query) void runSearch(searched.query, next);
  };

  const newConversation = () => {
    epoch.current += 1;
    setTurns([]);
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    void runSearch(draft, scope);
  };

  const ask = async () => {
    const text = draft.trim();
    if (!text || asking) return;
    const mine = epoch.current;
    const id = crypto.randomUUID();
    const update = (patch: Partial<Turn>) => {
      if (epoch.current === mine) setTurns((current) => current.map((turn) => (turn.id === id ? { ...turn, ...patch } : turn)));
    };
    const history: ChatMessage[] = turns
      .filter((turn) => turn.answer)
      .slice(-3)
      .flatMap((turn) => [{ id: `${turn.id}-q`, role: "user" as const, content: turn.question, createdAt: turn.answer!.createdAt }, turn.answer!]);
    setTurns((current) => [...current, { id, question: text, pending: modelReady, modelNote: modelReady ? undefined : modelUnavailable(model.status, model.error) }]);
    void runSearch(text, scope);
    if (!modelReady) return;
    const message: ChatMessage = { id: `${id}-q`, role: "user", content: text, createdAt: new Date().toISOString() };
    try {
      const result = await api.chat([...history, message], "optimized", undefined, scope === ALL ? undefined : scope);
      update({ answer: result.message, pending: false });
    } catch (cause) {
      update({ error: errorMessage(cause), pending: false });
    }
  };

  const options = [
    { value: ALL, label: "All work" },
    ...all.filter((project) => project.status === "active" || project.id === scope).map((project) => ({ value: project.id, label: project.name })),
    ...(scope !== ALL && !scoped ? [{ value: scope, label: projects.data ? "Missing project" : "Loading…" }] : []),
  ];

  const result = searched?.result;
  const projectHits = scope === ALL && searched && !searched.pending ? matchingProjects(all, searched.query) : [];
  const memoryHits = result?.hits.filter((hit) => hit.kind === "memory") ?? [];
  const workHits = result?.hits.filter((hit) => hit.kind !== "memory") ?? [];
  const nothing = Boolean(result) && !projectHits.length && !memoryHits.length && !workHits.length;

  return (
    <div className="page project-page search-page">
      <PageHeader eyebrow="Find past work" title="Search" description="Window and page titles, files, searches, on-screen summaries, and what Memoprism knows about you. Nothing leaves this Mac." />
      <form className="search-page-form" role="search" onSubmit={submit}>
        <TextField
          className="search-field"
          aria-label="Search your work"
          prefix={<Search size={16} aria-hidden="true" />}
          autoComplete="off"
          spellCheck={false}
          maxLength={4000}
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          placeholder="A page, a file, a decision, or a question…"
        />
        <Select className="search-scope" aria-label="Search in" options={options} value={scope} onChange={(value) => changeScope(value)} />
        <div className="search-page-actions">
          <Button type="submit" variant="primary" disabled={!draft.trim() || Boolean(searched?.pending)} loading={searched?.pending}>Search</Button>
          <Button variant="secondary" icon={<MessageSquare size={15} />} disabled={!draft.trim() || asking} onClick={() => void ask()}>Ask</Button>
        </div>
      </form>
      <p className="search-scope-line" role="status">
        {scope === ALL
          ? "Searching all your work."
          : <>Searching only <strong>{scopeName}</strong>. Other projects are left out. <button type="button" className="now-link" onClick={() => changeScope(ALL)}>Search all work instead</button></>}
      </p>
      {!modelReady && !model.loading && (
        <p className="now-muted">On-device answers aren't ready yet, so Ask shows what Memoprism found. <a className="now-link" href="#/settings">Model status</a></p>
      )}

      {turns.length > 0 && (
        <section className="search-section search-conversation" aria-labelledby="search-answer-title">
          <div className="search-section-head">
            <h2 id="search-answer-title">Answer</h2>
            <button type="button" className="now-chat-new" onClick={newConversation}><SquarePen size={14} aria-hidden="true" />New conversation</button>
          </div>
          {turns.map((turn) => (
            <article key={turn.id} className="search-turn" aria-label={turn.question}>
              <p className="project-ask-question">{turn.question}</p>
              {turn.pending && <p className="now-quiet" role="status"><Spinner size={14} /> Thinking about {scopeName}…</p>}
              {turn.modelNote && <p className="now-muted">{turn.modelNote}</p>}
              {turn.answer && <div className="now-answer"><MarkdownMessage>{turn.answer.content}</MarkdownMessage></div>}
              {turn.error && <p className="now-error" role="alert">Couldn't answer: {turn.error}</p>}
            </article>
          ))}
        </section>
      )}

      {searched?.pending && !result && <p className="now-quiet search-section" role="status"><Spinner size={14} /> Searching {scopeName}…</p>}
      {searched?.error && <p className="error-message" role="alert">Couldn't search: {searched.error}</p>}
      {searched && nothing && (
        <p className="search-empty" role="status">
          Nothing in {scopeName} matched “{searched.query}”. Memoprism searches window and page titles, files, searches, on-screen summaries, and the facts, decisions and notes you gave it; try other words.
        </p>
      )}
      {searched && !nothing && (projectHits.length > 0 || result) && (
        <div className="search-results">
          {projectHits.length > 0 && (
            <section className="search-section" aria-labelledby="search-projects-title">
              <div className="search-section-head"><h2 id="search-projects-title">Projects</h2></div>
              <ul className="search-projects">
                {projectHits.map((project) => (
                  <li key={project.id}>
                    <a href={projectHref(project.id)}>
                      <span>{project.name}</span>
                      {project.status !== "active" && <small>{project.status === "archived" ? "Archived" : "Suggested"}</small>}
                      <ArrowUpRight size={14} aria-hidden="true" />
                    </a>
                    {project.description && <p>{project.description}</p>}
                  </li>
                ))}
              </ul>
            </section>
          )}
          {result && memoryHits.length > 0 && (
            <section className="search-section" aria-label="Memory and project knowledge">
              <SearchHits result={{ ...result, hits: memoryHits }} title="Memory and project knowledge" />
            </section>
          )}
          {result && workHits.length > 0 && (
            <section className="search-section" aria-label="Work sessions and activity">
              <SearchHits result={{ ...result, hits: workHits }} title={`Work sessions and activity, ${result.rangeLabel}`} />
            </section>
          )}
        </div>
      )}
    </div>
  );
}
