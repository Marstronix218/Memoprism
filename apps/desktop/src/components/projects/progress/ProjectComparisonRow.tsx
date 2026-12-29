import { ChevronRight, CircleDot, CircleHelp, Copy, FlaskConical, History, Hourglass, ListTodo, Minus, OctagonAlert, type LucideIcon } from "lucide-react";
import { useId, useRef, useState, type MouseEvent } from "react";
import { IconButton } from "@/components/ui/icon-button";
import { useProjectsView } from "../../../hooks/useProjectProgress";
import { useNow } from "../../../lib/activityDetails";
import {
  appsUsed, dayLabel, deliverableSegments, deliverableTone, differenceLabel, dueLabel, readableDuration, segmentsText, workFact, workTypeSegments, type ProgressMode,
} from "../../../lib/progressFormat";
import { projectHref } from "../../../lib/routes";
import { ProjectBriefPanel } from "../../../pages/NowPage";
import type { DeliverableRow, ProjectProgressRow, ProjectRecord, ProjectStateKind } from "../../../types";
import { lastActiveLabel } from "../projectShared";
import { ProjectRowDetail } from "./ProjectRowDetail";
import { Swatch, TimeBar } from "./TimeBar";
import "./progress.css";

const STATE_ICONS: Record<ProjectStateKind, LucideIcon> = {
  review_needed: CircleHelp, blocked: OctagonAlert, waiting: Hourglass, testing: FlaskConical, in_progress: CircleDot, open_items: ListTodo, recorded: History, no_activity: Minus,
};
/** Named under a collapsed row; the rest are one click away. */
const DELIVERABLES_SHOWN = 3;

export interface Comparison {
  mode: ProgressMode;
  /** Seconds of a full-width bar, shared by every visible row. */
  scale: number;
  /** Dates of the period and of the one before it. */
  dates: string;
  previousDates: string;
  /** Whether a difference may be shown. */
  comparable: boolean;
  /** Whether anything is known about the period before. */
  previousKnown: boolean;
  /** Whether the figures are from before a refresh that failed, so nobody knows where the work stands now. */
  outdated: boolean;
}

