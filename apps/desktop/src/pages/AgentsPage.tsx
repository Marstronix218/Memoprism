import { FormEvent, useState } from "react";
import { Modal, PageHeader, ResourceState, Toggle, errorMessage } from "../components/ui";
import { useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import { relativeTime } from "../lib/agentFormat";
import { useAppStatus } from "../state/AppStatus";
import type { McpAuditEntry, McpAuditFilter, McpClient, McpClientKind, McpClientSetup, McpDecision, McpGrantInput, McpRange, McpRequest, McpScope } from "../types";

export const CLIENT_NAMES: Record<McpClientKind, string> = { claude_desktop: "Claude Desktop", claude_code: "Claude Code", cursor: "Cursor", codex: "OpenAI Codex", other: "Other agent" };
/** MCP `clientInfo.name` values each agent reports during initialize. */
const REPORTED_CLIENTS: Record<string, { name: string; kind: McpClientKind }> = {
  "claude-code": { name: "Claude Code", kind: "claude_code" },
  "claude-ai": { name: "Claude Desktop", kind: "claude_desktop" },
  "codex-mcp-client": { name: "Codex", kind: "codex" },
  "cursor-vscode": { name: "Cursor", kind: "cursor" },
  cursor: { name: "Cursor", kind: "cursor" },
};
const reportedClient = (name?: string) => (name ? REPORTED_CLIENTS[name.trim().toLowerCase()] : undefined);
/** Friendly name for a reported MCP client, falling back to the raw name. */
export function reportedClientName(name?: string): string | undefined {
  return reportedClient(name)?.name ?? name;
}
/**
 * The name to show for a connection. An agent that first connected without a
 * token is labeled with its raw clientInfo.name, and that label survives setup
 * even when the token is then given to a different agent. Raw client ids are
 * therefore replaced by the agent that actually connects; user-chosen labels stay.
 */
export function clientDisplayLabel(client: Pick<McpClient, "label" | "reportedName">): string {
  if (reportedClient(client.label) || client.label === client.reportedName) return reportedClientName(client.reportedName) ?? reportedClientName(client.label) ?? client.label;
  return client.label;
}
export const SCOPE_NAMES: Record<McpScope, string> = { profile: "Profile", projects: "Projects", recent_activity: "Recent activity", search: "Search", raw_activity: "Raw activity" };
const WIZARD_SCOPES: McpScope[] = ["profile", "projects", "recent_activity", "search"];
const SHARING_COPY = "What you share goes to this agent and leaves your Mac through it. Claude, Cursor and Codex send it to their cloud models under their own terms. Revoking stops future reads; it can't recall what was already sent.";

export function AgentsPage() {
  const { mcp } = useAppStatus();
  const [wizard, setWizard] = useState<{ client?: McpClient }>();
  const [setup, setSetup] = useState<McpClientSetup>();
  const [grantClient, setGrantClient] = useState<McpClient>();
  const [generalGrant, setGeneralGrant] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const run = async (work: () => Promise<unknown>) => {
    setBusy(true); setError("");
    try { await work(); await mcp.reload(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  return <div className="page">
    <PageHeader eyebrow="Context sharing" title="Agents" description="Choose what each connected agent may read." />
    <p className="sharing-copy">{SHARING_COPY}</p>
    {error && <p className="error-message" role="alert">{error}</p>}
    <div className="agents-toolbar">
      <button className="primary-button" onClick={() => setWizard({})}>Connect an agent</button>
      <button className="ghost-button" onClick={() => setGeneralGrant(true)}>Rules for all agents</button>
      <Toggle label="Pause all agents" detail="Stops context sharing immediately." checked={mcp.data?.sharingPaused ?? false} disabled={busy} onChange={(paused) => void run(() => api.setAgentSharingPaused(paused))} />
    </div>
    <ResourceState {...mcp}>{(overview) => <>
      <p className="status-detail">{overview.serverRunning ? "Ready for local agent connections" : "Agent connection service unavailable"}</p>
      {!overview.clients.length && <p>No agents connected yet.</p>}
      <div className="mcp-clients">{overview.clients.map((client) => <article className="panel mcp-client" key={client.id} aria-label={clientDisplayLabel(client)}>
        <header><h2>{clientDisplayLabel(client)}</h2><span className={`status-chip ${client.status}`}>{client.status}</span></header>
        <p>{client.reportedName ? `Connected as ${reportedClientName(client.reportedName)}` : `Set up for ${CLIENT_NAMES[client.kind]}`} · {client.lastSeenAt ? `Last access ${relativeTime(client.lastSeenAt)}` : "No access yet"}</p>
        {client.reportedName && reportedClientName(client.reportedName) !== client.reportedName && <p className="status-detail">Reported name · {client.reportedName}</p>}
        <div className="chip-row">{client.grants.filter((grant) => !grant.revokedAt).map((grant) => <span className="thread-chip" key={grant.id}>{SCOPE_NAMES[grant.scope]} · {grant.mode}{grant.maxRange ? ` · ${grant.maxRange}` : ""}{grant.expiresAt ? ` · until ${new Date(grant.expiresAt * 1000).toLocaleString()}` : ""}</span>)}</div>
        <div className="modal-actions">
          {!client.tokenHint && client.status === "pending" && <button className="primary-button" onClick={() => setWizard({ client })}>Set up this agent</button>}
          {client.status !== "revoked" && <button className="danger-button" disabled={busy} onClick={() => void run(() => api.revokeMcpClient(client.id))}>Revoke</button>}
          {client.tokenHint && client.status !== "revoked" && <button className="ghost-button" disabled={busy} onClick={() => void run(async () => setSetup(await api.rotateMcpClientToken(client.id)))}>Rotate token</button>}
          {client.status !== "revoked" && <button className="ghost-button" onClick={() => setGrantClient(client)}>Edit sharing</button>}
          <button className="ghost-button" disabled={busy} onClick={() => void run(() => api.removeMcpClient(client.id))}>Remove</button>
        </div>
      </article>)}</div>
    </>}</ResourceState>
    <AuditLog />
    {wizard && <ConnectWizard client={wizard.client} onClose={() => setWizard(undefined)} onCreated={(value) => { setSetup(value); setWizard(undefined); void mcp.reload(); }} />}
    {setup && <SetupSnippet setup={setup} onClose={() => setSetup(undefined)} />}
    {(grantClient || generalGrant) && <GrantEditor client={grantClient} onClose={() => { setGrantClient(undefined); setGeneralGrant(false); }} onSaved={() => void mcp.reload()} />}
  </div>;
}

export function McpApprovals() {
  const [deferred, setDeferred] = useState<string>();
  const { mcp } = useAppStatus();
  const request = mcp.data?.pending.find((entry) => entry.status === "pending" && mcp.data?.clients.some((client) => client.id === entry.clientId && client.tokenHint));
  const client = mcp.data?.clients.find((entry) => entry.id === request?.clientId);
  // Anonymous callers must first be bound to a fresh token in the wizard.
  if (!request || !client?.tokenHint) return null;
  if (deferred === request.id) return <button className="primary-button mcp-review-request" onClick={() => setDeferred(undefined)}>Review agent request</button>;
  return <ApprovalModal key={request.id} request={request} client={client} onClose={() => setDeferred(request.id)} onDecided={() => void mcp.reload()} />;
}

export function ApprovalModal({ request, client, onDecided, onClose = () => undefined }: { request: McpRequest; client: McpClient; onDecided: () => void; onClose?: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const raw = request.kind !== "connect" && (request.kind === "raw" || request.scope === "raw_activity");
  const decide = async (decision: McpDecision) => {
    setBusy(true); setError("");
    try { await api.decideMcpRequest(request.id, decision); onDecided(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  const choices: [McpDecision, string][] = raw ? [["allow_hour", "Allow for 1 hour"], ["deny", "Deny"]]
    : request.kind === "connect" ? [["allow", "Allow connection"], ["deny", "Deny"]]
    : [["allow_once", "Allow once"], ["allow", "Allow"], ["deny", "Deny"], ["always_deny", "Always deny"]];
  return <Modal title="Agent approval" onClose={onClose}>
    <p className="modal-copy">{clientDisplayLabel(client)} ({reportedClientName(client.reportedName) ?? "Unreported name"}) wants {request.kind === "connect" ? "to connect" : request.scope ? SCOPE_NAMES[request.scope].toLowerCase() : "context access"}{request.kind !== "connect" && request.range ? `, ${request.range}` : ""}.</p>
    <p>{SHARING_COPY}</p>
    {raw && <p>Raw activity includes individual titles and URLs. Access expires after 1 hour.</p>}
    {error && <p className="error-message" role="alert">{error}</p>}
    <div className="modal-actions">{choices.map(([decision, label]) => <button key={decision} className={decision === "deny" ? "ghost-button" : "primary-button"} disabled={busy} onClick={() => void decide(decision)}>{label}</button>)}</div>
  </Modal>;
}

export function ConnectWizard({ client, onClose, onCreated }: { client?: McpClient; onClose: () => void; onCreated: (value: McpClientSetup) => void }) {
  // An anonymous caller is preset to the agent it reported, not its raw client id.
  const detected = reportedClient(client?.reportedName);
  const initialKind = detected?.kind ?? (client?.kind === "other" ? "claude_desktop" : client?.kind ?? "claude_desktop");
  const [kind, setKind] = useState<McpClientKind>(initialKind);
  const [label, setLabel] = useState(client ? clientDisplayLabel(client) : CLIENT_NAMES[initialKind]);
  const [step, setStep] = useState(1);
  const [scopes, setScopes] = useState<McpScope[]>(["profile", "projects"]);
  const [range, setRange] = useState<McpRange>("7d");
  const [searchQueries, setSearchQueries] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const create = async (event: FormEvent) => {
    event.preventDefault(); setBusy(true); setError("");
    const grants: McpGrantInput[] = scopes.map((scope) => ({ scope, mode: "allow", maxRange: ["recent_activity", "search"].includes(scope) ? range : undefined, includeSearchQueries: searchQueries }));
    try { onCreated(await api.createMcpClient(kind, label.trim(), grants, client?.id)); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  return <Modal title="Connect an agent" onClose={onClose}>
    {step === 1 ? <div className="stack-form">
      <label>Agent<select value={kind} onChange={(event) => { const value = event.target.value as McpClientKind; setKind(value); setLabel(CLIENT_NAMES[value]); }}>{Object.entries(CLIENT_NAMES).filter(([value]) => value !== "other").map(([value, name]) => <option key={value} value={value}>{name}</option>)}</select></label>
      <button className="primary-button" onClick={() => setStep(2)}>Continue</button>
    </div> : <form className="stack-form" onSubmit={(event) => void create(event)}>
      <label>Agent label<input value={label} required maxLength={80} onChange={(event) => setLabel(event.target.value)} /></label>
      <fieldset className="check-group"><legend>Share context</legend>{WIZARD_SCOPES.map((scope) => <label className="check-row" key={scope}><input type="checkbox" checked={scopes.includes(scope)} onChange={(event) => setScopes(event.target.checked ? [...scopes, scope] : scopes.filter((value) => value !== scope))} />{SCOPE_NAMES[scope]}</label>)}</fieldset>
      <label>Maximum time range<select value={range} onChange={(event) => setRange(event.target.value as McpRange)}>{["24h", "7d", "30d"].map((value) => <option key={value}>{value}</option>)}</select></label>
      <label className="check-row"><input type="checkbox" checked={searchQueries} onChange={(event) => setSearchQueries(event.target.checked)} />Include search queries</label>
      <p>{SHARING_COPY}</p>
      {error && <p className="error-message" role="alert">{error}</p>}
      <button className="primary-button" disabled={busy || !label.trim()}>Create connection</button>
    </form>}
  </Modal>;
}

export function SetupSnippet({ setup, onClose }: { setup: McpClientSetup; onClose: () => void }) {
  const { mcp } = useAppStatus();
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState("");
  const snippet = setup.snippets[setup.client.kind] ?? setup.snippets.claude_desktop;
  const destination = {
    claude_desktop: "Add this entry to ~/Library/Application Support/Claude/claude_desktop_config.json, then restart Claude Desktop.",
    claude_code: "Run this command in your terminal, then reconnect Claude Code.",
    cursor: "Add this entry to ~/.cursor/mcp.json, then enable Knov in Cursor’s MCP settings.",
    codex: "Add this entry to ~/.codex/config.toml, then restart your Codex session.",
    other: "Add this stdio server configuration to your agent’s MCP settings.",
  }[setup.client.kind];
  const client = mcp.data?.clients.find((row) => row.id === setup.client.id);
  const copy = async () => {
    try { await navigator.clipboard.writeText(snippet); setCopied(true); }
    catch (cause) { setError(errorMessage(cause)); }
  };
  return <Modal title={`Connect ${clientDisplayLabel(setup.client)}`} onClose={onClose} wide>
    <p>{destination}</p>
    <p>The token is shown here once. Keep it private.</p>
    <pre className="mcp-snippet">{snippet}</pre>
    <button className="ghost-button" onClick={() => void copy()}>{copied ? "Copied" : "Copy configuration"}</button>
    {error && <p role="alert">{error}</p>}
    <p role="status" aria-label="Agent connection">{client?.status === "approved" ? "Connected and approved" : "Waiting for first connection…"}</p>
    <button className="primary-button" onClick={onClose}>Done</button>
  </Modal>;
}

function GrantEditor({ client, onClose, onSaved }: { client?: McpClient; onClose: () => void; onSaved: () => void }) {
  const { mcp } = useAppStatus();
  const grants = client?.grants ?? mcp.data?.globalGrants ?? [];
  const [scope, setScope] = useState<McpScope>("profile");
  const [mode, setMode] = useState<McpGrantInput["mode"]>("ask");
  const [range, setRange] = useState<McpRange>("7d");
  const [queries, setQueries] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const raw = scope === "raw_activity";
  const save = async (event: FormEvent) => {
    event.preventDefault(); setBusy(true); setError("");
    try {
      await api.setMcpGrant(client?.id, { scope, mode, maxRange: ["profile", "projects"].includes(scope) ? undefined : raw ? "1h" : range, includeSearchQueries: queries, expiresAt: raw && mode === "allow" ? Math.floor(Date.now() / 1000) + 3600 : undefined });
      onSaved(); onClose();
    } catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  const revoke = async (id: string) => {
    setBusy(true);
    try { await api.revokeMcpGrant(id); onSaved(); onClose(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  return <Modal title={client ? `Sharing with ${clientDisplayLabel(client)}` : "Rules for all agents"} onClose={onClose}>
    {grants.filter((grant) => !grant.revokedAt).map((grant) => <p key={grant.id}>{SCOPE_NAMES[grant.scope]} · {grant.mode} {grant.maxRange}<button className="ghost-button" disabled={busy} onClick={() => void revoke(grant.id)}>Remove rule</button></p>)}
    <form className="stack-form" onSubmit={(event) => void save(event)}>
      <label>Scope<select value={scope} onChange={(event) => setScope(event.target.value as McpScope)}>{Object.entries(SCOPE_NAMES).map(([value, name]) => <option key={value} value={value}>{name}</option>)}</select></label>
      <label>Permission<select value={mode} onChange={(event) => setMode(event.target.value as McpGrantInput["mode"])}>{["allow", "ask", "deny"].filter((value) => !(raw && !client && value === "allow")).map((value) => <option key={value} value={value}>{value === "ask" ? "Ask each time" : value === "allow" ? raw ? "Allow for 1 hour" : "Allow" : "Always deny"}</option>)}</select></label>
      {!raw && ["recent_activity", "search"].includes(scope) && <label>Maximum time range<select value={range} onChange={(event) => setRange(event.target.value as McpRange)}>{["24h", "7d", "30d"].map((value) => <option key={value}>{value}</option>)}</select></label>}
      <label className="check-row"><input type="checkbox" checked={queries} onChange={(event) => setQueries(event.target.checked)} />Include search queries</label>
      {raw && <p>Raw access is explicit and expires after 1 hour.</p>}
      {error && <p role="alert">{error}</p>}
      <button className="primary-button" disabled={busy || (raw && !client && mode === "allow")}>Save rule</button>
    </form>
  </Modal>;
}

function AuditLog() {
  const { mcp } = useAppStatus();
  const [filter, setFilter] = useState<McpAuditFilter>({ range: "24h", limit: 200 });
  const audit = useResource(() => api.mcpAudit(filter), [filter]);
  const [extra, setExtra] = useState<McpAuditEntry[]>([]);
  const [exhausted, setExhausted] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const rows = [...(audit.data ?? []), ...extra];
  const change = (patch: Partial<McpAuditFilter>) => { setExtra([]); setExhausted(false); setFilter({ ...filter, ...patch }); };
  const more = async () => {
    setBusy(true);
    try {
      const next = await api.mcpAudit({ ...filter, beforeId: rows[rows.length - 1]?.id });
      setExtra([...extra, ...next]);
      setExhausted(next.length < 200);
    }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  const exportLog = async (format: "csv" | "json") => {
    setError("");
    try { setNotice(`Saved ${await api.exportMcpAudit(format)}`); }
    catch (cause) { setError(errorMessage(cause)); }
  };
  return <section className="panel mcp-audit" aria-label="Agent audit log">
    <h2>Audit log</h2>
    <div className="audit-filters">
      <label>Agent<select value={filter.clientId ?? ""} onChange={(event) => change({ clientId: event.target.value || undefined })}><option value="">All agents</option>{mcp.data?.clients.map((client) => <option key={client.id} value={client.id}>{clientDisplayLabel(client)}</option>)}</select></label>
      <label>Decision<select value={filter.decision ?? ""} onChange={(event) => change({ decision: event.target.value || undefined })}><option value="">All decisions</option>{["allowed", "denied", "pending", "error", "unavailable"].map((decision) => <option key={decision}>{decision}</option>)}</select></label>
      <label>Tool<select value={filter.tool ?? ""} onChange={(event) => change({ tool: event.target.value || undefined })}><option value="">All tools</option>{["hello", "get_capabilities", "get_profile", "get_projects", "get_recent_activity", "search_context", "get_raw_activity"].map((tool) => <option key={tool}>{tool}</option>)}</select></label>
      <label>Date<select value={filter.range} onChange={(event) => change({ range: event.target.value as McpAuditFilter["range"] })}>{["24h", "7d", "30d", "90d"].map((range) => <option key={range}>{range}</option>)}</select></label>
      <button className="ghost-button" onClick={() => void exportLog("csv")}>Export CSV</button><button className="ghost-button" onClick={() => void exportLog("json")}>Export JSON</button>
    </div>
    {error && <p role="alert">{error}</p>}{notice && <p role="status">{notice}</p>}
    <ResourceState {...audit}>{() => rows.length ? <div className="audit-table"><table><thead><tr><th>Time</th><th>Agent</th><th>Tool</th><th>Scope</th><th>Decision</th><th>Items</th></tr></thead><tbody>{rows.map((row) => <tr key={row.id}><td>{new Date(row.at * 1000).toLocaleString()}</td><td>{clientDisplayLabel({ label: row.clientLabel, reportedName: row.reportedName })}</td><td>{row.tool}</td><td>{row.scope ? SCOPE_NAMES[row.scope] : "Connection"} {row.range}</td><td>{row.decision} · {row.reason}</td><td>{row.itemCount}</td></tr>)}</tbody></table></div> : <p>No agent access in this period.</p>}</ResourceState>
    {rows.length >= 200 && !exhausted && <button className="ghost-button" disabled={busy} onClick={() => void more()}>Load more</button>}
  </section>;
}
