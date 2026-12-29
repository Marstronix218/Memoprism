import { useEffect, useId, useRef, useState } from "react";
import { Bot, Check, ChevronRight, Eye, EyeOff, KeyRound, ScanEye, Workflow as WorkflowIcon, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select-clean";
import { Switch } from "@/components/ui/switch";
import { TextField } from "@/components/ui/text-field";
import { AgentPayload } from "../AgentPayload";
import { errorMessage, ResourceState } from "../ui";
import { relativeSeconds } from "../ProjectMemory";
import { onResourceCacheClear, useResource } from "../../hooks/useResource";
import { api } from "../../lib/api";
import { RANGE_LABELS, requestSentence } from "../../pages/AgentsPage";
import { useAppStatus } from "../../state/AppStatus";
import type { AgentContextPreview, McpRequest, ProjectAgentAccess, ProjectRecord, ProjectWorkflow, Workflow } from "../../types";
import "./project-tabs.css";

/* Agents -------------------------------------------------------------------- */

/** Why an agent can't read this project, in words. */
function readBlockedText(access: ProjectAgentAccess): string | undefined {
  switch (access.readBlockedBy) {
    case "notApproved": return "Waiting for your approval";
    case "sharingPaused": return "Sharing with AI apps is paused";
    case "archived": return "Archived projects aren't shared";
    case "notActive": return "Only active projects are shared";
    case "notListed": return "Not in this AI app's project list";
    default: return undefined;
  }
}

/** What an MCP refusal reason means for the preview. */
const PREVIEW_REASONS: Record<string, string> = {
  sharing_paused: "sharing with AI apps is paused",
  revoked: "this AI app was revoked",
  unknown_client: "this AI app isn't approved yet",
  first_connection: "this AI app isn't approved yet",
  identity_changed: "this AI app now calls itself something else and needs your approval",
  denied_by_user: "you denied this AI app recent activity",
  recently_denied: "you recently denied this request",
  not_granted: "this AI app has no access to recent activity",
  ask_each_time: "this AI app must ask you each time",
  range_exceeds_grant: "the range is wider than this AI app may read",
  projects_not_granted: "this AI app has no access to projects",
  project_not_shared: "this project isn't shared with this AI app",
};

/** Which connected agents can read this project and report on it. Rules stay on Agents; reading is the agent's project list. */
export function ProjectAgentsTab({ project }: { project: ProjectRecord }) {
  const { mcp } = useAppStatus();
  // Rules, not activity. The task being typed for a preview hangs on them.
  const access = useResource(() => api.projectAgentAccess(project.id), [project.id, project.status], `project-agents:${project.id}`, { dropWithdrawn: false });
  const [busy, setBusy] = useState<string>();
  const [error, setError] = useState("");

  const run = async (key: string, work: () => Promise<unknown>) => {
    setBusy(key); setError("");
    try { await work(); await access.reload(); void mcp.reload(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(undefined); }
  };
  const toggleRead = (agent: ProjectAgentAccess, allowed: boolean) =>
    run(`read:${agent.clientId}`, async () => {
      const next = await api.setProjectAgentRead(project.id, agent.clientId, allowed);
      access.setData((rows) => rows?.map((row) => (row.clientId === next.clientId ? next : row)));
    });
  const decide = (request: McpRequest, allow: boolean) =>
    run(`request:${request.id}`, () => api.decideMcpRequest(request.id, !allow ? "deny" : request.kind === "raw" || request.scope === "raw_activity" ? "allow_hour" : "allow"));

  return (
    <div className="project-linked">
      <p className="project-linked-intro">
        AI apps read a project only when you approved them, let them read projects under AI apps, and this project is in their list.
        {mcp.data?.sharingPaused && <strong> Sharing is paused, so no AI app can read anything right now.</strong>}
      </p>
      <ResourceState {...access}>
        {(agents) => agents.length ? (
          <>
            {error && <p className="error-message" role="alert">{error}</p>}
            {agents.some((agent) => agent.pendingRequests.length > 0) && (
              <section className="app-requests" aria-label="Waiting for your approval">
                <h3>Waiting for your approval</h3>
                <ul>
                  {agents.flatMap((agent) => agent.pendingRequests.map((request) => (
                    <li key={request.id}>
                      <span className="app-request-icon" aria-hidden="true"><KeyRound size={17} /></span>
                      <span className="app-request-what"><strong>{agent.label}</strong> {requestSentence(request)}</span>
                      <span className="app-request-actions">
                        <Button size="sm" variant="primary" disabled={busy !== undefined} onClick={() => void decide(request, true)}>Approve</Button>
                        <Button size="sm" variant="secondary" disabled={busy !== undefined} onClick={() => void decide(request, false)}>Deny</Button>
                      </span>
                    </li>
                  )))}
                </ul>
              </section>
            )}
            <ul className="app-cards" aria-label="AI apps">
              {agents.map((agent) => (
                <AppCard
                  key={agent.clientId}
                  agent={agent}
                  disabled={busy !== undefined || agent.status !== "approved" || project.status !== "active"}
                  onRead={(allowed) => void toggleRead(agent, allowed)}
                />
              ))}
            </ul>
            <p className="project-agents-note">
              Turning reading off for an AI app that can read every project limits it to your other current projects. Projects you create later aren't shared with it until you add them under AI apps.
            </p>
            <ContextPreviewPanel key={project.status} project={project} agents={agents} />
          </>
        ) : (
          <p className="fact-empty">No AI apps are connected. <a className="now-link" href="#/agents">Connect an AI app</a></p>
        )}
      </ResourceState>
      {Boolean(access.data?.length) && <a className="now-link project-linked-more" href="#/agents">Choose what AI apps can read <ChevronRight size={14} aria-hidden="true" /></a>}
    </div>
  );
}

/** One AI app: whether it can read this project right now, may report on it, and when it last asked. */
function AppCard({ agent, disabled, onRead }: { agent: ProjectAgentAccess; disabled: boolean; onRead: (allowed: boolean) => void }) {
  const nameId = useId();
  const on = agent.allowlist !== "notListed";
  const blocked = readBlockedText(agent);
  const state = agent.canRead ? "is-active" : on ? "is-waiting" : "is-off";
  return (
    <li className={`app-card ${state}`} aria-labelledby={nameId}>
      <div className="app-card-head">
        <span className="app-card-icon" aria-hidden="true"><Bot size={20} /></span>
        <div>
          <h3 id={nameId}>{agent.label}</h3>
          <p className="app-card-state">{agent.canRead ? <Eye size={15} aria-hidden="true" /> : <EyeOff size={15} aria-hidden="true" />}{agent.canRead ? "Can read this project" : agent.readBlockedBy === "needsPermission" ? "Can't read this project unless you allow it" : "Can't read this project"}</p>
        </div>
      </div>
      <dl>
        <div className="app-card-read">
          <dt>Read</dt>
          <dd>
            <Switch
              aria-label={`Let ${agent.label} read this project`}
              label={!on ? "Off" : agent.canRead ? "On" : "On, not active yet"}
              checked={on}
              disabled={disabled}
              onChange={(event) => onRead(event.target.checked)}
            />
            {agent.readBlockedBy === "needsPermission"
              ? <small><a className="now-link" href="#/agents">Needs permission under AI apps</a></small>
              : blocked && agent.readBlockedBy !== "notListed" && <small>{blocked}</small>}
          </dd>
        </div>
        <div>
          <dt>Report progress</dt>
          <dd>
            {agent.canReport ? "Allowed"
              : agent.canRead ? <a className="now-link" href="#/agents">Set up under AI apps</a>
              : <span className="project-agents-muted">Not without read access</span>}
          </dd>
        </div>
        <div>
          <dt>Last requested</dt>
          <dd>{agent.lastRequestedAt ? relativeSeconds(agent.lastRequestedAt) : <span className="project-agents-muted">Never</span>}</dd>
        </div>
      </dl>
    </li>
  );
}

/** Shows exactly what an agent would get for this project, through the same rules as a real request. */
function ContextPreviewPanel({ project, agents }: { project: ProjectRecord; agents: ProjectAgentAccess[] }) {
  const [clientId, setClientId] = useState(agents[0]?.clientId ?? "");
  const [task, setTask] = useState("");
  const [preview, setPreview] = useState<AgentContextPreview>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!agents.some((agent) => agent.clientId === clientId)) setClientId(agents[0]?.clientId ?? "");
  }, [agents, clientId]);
  // What an agent would get depends on everything stored, so a preview is only true until the next change.
  const changes = useRef(0);
  useEffect(() => onResourceCacheClear(() => { changes.current += 1; setPreview(undefined); }), []);
  const label = agents.find((agent) => agent.clientId === preview?.clientId)?.label ?? "This AI app";

  const run = async () => {
    setLoading(true); setError(""); setPreview(undefined);
    const before = changes.current;
    try {
      const next = await api.previewAgentProjectContext(project.id, clientId, task.trim() || undefined);
      if (before === changes.current) setPreview(next);
      else setError("Something changed while this was prepared. Preview it again.");
    }
    catch (cause) { setError(errorMessage(cause)); setPreview(undefined); }
    finally { setLoading(false); }
  };

  return (
    <section className="app-preview" aria-label="Preview what it would get">
      <h3><ScanEye size={18} aria-hidden="true" />Preview what it would get</h3>
      <div className="project-agent-preview-form">
        <Select size="sm" label="AI app" options={agents.map((agent) => ({ value: agent.clientId, label: agent.label }))} value={clientId} onChange={(value) => { setClientId(value); setPreview(undefined); }} />
        <TextField size="sm" label="Task" optional maxLength={500} placeholder="What the AI app is about to do" value={task} onChange={(event) => setTask(event.target.value)} />
        <Button size="sm" variant="secondary" loading={loading} disabled={!clientId || loading} onClick={() => void run()}>Preview</Button>
      </div>
      {error && <p className="error-message" role="alert">{error}</p>}
      {preview && (
        <div className="project-agent-preview-result">
          <p className="project-agent-preview-sent" role="status">Nothing was sent. This uses the same rules as a real request.</p>
          {preview.allowed ? (
            <>
              <p className="project-agent-preview-scope">Covers the last {RANGE_LABELS[preview.range] ?? preview.range}</p>
              <div className="project-agent-preview-lists">
                <div className="is-included"><h4>Included</h4><ul>{preview.included.map((item) => <li key={item}><Check size={15} aria-hidden="true" /><span>{item}</span></li>)}</ul></div>
                <div className="is-excluded"><h4>Not included</h4><ul>{preview.excluded.map((item) => <li key={item}><X size={15} aria-hidden="true" /><span>{item}</span></li>)}</ul></div>
              </div>
              <AgentPayload text={preview.text} rawLabel="Exact text the AI app would receive" />
            </>
          ) : (
            <p className="project-agent-preview-denied">{label} would receive nothing: {PREVIEW_REASONS[preview.reason ?? ""] ?? "it isn't allowed to read this project"}.</p>
          )}
        </div>
      )}
    </section>
  );
}

