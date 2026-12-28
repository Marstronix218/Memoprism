import { Info } from "lucide-react";
import { useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { updateProjectsView, useProjectsView, useUnassignedTime } from "../../../hooks/useProjectProgress";
import {
  comparedWith, comparisonShown, count, gapNotes, modeOptions, periodDates, previousDates, RANGE_OPTIONS, readableDuration, WORK_TYPES,
} from "../../../lib/progressFormat";
import type { DeliverableRow, ProgressRange, ProjectProgressRow, ProjectsProgress } from "../../../types";
import { useCaptureSummary } from "../../CaptureControls";
import { Segmented } from "../../ui";
import { RecordedWork } from "./RecordedWork";
import { Legend } from "./TimeBar";
import "./progress.css";

/** What the list below shows, so the total never covers hidden projects in silence. */
export interface Shown {
  kind: "active" | "suggested" | "archived";
  /** Projects of that kind in the list, and in all. */
  rows: number;
  of: number;
  seconds: number;
  previousSeconds: number;
}

function totalText(shown: Shown): string {
  const kind = shown.kind;
  return shown.rows < shown.of ? `recorded in ${shown.rows} of ${count(shown.of, `${kind} project`)}` : `recorded in ${count(shown.of, `${kind} project`)}`;
}

/** The total, the dates it covers, what it is compared with and what it leaves out. */
export function ComparisonSummary({ progress, shown, loading, error, onRetry, deliverablesOf }: {
  progress?: ProjectsProgress;
  shown: Shown;
  loading: boolean;
  error?: string;
  onRetry: () => void;
  deliverablesOf: (projectId: string) => DeliverableRow[];
}) {
  const { range } = useProjectsView();
  const [assigning, setAssigning] = useState(false);
  const panelId = useId();
  const totals = progress?.totals;
  return (
    <section className="compare-summary" aria-labelledby="projects-time-title">
      <h2 id="projects-time-title" className="sr-only">Recorded time</h2>
      <div className="compare-summary-head">
        <div>
          {progress && totals ? (
            <>
              <p className="compare-total"><strong>{readableDuration(shown.seconds)}</strong> {totalText(shown)}</p>
              <p><Dates progress={progress} shown={shown} /></p>
            </>
          ) : error && !loading ? (
            <p className="error-message" role="alert">Couldn't add up your recorded time: {error} Your projects are still listed below. <Button size="sm" variant="secondary" onClick={onRetry}>Try again</Button></p>
          ) : <p className="progress-quiet" role="status"><Spinner size={14} /> Adding up recorded time…</p>}
        </div>
        <Segmented label="Time range" value={range} onChange={(value) => updateProjectsView({ range: value })} options={RANGE_OPTIONS} />
      </div>
      {progress && totals && (
        <>
          {error && !loading && <p className="error-message" role="alert">Couldn't refresh these figures: {error} <Button size="sm" variant="secondary" onClick={onRetry}>Try again</Button></p>}
          <div className="compare-asides">
            <LeftOut totals={totals} shown={shown} assigning={assigning} panelId={panelId} onAssign={() => setAssigning((open) => !open)} />
            <CaptureNotes progress={progress} />
          </div>
          {assigning && <UnassignedTime id={panelId} range={range} deliverablesOf={deliverablesOf} />}
        </>
      )}
    </section>
  );
}

function Dates({ progress, shown }: { progress: ProjectsProgress; shown: Shown }) {
  const { period, coverage } = progress;
  const dates = <strong>{period.range === "today" ? `Today, ${periodDates(period)}` : periodDates(period)}</strong>;
  if (!comparisonShown(coverage)) return <>{dates} · {coverage.comparisonNote ?? "There is no full earlier period to compare with."}</>;
  const before = `${period.range === "today" ? "yesterday, " : ""}${previousDates(period)}`;
  return <>{dates} · {comparedWith(shown.seconds, shown.previousSeconds, before)}, up to the same time</>;
}

function LeftOut({ totals, shown, assigning, panelId, onAssign }: { totals: ProjectsProgress["totals"]; shown: Shown; assigning: boolean; panelId: string; onAssign: () => void }) {
  const others = [
    (shown.kind !== "active" || shown.rows < shown.of) && `${readableDuration(totals.assignedSeconds)} in all active projects`,
    shown.kind !== "suggested" && totals.suggestedSeconds > 0 && `${readableDuration(totals.suggestedSeconds)} in suggested projects`,
    shown.kind !== "archived" && totals.archivedSeconds > 0 && `${readableDuration(totals.archivedSeconds)} in archived projects`,
  ].filter(Boolean);
  if (!totals.unassignedSeconds && !others.length && !assigning) return null;
  return (
    <p className="compare-left-out">
      <span>Counted separately:</span>
      {/* The panel it opened stays until it is closed, also once it is empty. */}
      {(totals.unassignedSeconds > 0 || assigning) && (
        <span>
          {readableDuration(totals.unassignedSeconds)} unassigned{" "}
          <button type="button" className="now-link" aria-expanded={assigning} aria-controls={assigning ? panelId : undefined} onClick={onAssign}>{assigning ? "Hide unassigned time" : "See and assign"}</button>
        </span>
      )}
      {others.map((text) => <span key={String(text)}>{text}</span>)}
    </p>
  );
}

/** Why the figures may be incomplete. Gaps are stated, never explained by guessing. */
function CaptureNotes({ progress }: { progress: ProjectsProgress }) {
  const capture = useCaptureSummary();
  const { coverage, period } = progress;
  const off = !coverage.collectionEnabled || capture.mode === "off";
  const notes = [
    off ? "Capture is off, so new work isn't added. Turn it on in the sidebar." : capture.mode === "paused" && "Capture is paused, so new work isn't added until it resumes.",
    coverage.recordedSince === null ? "Nothing has been recorded yet. As you work, Memoprism adds up the time here by itself." : gapNotes(coverage, period).join(" "),
  ].filter(Boolean);
  if (!notes.length && !coverage.titlesMissing) return null;
  return (
    <p className="compare-gaps">
      <Info size={14} aria-hidden="true" />
      <span>
        {notes.join(" ")}
        {coverage.titlesMissing && <> Window titles are missing, so little of this time can be matched to a project. <a className="now-link" href="#/settings">Check the Accessibility permission</a></>}
      </span>
    </p>
  );
}

function UnassignedTime({ id, range, deliverablesOf }: { id: string; range: ProgressRange; deliverablesOf: (projectId: string) => DeliverableRow[] }) {
  const { data, error, loading, reload } = useUnassignedTime(range);
  const blocks = data?.range === range ? data.blocks : undefined;
  return (
    <div id={id} className="unassigned-time">
      <p className="progress-quiet">Memoprism couldn't tell which project this belongs to. Assigning it adds it to that project's total.</p>
      {blocks ? <RecordedWork projectId={null} blocks={blocks} deliverables={[]} deliverablesOf={deliverablesOf} />
        : error && !loading ? <p className="error-message" role="alert">Couldn't load unassigned time: {error} <Button size="sm" variant="secondary" onClick={() => void reload()}>Try again</Button></p>
        : <p className="progress-quiet" role="status"><Spinner size={14} /> Loading unassigned time…</p>}
    </div>
  );
}

/** How to compare the rows, and what the marks in them mean. */
export function ComparisonModes({ progress, rows }: { progress?: ProjectsProgress; rows: ProjectProgressRow[] }) {
  const view = useProjectsView();
  const { mode } = view;
  // While another range loads, the labels stay with the figures they name.
  const range = progress?.period.range ?? view.range;
  const types = new Set(rows.flatMap((row) => row.workTypes.filter((item) => item.seconds > 0).map((item) => item.workType)));
  const used = WORK_TYPES.filter((item) => types.has(item.value));
  const dates = progress && periodDates(progress.period);
  const known = progress && progress.coverage.comparison !== "unavailable";
  return (
    <div className="compare-modes">
      <Segmented label="Compare project time" value={mode} onChange={(value) => updateProjectsView({ mode: value })} options={modeOptions(range)} />
      {progress && dates && (
        mode === "workType" ? used.length > 0 && <Legend items={used.map((item) => ({ tone: item.value, label: item.label }))} />
          : mode === "deliverable" ? <p className="progress-quiet">Colors follow the order within a project.</p>
          : <Legend items={[{ tone: "current", label: dates }, ...(known ? [{ tone: "previous" as const, label: previousDates(progress.period) }] : [])]} />
      )}
      <p className="sr-only" role="status">{dates ? `Showing ${dates}, ${modeOptions(range).find((item) => item.value === mode)?.label.toLowerCase()}` : ""}</p>
    </div>
  );
}
