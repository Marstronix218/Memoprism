import { useEffect, useState } from "react";
import { EmptyState, PageHeader, ResourceState } from "../components/ui";
import { Select } from "@/components/ui/select-clean";
import { Button } from "@/components/ui/button";
import { useResource } from "../hooks/useResource";
import { api, isDesktopRuntime } from "../lib/api";
import type { GraphEvidence, InterviewGraph, WorkflowDocument } from "../types";
import { DiscoveryTabs } from "./DiscoveryPage";
import { count } from "../lib/agentFormat";
import { confidenceLabel, sameNameHint, WorkflowDiagram, WorkflowEditor, WorkflowEvidence } from "./WorkflowEditor";
import "./discovery.css";

function graphTime(timestamp: string): string {
  const numeric = Number(timestamp);
  const date = new Date(timestamp.trim() && Number.isFinite(numeric) ? numeric * 1000 : timestamp);
  return Number.isFinite(date.getTime()) ? date.toLocaleString() : timestamp;
}

export function KnowledgePage() {
  const workflows = useResource(() => api.discoveredWorkflows(), []);
  const [selectedId, setSelectedId] = useState<string>();
  const [editing, setEditing] = useState<WorkflowDocument>();
  const selected = workflows.data?.find((workflow) => workflow.id === selectedId) ?? workflows.data?.[0];
  return <div className="page knowledge-page"><PageHeader eyebrow="Labs · Workflow Discovery" title="Saved workflows" description="Inspect the process, tools, dependencies, and evidence gathered through interviews. Correct the workflow to update its graph while keeping source history." />
    <DiscoveryTabs active="saved" />
    {!isDesktopRuntime() ? <EmptyState title="Saved workflows live in the desktop app" detail="Open Memoprism on this Mac to inspect persisted workflows and their evidence graph." /> : <>
      {workflows.error && workflows.data && <p className="notice error" role="alert">{workflows.error} <Button variant="secondary" size="sm" onClick={() => void workflows.reload()}>Try again</Button></p>}
      <ResourceState {...workflows}>{(items) => !items.length ? <EmptyState title="No workflow knowledge yet" detail="Start an interview from a work thread or describe a recurring task. Its structured workflow and evidence will be saved here." action={<a href="#/discovery" className="primary-button">Start an interview</a>} /> : <div className="discovery-layout"><aside className="discovery-sessions" aria-label="Interview workflows"><h2>My workflows</h2>{items.map((workflow) => <button className={`discovery-session ${selected?.id === workflow.id ? "selected" : ""}`} aria-pressed={selected?.id === workflow.id} key={workflow.id} onClick={() => setSelectedId(workflow.id)}><strong>{workflow.name}</strong>{sameNameHint(workflow, items) && <span className="discovery-session-hint">{sameNameHint(workflow, items)}</span>}<span>{workflow.confirmed ? "User confirmed" : "Draft hypothesis"} · {count(workflow.steps.length, "step")}</span></button>)}</aside>{selected && <section className="discovery-conversation"><header className="discovery-session-heading"><div><h2>{selected.name}</h2><p>{selected.description}</p></div><Button variant="secondary" size="sm" onClick={() => setEditing(selected)}>Correct workflow</Button></header><div className="discovery-knowledge-body"><p><strong>Goal:</strong> {selected.businessGoal || "Not specified"}</p><p><strong>Trigger:</strong> {selected.trigger || "Not specified"}</p><p><strong>Desired outcome:</strong> {selected.desiredOutcome || "Not specified"}</p><WorkflowDiagram key={selected.id} workflow={selected} /><WorkflowEvidence workflow={selected} />{selected.automationOpportunities.length > 0 && <details><summary>Possible automation · hypotheses for review</summary><ul>{selected.automationOpportunities.map((idea, index) => <li key={index}>{idea}</li>)}</ul><p className="field-hint">These ideas do not create skills or authorize execution.</p></details>}<KnowledgeGraph key={selected.sessionId} workflow={selected} /></div></section>}</div>}</ResourceState>
    </>}{editing && <WorkflowEditor workflow={editing} onClose={() => setEditing(undefined)} onSaved={(updated) => { workflows.setData((items) => items?.map((item) => item.id === updated.id ? updated : item)); setEditing(undefined); }} />}
  </div>;
}

