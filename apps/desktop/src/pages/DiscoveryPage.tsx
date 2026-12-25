import { FormEvent, useEffect, useRef, useState } from "react";
import { MessageSquare, Pause, Play, Plus, SkipForward, Trash2 } from "lucide-react";
import { EmptyState, errorMessage, PageHeader, ResourceState } from "../components/ui";
import { ModelNotReadyNotice } from "../components/LocalModel";
import { MarkdownMessage } from "../components/MarkdownMessage";
import { Select } from "@/components/ui/select-clean";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { TextArea } from "@/components/ui/text-area";
import { useModelStatus } from "../hooks/useModelStatus";
import { onResourceCacheClear, useResource } from "../hooks/useResource";
import { api, isDesktopRuntime } from "../lib/api";
import type { DashboardData, InterviewSession, ThreadContext, WorkflowDocument } from "../types";
import { count } from "../lib/agentFormat";
import { sameNameHint, WorkflowEditor } from "./WorkflowEditor";
import "./discovery.css";

/** Interviews and their saved results are one Labs feature, shown as two tabs. */
export function DiscoveryTabs({ active }: { active: "interviews" | "saved" }) {
  return <nav className="segmented discovery-tabs" aria-label="Workflow Discovery sections">
    <a href="#/discovery" className={active === "interviews" ? "selected" : undefined} aria-current={active === "interviews" ? "page" : undefined}>Interviews</a>
    <a href="#/knowledge" className={active === "saved" ? "selected" : undefined} aria-current={active === "saved" ? "page" : undefined}>Saved workflows</a>
  </nav>;
}

/** An answer the model is still working on, or one that failed and has not been shown yet (`failure`). */
interface Turn { result: Promise<InterviewSession>; answer: string; stopped: boolean; failure?: string }
/** By interview. Kept outside the page so that leaving Labs and coming back does not lose track of one. */
const turns = new Map<string, Turn>();

/** Ignores whatever an interview's pending answer still returns. True when there was one. */
function forgetTurn(id: string): boolean {
  const turn = turns.get(id);
  if (turn) turn.stopped = true;
  return turns.delete(id);
}

// Deleting everything also drops answers still held in memory.
onResourceCacheClear((command) => {
  if (command === "delete_all_data") [...turns.keys()].forEach(forgetTurn);
});

