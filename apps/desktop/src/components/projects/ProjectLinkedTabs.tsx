import { useEffect, useState } from "react";
import { ChevronRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select-clean";
import { Switch } from "@/components/ui/switch";
import { TextField } from "@/components/ui/text-field";
import { errorMessage, ResourceState } from "../ui";
import { relativeSeconds } from "../ProjectMemory";
import { useResource } from "../../hooks/useResource";
import { api } from "../../lib/api";
import { useAppStatus } from "../../state/AppStatus";
import type { AgentContextPreview, McpRequest, ProjectAgentAccess, ProjectRecord, ProjectWorkflow, Workflow } from "../../types";

/* Agents -------------------------------------------------------------------- */

/** Why an agent can't read this project, in words. */
function readBlockedText(access: ProjectAgentAccess): string | undefined {
  switch (access.readBlockedBy) {
    case "notApproved": return "Waiting for your approval";
    case "sharingPaused": return "Agent sharing is paused";
    case "archived": return "Archived projects aren't shared";
    case "notActive": return "Only active projects are shared";
    case "notListed": return "Not in this agent's project list";
    default: return undefined;
  }
}

/** What an MCP refusal reason means for the preview. */
const PREVIEW_REASONS: Record<string, string> = {
  sharing_paused: "agent sharing is paused",
  revoked: "this agent was revoked",
  unknown_client: "this agent isn't approved yet",
  first_connection: "this agent isn't approved yet",
  identity_changed: "this agent's identity changed and needs your approval",
  denied_by_user: "you denied this agent recent activity",
  recently_denied: "you recently denied this request",
  not_granted: "this agent has no access to recent activity",
  ask_each_time: "this agent must ask you each time",
  range_exceeds_grant: "the range is wider than this agent may read",
  projects_not_granted: "this agent has no access to projects",
  project_not_shared: "this project isn't shared with this agent",
};

function requestText(request: McpRequest): string {
  if (request.kind === "connect") return "wants to connect";
  if (request.scope === "project_updates") return "wants to report project updates";
  const what = request.tool === "get_project_context" ? "project context" : (request.scope ?? "context").replace(/_/g, " ");
  return `wants ${what}${request.range ? ` for the last ${request.range}` : ""}`;
}

/** Which connected agents can read this project and report on it. Rules stay on Agents; reading is the agent's project list. */
export function ProjectAgentsTab({ project }: { project: ProjectRecord }) {
  const { mcp } = useAppStatus();
  const access = useResource(() => api.projectAgentAccess(project.id), [project.id], `project-agents:${project.id}`);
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
        Agents read a project only when you approved them, gave them access to projects in Agents, and this project is in their list.
        {mcp.data?.sharingPaused && <strong> Agent sharing is paused, so no agent can read anything right now.</strong>}
      </p>
      <ResourceState {...access}>
        {(agents) => agents.length ? (
          <>
            {error && <p className="error-message" role="alert">{error}</p>}
            <table className="project-agents-table">
              <thead>
                <tr><th scope="col">Agent</th><th scope="col">Read context</th><th scope="col">Report updates</th><th scope="col">Last requested</th></tr>
              </thead>
              <tbody>
                {agents.map((agent) => {
                  const blocked = readBlockedText(agent);
                  return (
                    <tr key={agent.clientId}>
                      <th scope="row">{agent.label}</th>
                      <td>
                        <Switch
                          size="sm"
                          aria-label={`Let ${agent.label} read this project`}
                          label={agent.allowlist === "notListed" ? "Off" : agent.canRead ? "On" : "On, not active yet"}
                          checked={agent.allowlist !== "notListed"}
                          disabled={busy !== undefined || agent.status !== "approved" || project.status !== "active"}
                          onChange={(event) => void toggleRead(agent, event.target.checked)}
                        />
                        {agent.readBlockedBy === "needsPermission"
                          ? <small><a href="#/agents">Needs permission in Agents</a></small>
                          : blocked && agent.readBlockedBy !== "notListed" && <small>{blocked}</small>}
                      </td>
                      <td>
                        {agent.canReport ? "Allowed"
                          : agent.canRead ? <a href="#/agents">Set up in Agents</a>
                          : <span className="project-agents-muted">Not without read access</span>}
                      </td>
                      <td>{agent.lastRequestedAt ? relativeSeconds(agent.lastRequestedAt) : <span className="project-agents-muted">Never</span>}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            <p className="project-agents-note">
              Turning reading off for an agent that can read every project limits it to your other current projects. Projects you create later aren't shared with it until you add them in Agents.
            </p>
            {agents.some((agent) => agent.pendingRequests.length > 0) && (
              <section className="project-agents-requests" aria-label="Waiting for your approval">
                <h3>Waiting for your approval</h3>
                <ul className="project-linked-list">
                  {agents.flatMap((agent) => agent.pendingRequests.map((request) => (
                    <li key={request.id} className="project-agents-request">
                      <span><strong>{agent.label}</strong> {requestText(request)}</span>
                      <span className="project-agents-actions">
                        <Button size="sm" variant="primary" disabled={busy !== undefined} onClick={() => void decide(request, true)}>Approve</Button>
                        <Button size="sm" variant="secondary" disabled={busy !== undefined} onClick={() => void decide(request, false)}>Deny</Button>
                      </span>
                    </li>
                  )))}
                </ul>
              </section>
            )}
            <ContextPreviewPanel project={project} agents={agents} />
          </>
        ) : (
          <p className="projects-empty">No agents are connected. <a className="now-link" href="#/agents">Connect an agent</a></p>
        )}
      </ResourceState>
      {Boolean(access.data?.length) && <a className="now-link project-linked-more" href="#/agents">Manage agent access <ChevronRight size={14} aria-hidden="true" /></a>}
    </div>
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
  const label = agents.find((agent) => agent.clientId === preview?.clientId)?.label ?? "This agent";

  const run = async () => {
    setLoading(true); setError("");
    try { setPreview(await api.previewAgentProjectContext(project.id, clientId, task.trim() || undefined)); }
    catch (cause) { setError(errorMessage(cause)); setPreview(undefined); }
    finally { setLoading(false); }
  };

  return (
    <section className="project-agent-preview" aria-label="Preview shared context">
      <h3>Preview shared context</h3>
      <div className="project-agent-preview-form">
        <Select size="sm" label="Agent" options={agents.map((agent) => ({ value: agent.clientId, label: agent.label }))} value={clientId} onChange={(value) => { setClientId(value); setPreview(undefined); }} />
        <TextField size="sm" label="Task" optional maxLength={500} placeholder="What the agent is about to do" value={task} onChange={(event) => setTask(event.target.value)} />
        <Button size="sm" variant="secondary" loading={loading} disabled={!clientId || loading} onClick={() => void run()}>Preview</Button>
      </div>
      {error && <p className="error-message" role="alert">{error}</p>}
      {preview && (
        <div className="project-agent-preview-result">
          <p className="project-agent-preview-sent" role="status">Nothing was sent. This uses the same rules as a real request.</p>
          {preview.allowed ? (
            <>
              <p className="project-agent-preview-scope">Range: last {preview.range} · Budget: about {preview.budgetTokens.toLocaleString()} tokens</p>
              <div className="project-agent-preview-lists">
                <div><h4>Included</h4><ul>{preview.included.map((item) => <li key={item}>{item}</li>)}</ul></div>
                <div><h4>Not included</h4><ul>{preview.excluded.map((item) => <li key={item}>{item}</li>)}</ul></div>
              </div>
              <pre className="project-agent-preview-text" tabIndex={0} aria-label="Exact text the agent would receive">{preview.text}</pre>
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
    <li>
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
  const linked = useResource(() => api.projectWorkflows(project.id), [project.id]);
  const workflows = useResource(() => api.workflows(), [], "workflows");
  const linkedIds = new Set((linked.data ?? []).map((workflow) => workflow.id));
  return (
    <div className="project-linked">
      <section aria-labelledby={`workflows-in-${project.id}`}>
        <h3 id={`workflows-in-${project.id}`} className="project-linked-heading">Seen in this project</h3>
        <p className="project-linked-intro">Workflows whose recent runs mostly happened during work sessions Memoprism attributed to {project.name}.</p>
        <ResourceState {...linked}>
          {(data) => data.length ? (
            <ul className="project-linked-list">
              {data.map((workflow) => <WorkflowRow key={workflow.id} workflow={workflow} linked={workflow} />)}
            </ul>
          ) : <p className="projects-empty">No workflow has been seen mostly in this project's work yet.</p>}
        </ResourceState>
      </section>
      <section aria-labelledby={`workflows-other-${project.id}`}>
        <h3 id={`workflows-other-${project.id}`} className="project-linked-heading">Other workflows</h3>
        <p className="project-linked-intro">Not linked to this project. They may still be part of it.</p>
        <ResourceState {...workflows}>
          {(data) => {
            const shown = data.filter((workflow) => workflow.status !== "dismissed" && !linkedIds.has(workflow.id));
            return shown.length ? (
              <ul className="project-linked-list">
                {shown.map((workflow) => <WorkflowRow key={workflow.id} workflow={workflow} />)}
              </ul>
            ) : <p className="projects-empty">No other workflows noticed.</p>;
          }}
        </ResourceState>
      </section>
      <a className="now-link project-linked-more" href="#/workflows">Review workflows <ChevronRight size={14} aria-hidden="true" /></a>
    </div>
  );
}