/** One project: its time, what changed, where it stands. Opening it, expanding it and preparing a brief are separate. */
export function ProjectComparisonRow({ project, progress, comparison, loading, expanded, onExpand, deliverablesOf }: {
  project: ProjectRecord;
  progress?: ProjectProgressRow;
  /** Missing while the figures load, or when they couldn't be. */
  comparison?: Comparison;
  loading: boolean;
  expanded: boolean;
  onExpand: (expanded: boolean) => void;
  deliverablesOf: (projectId: string) => DeliverableRow[];
}) {
  const now = useNow(60_000);
  const { range } = useProjectsView();
  const [briefOpen, setBriefOpen] = useState(false);
  const row = useRef<HTMLLIElement>(null);
  const id = useId();
  const closeBrief = () => {
    row.current?.querySelector<HTMLButtonElement>("[data-brief]")?.focus();
    setBriefOpen(false);
  };
  // The row itself is a larger target for the pointer; the chevron carries the keyboard and screen readers.
  const clickRow = (event: MouseEvent<HTMLElement>) => {
    if ((event.target as HTMLElement).closest("a, button") || window.getSelection()?.toString()) return;
    onExpand(!expanded);
  };
  const state = progress?.state;
  const StateIcon = state && STATE_ICONS[state.kind];
  // The state has its own item and source; the first pending one may be another.
  const next = progress?.next && progress.next.text !== state?.detail ? progress.next : undefined;
  // That something was worked on is no change; the time and the last thing seen say more.
  const change = progress?.change?.source === "observed" ? undefined : progress?.change;
  const work = progress && (workFact(progress) ?? appsUsed(progress));
  const seen = progress?.last;

  return (
    <li ref={row} className={`compare-row${expanded ? " is-expanded" : ""}`}>
      <div className="compare-grid" onClick={clickRow}>
        <div className="compare-name">
          <a href={projectHref(project.id)} title={project.name}>{project.name}</a>
          <small>{lastActiveLabel(project, now)}</small>
        </div>
        <div className="compare-time">
          {comparison && progress ? <Time progress={progress} comparison={comparison} /> : <span className="progress-quiet">{loading ? "Adding up…" : "Time not available"}</span>}
        </div>
        <div className="compare-change">
          <span className="compare-label">Recent work</span>
          {change
            ? <><span className="clamp" title={change.text}>{change.text}</span><Source label={change.sourceLabel} when={dayLabel(change.at, now)} /></>
            : work ? <span className="clamp" title={work}>{work}</span>
            : comparison && progress ? progress.seconds === 0 && <span className="progress-quiet">No change recorded</span>
            : project.latestHeadline && <span className="clamp">{project.latestHeadline}</span>}
        </div>
        <div className="compare-state">
          <span className="compare-label">Where it stands</span>
          {comparison?.outdated && <span className="progress-quiet">Can't be checked right now</span>}
          {state?.kind === "recorded" && change && work && <span className="clamp">{work}</span>}
          {state && StateIcon && !(state.kind === "recorded" && (work || seen)) && (
            <>
              <span className={`work-state is-${state.kind}`}><StateIcon size={15} aria-hidden="true" />{state.label}{progress && progress.openCount > 1 && <small>{progress.openCount} open</small>}</span>
              {state.detail && <span className="clamp compare-next" title={state.detail}>{state.detail}</span>}
              {state.sourceLabel && <Source label={state.sourceLabel} when={state.at ? dayLabel(state.at, now) : undefined} />}
              {next && <><span className="clamp compare-next" title={next.text}>Pending: {next.text}{next.dueOn && ` · ${next.overdue ? "past due" : "due"} ${dueLabel(next.dueOn)}`}</span><Source label={next.sourceLabel} when={dayLabel(next.at, now)} /></>}
            </>
          )}
          {seen && (!state || state.kind === "recorded" || state.kind === "no_activity") && (
            <><span className="clamp" title={seen.label}>Last {seen.verb} {seen.label}</span><Source label={seen.app} when={dayLabel(seen.at, now)} /></>
          )}
        </div>
        <div className="compare-actions">
          <IconButton size="sm" data-brief="" icon={<Copy size={15} />} label={`Prepare a brief for ${project.name}`} aria-expanded={briefOpen} aria-controls={briefOpen ? `${id}-brief` : undefined} onClick={() => setBriefOpen((open) => !open)} />
          <IconButton size="sm" className="compare-toggle" icon={<ChevronRight size={16} />} label={`${expanded ? "Hide" : "Show"} details of ${project.name}`} aria-expanded={expanded} aria-controls={expanded ? `${id}-detail` : undefined} onClick={() => onExpand(!expanded)} />
        </div>
      </div>
      {comparison?.mode === "deliverable" && progress && progress.deliverables.some((item) => item.seconds > 0) && <Pieces progress={progress} comparison={comparison} />}
      {briefOpen && (
        <div id={`${id}-brief`} className="home-brief" role="group" aria-label={`Brief for ${project.name}`}>
          <ProjectBriefPanel projectId={project.id} name={project.name} onClose={closeBrief} />
        </div>
      )}
      {expanded && (
        <div id={`${id}-detail`} tabIndex={-1} className="refresh-home" role="group" aria-label={`Details of ${project.name}`}>
          <ProjectRowDetail project={project} range={range} deliverablesOf={deliverablesOf} />
        </div>
      )}
    </li>
  );
}

function Source({ label, when }: { label: string; when?: string }) {
  return <small>{label}{when && ` · ${when}`}</small>;
}

function Time({ progress, comparison }: { progress: ProjectProgressRow; comparison: Comparison }) {
  const { mode, scale, comparable, previousKnown } = comparison;
  const { seconds, previousSeconds } = progress;
  const total = <strong>{seconds > 0 ? readableDuration(seconds) : "No recorded time"}</strong>;
  if (mode !== "compare") {
    const segments = mode === "deliverable" ? deliverableSegments(progress) : workTypeSegments(progress);
    return <>{total}<TimeBar segments={segments} scale={scale} label={`${readableDuration(seconds)}: ${segmentsText(segments)}`} /></>;
  }
  return (
    <>
      <span className="compare-figures">{total}{comparable && (seconds > 0 || previousSeconds > 0) && <small>{differenceLabel(seconds, previousSeconds)}</small>}</span>
      <TimeBar segments={[{ key: "current", label: comparison.dates, seconds, tone: "current" }]} scale={scale} label={`${comparison.dates}: ${readableDuration(seconds)}`} />
      {/* Part of the period before wasn't recorded, so nothing found in it is not the same as no work. */}
      {previousKnown && !comparable && previousSeconds <= 0 && <small>No earlier recording</small>}
      {previousKnown && (comparable || previousSeconds > 0) && (
        <span className="compare-previous">
          <TimeBar segments={[{ key: "previous", label: comparison.previousDates, seconds: previousSeconds, tone: "previous" }]} scale={scale} label={`${comparison.previousDates}: ${readableDuration(previousSeconds)}`} />
          <small aria-hidden="true">{readableDuration(previousSeconds)}</small>
        </span>
      )}
    </>
  );
}

/** The row's bar pulled apart: each deliverable by name, on the same scale. */
function Pieces({ progress, comparison }: { progress: ProjectProgressRow; comparison: Comparison }) {
  const items = progress.deliverables.map((item, index) => ({ item, tone: deliverableTone(item, index) })).filter(({ item }) => item.seconds > 0);
  const hidden = items.slice(DELIVERABLES_SHOWN);
  return (
    <dl className="compare-pieces" aria-label={`Deliverables of ${progress.name}`}>
      {items.slice(0, DELIVERABLES_SHOWN).map(({ item, tone }) => (
        <div key={item.id ?? "other"}>
          <dt><Swatch tone={tone} /><span>{item.name}</span></dt>
          <dd><TimeBar thin segments={[{ key: "piece", label: item.name, seconds: item.seconds, tone }]} scale={comparison.scale} label={`${item.name}: ${readableDuration(item.seconds)}`} /></dd>
          <dd aria-hidden="true">{readableDuration(item.seconds)}</dd>
          <dd className="compare-piece-note">
            {item.change && <span>{item.change.text} <small>({item.change.sourceLabel} · {dayLabel(item.change.at)})</small></span>}
            {item.openIssue && <span>Pending: {item.openIssue.text} <small>({item.openIssue.sourceLabel} · {dayLabel(item.openIssue.at)})</small></span>}
          </dd>
        </div>
      ))}
      {hidden.length > 0 && (
        <div>
          <dt className="progress-quiet">{hidden.length} more</dt>
          <dd /><dd>{readableDuration(hidden.reduce((sum, { item }) => sum + item.seconds, 0))}</dd>
        </div>
      )}
    </dl>
  );
}