export function DiscoveryPage({ threadContexts }: { threadContexts: (dashboard: DashboardData) => ThreadContext[] }) {
  const sessions = useResource(() => api.discoverySessions(), []);
  const dashboard = useResource(() => api.dashboard("7d"), [], "dashboard:7d");
  const model = useModelStatus();
  const [selected, setSelected] = useState<string>();
  const [description, setDescription] = useState("");
  const [contextIndex, setContextIndex] = useState("");
  /** Unsent answers and failures, per interview, so switching between interviews keeps them. */
  const [drafts, setDrafts] = useState<Record<string, string>>(() => Object.fromEntries([...turns].map(([id, turn]) => [id, turn.answer])));
  const [errors, setErrors] = useState<Record<string, string>>(() => Object.fromEntries([...turns].map(([id, turn]) => [id, turn.failure ?? ""])));
  const [waiting, setWaiting] = useState<string[]>(() => [...turns].filter(([, turn]) => !turn.failure).map(([id]) => id));
  const [busy, setBusy] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [editing, setEditing] = useState<WorkflowDocument>();
  const messagesRef = useRef<HTMLDivElement>(null);
  const answerRef = useRef<HTMLTextAreaElement>(null);
  const shown = useRef<{ id: string; messages: number }>(undefined);
  const contexts = dashboard.data ? threadContexts(dashboard.data) : [];
  const session = sessions.data?.find((item) => item.id === selected);
  const modelReady = model.status?.state === "ready";
  const answer = drafts[session?.id ?? ""] ?? "";
  const error = errors[session?.id ?? ""];
  const isWaiting = session !== undefined && waiting.includes(session.id);

  const setDraft = (id: string, text: string) => setDrafts((current) => ({ ...current, [id]: text }));
  const setError = (id: string, text: string) => setErrors((current) => ({ ...current, [id]: text }));
  const stopShowingWait = (id: string) => setWaiting((current) => current.filter((item) => item !== id));
  const show = (updated: InterviewSession) => sessions.setData((current) => [updated, ...(current ?? []).filter((item) => item.id !== updated.id)]);
  const open = (id?: string) => { setSelected(id); setConfirmDelete(false); };

  // Answers sent before the user left this page: pick up their results.
  const { reload } = sessions;
  useEffect(() => {
    let left = false;
    turns.forEach((turn, id) => {
      const settle = async (failure?: string) => {
        if (left || turn.stopped) return;
        await reload();
        if (left || turn.stopped) return;
        if (failure) setError(id, failure); else setDraft(id, "");
        stopShowingWait(id);
      };
      turn.result.then(() => settle(), (cause) => settle(errorMessage(cause)));
    });
    return () => { left = true; };
  }, [reload]);

  // A failure is only let go once its interview is open and showing it.
  const sessionId = session?.id;
  useEffect(() => {
    if (sessionId && error && turns.get(sessionId)?.failure) forgetTurn(sessionId);
  }, [sessionId, error]);

  // Bring the newest message into view, and return the keyboard to the answer box when a question arrives.
  const messageCount = session?.messages.length ?? 0;
  useEffect(() => {
    const before = shown.current;
    shown.current = sessionId === undefined ? undefined : { id: sessionId, messages: messageCount };
    if (sessionId === undefined) return;
    messagesRef.current?.lastElementChild?.scrollIntoView({ block: "nearest" });
    const focused = document.activeElement;
    const free = !focused || focused === document.body || messagesRef.current?.parentElement?.contains(focused);
    if (before?.id === sessionId && messageCount > before.messages && free) answerRef.current?.focus({ preventScroll: true });
  }, [sessionId, messageCount, isWaiting]);

  /** Local operations. One on an interview that is waiting also moves its revision on, so the late answer is refused. */
  const run = async (operation: () => Promise<InterviewSession>) => {
    const id = session?.id ?? "";
    const dropped = forgetTurn(id);
    setBusy(true);
    setError(id, "");
    try {
      const updated = await operation();
      show(updated);
      open(updated.id);
      if (session && updated.messages.length > session.messages.length) setDraft(id, "");
    } catch (cause) {
      setError(id, errorMessage(cause));
      if (dropped) void sessions.reload();
    }
    finally { stopShowingWait(id); setBusy(false); }
  };
  const deleteSession = async () => {
    if (!session) return;
    const { id } = session;
    const dropped = forgetTurn(id);
    setBusy(true); setError(id, "");
    try {
      await api.deleteDiscovery(id);
      sessions.setData((items) => items?.filter((item) => item.id !== id));
      open(); setDraft(id, "");
    } catch (cause) {
      setError(id, errorMessage(cause));
      if (dropped) void sessions.reload();
    }
    finally { stopShowingWait(id); setBusy(false); }
  };
  const start = (event: FormEvent) => {
    event.preventDefault();
    void run(() => api.startDiscovery(description.trim(), contextIndex === "" ? undefined : contexts[Number(contextIndex)]));
  };
  /** Sends one turn to the model without holding up the rest of the page. */
  const ask = (action: "answer" | "skip") => {
    if (!session) return;
    const { id } = session;
    const turn: Turn = { result: api.advanceDiscovery(id, action, action === "answer" ? answer.trim() : undefined), answer, stopped: false };
    forgetTurn(id);
    turns.set(id, turn);
    setWaiting((current) => [...current, id]);
    setError(id, "");
    const settle = (apply: () => void) => {
      if (turn.stopped) return;
      apply();
      stopShowingWait(id);
    };
    turn.result.then(
      (updated) => settle(() => { turns.delete(id); show(updated); setDraft(id, ""); }),
      (cause) => settle(() => { turn.failure = errorMessage(cause); setError(id, turn.failure); }),
    );
  };

  return <div className="page discovery-page">
    <PageHeader eyebrow="Observe → ask → understand" title="Workflow Discovery" description="Explain how your work happens. Memoprism asks focused follow-up questions and saves an editable workflow on this Mac." actions={<Button variant="secondary" icon={<Plus size={15} />} disabled={busy} onClick={() => { open(); setError("", ""); }}>New interview</Button>} />
    <DiscoveryTabs active="interviews" />
    {!isDesktopRuntime() ? <EmptyState title="Open Workflow Discovery in the desktop app" detail="Interviews and workflow evidence are stored in your local database. Browser preview does not run or save discovery sessions." /> : <>
      <div className="discovery-boundary">Saved locally · Answers, the current workflow, and selected thread metadata are read by the on-device model when you answer or skip a question. Starting, pausing, finishing, and editing stay local. No actions are executed.</div>
      {!modelReady && !model.loading && <ModelNotReadyNotice status={model.status} error={model.error} consequence="Questions can't be answered or skipped until it's ready; you can still start, pause, finish, and edit interviews." />}
      {error && <p role="alert" className="notice error">{error}</p>}
      <div className="discovery-layout">
        <aside className="discovery-sessions" aria-label="Saved interviews"><h2>Saved interviews</h2>
          {sessions.error && sessions.data && <p role="alert" className="notice error">{sessions.error} <Button variant="secondary" size="sm" onClick={() => void sessions.reload()}>Try again</Button></p>}
          <ResourceState {...sessions}>{(items) => items.length ? items.map((item) => <button key={item.id} className={`discovery-session ${selected === item.id ? "selected" : ""}`} aria-pressed={selected === item.id} disabled={busy} onClick={() => open(item.id)}><strong>{item.workflow.name || item.threadContext?.subject || "New workflow"}</strong>{sameNameHint(item.workflow, items.map((other) => other.workflow)) && <span className="discovery-session-hint">{sameNameHint(item.workflow, items.map((other) => other.workflow))}</span>}<span>{waiting.includes(item.id) ? "Preparing a question" : item.status} · {new Date(item.updatedAt * 1000).toLocaleDateString()}</span></button>) : <p className="field-hint">Start a conversation to save your first interview. You can pause and return anytime.</p>}</ResourceState>
        </aside>
        <section className="discovery-conversation" aria-label="Workflow interview">
          {!session ? <form className="stack-form discovery-start" onSubmit={start}>
            <MessageSquare size={28} /><h2>Walk through a real workflow</h2><p>Allow about 10–15 minutes. Start with one recurring task; you can stop whenever you have enough detail.</p>
            <Select label="Work thread" optional options={[{ value: "", label: "Describe a workflow from scratch" }, ...contexts.map((context, index) => ({ value: String(index), label: context.subject, description: count(context.signalCount, "signal") }))]} value={contextIndex} disabled={dashboard.loading} onChange={setContextIndex} />
            {dashboard.error && <p className="notice error" role="alert">Thread context could not load: {dashboard.error} <Button variant="secondary" size="sm" onClick={() => void dashboard.reload()}>Try again</Button></p>}
            {contextIndex !== "" && contexts[Number(contextIndex)] && <details><summary>Review selected metadata before sharing</summary><pre>{JSON.stringify(contexts[Number(contextIndex)], null, 2)}</pre><p>Related intent is a hypothesis until you confirm it.</p></details>}
            <TextArea label="What work would you like to understand?" minRows={4} required={contextIndex === ""} value={description} maxLength={4000} onChange={(event) => setDescription(event.target.value)} placeholder="For example: I reconcile incoming invoices every Friday…" />
            <Button type="submit" variant="primary" icon={<Plus size={16} />} loading={busy} disabled={!description.trim() && contextIndex === ""}>Start interview</Button>
          </form> : <>
            <header className="discovery-session-heading"><div><h2>{session.workflow.name || "Your workflow"}</h2><span>{session.status}{session.threadContext ? ` · Context: ${session.threadContext.subject}` : " · From scratch"}</span></div><div className="discovery-actions"><Button variant="secondary" size="sm" disabled={busy || isWaiting} onClick={() => setEditing(session.workflow)}>Review & edit workflow</Button>{confirmDelete ? <><span className="field-hint">Delete interview, workflow, evidence and revision history from this Mac?</span><Button variant="destructive" size="sm" disabled={busy} onClick={() => void deleteSession()}>Delete interview</Button><Button variant="secondary" size="sm" disabled={busy} onClick={() => setConfirmDelete(false)}>Keep interview</Button></> : <Button variant="secondary" size="sm" icon={<Trash2 size={14} />} disabled={busy} onClick={() => setConfirmDelete(true)}>Delete</Button>}</div></header>
            <div ref={messagesRef} className="discovery-messages" aria-label="Interview messages" aria-live="polite">{session.messages.map((message, index) => <article key={`${session.id}-${index}`} className={`discovery-message ${message.role}`}><strong>{message.role === "assistant" ? "Memoprism · interviewer" : "You"}</strong><MarkdownMessage>{message.content}</MarkdownMessage></article>)}{isWaiting && <div className="discovery-actions"><span role="status"><Spinner size={16} /> Saving and preparing your next question…</span><Button variant="secondary" size="sm" disabled={busy} onClick={() => void run(() => api.setDiscoveryStatus(session.id, "active"))}>Stop waiting</Button></div>}</div>
            {session.missingInformation.length > 0 && <details className="discovery-gaps"><summary>{count(session.missingInformation.length, "area")} still {session.missingInformation.length === 1 ? "needs" : "need"} clarification</summary><ul>{session.missingInformation.map((item) => <li key={item}>{item}</li>)}</ul></details>}
            {session.status === "active" ? <form className="stack-form discovery-answer" onSubmit={(event) => { event.preventDefault(); ask("answer"); }}><TextArea ref={answerRef} label="Your answer" minRows={3} value={answer} disabled={busy || isWaiting} maxLength={6000} onChange={(event) => setDraft(session.id, event.target.value)} placeholder="Describe what happens, including a concrete example." /><div className="discovery-actions"><Button type="submit" variant="primary" disabled={busy || isWaiting || !modelReady || !answer.trim()}>Send answer</Button><Button variant="secondary" icon={<SkipForward size={14} />} disabled={busy || isWaiting || !modelReady} onClick={() => ask("skip")}>Skip question</Button><Button variant="secondary" icon={<Pause size={14} />} disabled={busy} onClick={() => void run(() => api.setDiscoveryStatus(session.id, "paused"))}>Pause</Button><Button variant="secondary" disabled={busy || isWaiting} onClick={() => void run(() => api.advanceDiscovery(session.id, "end", undefined))}>Finish & review</Button></div></form> : session.status === "paused" ? <div className="discovery-actions"><p>Progress is saved. Resume when you are ready.</p><Button variant="primary" icon={<Play size={15} />} disabled={busy} onClick={() => void run(() => api.setDiscoveryStatus(session.id, "active"))}>Resume interview</Button></div> : <div className="discovery-actions"><p>Interview complete. Review the draft before confirming its conclusions.</p><Button variant="primary" disabled={busy} onClick={() => setEditing(session.workflow)}>Review workflow</Button><a className="ghost-button" href="#/knowledge">Inspect saved workflow</a></div>}
          </>}
        </section>
      </div>
    </>}
    {editing && <WorkflowEditor workflow={editing} onClose={() => setEditing(undefined)} onSaved={(updated) => { sessions.setData((items) => items?.map((item) => item.id === updated.sessionId ? { ...item, workflow: updated } : item)); setEditing(undefined); void sessions.reload(); }} />}
  </div>;
}
