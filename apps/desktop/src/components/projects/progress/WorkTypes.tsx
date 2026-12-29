import { ChevronRight } from "lucide-react";
import { useId, useRef, useState } from "react";
import { useFocusAfterChange } from "../../../hooks/useProjectProgress";
import { outcomesOf, previousTime, readableDuration, splitOutcomes, workTypeSegments, type Segment } from "../../../lib/progressFormat";
import type { DeliverableRow, ProgressFact, ProjectProgressDetail, TimeBlock, WorkType } from "../../../types";
import { Outcomes } from "./Outcomes";
import { WorkedOn } from "./RecordedWork";
import { Swatch, TimeBar } from "./TimeBar";
import "./progress.css";

/** A project's time by work type, each opening to the work behind it. It adds up to the same total as its deliverables. */
export function WorkTypes({ detail, comparable, deliverablesOf, onChanged }: {
  detail: Pick<ProjectProgressDetail, "project" | "blocks" | "outcomes">;
  /** Whether the period before can be compared; without it, its time is left out. */
  comparable: boolean;
  deliverablesOf?: (projectId: string) => DeliverableRow[];
  onChanged?: () => unknown;
}) {
  const { project, blocks, outcomes } = detail;
  const list = useRef<HTMLUListElement>(null);
  const changed = useFocusAfterChange(list, blocks);
  const segments = workTypeSegments(project);
  if (!segments.length) return <p className="progress-quiet">No recorded time in this range.</p>;
  const longest = Math.max(...segments.map((segment) => segment.seconds));
  return (
    <ul ref={list} tabIndex={-1} className="work-breakdown">
      {segments.map((segment) => (
        <WorkTypeRow
          key={segment.key}
          segment={segment}
          scale={longest}
          before={comparable ? project.workTypes.find((item) => item.workType === segment.key)?.previousSeconds ?? 0 : undefined}
          projectId={project.projectId}
          blocks={blocks.filter((block) => block.workType === segment.key)}
          outcomes={outcomesOf(segment.key as WorkType, outcomes, blocks)}
          deliverablesOf={(id) => (id === project.projectId ? project.deliverables : deliverablesOf?.(id) ?? [])}
          onChanged={async () => { changed(); await onChanged?.(); }}
        />
      ))}
    </ul>
  );
}

function WorkTypeRow({ segment, scale, before, projectId, blocks, outcomes, deliverablesOf, onChanged }: {
  segment: Segment;
  scale: number;
  before?: number;
  projectId: string;
  blocks: TimeBlock[];
  outcomes: ProgressFact[];
  deliverablesOf: (projectId: string) => DeliverableRow[];
  onChanged: () => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const panelId = useId();
  const { confirmed, reported } = splitOutcomes(outcomes);
  return (
    <li>
      <div className="work-type-row">
        <button type="button" className="deliverable-name" aria-expanded={open} aria-controls={open ? panelId : undefined} onClick={() => setOpen((value) => !value)}>
          <ChevronRight size={14} aria-hidden="true" /><Swatch tone={segment.tone} /><span>{segment.label}</span>
        </button>
        {before !== undefined && <small>{previousTime(before)}</small>}
        <strong>{readableDuration(segment.seconds)}</strong>
        <TimeBar thin segments={[segment]} scale={scale} />
      </div>
      {open && (
        <div id={panelId} className="deliverable-panel work-type-panel" role="group" aria-label={`${segment.label} details`}>
          {segment.key === "unclassified" && <p className="progress-quiet">Memoprism couldn't tell what kind of work this was. Choose Move to set its work type.</p>}
          {confirmed.length > 0 && <><h5>Confirmed progress</h5><Outcomes outcomes={confirmed} /></>}
          {reported.length > 0 && <><h5>Reported and recorded</h5><Outcomes outcomes={reported} /></>}
          <h5>What you worked on</h5>
          <WorkedOn projectId={projectId} blocks={blocks} deliverablesOf={deliverablesOf} onChanged={onChanged} />
        </div>
      )}
    </li>
  );
}
