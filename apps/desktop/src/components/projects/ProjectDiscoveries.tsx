import { History, RefreshCw, SlidersHorizontal, Unlink } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog } from "@/components/ui/dialog";
import { IconButton } from "@/components/ui/icon-button";
import { useResource } from "../../hooks/useResource";
import { useWithdrawn } from "../../hooks/useWithdrawn";
import { reopenableWebUrl } from "../../lib/activityDetails";
import { api, isDesktopRuntime } from "../../lib/api";
import { activityHref, projectHref } from "../../lib/routes";
import { displayUrl } from "../../lib/workRecap";
import type { ProjectRecord, ProjectResource, ProjectSessionView, ProjectUnderstanding } from "../../types";
import { errorMessage } from "../ui";
import { ProjectMatchesDialog } from "./ProjectMatchesDialog";
import "./project-discoveries.css";

function count(value: number, one: string, many = one + "s") {
  return `${value} ${value === 1 ? one : many}`;
}

/** The same recent evidence that supplies the recap. The preview lists are intentionally shorter. */
function activitySummary({ basedOn: basis }: ProjectUnderstanding) {
  return [
    count(basis.sessions, "session"),
    basis.pages && count(basis.pages, "page"),
    basis.files && count(basis.files, "file"),
    basis.searches && count(basis.searches, "search", "searches"),
    basis.screenSummaries && count(basis.screenSummaries, "screen summary", "screen summaries"),
  ].filter(Boolean).join(" · ");
}

export function ProjectDiscoveries({ project, data, refreshing, onRefresh, onChanged }: {
  project: ProjectRecord;
  /** Undefined while it isn't known; null when there is nothing. */
  data?: ProjectUnderstanding | null;
  refreshing: boolean;
  onRefresh: () => Promise<void>;
  onChanged: () => Promise<void>;
}) {
  const [dialog, setDialog] = useState<"review" | "rules">();
  const [notice, setNotice] = useState("");
  const close = () => setDialog(undefined);
  const found = data && data.basedOn.sessions > 0;
  return (
    <section className="project-discoveries" aria-label="From your activity">
      <div className="discoveries-summary">
        <div>
          <h3>From your activity</h3>
          <p>{found ? activitySummary(data) : data === undefined && refreshing ? "Looking through your recent work…" : "No matches yet. Memoprism looks for the project name in past and new activity. Add a folder or website to help it find more."}</p>
        </div>
        <div className="discoveries-actions">
          <IconButton label="Refresh matches" icon={<RefreshCw size={15} />} size="sm" disabled={refreshing} onClick={() => void onRefresh()} />
          <Button size="sm" variant="ghost" icon={<SlidersHorizontal size={15} />} onClick={() => { setNotice(""); setDialog("rules"); }}>Match work</Button>
          {found && <Button size="sm" variant="secondary" onClick={() => { setNotice(""); setDialog("review"); }}>Review matches</Button>}
        </div>
      </div>
      {notice && <p role="status">{notice} <a className="now-link" href={projectHref(project.id, "context")}>View in About</a></p>}
      {dialog === "rules" && <ProjectMatchesDialog projectId={project.id} onClose={close} onChanged={() => void onChanged()} />}
      {dialog === "review" && data !== null && (
        <ReviewMatches project={project} data={data} onChanged={onChanged} onClose={close} onSaved={(number) => {
          setNotice(`Saved ${count(number, "link")} to this project.`);
          close();
        }} />
      )}
    </section>
  );
}

/** Only promote explicitly chosen web references. A captured file name isn't a readable file path. */
function pagesToKeep(resources: ProjectResource[]) {
  const pages = new Map<string, ProjectResource>();
  for (const item of resources) {
    const safe = reopenableWebUrl(item.url);
    if (!safe) continue;
    const url = new URL(safe);
    url.search = "";
    url.hash = "";
    if (!pages.has(url.href)) pages.set(url.href, item);
  }
  return [...pages];
}

