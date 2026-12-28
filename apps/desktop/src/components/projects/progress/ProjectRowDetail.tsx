import { ArrowUpRight, ChevronRight } from "lucide-react";
import { type ReactNode, useId, useMemo, useState } from "react";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { useProjectProgress } from "../../../hooks/useProjectProgress";
import { api, isDesktopRuntime } from "../../../lib/api";
import { comparisonShown, dayLabel, dueLabel, pastOnly, previousDates, readableDuration } from "../../../lib/progressFormat";
import { projectHref } from "../../../lib/routes";
import type { DeliverableRow, ProgressOpenItem, ProgressRange, ProjectProgressDetail, ProjectRecord } from "../../../types";
import { DeliverableList } from "./DeliverableActions";
import { Outcomes } from "./Outcomes";
import { RecordedWork } from "./RecordedWork";
import { RefreshProblem } from "./RefreshProblem";
import { ReviewQueue } from "./ReviewQueue";
import { WorkTypes } from "./WorkTypes";
import "./progress.css";

const OPEN_KINDS: Record<ProgressOpenItem["kind"], string> = { blocker: "Blocker", question: "Open question", waiting: "Waiting", testing: "Testing", task: "Task" };

export function DetailBlock({ title, wide = false, heading: Heading = "h4", children }: { title: string; wide?: boolean; heading?: "h3" | "h4"; children: ReactNode }) {
  const id = useId();
  return (
    <section className={`detail-block${wide ? " is-wide" : ""}`} aria-labelledby={id}>
      <Heading id={id}>{title}</Heading>
      {children}
    </section>
  );
}

/** An expanded project: the one place that loads a single project's evidence. */
export function ProjectRowDetail({ project, range, deliverablesOf }: {
  project: ProjectRecord;
  range: ProgressRange;
  deliverablesOf?: (projectId: string) => DeliverableRow[];
}) {
  const { data, failure, retry } = useProjectProgress(project.id, range);
  // Another range's figures never stand in for this one's.
  const current = data?.period.range === range ? data : undefined;
  const outdated = Boolean(failure);
  const detail = useMemo(() => (current && outdated ? { ...current, project: pastOnly(current.project) } : current), [current, outdated]);
  if (!detail) {
    return failure
      ? <RefreshProblem shared what="Couldn't load this project's recorded work" error={failure} onRetry={retry} />
      : <p className="progress-quiet" role="status"><Spinner size={14} /> Loading recorded work…</p>;
  }
  const comparable = comparisonShown(detail.coverage);
  const { project: row } = detail;
  return (
    <div className="row-detail">
      {failure && <RefreshProblem shared className="error-message is-wide" what="Couldn't refresh this project's figures" error={failure} since={detail.period.end} onRetry={retry} />}
      <div className="is-wide row-review"><ReviewQueue reviews={detail.reviews} decisions={detail.decisions} paused={outdated} /></div>
      {(project.description || project.latestHeadline) && (
        <p className="detail-about">{project.description}{project.description && project.latestHeadline && " "}{project.latestHeadline && <span>Latest: {project.latestHeadline}</span>}</p>
      )}
      <DetailBlock title="Time by work type">
        <WorkTypes detail={detail} comparable={comparable} deliverablesOf={deliverablesOf} />
        {comparable && <p className="progress-quiet">Before is {previousDates(detail.period)}, up to the same time: {readableDuration(row.previousSeconds)} in all.</p>}
      </DetailBlock>
      <DetailBlock title="Time by deliverable">
        <DeliverableList projectId={project.id} deliverables={row.deliverables} comparable={comparable} />
      </DetailBlock>
      <DetailBlock title="What moved forward"><Outcomes outcomes={detail.outcomes} /></DetailBlock>
      <DetailBlock title="Still open and next">
        {outdated ? <p className="progress-quiet">What is open can't be checked right now.</p> : <StillOpen detail={detail} />}
        <Resume project={project} app={detail.blocks[0]?.app} />
      </DetailBlock>
      <DetailBlock title="Recorded work" wide>
        <RecordedWork projectId={project.id} blocks={detail.blocks} deliverables={row.deliverables} deliverablesOf={deliverablesOf} />
      </DetailBlock>
    </div>
  );
}

function StillOpen({ detail }: { detail: ProjectProgressDetail }) {
  const { milestones } = detail.project;
  return (
    <>
      {detail.open.length ? (
        <ul className="fact-lines">
          {detail.open.map((item, index) => (
            <li key={item.id}>
              {index === 0 && <b>Next: </b>}{item.text}
              <small>
                {OPEN_KINDS[item.kind]} · {item.sourceLabel} · {dayLabel(item.at)}
                {item.dueOn && <> · {item.overdue ? "Past its due date, " : "Due "}{dueLabel(item.dueOn)}</>}
              </small>
            </li>
          ))}
        </ul>
      ) : <p className="progress-quiet">Nothing is known to be open.</p>}
      {milestones && <p className="detail-milestones"><strong>{milestones.done} of {milestones.total}</strong> {milestones.basis}</p>}
    </>
  );
}

/** Back to the work: the app last used for it, or the project's own page with its files and links. */
function Resume({ project, app }: { project: ProjectRecord; app?: string }) {
  const [failed, setFailed] = useState(false);
  return (
    <div className="detail-resume">
      {app && isDesktopRuntime() && (
        <Button size="sm" variant="secondary" iconRight={<ArrowUpRight size={14} />} onClick={() => { setFailed(false); void api.openApplication(app).catch(() => setFailed(true)); }}>{`Resume in ${app}`}</Button>
      )}
      <a className="now-link" href={projectHref(project.id)}>Where you left off <ChevronRight size={14} aria-hidden="true" /></a>
      {failed && <span className="error-message" role="alert">Couldn't open {app}.</span>}
    </div>
  );
}
