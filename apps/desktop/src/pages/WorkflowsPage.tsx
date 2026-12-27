import { useState } from "react";
import { WorkflowChain } from "../components/agent/WorkflowChain";
import { EmptyState, PageHeader, ResourceState, errorMessage } from "../components/ui";
import { Button } from "@/components/ui/button";
import { TextField } from "@/components/ui/text-field";
import { useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import { count, minutesLabel } from "../lib/agentFormat";
import { useAppStatus } from "../state/AppStatus";
import type { Workflow } from "../types";

export function WorkflowsPage() {
  const workflows = useResource(() => api.workflows(), []);
  const { refreshContext } = useAppStatus();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const review = async (workflow: Workflow, status: Workflow["status"], title?: string) => {
    setBusy(true);
    setError("");
    try {
      const next = await api.reviewWorkflow(workflow.id, status, title);
      workflows.setData((rows) => rows?.map((row) => row.id === next.id ? next : row));
      await refreshContext();
    } catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  const rescan = async () => {
    setBusy(true);
    try { workflows.setData(await api.rescanWorkflows()); await refreshContext(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  return <div className="page">
    <PageHeader eyebrow="Labs" title="Workflows" description="Repeated patterns in your local activity." />
    <Button variant="secondary" disabled={busy} onClick={() => void rescan()}>Rescan now</Button>
    {error && <p role="alert" className="error-message">{error}</p>}
    <ResourceState {...workflows}>{(rows) => rows.length ? <div className="workflow-list">{rows.map((workflow) => <WorkflowCard key={workflow.id} workflow={workflow} busy={busy} onReview={(status, title) => void review(workflow, status, title)} />)}</div> : <EmptyState title="No workflows yet" detail="Patterns appear as you work with capture enabled." />}</ResourceState>
  </div>;
}

function WorkflowCard({ workflow, busy, onReview }: { workflow: Workflow; busy: boolean; onReview: (status: Workflow["status"], title?: string) => void }) {
  const [renaming, setRenaming] = useState(false);
  const [title, setTitle] = useState(workflow.title);
  return <article className="panel workflow-card" aria-label={workflow.title}>
    <div className="workflow-card-main">
      <p className="workflow-status">{workflow.status === "confirmed" ? "Confirmed by you" : workflow.status === "dismissed" ? "Dismissed" : "Discovered"}{workflow.titleSource === "model" && <span className="workflow-name-source" title={`Named by the local model. Rule-based name: ${workflow.generatedTitle}`}> · Named on this Mac</span>}</p>
      {renaming ? <form className="inline-rename" onSubmit={(event) => { event.preventDefault(); onReview(workflow.status, title); setRenaming(false); }}>
        <TextField aria-label="Workflow name" value={title} maxLength={80} onChange={(event) => setTitle(event.target.value)} />
        <Button type="submit" variant="primary" size="sm" disabled={busy || !title.trim()}>Save</Button>
        <Button variant="secondary" size="sm" onClick={() => setRenaming(false)}>Cancel</Button>
      </form> : <h2>{workflow.title}</h2>}
      {workflow.summary && <p className="workflow-summary">{workflow.summary}</p>}
      <p className="workflow-stats">Seen {count(workflow.stats.occurrences, "time")} on {count(workflow.stats.distinctDays, "day")} · {minutesLabel(workflow.stats.averageDurationSeconds)} per occurrence</p>
      <WorkflowChain steps={workflow.steps} />
      <details><summary>Recent evidence</summary><ul>{workflow.evidence.map((item) => <li key={item.startedAt}>{new Date(item.startedAt * 1000).toLocaleDateString()} · {item.details.join(" → ")}</li>)}</ul></details>
      <div className="workflow-actions">
        {workflow.status === "discovered" && <Button variant="secondary" size="sm" disabled={busy} onClick={() => onReview("confirmed")}>Confirm workflow</Button>}
        <Button variant="secondary" size="sm" disabled={busy} onClick={() => onReview(workflow.status === "dismissed" ? "discovered" : "dismissed")}>{workflow.status === "dismissed" ? "Restore" : "Dismiss"}</Button>
        <Button variant="secondary" size="sm" disabled={busy} onClick={() => { setTitle(workflow.title); setRenaming(true); }}>Rename</Button>
      </div>
    </div>
  </article>;
}
