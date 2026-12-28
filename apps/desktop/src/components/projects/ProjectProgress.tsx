import { ListChecks, Trash2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { updateProjectsView, useFocusAfterChange, useProjectsView, type useProjectProgress } from "../../hooks/useProjectProgress";
import { api } from "../../lib/api";
import { comparedWith, comparisonShown, count, dayLabel, dueLabel, gapNotes, pastOnly, periodDates, previousDates, RANGE_OPTIONS, readableDuration } from "../../lib/progressFormat";
import type { ProjectRecord, TaskList } from "../../types";
import { errorMessage, Segmented } from "../ui";
import { DeliverableList } from "./progress/DeliverableActions";
import { Outcomes } from "./progress/Outcomes";
import { DetailBlock } from "./progress/ProjectRowDetail";
import { RecordedWork } from "./progress/RecordedWork";
import { RefreshProblem } from "./progress/RefreshProblem";
import { WorkTypes } from "./progress/WorkTypes";
import { ProjectUpdateDialog } from "./ProjectUpdateDialog";
import "./progress/progress.css";
import "./project-progress.css";

/**
 * A project's recorded time, outcomes and tasks: the same figures, for the
 * same range, as its row on Projects. `onChanged` reloads what the rest of the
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
  const milestones = detail?.project.milestones;
  const lists = useRef<HTMLDivElement>(null);
  const listsChanged = useFocusAfterChange(lists, detail?.taskLists);

  return (
    <section tabIndex={-1} className="home-block project-progress refresh-home" aria-labelledby="overview-progress">
      <div className="home-block-head">
        <h2 id="overview-progress">Time and progress</h2>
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
            </div>
            {project.status === "active" && <Button size="sm" variant="secondary" icon={<ListChecks size={15} />} onClick={() => setPreparing(true)}>Prepare an update</Button>}
          </div>
          <div className="row-detail">
            <DetailBlock heading="h3" title="Time by work type"><WorkTypes detail={detail} comparable={comparable} onChanged={onChanged} /></DetailBlock>
            <DetailBlock heading="h3" title="Time by deliverable"><DeliverableList projectId={project.id} deliverables={detail.project.deliverables} comparable={comparable} /></DetailBlock>
            <DetailBlock heading="h3" title="What moved forward"><Outcomes outcomes={detail.outcomes} /></DetailBlock>
            <DetailBlock heading="h3" title="Imported tasks">
              {milestones && <p className="detail-milestones"><strong>{milestones.done} of {milestones.total}</strong> {milestones.basis}</p>}
              <div ref={lists} tabIndex={-1} role="group" aria-label="Imported lists">{detail.taskLists.length
                ? detail.taskLists.map((list) => <ImportedList key={list.source} list={list} onChanged={async () => { listsChanged(); await onChanged(); }} />)
                : <p className="progress-quiet">Already keep tasks elsewhere? Choose <b>Import a source</b> above, then <b>Task list</b>. It works without signing in anywhere.</p>}</div>
            </DetailBlock>
            <DetailBlock heading="h3" title="Recorded work" wide><RecordedWork projectId={project.id} blocks={detail.blocks} deliverables={detail.project.deliverables} onChanged={onChanged} /></DetailBlock>
          </div>
        </>
      )}
      {preparing && <ProjectUpdateDialog projectId={project.id} name={project.name} range={range} onClose={() => setPreparing(false)} />}
    </section>
  );
}

/** A dated copy of someone else's list: its own words, with its age. */
function ImportedList({ list, onChanged }: { list: TaskList; onChanged: () => Promise<void> }) {
  const [removing, setRemoving] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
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
    try {
      await api.removeProjectTasks(list.projectId, list.source);
      await onChanged();
    } catch (cause) {
      setError(errorMessage(cause));
      setBusy(false);
    }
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
      {error && <p className="error-message" role="alert">{error}</p>}
    </details>
  );
}