function ReviewMatches({ project, data, onClose, onChanged, onSaved }: {
  project: ProjectRecord;
  /** Undefined while it loads again: the dialog stays, with its choices and any failure. */
  data?: ProjectUnderstanding;
  onClose: () => void;
  onChanged: () => Promise<void>;
  onSaved: (number: number) => void;
}) {
  const attached = useResource(() => api.listProjectResources(project.id), [project.id], undefined, { dropWithdrawn: true });
  const [selected, setSelected] = useState<string[]>([]);
  const [removing, setRemoving] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  // A failure can name a page that was just taken out.
  useWithdrawn(() => setError(""));
  const pages = pagesToKeep(data?.resources ?? []);
  const saved = new Set(attached.data?.filter((item) => item.kind === "url").map((item) => item.location));
  const choices = pages.filter(([url]) => !saved.has(url) && selected.includes(url));

  const save = async () => {
    if (busy || !attached.data || !choices.length) return;
    setBusy(true);
    setError("");
    let added = 0;
    try {
      for (const [url, page] of choices) {
        await api.addProjectResource(project.id, { kind: "url", url, label: page.label });
        added++;
        setSelected((current) => current.filter((value) => value !== url));
      }
      await onChanged();
      onSaved(added);
    } catch (cause) {
      const failed = choices[added];
      const message = failed ? `Couldn't save “${failed[1].label}”.` : "Couldn't refresh the project.";
      setError(`${added ? `Saved ${count(added, "link")}. ` : ""}${message} ${errorMessage(cause)}`);
      await attached.reload();
      if (added && failed) await onChanged();
    } finally {
      setBusy(false);
    }
  };

  const unlink = async (id: string) => {
    setBusy(true);
    setError("");
    try {
      await api.reassignWorkSession(id, null);
      await onChanged();
      setRemoving(undefined);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open size="lg" title="Review matches" closeLabel="Close dialog"
      description={`Memoprism linked this work to ${project.name}. Matches already inform the project overview, search and briefs. Your AI app permissions still apply.`}
      onOpenChange={(open) => { if (!open && !busy) onClose(); }}
      footer={<>
        <Button variant="secondary" disabled={busy} onClick={onClose}>Close</Button>
        {pages.length > 0 && <Button variant="primary" disabled={busy || !attached.data || !choices.length || data?.sessions.some(({ id }) => id === removing)} onClick={() => void save()}>Save selected</Button>}
      </>}
    >
      <div className="review-matches">
        {pages.length > 0 && <section>
          <h3>Pages to keep</h3>
          <p>Keep links from your top matches in About after activity expires. Saved links start private. Memoprism doesn’t download the pages.</p>
          {attached.error && <p role="alert">{attached.error} <button className="now-link" onClick={() => void attached.reload()}>Try again</button></p>}
          <div className="review-pages">
            {pages.map(([url, item]) => (
              <Checkbox key={url} label={item.label} aria-label={item.label}
                description={`${displayUrl(url)} · ${count(item.count, "visit")}${saved.has(url) ? " · Already saved" : ""}`}
                checked={saved.has(url) || selected.includes(url)} disabled={busy || !attached.data || saved.has(url)}
                onChange={(event) => {
                  const checked = event.target.checked;
                  setSelected((current) => checked ? [...current, url] : current.filter((value) => value !== url));
                }}
              />
            ))}
          </div>
        </section>}
        <section>
          <h3>Recent sessions</h3>
          {!data && <p role="status">Loading sessions…</p>}
          {data && !data.sessions.length && <p>No recent sessions to review.</p>}
          {data?.sessions.map((session) => (
            <div className="review-session" key={session.id}>
              <SessionEvidence session={session} />
              {isDesktopRuntime() && (removing === session.id ? (
                <div className="review-unlink">
                  <p>Unlink this session from the project? The activity and any saved links will stay.</p>
                  <Button size="sm" variant="ghost" disabled={busy} onClick={() => setRemoving(undefined)}>Cancel</Button>
                  <Button size="sm" variant="secondary" disabled={busy} onClick={() => void unlink(session.id)}>Unlink session</Button>
                </div>
              ) : (
                <Button size="sm" variant="ghost" icon={<Unlink size={14} />} disabled={busy} onClick={() => setRemoving(session.id)}>Not this project</Button>
              ))}
            </div>
          ))}
          {data && data.basedOn.sessions > data.sessions.length && <a href={projectHref(project.id, "history")} className="now-link" onClick={onClose}>See all sessions in History</a>}
        </section>
        {error && <p role="alert">{error}</p>}
      </div>
    </Dialog>
  );
}

function SessionEvidence({ session }: { session: ProjectSessionView }) {
  const date = new Date(session.startedAt * 1000);
  const evidence = [...new Set([...session.files, ...session.pages, ...(session.windows ?? []), ...session.searches])];
  return (
    <div>
      <a className="now-link" href={activityHref(date.toISOString())}>
        <History size={13} aria-hidden="true" />
        {date.toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })}
      </a>
      <p>{session.headline}</p>
      {evidence.length > 0 && <details>
        <summary>View activity details</summary>
        <ul>{evidence.map((value) => <li key={value}>{value}</li>)}</ul>
      </details>}
    </div>
  );
}
