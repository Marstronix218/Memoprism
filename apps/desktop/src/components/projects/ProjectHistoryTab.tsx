import { useCallback, useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { errorMessage } from "../ui";
import { api } from "../../lib/api";
import { formatTime } from "../../lib/format";
import { activityHref } from "../../lib/routes";
import type { ProjectHistoryEntry, ProjectHistoryKind, ProjectRecord } from "../../types";

export const HISTORY_PAGE_SIZE = 40;

const KIND_LABELS: Record<ProjectHistoryKind, string> = {
  session: "Worked on",
  decision: "Decision",
  completed: "Done",
  objective: "Objective",
  blocker: "Blocker",
  resolved: "Resolved",
  agentReport: "Update from an AI app",
  resource: "Resource",
  created: "Created",
  renamed: "Renamed",
  archived: "Archived",
  restored: "Restored",
  merged: "Merged",
  contextEdited: "About edited",
};

function dayLabel(seconds: number, now = new Date()): string {
  const date = new Date(seconds * 1000);
  const startOf = (value: Date) => new Date(value.getFullYear(), value.getMonth(), value.getDate()).getTime();
  const days = Math.round((startOf(now) - startOf(date)) / 86_400_000);
  if (days === 0) return "Today";
  if (days === 1) return "Yesterday";
  return new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric", ...(date.getFullYear() !== now.getFullYear() ? { year: "numeric" } : {}) }).format(date);
}

function groupByDay(entries: ProjectHistoryEntry[]): { label: string; entries: ProjectHistoryEntry[] }[] {
  const groups: { label: string; entries: ProjectHistoryEntry[] }[] = [];
  for (const entry of entries) {
    const label = dayLabel(entry.at);
    const last = groups[groups.length - 1];
    if (last?.label === label) last.entries.push(entry);
    else groups.push({ label, entries: [entry] });
  }
  return groups;
}

/** The project's history, newest first, a page at a time and grouped by day. */
export function ProjectHistoryTab({ project }: { project: ProjectRecord }) {
  const [entries, setEntries] = useState<ProjectHistoryEntry[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [more, setMore] = useState(false);

  const load = useCallback(async (before?: number) => {
    setLoading(true);
    setError("");
    try {
      const page = await api.projectHistory(project.id, HISTORY_PAGE_SIZE, before);
      setEntries((current) => {
        const merged = before === undefined ? page : [...current, ...page];
        return [...new Map(merged.map((entry) => [entry.id, entry])).values()];
      });
      setMore(page.length === HISTORY_PAGE_SIZE);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setLoading(false);
    }
  }, [project.id]);

  useEffect(() => { void load(); }, [load]);

  const oldest = entries[entries.length - 1]?.at;
  return (
    <div className="project-history">
      {error && (
        <p className="notice error" role="alert">
          Couldn't load history: {error} <Button variant="secondary" size="sm" onClick={() => void load(entries.length ? oldest : undefined)}>Try again</Button>
        </p>
      )}
      {loading && !entries.length && <p className="field-hint" role="status">Loading history…</p>}
      {!loading && !error && !entries.length && <p className="projects-empty">No history yet. Work sessions, decisions and changes you make to this project show up here.</p>}
      {groupByDay(entries).map((group) => (
        <section key={group.label} className="history-day" aria-label={group.label}>
          <h2>{group.label}</h2>
          <ol>
            {group.entries.map((entry) => (
              <li key={entry.id} className={`history-entry kind-${entry.kind}`}>
                <time dateTime={new Date(entry.at * 1000).toISOString()}>{formatTime(new Date(entry.at * 1000).toISOString())}</time>
                <div>
                  {/* Session headlines are already sentences ("Worked on X in VS Code"). */}
                  <p>{entry.kind !== "session" && <><span className="history-kind">{KIND_LABELS[entry.kind] ?? entry.kind}</span>{" "}</>}{entry.title}</p>
                  {(entry.detail || entry.provenance || entry.sessionId) && (
                    <small>
                      {[entry.detail, entry.provenance].filter(Boolean).join(" · ")}
                      {entry.sessionId && <>{entry.detail || entry.provenance ? " · " : ""}<a className="now-link" href={activityHref(new Date(entry.at * 1000).toISOString())}>See in Activity</a></>}
                    </small>
                  )}
                </div>
              </li>
            ))}
          </ol>
        </section>
      ))}
      {more && entries.length > 0 && (
        <Button variant="secondary" size="sm" disabled={loading} loading={loading} onClick={() => void load(oldest)}>Show earlier</Button>
      )}
    </div>
  );
}
