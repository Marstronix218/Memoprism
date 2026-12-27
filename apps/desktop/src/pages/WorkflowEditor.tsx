import { FormEvent, useState } from "react";
import { ArrowDown, ArrowUp, Plus, Trash2 } from "lucide-react";
import { errorMessage, Modal } from "../components/ui";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { IconButton } from "@/components/ui/icon-button";
import { NumberInput } from "@/components/ui/number-input";
import { TextArea } from "@/components/ui/text-area";
import { TextField } from "@/components/ui/text-field";
import { api } from "../lib/api";
import { count } from "../lib/agentFormat";
import type { DiscoveredStep, WorkflowDocument } from "../types";

const list = (value: string) => value.split("\n").map((item) => item.trim()).filter(Boolean);
const textFields = [
  ["name", "Workflow name"], ["description", "Description"], ["businessGoal", "Business goal"], ["trigger", "Trigger"], ["frequency", "Frequency"], ["desiredOutcome", "Desired outcome / success criteria"],
] as const;
const listFields = [
  ["actors", "Actors"], ["applications", "Applications"], ["resources", "Resources"], ["inputs", "Inputs"], ["outputs", "Outputs"], ["decisions", "Decision points / business rules"], ["dependencies", "Dependencies"], ["approvals", "Approvals"], ["exceptions", "Exceptions"], ["bottlenecks", "Frustrations / bottlenecks"], ["automationOpportunities", "Possible automation (hypotheses)"],
] as const;

/** Zero is what a workflow starts with before anything has been estimated. */
export function confidenceLabel(value: number): string {
  return value > 0 ? `${Math.round(value * 100)}% confidence` : "No confidence data yet";
}

/** What tells a workflow apart from others with the same name: its apps, its steps or its description. */
export function sameNameHint(workflow: WorkflowDocument, all: WorkflowDocument[]): string | undefined {
  const twins = all.filter((other) => other.id !== workflow.id && other.name === workflow.name);
  if (!twins.length) return undefined;
  const details: ((item: WorkflowDocument) => string)[] = [
    (item) => [...new Set([...item.applications, ...item.steps.map((step) => step.application)])].filter(Boolean).join(", "),
    (item) => item.steps.map((step) => step.name).join(" → "),
    (item) => item.description,
  ];
  return details.find((detail) => detail(workflow) && twins.every((twin) => detail(twin) !== detail(workflow)))?.(workflow);
}

export function WorkflowDiagram({ workflow }: { workflow: WorkflowDocument }) {
  const [selected, setSelected] = useState<string>();
  const step = workflow.steps.find((item) => item.id === selected);
  return <div className="discovery-diagram"><h3>Process · {workflow.confirmed ? "User confirmed" : "Draft hypothesis"}</h3>
    {!workflow.steps.length ? <p className="field-hint">Steps will appear as the workflow becomes clearer.</p> : <ol className="discovery-process" aria-label="Ordered workflow steps">{workflow.steps.map((item, index) => <li key={item.id}><button type="button" aria-pressed={selected === item.id} onClick={() => setSelected(selected === item.id ? undefined : item.id)}><small>Step {index + 1} · {confidenceLabel(item.confidence)}</small><strong>{item.name}</strong><span>{[item.actor, item.application].filter(Boolean).join(" · ") || "Actor / tool not yet specified"}</span>{item.decision && <em>Decision: {item.decision}</em>}{item.requiresApproval && <em>Human approval required</em>}{item.dependsOn.length > 0 && <span>Depends on: {item.dependsOn.map((id) => workflow.steps.find((candidate) => candidate.id === id)?.name ?? id).join(", ")}</span>}</button></li>)}</ol>}
    {step && <section className="discovery-step-detail" aria-label={`Details: ${step.name}`}><h4>{step.name}</h4><p>{step.description}</p><p>Inputs: {step.inputs.join(", ") || "Not specified"}</p><p>Outputs: {step.outputs.join(", ") || "Not specified"}</p><h4>Supporting evidence</h4>{step.evidence.length ? <ul>{step.evidence.map((value, index) => <li key={index}>{value}</li>)}</ul> : <p>No supporting evidence provided yet.</p>}</section>}
    {workflow.bottlenecks.length > 0 && <p className="notice info">Bottlenecks: {workflow.bottlenecks.join(" · ")}</p>}
  </div>;
}

export function WorkflowEvidence({ workflow }: { workflow: WorkflowDocument }) {
  return <details className="discovery-evidence"><summary>Evidence & provenance · {count(workflow.evidence.length, "source")} · {confidenceLabel(workflow.confidence)}</summary><p>Confidence is a model estimate. Confirmation records your review; underlying source history is retained.</p>{workflow.evidence.length ? <ul>{workflow.evidence.map((item, index) => <li key={index}><strong>{item.source.replace(/_/g, " ")}</strong><span>{item.detail}</span></li>)}</ul> : <p>No evidence recorded yet.</p>}</details>;
}

