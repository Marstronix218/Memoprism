import { useRef, useState } from "react";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog } from "@/components/ui/dialog";
import { Spinner } from "@/components/ui/spinner";
import { usePreparedText } from "../../../hooks/useProjectProgress";
import { api } from "../../../lib/api";
import { periodDates, REVIEW_TITLES } from "../../../lib/progressFormat";
import type { ProgressRange, ReportSectionId } from "../../../types";
import { EvidenceLinks } from "../../ProjectMemory";
import { DraftEditor, useDraftGuard } from "../DraftEditor";
import { RefreshProblem } from "./RefreshProblem";
import "./progress.css";

/** The period's review as text to check, edit and copy. Nothing is sent. */
export function WeeklyReviewDialog({ range, projectIds, onClose }: {
  range: ProgressRange;
  /** Projects chosen at first; all active ones when left out. */
  projectIds?: string[];
  onClose: () => void;
}) {
  const [projects, setProjects] = useState(projectIds);
  const [sections, setSections] = useState<ReportSectionId[]>();
  const report = usePreparedText(() => api.progressReport({ range, projectIds: projects, sections }), [range, projects?.join(), sections?.join()]);
  const { data, failure } = report;
  const prepared = useRef(false);
  if (data) prepared.current = true;
  const guard = useDraftGuard(onClose);
  // The boxes answer at once; the text follows when it is ready.
  const chosenProjects = projects ?? data?.projects.filter((item) => item.included).map((item) => item.id) ?? [];
  const chosenSections = sections ?? data?.sections.filter((item) => item.included).map((item) => item.id) ?? [];
  const toggle = <T,>(list: T[], id: T, checked: boolean) => (checked ? [...list.filter((item) => item !== id), id] : list.filter((item) => item !== id));
  const nothing = Boolean(data) && (!chosenProjects.length || !chosenSections.length);
  const names = new Map(data?.projects.map((item) => [item.id, item.name]));

  return (
    // A stray click outside must not throw away what the user wrote.
    <Dialog open onOpenChange={(open) => { if (!open) guard.requestClose(); }} footer={guard.question || undefined} closeOnBackdrop={false} title={REVIEW_TITLES[range]} description={data && `${periodDates(data.period)}. Prepared on this Mac from what Memoprism recorded.`} size="lg" closeLabel="Close dialog">
      <div tabIndex={-1} className="weekly-review refresh-home">
        {!prepared.current && !failure && <p className="progress-quiet" role="status"><Spinner size={14} /> Preparing the text…</p>}
        {data && (
          <>
            <fieldset>
              <legend>Projects</legend>
              {data.projects.length
                ? data.projects.map((item) => <Checkbox key={item.id} label={item.name} checked={chosenProjects.includes(item.id)} onChange={(event) => setProjects(toggle(chosenProjects, item.id, event.target.checked))} />)
                : <p className="progress-quiet">No active projects yet.</p>}
            </fieldset>
            <fieldset>
              <legend>Sections</legend>
              {data.sections.map((item) => <Checkbox key={item.id} label={item.label} disabled={!item.available} checked={item.available && chosenSections.includes(item.id)} onChange={(event) => setSections(toggle(chosenSections, item.id, event.target.checked))} />)}
            </fieldset>
          </>
        )}
        {nothing && <p className="progress-quiet" role="status">Choose at least one project and one section.</p>}
        {failure && <RefreshProblem what="Couldn't prepare the text" error={failure} onRetry={report.reload} />}
        {/* Once there was a text, the editor stays with what the user wrote, also when the rest is gone. */}
        {prepared.current && <DraftEditor label={`${REVIEW_TITLES[range]} text`} prepared={failure ? undefined : data?.text} loading={report.loading} unchecked={Boolean(failure)} copyLabel="Copy review" onUnsavedChange={guard.onUnsavedChange} />}
        {data && !failure && data.lines.length > 0 && (
          <details className="weekly-sources">
            <summary>Where each line comes from</summary>
            <ul>
              {data.lines.map((line, index) => (
                <li key={`${line.section}-${line.projectId}-${index}`}>
                  {line.text}
                  <small>{line.sourceLabel ?? (line.section === "time" || line.section === "quiet" ? "Measured from activity on this Mac" : names.get(line.projectId ?? ""))}</small>
                  <EvidenceLinks sources={line.evidence} />
                </li>
              ))}
            </ul>
          </details>
        )}
      </div>
    </Dialog>
  );
}
