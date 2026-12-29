import { ListChecks, Trash2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { updateProjectsView, useFocusAfterChange, useProjectsView, type useProjectProgress } from "../../hooks/useProjectProgress";
import { useKeptState } from "../../hooks/useKeptState";
import { api } from "../../lib/api";
import { comparedWith, comparisonShown, count, dayLabel, dueLabel, gapNotes, pastOnly, periodDates, previousDates, RANGE_OPTIONS, readableDuration } from "../../lib/progressFormat";
import type { ProjectProgressDetail, ProjectRecord, TaskList } from "../../types";
import { errorMessage, Segmented } from "../ui";
import { DeliverableList } from "./progress/DeliverableActions";
import { DetailBlock } from "./progress/ProjectRowDetail";
import { RecordedWork } from "./progress/RecordedWork";
import { RefreshProblem } from "./progress/RefreshProblem";
import { UntitledBrowsers } from "./progress/UntitledBrowsers";
import { WorkTypes } from "./progress/WorkTypes";
import { ProjectUpdateDialog } from "./ProjectUpdateDialog";
import "./progress/progress.css";
import "./project-progress.css";

/**
 * A project's recorded time: the same figures, for the same range, as its row
 * on Projects. `onChanged` reloads what the rest of the
 * page derives from project memory.
 */
export function ProjectProgress({ project, progress, onChanged }: { project: ProjectRecord; progress: ReturnType<typeof useProjectProgress>; onChanged: () => Promise<void> }) {
  const { range } = useProjectsView();
  const { data, failure, retry } = progress;
  const [preparing, setPreparing] = useState(false);
  // Another range's figures never stand in for this one's.
  const current = data?.period.range === range ? data : undefined;
  const outdated = Boolean(failure);
  const detail = useMemo(() => (current && outdated ? { ...current, project: pastOnly(current.project) } : current), [current, outdated]);
  const comparable = Boolean(detail && comparisonShown(detail.coverage));

  return (
    <section tabIndex={-1} className="home-block project-progress refresh-home" aria-labelledby="overview-progress">
      <div className="home-block-head">
        <h2 id="overview-progress">What you worked on</h2>
        <Segmented label="Time range" value={range} onChange={(value) => updateProjectsView({ range: value })} options={RANGE_OPTIONS} />
      </div>
      {failure && <RefreshProblem what={detail ? "Couldn't refresh these figures" : "Couldn't load recorded work"} error={failure} since={detail?.period.end} onRetry={retry} />}
      {!detail && !failure && <p className="progress-quiet" role="status"><Spinner size={14} /> Loading recorded work…</p>}
      {detail && (
        <>
          <div className="project-progress-total">
            <div>
              <p><strong>{readableDuration(detail.project.seconds)}</strong> recorded · {periodDates(detail.period)}</p>
              <p className="progress-quiet">
                {[
                  comparable ? `${comparedWith(detail.project.seconds, detail.project.previousSeconds, previousDates(detail.period))}, up to the same time.` : detail.coverage.comparisonNote,
                  ...gapNotes(detail.coverage, detail.period),
                ].filter(Boolean).join(" ")}
              </p>
              {detail.coverage.untitledBrowsers.length > 0 && <p className="progress-quiet"><UntitledBrowsers browsers={detail.coverage.untitledBrowsers} /></p>}
            </div>
            {project.status === "active" && <Button size="sm" variant="secondary" icon={<ListChecks size={15} />} onClick={() => setPreparing(true)}>Prepare an update</Button>}
          </div>
          <div className="row-detail">
            <DetailBlock heading="h3" title="Time by work type"><WorkTypes detail={detail} comparable={comparable} onChanged={onChanged} /></DetailBlock>
            <DetailBlock heading="h3" title="Time by deliverable"><DeliverableList projectId={project.id} deliverables={detail.project.deliverables} comparable={comparable} /></DetailBlock>
            <DetailBlock heading="h3" title="Recorded work" wide><RecordedWork projectId={project.id} blocks={detail.blocks} deliverables={detail.project.deliverables} onChanged={onChanged} /></DetailBlock>
          </div>
        </>
      )}
      {preparing && <ProjectUpdateDialog projectId={project.id} name={project.name} range={range} onClose={() => setPreparing(false)} />}
    </section>
  );
}

/** The project's imported task lists. A failed removal is said here, since the list itself leaves the page while it is checked. */
export function ImportedLists({ projectId, detail, outdated, onChanged }: { projectId: string; detail?: ProjectProgressDetail; outdated: boolean; onChanged: () => Promise<void> }) {
  const [error, setError] = useKeptState(`list-removal:${projectId}`, "");
  const root = useRef<HTMLDivElement>(null);
  const changed = useFocusAfterChange(root, detail?.taskLists);
  const milestones = outdated ? undefined : detail?.project.milestones;
  const remove = async (list: TaskList) => {
    setError("");
    changed();
    try {
      await api.removeProjectTasks(list.projectId, list.source);
    } catch (cause) {
      setError(`Couldn't remove ${list.source}: ${errorMessage(cause)}`);
      return;
    }
    await onChanged();
  };
  return (
    <div ref={root} tabIndex={-1} role="group" aria-label="Imported lists" className="imported-lists">
      {detail && detail.taskLists.length > 0 && (
        <DetailBlock heading="h3" title="Imported tasks">
          {milestones && <p className="detail-milestones"><strong>{milestones.done} of {milestones.total}</strong> {milestones.basis}</p>}
          {detail.taskLists.map((list) => <ImportedList key={list.source} list={list} onRemove={() => remove(list)} />)}
        </DetailBlock>
      )}
      {error && <p className="error-message" role="alert">{error}</p>}
    </div>
  );
}

/** A dated copy of someone else's list: its own words, with its age. */
function ImportedList({ list, onRemove }: { list: TaskList; onRemove: () => Promise<void> }) {
  const [removing, setRemoving] = useState(false);
  const [busy, setBusy] = useState(false);
  const root = useRef<HTMLDetailsElement>(null);
  const asked = useRef(false);
  // One button replaces the other; the focus lands on the harmless one.
  useEffect(() => {
    if (removing || asked.current) root.current?.querySelector<HTMLElement>(removing ? "[data-keep]" : "[data-remove]")?.focus();
    asked.current = removing;
  }, [removing]);
  // What the list itself says: an answer given here does not change it.
  const done = list.tasks.filter((task) => task.state === "done").length;
  const remove = async () => {
    setBusy(true);
    await onRemove();
    setBusy(false);
  };
  return (
    <details ref={root} className="imported-list">
      <summary>{list.source} <small>{count(list.tasks.length, "task")}, {done || "none"} marked done in the list · as of {dayLabel(list.importedAt)}</small></summary>
      <ul className="fact-lines">
        {list.tasks.map((task) => (
          <li key={task.id}>
            {task.title}
            <small>{[task.sourceId, task.status ?? "No status", task.dueOn && `due ${dueLabel(task.dueOn)}`, !task.inLatest && "missing from the latest import"].filter(Boolean).join(" · ")}</small>
          </li>
        ))}
      </ul>
      {removing ? (
        <div className="imported-list-remove" role="group" aria-label={`Remove ${list.source}`}>
          <span>Remove this copy? The original list stays as it is.</span>
          <Button data-keep="" size="sm" variant="secondary" disabled={busy} onClick={() => setRemoving(false)}>Keep</Button>
          <Button size="sm" variant="destructive" disabled={busy} loading={busy} onClick={() => void remove()}>Remove</Button>
        </div>
      ) : <Button data-remove="" size="sm" variant="ghost" icon={<Trash2 size={14} />} onClick={() => setRemoving(true)}>Remove list</Button>}
    </details>
  );
}