export function WorkflowEditor({ workflow, onClose, onSaved }: { workflow: WorkflowDocument; onClose: () => void; onSaved: (updated: WorkflowDocument) => void }) {
  const [draft, setDraft] = useState(() => structuredClone(workflow));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const patch = (value: Partial<WorkflowDocument>) => setDraft((current) => ({ ...current, ...value }));
  const patchStep = (id: string, value: Partial<DiscoveredStep>) => setDraft((current) => ({ ...current, steps: current.steps.map((step) => step.id === id ? { ...step, ...value } : step) }));
  const move = (index: number, delta: number) => {
    const steps = [...draft.steps];
    [steps[index], steps[index + delta]] = [steps[index + delta], steps[index]];
    patch({ steps: steps.map((step, position) => ({ ...step, dependsOn: step.dependsOn.filter((id) => steps.slice(0, position).some((prior) => prior.id === id)) })) });
  };
  const remove = (id: string) => patch({ steps: draft.steps.filter((step) => step.id !== id).map((step) => ({ ...step, dependsOn: step.dependsOn.filter((dependency) => dependency !== id) })) });
  const add = () => patch({ steps: [...draft.steps, { id: crypto.randomUUID(), name: "", description: "", actor: "", application: "", inputs: [], outputs: [], dependsOn: [], decision: null, requiresApproval: false, evidence: [], confidence: 1 }] });
  const submit = async (event: FormEvent) => {
    event.preventDefault(); setSaving(true); setError("");
    try { onSaved(await api.saveDiscoveredWorkflow(draft)); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setSaving(false); }
  };
  return <Modal title={`Review workflow: ${workflow.name || "Untitled"}`} wide onClose={() => { if (!saving) onClose(); }}>
    <form className="stack-form discovery-editor" onSubmit={(event) => void submit(event)}>
      <p className="field-hint">Changes are saved locally as user corrections. Review conclusions before confirming. This does not authorize an automation.</p>
      <fieldset disabled={saving}><legend>Workflow understanding</legend><div className="discovery-field-grid">{textFields.map(([key, label]) => <TextArea key={key} label={label} minRows={key === "description" ? 3 : 2} required={key === "name"} maxLength={4000} value={draft[key]} onChange={(event) => patch({ [key]: event.target.value })} />)}<NumberInput label="Estimated minutes per run" min={0} max={100000} value={draft.estimatedMinutes ?? null} onValueChange={(value) => patch({ estimatedMinutes: value })} /></div></fieldset>
      <fieldset disabled={saving}><legend>Steps, in order</legend><p className="field-hint">Dependencies refer to earlier steps. Moving a step removes dependencies that no longer precede it.</p>{draft.steps.map((step, index) => <section className="discovery-edit-step" key={step.id}><header><h3>Step {index + 1}</h3><IconButton variant="secondary" size="sm" icon={<ArrowUp size={14} />} label={`Move step ${index + 1} up`} disabled={index === 0} onClick={() => move(index, -1)} /><IconButton variant="secondary" size="sm" icon={<ArrowDown size={14} />} label={`Move step ${index + 1} down`} disabled={index === draft.steps.length - 1} onClick={() => move(index, 1)} /><IconButton variant="secondary" size="sm" icon={<Trash2 size={14} />} label={`Remove step ${index + 1}`} onClick={() => remove(step.id)} /></header><div className="discovery-field-grid">
        <TextField label="Step name" required maxLength={300} value={step.name} onChange={(event) => patchStep(step.id, { name: event.target.value })} /><TextArea label="What happens" minRows={2} value={step.description} maxLength={4000} onChange={(event) => patchStep(step.id, { description: event.target.value })} /><TextField label="Actor" value={step.actor} onChange={(event) => patchStep(step.id, { actor: event.target.value })} /><TextField label="Application" value={step.application} onChange={(event) => patchStep(step.id, { application: event.target.value })} /><TextArea label="Inputs (one per line)" minRows={2} value={step.inputs.join("\n")} onChange={(event) => patchStep(step.id, { inputs: event.target.value.split("\n") })} onBlur={() => patchStep(step.id, { inputs: list(step.inputs.join("\n")) })} /><TextArea label="Outputs (one per line)" minRows={2} value={step.outputs.join("\n")} onChange={(event) => patchStep(step.id, { outputs: event.target.value.split("\n") })} onBlur={() => patchStep(step.id, { outputs: list(step.outputs.join("\n")) })} /><TextArea label="Decision / rule" minRows={2} value={step.decision ?? ""} onChange={(event) => patchStep(step.id, { decision: event.target.value || null })} />
        <fieldset><legend>Depends on</legend>{draft.steps.slice(0, index).map((other) => <Checkbox key={other.id} label={other.name || "Unnamed step"} checked={step.dependsOn.includes(other.id)} onChange={(event) => patchStep(step.id, { dependsOn: event.target.checked ? [...step.dependsOn, other.id] : step.dependsOn.filter((id) => id !== other.id) })} />)}</fieldset>
        <Checkbox label="Requires human approval" checked={step.requiresApproval} onChange={(event) => patchStep(step.id, { requiresApproval: event.target.checked })} />
      </div></section>)}<Button variant="secondary" icon={<Plus size={14} />} onClick={add}>Add step</Button></fieldset>
      <details><summary>Actors, resources, exceptions and opportunities</summary><div className="discovery-field-grid">{listFields.map(([key, label]) => <TextArea key={key} label={`${label} (one per line)`} minRows={2} disabled={saving} value={draft[key].join("\n")} maxLength={8000} onChange={(event) => patch({ [key]: event.target.value.split("\n") })} onBlur={() => patch({ [key]: list(draft[key].join("\n")) })} />)}</div></details>
      <WorkflowDiagram workflow={draft} /><WorkflowEvidence workflow={draft} />
      <Checkbox label="I confirm this workflow describes my work" disabled={saving} checked={draft.confirmed} onChange={(event) => patch({ confirmed: event.target.checked })} />
      {error && <p className="notice error" role="alert">{error}</p>}<div className="modal-actions"><Button variant="secondary" disabled={saving} onClick={onClose}>Cancel</Button><Button type="submit" variant="primary" loading={saving} disabled={!draft.name.trim()}>Save workflow</Button></div>
    </form>
  </Modal>;
}