function KnowledgeGraph({ workflow }: { workflow: WorkflowDocument }) {
  const [revision, setRevision] = useState<number>();
  const graph = useResource(() => api.interviewGraph(workflow.sessionId, revision), [workflow.sessionId, workflow.updatedAt, revision]);
  const history = useResource(() => api.interviewGraphHistory(workflow.sessionId), [workflow.sessionId, workflow.updatedAt]);
  const [selected, setSelected] = useState<string>();
  const node = graph.data?.nodes.find((item) => item.id === selected);
  useEffect(() => { setSelected(undefined); setRevision(undefined); }, [workflow.updatedAt]);
  return <section className="discovery-graph" aria-label="Workflow knowledge graph"><h3>Knowledge graph</h3><p className="field-hint">Select an entity to inspect its relationships and source evidence. Corrections append a new local graph revision.</p>
    {graph.error && graph.data && <p className="notice error" role="alert">{graph.error} <Button variant="secondary" size="sm" onClick={() => void graph.reload()}>Retry graph</Button></p>}
    <Select className="discovery-revision" label="Graph revision" options={[{ value: "", label: "Latest" }, ...(history.data?.map((item) => ({ value: String(item.revision), label: `Revision ${item.revision}`, description: graphTime(item.timestamp) })) ?? [])]} value={revision === undefined ? "" : String(revision)} onChange={(value) => { setRevision(value === "" ? undefined : Number(value)); setSelected(undefined); }} />{revision !== undefined && <p className="notice info">Inspecting historical evidence. Correct workflow edits the latest document.</p>}
    {graph.loading && graph.data && <p role="status" className="field-hint">Loading selected graph revision…</p>}
    <ResourceState {...graph} data={graph.loading ? undefined : graph.data}>{(data) => <><p className="field-hint">Revision {data.revision} · {count(data.nodes.length, "entity", "entities")} · {count(data.edges.length, "relationship")}</p><div className="discovery-graph-nodes">{data.nodes.map((item) => <button key={item.id} type="button" aria-pressed={selected === item.id} className={selected === item.id ? "selected" : ""} onClick={() => setSelected(selected === item.id ? undefined : item.id)}><small>{item.kind}</small><strong>{item.label}</strong></button>)}</div>{node && <section className="discovery-step-detail"><h4>{node.label}</h4><p>{node.description}</p><GraphSources evidence={node.evidence} /><h4>Relationships</h4><GraphRelationships graph={data} nodeId={node.id} /></section>}<details><summary>All relationships</summary><GraphRelationships graph={data} /></details></>}</ResourceState>
    <details><summary>Revision history</summary>{history.loading ? <p>Loading local revisions…</p> : history.error ? <p role="alert">{history.error}</p> : <ol>{history.data?.map((revision) => <li key={revision.revision}>Revision {revision.revision} · {graphTime(revision.timestamp)} · {count(revision.nodes, "entity", "entities")}, {count(revision.edges, "relationship")}</li>)}</ol>}</details>
  </section>;
}

function GraphSources({ evidence }: { evidence: GraphEvidence[] }) {
  return <details><summary>Source evidence · {evidence.length}</summary>{evidence.length ? <ul>{evidence.map((item, index) => <li key={index}><strong>{item.sourceType} · {item.status}{item.userConfirmed ? " · user confirmed" : ""}</strong><p>{item.detail}</p><small>{confidenceLabel(item.confidence)} · {graphTime(item.timestamp)} · {item.sourceRef}</small></li>)}</ul> : <p>No evidence recorded.</p>}</details>;
}

function GraphRelationships({ graph, nodeId }: { graph: InterviewGraph; nodeId?: string }) {
  const edges = graph.edges.filter((edge) => !nodeId || edge.source === nodeId || edge.target === nodeId);
  const label = (id: string) => graph.nodes.find((node) => node.id === id)?.label ?? id;
  return edges.length ? <ul className="discovery-relations">{edges.map((edge) => <li key={edge.id}><span>{label(edge.source)} <strong>→ {edge.relationship.replace(/_/g, " ").toLowerCase()} →</strong> {label(edge.target)}</span><GraphSources evidence={edge.evidence} /></li>)}</ul> : <p>No relationships recorded.</p>;
}
