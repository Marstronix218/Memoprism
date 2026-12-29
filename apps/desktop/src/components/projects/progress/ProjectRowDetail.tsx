import { ChevronRight } from "lucide-react";
import { type ReactNode, useId, useMemo } from "react";
import { Spinner } from "@/components/ui/spinner";
import { useProjectProgress } from "../../../hooks/useProjectProgress";
import { comparisonShown, dayLabel, dueLabel, pastOnly, previousDates, readableDuration, splitOutcomes } from "../../../lib/progressFormat";
import { projectHref } from "../../../lib/routes";
import type { DeliverableRow, ProgressOpenItem, ProgressRange, ProjectRecord } from "../../../types";
import { LastWork } from "../projectShared";
import { DeliverableList } from "./DeliverableActions";
import { Outcomes } from "./Outcomes";
import { RecordedWork } from "./RecordedWork";
import { RefreshProblem } from "./RefreshProblem";
import { ReviewQueue } from "./ReviewQueue";
import { WorkTypes } from "./WorkTypes";
import "./progress.css";

const OPEN_KINDS: Record<ProgressOpenItem["kind"], string> = { blocker: "Blocker", question: "Pending", waiting: "Waiting", testing: "Testing", task: "Task" };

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
  const milestones = row.milestones && <p className="detail-milestones"><strong>{row.milestones.done} of {row.milestones.total}</strong> {row.milestones.basis}</p>;
  const { confirmed, reported } = splitOutcomes(detail.outcomes);
  const pending = outdated || detail.open.length > 0;
  return (
    <div className="row-detail">
      {failure && <RefreshProblem shared className="error-message is-wide" what="Couldn't refresh this project's figures" error={failure} since={detail.period.end} onRetry={retry} />}
      <div className="is-wide row-review"><ReviewQueue proactive={false} reviews={detail.reviews} decisions={detail.decisions} paused={outdated} /></div>
      {project.description && <p className="detail-about">{project.description}</p>}
      <DetailBlock title="Where you left off" wide>
        {row.last ? <LastWork last={row.last} periodStart={detail.period.start} /> : <p className="progress-quiet">Memoprism has no window, page or file to go back to.</p>}
        <a className="now-link detail-overview" href={projectHref(project.id)}>Open the project's overview <ChevronRight size={14} aria-hidden="true" /></a>
      </DetailBlock>
      <DetailBlock title="Time by work type">
        <WorkTypes detail={detail} comparable={comparable} deliverablesOf={deliverablesOf} />
        {comparable && <p className="progress-quiet">Before is {previousDates(detail.period)}, up to the same time: {readableDuration(row.previousSeconds)} in all.</p>}
      </DetailBlock>
      <DetailBlock title="Time by deliverable">
        <DeliverableList projectId={project.id} deliverables={row.deliverables} comparable={comparable} />
      </DetailBlock>
      {confirmed.length > 0 && <DetailBlock title="Confirmed progress"><Outcomes outcomes={confirmed} /></DetailBlock>}
      {(reported.length > 0 || (milestones && !pending)) && <DetailBlock title="Reported and recorded"><Outcomes outcomes={reported} />{!pending && milestones}</DetailBlock>}
      {pending && (
        <DetailBlock title="Pending work">
          {outdated ? <p className="progress-quiet">Pending work can't be checked right now.</p> : <PendingItems items={detail.open} />}
          {milestones}
        </DetailBlock>
      )}
      <DetailBlock title="Recorded work" wide>
        <RecordedWork projectId={project.id} blocks={detail.blocks} deliverables={row.deliverables} deliverablesOf={deliverablesOf} />
      </DetailBlock>
    </div>
  );
}

function PendingItems({ items }: { items: ProgressOpenItem[] }) {
  return (
    <ul className="fact-lines">
      {items.map((item) => (
        <li key={item.id}>
          {item.text}
          <small>
            {OPEN_KINDS[item.kind]} · {item.sourceLabel} · {dayLabel(item.at)}
            {item.dueOn && <> · {item.overdue ? "Past its due date, " : "Due "}{dueLabel(item.dueOn)}</>}
          </small>
        </li>
      ))}
    </ul>
  );
}
