import {
  Archive, ArchiveRestore, Bot, CircleCheck, CircleDot, FolderPlus, GitMerge, OctagonAlert, Paperclip, PencilLine, Signpost, Target, TextCursorInput,
  type LucideIcon,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { provenanceWords } from "../ProjectMemory";
import { errorMessage } from "../ui";
import { readGuard } from "../../hooks/useResource";
import { useWithdrawn } from "../../hooks/useWithdrawn";
import { api } from "../../lib/api";
import { formatTime } from "../../lib/format";
import { activityHref } from "../../lib/routes";
import type { MemoryProvenance, ProjectHistoryEntry, ProjectHistoryKind, ProjectRecord } from "../../types";
import "./project-tabs.css";

export const HISTORY_PAGE_SIZE = 40;

/** Labels for entries whose title is only the item's own text. The others are already sentences ("Renamed to Atlas"). */
const KIND_LABELS: Partial<Record<ProjectHistoryKind, string>> = {
  decision: "Decision",
  completed: "Done",
  objective: "Objective",
  blocker: "Blocker",
  resolved: "Resolved",
};

/** Work sessions have no icon: they are the quiet run the rest stands out from. */
const KIND_ICONS: Partial<Record<ProjectHistoryKind, LucideIcon>> = {
  decision: Signpost,
  completed: CircleCheck,
  resolved: CircleCheck,
  objective: Target,
  blocker: OctagonAlert,
  agentReport: Bot,
  resource: Paperclip,
  created: FolderPlus,
  renamed: TextCursorInput,
  archived: Archive,
  restored: ArchiveRestore,
  merged: GitMerge,
  contextEdited: PencilLine,
};

/** What the project itself went through; the others are changes to the workspace. */
const MILESTONES = new Set<ProjectHistoryKind>(["decision", "completed", "resolved", "objective", "blocker", "agentReport"]);

/** Where an entry came from, in the words the rest of the app uses; a code it doesn't know is already words. */
function sourceWords(entry: ProjectHistoryEntry): string | undefined {
  const code = entry.provenance?.toLowerCase();
  // "Update from Claude Code" already names its source.
  if (!code || entry.kind === "agentReport") return undefined;
  // A resolved entry carries where the item came from, not what resolved it, unless the user did.
  if (entry.kind === "resolved" && code !== "user_confirmed") return undefined;
  return provenanceWords(code as MemoryProvenance, entry.agentName) ?? entry.provenance;
}

function weight(kind: ProjectHistoryKind): string {
  return kind === "session" ? "is-session" : MILESTONES.has(kind) ? "is-milestone" : "is-change";
}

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

  const request = useRef(0);

  const load = useCallback(async (before?: number) => {
    const generation = ++request.current;
    const unchanged = readGuard();
    // After a change that may have taken something out, the list is loaded again from the top.
    const current = () => generation === request.current && unchanged();
    setLoading(true);
    setError("");
    try {
      const page = await api.projectHistory(project.id, HISTORY_PAGE_SIZE, before);
      if (!current()) return;
      setEntries((current) => {
        const merged = before === undefined ? page : [...current, ...page];
        return [...new Map(merged.map((entry) => [entry.id, entry])).values()];
      });
      setMore(page.length === HISTORY_PAGE_SIZE);
    } catch (cause) {
      if (current()) setError(errorMessage(cause));
    } finally {
      if (current()) setLoading(false);
    }
  }, [project.id]);

  useEffect(() => { void load(); }, [load]);
  useWithdrawn(() => {
    request.current += 1;
    setEntries([]);
    setMore(false);
    setError("");
    setLoading(true);
  }, () => void load());

  const oldest = entries[entries.length - 1]?.at;
  return (
    <div className="project-history">
      {error && (
        <p className="notice error" role="alert">
          Couldn't load history: {error} <Button variant="secondary" size="sm" onClick={() => void load(entries.length ? oldest : undefined)}>Try again</Button>
        </p>
      )}
      {loading && !entries.length && <p className="field-hint" role="status">Loading history…</p>}
      {!loading && !error && !entries.length && <p className="fact-empty">No history yet. Work sessions, decisions and changes you make to this project show up here.</p>}
      {groupByDay(entries).map((group) => (
        <section key={group.label} className="timeline-day" aria-label={group.label}>
          <h2>{group.label}</h2>
          <ol>
            {group.entries.map((entry) => {
              const Icon = KIND_ICONS[entry.kind] ?? (entry.kind === "session" ? undefined : CircleDot);
              const at = new Date(entry.at * 1000).toISOString();
              const code = entry.provenance?.toLowerCase();
              const provenance = sourceWords(entry);
              return (
                <li key={entry.id} className={`timeline-entry kind-${entry.kind} ${weight(entry.kind)}${entry.kind === "decision" && code !== "user_confirmed" ? " is-not-yours" : ""}`}>
                  <span className="timeline-node" aria-hidden="true">{Icon && <Icon size={15} />}</span>
                  <div>
                    <p>{KIND_LABELS[entry.kind] && <><span className="timeline-kind">{KIND_LABELS[entry.kind]}</span>{" "}</>}{entry.title}</p>
                    {entry.kind !== "session" && entry.detail && <p className="timeline-detail">{entry.detail}</p>}
                    <small>
                      <time dateTime={at}>{formatTime(at)}</time>
                      {entry.kind === "session" && entry.detail && <span>{entry.detail}</span>}
                      {provenance && <span>{provenance}</span>}
                      {entry.sessionId && <a className="now-link" href={activityHref(at)}>See in Activity</a>}
                    </small>
                  </div>
                </li>
              );
            })}
          </ol>
        </section>
      ))}
      {more && entries.length > 0 && (
        <Button className="timeline-more" variant="secondary" size="sm" disabled={loading} loading={loading} onClick={() => void load(oldest)}>Show earlier</Button>
      )}
    </div>
  );
}
