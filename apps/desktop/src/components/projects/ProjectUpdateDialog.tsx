import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog } from "@/components/ui/dialog";
import { usePreparedText } from "../../hooks/useProjectProgress";
import { useNow } from "../../lib/activityDetails";
import { api } from "../../lib/api";
import { projectHref } from "../../lib/routes";
import type { ProgressFact, ProgressRange } from "../../types";
import { EvidenceLinks, relativeSeconds } from "../ProjectMemory";
import { DraftEditor, useDraftGuard } from "./DraftEditor";
import { RefreshProblem } from "./progress/RefreshProblem";
import "./project-update.css";

const RANGE_WORDS: Record<ProgressRange, string> = { today: "today", "7d": "the last 7 days", "30d": "the last 30 days" };

function Support({ fact, now }: { fact: ProgressFact; now: Date }) {
  return <><small>{fact.sourceLabel} · {relativeSeconds(fact.at, now)}</small><EvidenceLinks sources={fact.evidence} /></>;
}

/**
 * An update for the project's tracker, to paste into an assistant that can
 * reach it. Only confirmed outcomes are proposed as changes; everything
 * else is listed apart. Memoprism sends nothing and changes no tracker.
 */
export function ProjectUpdateDialog({ projectId, name, range, onClose }: { projectId: string; name: string; range: ProgressRange; onClose: () => void }) {
  const [includeTasks, setIncludeTasks] = useState(false);
  const [includeTime, setIncludeTime] = useState(false);
  const handoff = usePreparedText(() => api.progressHandoff({ projectId, range, includeTasks, includeTime }), [projectId, range, includeTasks, includeTime]);
  const now = useNow(60_000);
  const data = handoff.data;
  const guard = useDraftGuard(onClose);

  return (
    <Dialog open size="lg" title={`Prepare an update for ${name}`} closeLabel="Close update"
      description={`From ${RANGE_WORDS[range]}, about this project only. Paste it into an assistant that can open your tracker, or send it yourself.`}
      closeOnBackdrop={false} onOpenChange={(open) => { if (!open) guard.requestClose(); }}
      footer={guard.question || <Button variant="secondary" onClick={guard.requestClose}>Close</Button>}>
      <div tabIndex={-1} className="project-update refresh-home">
        <fieldset className="now-brief-sections">
          <legend>Include</legend>
          <Checkbox label="Recorded time" checked={includeTime} onChange={(event) => setIncludeTime(event.target.checked)} />
          <Checkbox label="My imported task list" checked={includeTasks} onChange={(event) => setIncludeTasks(event.target.checked)} />
        </fieldset>
        {handoff.failure && <RefreshProblem className="now-error" what="Couldn't prepare the update" error={handoff.failure} onRetry={handoff.reload} />}
        {data && !handoff.failure && <>
          <section aria-labelledby="update-approved">
            <h3 id="update-approved">Changes to propose</h3>
            {data.approved.length ? (
              <ul>{data.approved.map((change) => (
                <li key={`${change.task}-${change.because.at}`}><p><strong>{change.task}</strong>: {change.change}</p><Support fact={change.because} now={now} /></li>
              ))}</ul>
            ) : <p>Nothing yet. Only outcomes you confirm in Memoprism are proposed as changes.</p>}
          </section>
          {data.unconfirmed.length > 0 && (
            <section aria-labelledby="update-unconfirmed">
              <h3 id="update-unconfirmed">Not confirmed</h3>
              <p>Listed apart in the text, marked as not to apply.</p>
              <ul>{data.unconfirmed.map((fact) => <li key={`${fact.text}-${fact.at}`}><p>{fact.text}</p><Support fact={fact} now={now} /></li>)}</ul>
            </section>
          )}
          {data.leftOut.length > 0 && (
            <section aria-labelledby="update-left-out">
              <h3 id="update-left-out">Left out</h3>
              <ul>{data.leftOut.map((text) => <li key={text}><p>{text}</p></li>)}</ul>
            </section>
          )}
        </>}
        {/* It stays through an error, with what the user wrote; text for other choices does not. */}
        <DraftEditor label="Update text" prepared={handoff.failure ? undefined : data?.text} loading={handoff.loading} unchecked={Boolean(handoff.failure)} copyLabel="Copy update" onUnsavedChange={guard.onUnsavedChange} />
        <p className="now-muted now-brief-local">
          Copying changes nothing in your tracker, and Memoprism can't tell whether it was applied.{" "}
          <a className="now-link" href={projectHref(projectId, "agents")}>See what an AI app can access</a>
        </p>
      </div>
    </Dialog>
  );
}
