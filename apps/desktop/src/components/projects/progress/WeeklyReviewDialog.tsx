import { useState } from "react";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog } from "@/components/ui/dialog";
import { useResource } from "../../../hooks/useResource";
import { api } from "../../../lib/api";
import { periodDates, REVIEW_TITLES } from "../../../lib/progressFormat";
import type { ProgressRange, ReportSectionId } from "../../../types";
import { EvidenceLinks } from "../../ProjectMemory";
import { ResourceState } from "../../ui";
import { DraftEditor, useDraftGuard } from "../DraftEditor";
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
  const report = useResource(() => api.progressReport({ range, projectIds: projects, sections }), [range, projects?.join(), sections?.join()]);
  const { data } = report;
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
      <ResourceState data={data} error={report.error} loading={report.loading} reload={report.reload}>
        {(value) => (
          <div className="weekly-review">
            <fieldset>
              <legend>Projects</legend>
              {value.projects.length
                ? value.projects.map((item) => <Checkbox key={item.id} label={item.name} checked={chosenProjects.includes(item.id)} onChange={(event) => setProjects(toggle(chosenProjects, item.id, event.target.checked))} />)
                : <p className="progress-quiet">No active projects yet.</p>}
            </fieldset>
            <fieldset>
              <legend>Sections</legend>
              {value.sections.map((item) => <Checkbox key={item.id} label={item.label} disabled={!item.available} checked={item.available && chosenSections.includes(item.id)} onChange={(event) => setSections(toggle(chosenSections, item.id, event.target.checked))} />)}
            </fieldset>
            {nothing && <p className="progress-quiet" role="status">Choose at least one project and one section.</p>}
            {report.error && <p className="error-message" role="alert">Couldn't prepare the text for these choices: {report.error} <button type="button" className="now-link" onClick={() => void report.reload()}>Try again</button></p>}
            <DraftEditor label={`${value.title} text`} prepared={report.error ? undefined : value.text} loading={report.loading} copyLabel="Copy review" onUnsavedChange={guard.onUnsavedChange} />
            {value.lines.length > 0 && (
              <details className="weekly-sources">
                <summary>Where each line comes from</summary>
                <ul>
                  {value.lines.map((line, index) => (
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
        )}
      </ResourceState>
    </Dialog>
  );
}
