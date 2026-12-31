import { useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { TextArea } from "@/components/ui/text-area";
import { useResource } from "../../hooks/useResource";
import { useWithdrawn } from "../../hooks/useWithdrawn";
import { api } from "../../lib/api";
import { findHighlights, type Highlight } from "../../lib/projectImport";
import { projectHref } from "../../lib/routes";
import type { ProjectResourceRecord, ProjectUnderstanding } from "../../types";
import { errorMessage } from "../ui";
import "./project-import.css";

interface Excerpt extends Highlight { resource: ProjectResourceRecord }

/** Read a bounded set of saved text copies only while Overview is visible.
 * Highlights are derived on demand so removing a document also removes its suggestions. */
async function readSources(projectId: string) {
  const text = (await api.listProjectResources(projectId))
    .filter((resource) => resource.kind === "text" && resource.status === "ready")
    .sort((a, b) => b.createdAt - a.createdAt);
  const recent = await Promise.all(text.slice(0, 6).map((resource) => api.getProjectResource(resource.id)));
  const excerpts: Excerpt[] = [];
  for (const resource of recent) {
    if (resource.projectId !== projectId) continue;
    for (const match of findHighlights(resource.content ?? "")) {
      if (!excerpts.some((entry) => entry.text === match.text)) excerpts.push({ ...match, resource });
    }
  }
  return { count: text.length, excerpts };
}

export function ProjectSources({ projectId, data, onChanged }: {
  projectId: string;
  data?: ProjectUnderstanding | null;
  onChanged: () => Promise<void>;
}) {
  const sources = useResource(() => readSources(projectId), [projectId], undefined, { dropWithdrawn: true });
  const [viewing, setViewing] = useState<Excerpt>();
  const [saving, setSaving] = useState<Excerpt>();
  const [notice, setNotice] = useState("");
  const [expanded, setExpanded] = useState(false);
  const [confirmed, setConfirmed] = useState(new Map<string, string>());
  // A source still open to read, or named in a notice, may be what was just removed.
  useWithdrawn(() => { setViewing(undefined); setNotice(""); });
  const { count = 0, excerpts = [] } = sources.data ?? {};
  const existing = [...(data?.decisions ?? []), ...(data?.open ?? []), ...(data?.stale ?? [])];
  const alreadyAdded = (item: Excerpt) => existing.some((memory) =>
    memory.id === confirmed.get(item.text) || memory.text === item.text
    || (item.kind === "Decision" && memory.kind === "decision" && decisionText(memory.text) === decisionText(item.text)));
  // Loading again after a change is not the same as having no sources.
  const hadSources = useRef(false);
  if (sources.data) hadSources.current = count > 0;
  const reading = !sources.data && sources.loading && hadSources.current;
  if (!count && !reading && !sources.failure && !saving && !notice) return null;
  return (
    <section className="project-sources" aria-label="From email and documents">
      <div className="sources-head">
        <div>
          <h3>From email and documents</h3>
          {count > 0 ? <p>{excerpts.length ? "Suggestions from" : "No suggestions in"} {count > 6 ? "the 6 most recent" : count} text {count === 1 ? "source" : "sources"}. <a href={projectHref(projectId, "context")} className="now-link">Manage in About</a></p>
            : reading && <p>Reading your sources…</p>}
        </div>
      </div>
      {notice && <p role="status">{notice}</p>}
      {sources.failure && <p role="alert">Couldn't read sources. <button className="now-link" onClick={() => void sources.reload()}>Try again</button></p>}
      {excerpts.length > 0 && <ul>
        {excerpts.slice(0, expanded ? undefined : 3).map((item) => (
          <li key={item.text}>
            <div>
              <small>{item.kind}</small>
              <p>{item.text}</p>
              <button className="now-link" onClick={() => setViewing(item)}>{item.resource.label} · Line {item.line}</button>
            </div>
            {alreadyAdded(item)
              ? <small>In project memory</small>
              : <Button size="sm" variant="ghost" onClick={() => setSaving(item)}>{addLabel(item)}</Button>}
          </li>
        ))}
      </ul>}
      {excerpts.length > 3 && <button className="now-link" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>{expanded ? "Show fewer" : `Show ${excerpts.length - 3} more`}</button>}
      {viewing && <Dialog open title={viewing.resource.label} size="lg" description={`Saved text · Line ${viewing.line}`} onOpenChange={(open) => { if (!open) setViewing(undefined); }}>
        <SourceText excerpt={viewing} />
      </Dialog>}
      {saving && <ConfirmExcerpt item={saving} projectId={projectId} onClose={() => setSaving(undefined)} onAdded={(id) => {
        setConfirmed((current) => new Map(current).set(saving.text, id));
        setSaving(undefined);
        setNotice("Added to project memory. The original source stays separate.");
        void onChanged();
      }} />}
    </section>
  );
}

function SourceText({ excerpt }: { excerpt: Excerpt }) {
  const lines = (excerpt.resource.content ?? "").split(/\r\n?|\n/);
  const before = lines.slice(0, excerpt.line - 1);
  const after = lines.slice(excerpt.line);
  return <pre className="source-original">{before.length ? before.join("\n") + "\n" : ""}<mark ref={(el) => el?.scrollIntoView?.({ block: "center" })}>{lines[excerpt.line - 1]}</mark>{after.length ? "\n" + after.join("\n") : ""}</pre>;
}

function addLabel(item: Highlight) {
  return item.kind === "Decision" ? "Add decision" : "Add to Pending work";
}

function decisionText(text: string) {
  return text.replace(/^(?:decision|決定事項|決定)\s*[:：]\s*/i, "").trim().replace(/[.。]$/, "");
}

function ConfirmExcerpt({ item, projectId, onClose, onAdded }: { item: Excerpt; projectId: string; onClose: () => void; onAdded: (id: string) => void }) {
  const [text, setText] = useState(item.text);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  /** The text may be the user's own by now, so it stays, with a warning. */
  const [outdated, setOutdated] = useState(false);
  useWithdrawn(() => setOutdated(true));
  const add = async () => {
    setBusy(true);
    try {
      const kind = item.kind === "Decision" ? "decision" : item.kind === "Blocker" ? "blocker" : "open_question";
      const memory = await api.addProjectMemory(projectId, kind, text.trim());
      onAdded(memory.id);
    } catch (cause) { setBusy(false); setError(errorMessage(cause)); }
  };
  return (
    <Dialog open title={addLabel(item)} closeLabel="Close dialog" onOpenChange={(open) => { if (!busy && !open) onClose(); }}
      description="AI apps with project access may read this entry. It stays in project memory even if you remove the source."
      footer={<>
        <Button variant="secondary" disabled={busy} onClick={onClose}>Cancel</Button>
        <Button variant="primary" disabled={busy || !text.trim() || text.trim().length > 300} onClick={() => void add()}>Add to project memory</Button>
      </>}>
      <TextArea label="Review the text" value={text} disabled={busy} onChange={(event) => setText(event.target.value)} hint="Up to 300 characters." error={text.trim().length > 300 ? "Shorten to 300 characters before adding." : undefined} />
      {outdated && <p role="status">Something changed since you opened this. Check that the text holds nothing you have since removed or excluded.</p>}
      {error && <p className="source-error" role="alert">{error}</p>}
    </Dialog>
  );
}