/* Workflows ----------------------------------------------------------------- */

/** One workflow row: its title, summary and whether the user confirmed it. */
function WorkflowRow({ workflow, linked }: { workflow: Workflow; linked?: ProjectWorkflow }) {
  return (
    <li className={linked ? "is-linked" : undefined}>
      <span className="workflow-icon" aria-hidden="true"><WorkflowIcon size={17} /></span>
      <div>
        <strong>{workflow.title}</strong>
        {workflow.summary && <p>{workflow.summary}</p>}
        <small>
          {workflow.status === "confirmed" ? "Confirmed by you" : "Noticed by Memoprism"} · last seen {relativeSeconds(workflow.lastSeenAt)}
          {linked && ` · ${linked.projectOccurrences} of ${linked.recordedOccurrences} recent runs were during this project's work`}
        </small>
      </div>
    </li>
  );
}

/**
 * Repeated work Memoprism noticed: first the workflows seen during this project's work sessions, then
 * every other one, so nothing is hidden. Read only: reviewing and enabling stay on the Workflows page.
 */
export function ProjectWorkflowsTab({ project }: { project: ProjectRecord }) {
  const linked = useResource(() => api.projectWorkflows(project.id), [project.id], undefined, { dropWithdrawn: true });
  const workflows = useResource(() => api.workflows(), [], "workflows");
  const linkedIds = new Set((linked.data ?? []).map((workflow) => workflow.id));
  return (
    <div className="project-linked">
      <section aria-labelledby={`workflows-in-${project.id}`}>
        <h3 id={`workflows-in-${project.id}`} className="project-linked-heading">Seen in this project</h3>
        <p className="project-linked-intro">Workflows whose recent runs mostly happened during work sessions Memoprism attributed to {project.name}.</p>
        <ResourceState {...linked}>
          {(data) => data.length ? (
            <ul className="workflow-tiles">
              {data.map((workflow) => <WorkflowRow key={workflow.id} workflow={workflow} linked={workflow} />)}
            </ul>
          ) : <p className="fact-empty">No workflow has been seen mostly in this project's work yet.</p>}
        </ResourceState>
      </section>
      <section aria-labelledby={`workflows-other-${project.id}`}>
        <h3 id={`workflows-other-${project.id}`} className="project-linked-heading">Other workflows</h3>
        <p className="project-linked-intro">Not linked to this project. They may still be part of it.</p>
        <ResourceState {...workflows}>
          {(data) => {
            const shown = data.filter((workflow) => workflow.status !== "dismissed" && !linkedIds.has(workflow.id));
            return shown.length ? (
              <ul className="workflow-tiles">
                {shown.map((workflow) => <WorkflowRow key={workflow.id} workflow={workflow} />)}
              </ul>
            ) : <p className="fact-empty">No other workflows noticed.</p>;
          }}
        </ResourceState>
      </section>
      <a className="now-link project-linked-more" href="#/workflows">Review workflows <ChevronRight size={14} aria-hidden="true" /></a>
    </div>
  );
}
