import {
  Ban, Bot, Check, CircleCheck, CircleDashed, CirclePause, CircleSlash, Clock, Download, Hand, Hourglass, KeyRound, ListChecks, Plug, Plus, Share2,
  ShieldAlert, SlidersHorizontal, TicketCheck, TriangleAlert, Unplug, type LucideIcon,
} from "lucide-react";
import { FormEvent, useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Modal, PageHeader, ResourceState, Toggle, errorMessage } from "../components/ui";
import { Select, type SelectOption } from "@/components/ui/select-clean";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { TextField } from "@/components/ui/text-field";
import { useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import { relativeTime } from "../lib/agentFormat";
import { CopyProfile } from "../components/CopyProfile";
import { ReportHelp } from "../components/ReportHelp";
import { SharedProfileList } from "../components/SharedProfile";
import { offerUndo, undo } from "../lib/undo";
import { useAppStatus } from "../state/AppStatus";
import type { McpAuditEntry, McpAuditFilter, McpClient, McpClientKind, McpClientSetup, McpDecision, McpGrant, McpGrantInput, McpOverview, McpProjectChoice, McpRange, McpRequest, McpScope } from "../types";
import "../components/facts.css";
import "../components/projects/project-tabs.css";
import "./agents.css";

export const CLIENT_NAMES: Record<McpClientKind, string> = { claude_desktop: "Claude chat", claude_code: "Claude Code", codex: "Codex", cursor: "Cursor", other: "Other AI app" };
export const RANGE_LABELS: Record<string, string> = { "1h": "1 hour", "24h": "24 hours", "7d": "7 days", "30d": "30 days", "90d": "90 days" };
const ranges = (values: string[]): SelectOption[] => values.map((value) => ({ value, label: RANGE_LABELS[value] }));
const named = (words: Record<string, string>): SelectOption[] => Object.entries(words).map(([value, label]) => ({ value, label }));
/** What each request asks for, in the record of requests. */
const TOOL_WORDS: Record<string, string> = {
  hello: "Connect", get_capabilities: "What it may do", get_profile: "Facts about you", get_projects: "Your projects", get_recent_activity: "Recent activity",
  search_context: "Search", get_raw_activity: "Every page and window title", get_project_context: "Work on a project", report_project_update: "Report progress", project_access: "Project choice changed",
};
const DECISION_WORDS: Record<string, string> = { allowed: "Allowed", denied: "Denied", pending: "Needed your approval", error: "Failed", unavailable: "Unavailable" };
/** Where a connection stands, and who has to act next. */
function connectionStatus(client: McpClient, pending: McpRequest[]): string {
  if (client.status === "revoked") return "revoked";
  if (client.status === "approved") return client.approvedName && client.reportedName && client.approvedName !== client.reportedName ? "needs your approval again" : "approved";
  if (!client.tokenHint) return "not set up yet";
  return pending.some((request) => request.clientId === client.id && request.kind === "connect") ? "waiting for you" : "waiting for it to connect";
}
/** How each standing looks; the words come from `connectionStatus`. */
const STATUS_LOOKS: Record<string, { icon: LucideIcon; tone: string }> = {
  approved: { icon: CircleCheck, tone: "is-active" },
  paused: { icon: CirclePause, tone: "is-waiting" },
  revoked: { icon: Ban, tone: "is-revoked" },
  "waiting for you": { icon: KeyRound, tone: "is-waiting" },
  "needs your approval again": { icon: ShieldAlert, tone: "is-waiting" },
  "waiting for it to connect": { icon: Hourglass, tone: "is-off" },
  "not set up yet": { icon: CircleDashed, tone: "is-off" },
};
const MODE_WORDS: Record<string, string> = { allow: "allowed", ask: "asks each time", deny: "never" };
/** What the user picks. Claude is one choice with two ways to use it, because each keeps its connections in its own settings. */
type AppChoice = "claude" | "codex" | "cursor";
const APP_OPTIONS: SelectOption[] = named({ claude: "Claude", codex: "Codex", cursor: "Cursor" });
const CLAUDE_USES: { kind: McpClientKind; label: string; description: string }[] = [
  { kind: "claude_desktop", label: "Claude chat", description: "Chats in the Claude app on this Mac" },
  { kind: "claude_code", label: "Claude Code", description: "In the terminal, an editor or the Claude app's Code tab" },
];
const isClaude = (kind: McpClientKind) => kind === "claude_desktop" || kind === "claude_code";
const RANGE_OPTIONS = ranges(["24h", "7d", "30d"]);
const AUDIT_RANGES = ranges(["24h", "7d", "30d", "90d"]);
const DECISION_FILTERS: SelectOption[] = [{ value: "", label: "All decisions" }, ...named(DECISION_WORDS)];
const TOOL_FILTERS: SelectOption[] = [{ value: "", label: "Everything" }, ...named(TOOL_WORDS)];
/** MCP `clientInfo.name` values each agent reports during initialize. */
const REPORTED_CLIENTS: Record<string, { name: string; kind: McpClientKind }> = {
  "claude-code": { name: "Claude Code", kind: "claude_code" },
  "claude-ai": { name: "Claude chat", kind: "claude_desktop" },
  "codex-mcp-client": { name: "Codex", kind: "codex" },
  "cursor-vscode": { name: "Cursor", kind: "cursor" },
  cursor: { name: "Cursor", kind: "cursor" },
};
const reportedClient = (name?: string) => (name ? REPORTED_CLIENTS[name.trim().toLowerCase()] : undefined);
/** Friendly name for a reported MCP client, falling back to the raw name. */
export function reportedClientName(name?: string): string | undefined {
  return reportedClient(name)?.name ?? name;
}
/** Names Memoprism gave connections, now and earlier. Nobody chose these, so they follow the app that connects. */
const GIVEN_LABELS: Record<string, string> = {
  "claude chat": "Claude chat", "claude desktop": "Claude chat", "claude code": "Claude Code", codex: "Codex", "openai codex": "Codex", cursor: "Cursor",
};
/**
 * The name to show for a connection. An agent that first connected without a
 * token is labeled with its raw clientInfo.name, and that label survives setup
 * even when the token is then given to a different agent. The same goes for a
 * connection set up as one app and used by another. Raw client ids and names
 * Memoprism gave are therefore replaced by the agent that actually connects,
 * as the user approved it; user-chosen labels stay.
 */
export function clientDisplayLabel(client: Pick<McpClient, "label" | "reportedName" | "approvedName">): string {
  const connects = client.approvedName ?? client.reportedName;
  const given = GIVEN_LABELS[client.label.trim().toLowerCase()];
  if (given) return reportedClient(connects)?.name ?? given;
  if (reportedClient(client.label) || client.label === client.reportedName) return reportedClientName(connects) ?? reportedClientName(client.label) ?? client.label;
  return client.label;
}
export const SCOPE_NAMES: Record<McpScope, string> = { profile: "Facts about you", projects: "Your projects", recent_activity: "Recent activity", search: "Search your activity", raw_activity: "Every page and window title", project_updates: "Report progress on projects" };
const RANGE_WORDS: Record<McpRange, string> = { "1h": "the last hour", "24h": "the last 24 hours", "7d": "the last 7 days", "30d": "the last 30 days" };
/** What a waiting request asks for, to follow the app's name: "wants to …". */
export function requestSentence(request: McpRequest): string {
  if (request.kind === "connect") return "wants to connect to Memoprism";
  const over = request.range ? ` from ${RANGE_WORDS[request.range]}` : "";
  if (request.tool === "get_project_context") return `wants to read about your work on a project${over}`;
  switch (request.scope) {
    case "profile": return "wants to read the facts you approved";
    case "projects": return "wants to see your list of projects";
    case "recent_activity": return `wants a summary of your activity${over}`;
    case "search": return `wants to search your activity${over}`;
    case "raw_activity": return `wants every page and window title${over}`;
    case "project_updates": return "wants to report progress on your projects";
    default: return "wants to read something from Memoprism";
  }
}
/** The one thing an app can write; everything else is reading. */
const WRITE_SCOPE: McpScope = "project_updates";
const READ_OPTIONS = named(SCOPE_NAMES).filter(({ value }) => value !== WRITE_SCOPE);
const ACCESS_OPTIONS: SelectOption[] = [{ value: "read", label: "Reading" }, { value: "write", label: "Writing" }];
const nowSeconds = () => Date.now() / 1000;
const isExpired = (grant: McpGrant) => grant.expiresAt !== undefined && grant.expiresAt !== null && grant.expiresAt <= nowSeconds();
/** One rule in words. A rule past its end grants nothing, so it never says "allowed". */
function grantText(grant: McpGrant): string {
  const until = grant.expiresAt ? new Date(grant.expiresAt * 1000).toLocaleString() : "";
  if (isExpired(grant)) return `${SCOPE_NAMES[grant.scope]} · expired ${until}`;
  return `${SCOPE_NAMES[grant.scope]} · ${MODE_WORDS[grant.mode]}${grant.maxRange ? ` · last ${RANGE_LABELS[grant.maxRange]}` : ""}${until ? ` · until ${until}` : ""}`;
}
type Access = "allow" | "ask" | "deny" | "unset";
interface ScopeAccess { access: Access; grant?: McpGrant; expired?: McpGrant }
const RANGED_SCOPES: McpScope[] = ["recent_activity", "search"];
/**
 * What happens when an app asks for one kind of access, by the same order as `consent.rs`: any "never"
 * wins, then the app's own rule, then the one for all apps. With no rule the user is asked, so nothing
 * here is ever simply out of reach. Reports, and every page and window title, need a rule of the app's own.
 */
export function scopeAccess(scope: McpScope, own: McpGrant[], global: McpGrant[]): ScopeAccess {
  const matches = (grant: McpGrant) => grant.scope === scope && !grant.revokedAt;
  const live = [own, global].map((grants) => grants.filter((grant) => matches(grant) && !isExpired(grant)));
  const expired = own.find((grant) => matches(grant) && isExpired(grant));
  const denied = live.flat().find((grant) => grant.mode === "deny");
  if (denied) return { access: "deny", grant: denied };
  const newest = (grants: McpGrant[]) => [...grants].sort((left, right) => right.createdAt - left.createdAt)[0];
  const best = newest(live[0]) ?? (scope === WRITE_SCOPE ? undefined : newest(live[1]));
  if (!best) return { access: "unset", expired };
  if (best.mode !== "allow") return { access: "ask", grant: best };
  const timeBoxed = live[0].includes(best) && Boolean(best.expiresAt) && best.expiresAt! - best.createdAt <= 86_400 && (best.maxRange === "1h" || best.maxRange === "24h");
  if (scope === "raw_activity" ? !timeBoxed : RANGED_SCOPES.includes(scope) && !best.maxRange) return { access: "unset", expired };
  return { access: "allow", grant: best };
}
const ACCESS_LOOKS: Record<Access, { icon: LucideIcon; word: string }> = {
  allow: { icon: Check, word: "Allowed" }, ask: { icon: Hand, word: "Asks each time" }, deny: { icon: Ban, word: "Never" }, unset: { icon: Hand, word: "Asks you first" },
};
const shortTime = (seconds: number) => new Date(seconds * 1000).toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });

/** Opens one waiting request in the same dialog that new requests open in. */
const REVIEW_REQUEST_EVENT = "memoprism:review-request";
const reviewRequest = (id: string) => window.dispatchEvent(new CustomEvent(REVIEW_REQUEST_EVENT, { detail: id }));

// Project updates are never part of setup: they are allowed per agent, later.
const WIZARD_SCOPES: McpScope[] = ["profile", "projects", "recent_activity", "search"];
const PROJECT_UPDATES_COPY = "It can write down progress on your projects. You can review and delete what it reports, and Memoprism never treats it as confirmed. It can also suggest a project description, which changes nothing until you accept it.";
const PROJECT_ACCESS_COPY = "Applies to everything this AI app reads and reports. From your activity it gets only what Memoprism matched to the projects you select, never the rest. Anything that names another project is left out, including facts about you and your notes.";
const PROFILE_COPY = "Facts about you are the ones you approved, your decisions and your notes. The app gets what fits its question, not everything at once, and never what Memoprism only guessed.";
const RECENT_ACTIVITY_COPY = "Recent activity covers summaries of what you did and your work on projects. Work on projects also needs Your projects.";
/** Current projects an allowlist covers, by current or earlier name. */
const coveredProjects = (allowlist: string[], projects: McpProjectChoice[]) => projects.filter((project) => project.keys.some((key) => allowlist.includes(key)));
/** Allowlist keys no current project has: they grant nothing and are dropped on save. */
const staleKeys = (allowlist: string[], projects: McpProjectChoice[]) => allowlist.filter((key) => !projects.some((project) => project.keys.includes(key)));
/** Longer than other offers, because the new token is shown at the same time. */
const KEEP_TOKEN_MS = 45_000;
const SHARING_COPY = "What you share goes to that AI app and leaves your Mac through it. Claude, Cursor and Codex send it to their cloud models under their own terms. Revoking stops future reads; it can't recall what was already sent.";

export function AgentsPage() {
  const { mcp } = useAppStatus();
  const [wizard, setWizard] = useState<{ client?: McpClient }>();
  const [setup, setSetup] = useState<McpClientSetup[]>();
  const [grantClient, setGrantClient] = useState<McpClient>();
  const [generalGrant, setGeneralGrant] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  // Rules end while the page is open.
  const [, setTick] = useState(0);
  useEffect(() => {
    const timer = window.setInterval(() => setTick((tick) => tick + 1), 30_000);
    return () => window.clearInterval(timer);
  }, []);
  const run = async (work: () => Promise<unknown>) => {
    setBusy(true); setError("");
    try { await work(); await mcp.reload(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  const paused = mcp.data?.sharingPaused ?? false;
  return <div className="page agents-page">
    <PageHeader eyebrow="Sharing" title="AI apps" description="Choose what each connected app may read, and whether it may report progress." actions={<>
      <Button variant="secondary" icon={<SlidersHorizontal size={16} />} onClick={() => setGeneralGrant(true)}>Rules for all AI apps</Button>
      <Button variant="primary" icon={<Plus size={16} />} onClick={() => setWizard({})}>Connect an AI app</Button>
    </>} />
    {error && <p className="error-message agents-error" role="alert">{error}</p>}
    {mcp.data && <WaitingRequests requests={mcp.data.pending} clients={mcp.data.clients} onSetUp={(client) => setWizard({ client })} />}
    <div className={`sharing-panel${paused ? " is-paused" : ""}`}>
      {mcp.data && !mcp.data.serverRunning && <p className="sharing-line is-down"><span className="sharing-icon" aria-hidden="true"><Unplug size={18} /></span><span><strong>Memoprism can't accept connections right now.</strong> Quit it and open it again.</span></p>}
      {mcp.data?.serverRunning && !paused && <p className="sharing-line"><span className="sharing-icon" aria-hidden="true"><Plug size={18} /></span><span>Memoprism is running and accepts connections from AI apps on this Mac.</span></p>}
      {paused && <p className="sharing-line is-paused"><span className="sharing-icon" aria-hidden="true"><CirclePause size={18} /></span><strong>Sharing is paused, so AI apps can't read or report anything.</strong></p>}
      <Toggle label="Pause all AI apps" detail="Nothing can be read or reported until you turn this off." checked={paused} disabled={busy} onChange={(next) => void run(() => api.setAgentSharingPaused(next))} />
      <p className="sharing-promise"><Share2 size={16} aria-hidden="true" /><span>{SHARING_COPY}</span></p>
    </div>
    <ResourceState {...mcp}>{(overview) => <section className="agents-connected" aria-label="Connected apps">
      {!overview.clients.length && <p className="agents-none"><span className="app-card-icon" aria-hidden="true"><Bot size={20} /></span>No AI apps connected yet.</p>}
      {groupClients(overview.clients).map(({ title, clients }) => <ClientGroup key={title ?? "all"} title={title}>{clients.map((client) => {
        const sharing = overview.clients.filter((other) => other.sharesKeyWith === client.id);
        const name = [client, ...sharing].map(clientDisplayLabel).join(" and ");
        return <ClientCard
          key={client.id}
          client={client}
          overview={overview}
          busy={busy}
          onSetUp={() => setWizard({ client })}
          onEdit={() => setGrantClient(client)}
          onRotate={() => void run(async () => setSetup([await api.rotateMcpClientToken(client.id)]))}
          onRevoke={() => void run(async () => offerUndo((await api.revokeMcpClient(client.id))?.undoId, `Revoked ${name}. ${sharing.length ? "They" : "It"} can no longer read anything.`, mcp.reload))}
          onRemove={() => void run(async () => offerUndo((await api.removeMcpClient(client.id))?.undoId, `Removed ${name} and ${sharing.length ? "their" : "its"} rules.${client.sharesKeyWith ? " It can ask to connect again while the key it used works. To block it, revoke it instead." : ""}`, mcp.reload))}
        />;
      })}</ClientGroup>)}
      {overview.clients.length > 0 && <p className="agents-note">“Asks you first” and “Asks each time” mean the app gets nothing until you answer. It also has to ask for more days than its rule covers.</p>}
    </section>}</ResourceState>
    <div className="copy-strip"><p>Using ChatGPT or another app that can't connect? Copy what you approved and paste it into your chat.</p><CopyProfile /></div>
    <AuditLog />
    {wizard && <ConnectWizard client={wizard.client} onClose={() => setWizard(undefined)} onCreated={(value) => { setSetup(value); setWizard(undefined); void mcp.reload(); }} />}
    {setup && <SetupSnippet setups={setup} onClose={() => setSetup(undefined)} />}
    {(grantClient || generalGrant) && <GrantEditor client={grantClient} onClose={() => { setGrantClient(undefined); setGeneralGrant(false); }} onSaved={() => void mcp.reload()} />}
  </div>;
}

/** Claude's connections under one heading when there are several, then the other apps. */
export function groupClients(clients: McpClient[]): { title?: string; clients: McpClient[] }[] {
  const claude = clients.filter((client) => isClaude(reportedClient(client.approvedName ?? client.reportedName)?.kind ?? client.kind));
  if (claude.length < 2) return clients.length ? [{ clients }] : [];
  const rest = clients.filter((client) => !claude.includes(client));
  return [{ title: "Claude", clients: claude }, ...(rest.length ? [{ title: "Other apps", clients: rest }] : [])];
}

function ClientGroup({ title, children }: { title?: string; children: ReactNode }) {
  const titleId = useId();
  if (!title) return <div className="agent-cards">{children}</div>;
  return <section className="agent-group" aria-labelledby={titleId}>
    <h2 id={titleId}>{title}</h2>
    <div className="agent-cards">{children}</div>
  </section>;
}

/** Requests nobody has answered yet, above everything else on the page. */
function WaitingRequests({ requests, clients, onSetUp }: { requests: McpRequest[]; clients: McpClient[]; onSetUp: (client: McpClient) => void }) {
  const waiting = requests.flatMap((request) => {
    const client = request.status === "pending" && clients.find((entry) => entry.id === request.clientId);
    return client ? [{ request, client }] : [];
  });
  if (!waiting.length) return null;
  return <section className="app-requests agent-requests" aria-labelledby="agent-requests-title">
    <h2 id="agent-requests-title">Waiting for your approval</h2>
    <ul>{waiting.map(({ request, client }) => {
      const name = clientDisplayLabel(client);
      return <li key={request.id}>
        <span className="app-request-icon" aria-hidden="true"><KeyRound size={17} /></span>
        <span className="app-request-what"><strong>{name}</strong> {requestSentence(request)}<small>Asked {relativeTime(request.createdAt)}</small></span>
        {/* An app without a key is set up first; it can't be approved before that. */}
        {client.tokenHint
          ? <Button variant="primary" size="sm" aria-label={`Review: ${name} ${requestSentence(request)}`} onClick={() => reviewRequest(request.id)}>Review</Button>
          : <Button variant="primary" size="sm" aria-label={`Set up ${name}`} onClick={() => onSetUp(client)}>Set up</Button>}
      </li>;
    })}</ul>
  </section>;
}

/** One connected app: where it stands, what it can read and over what range, whether it can report, and when it last asked. */
function ClientCard({ client, overview, busy, onSetUp, onEdit, onRotate, onRevoke, onRemove }: {
  client: McpClient; overview: McpOverview; busy: boolean;
  onSetUp: () => void; onEdit: () => void; onRotate: () => void; onRevoke: () => void; onRemove: () => void;
}) {
  const standing = connectionStatus(client, overview.pending);
  const status = standing === "approved" && overview.sharingPaused ? "paused" : standing;
  const { icon: StatusIcon, tone } = STATUS_LOOKS[status];
  const revoked = client.status === "revoked";
  const owner = overview.clients.find((other) => other.id === client.sharesKeyWith);
  const projects = overview.projects ?? [];
  const covered = client.projectAllowlist ? coveredProjects(client.projectAllowlist, projects) : [];
  const gone = client.projectAllowlist ? staleKeys(client.projectAllowlist, projects).length : 0;
  const access = (scope: McpScope) => scopeAccess(scope, client.grants, overview.globalGrants ?? []);
  // Rules only count once the user has approved the connection, and not while sharing is paused.
  const later = status === "approved" || revoked ? undefined
    : status === "paused" ? "It gets nothing while all AI apps are paused. After that:"
    : !client.tokenHint ? undefined : "It gets nothing until you approve the connection. After that:";
  return <article className={`app-card agent-card ${tone}`} aria-label={clientDisplayLabel(client)}>
    <header className="app-card-head">
      <span className="app-card-icon" aria-hidden="true"><Bot size={20} /></span>
      <div>
        <h2>{clientDisplayLabel(client)}</h2>
        <p className="app-card-state"><StatusIcon size={15} aria-hidden="true" /><span>{status}</span></p>
      </div>
    </header>
    <div className="agent-card-body">
      <p className="agent-identity">{client.reportedName ? `Connected as ${reportedClientName(client.reportedName)}` : `Set up for ${CLIENT_NAMES[client.kind]}`} · {client.lastSeenAt ? `Last access ${relativeTime(client.lastSeenAt)}` : "No access yet"}</p>
      {client.reportedName && reportedClientName(client.reportedName) !== client.reportedName && <p className="agent-identity">It calls itself {client.reportedName}</p>}
      {owner && <p className="agent-identity">Uses the key of {clientDisplayLabel(owner)}, with permissions of its own</p>}
      {revoked ? <p className="agent-card-note">It can't read or report anything. Revoking can't recall what was already sent.</p>
        : !client.tokenHint && client.status === "pending" ? <p className="agent-card-note">It gets nothing until you set it up and approve the connection.</p>
        : <>
          {later && <p className="agent-card-note">{later}</p>}
          <AccessList title="Can read" rows={(READ_OPTIONS.map(({ value }) => value) as McpScope[]).map((scope) => [scope, access(scope)])}>
            {client.projectAllowlist && <div><dt>Only some projects</dt><dd><ListChecks size={15} aria-hidden="true" /><span>{covered.length} selected{gone > 0 && <small>{gone} no longer a project</small>}{covered.length > 0 && <small>{covered.map((project) => project.name).join(", ")}</small>}</span></dd></div>}
          </AccessList>
          <AccessList title="Can write" rows={[[WRITE_SCOPE, access(WRITE_SCOPE)]]} help={<ReportHelp kind={client.kind} access={access(WRITE_SCOPE).access} />} />
        </>}
    </div>
    <footer>
      {!client.tokenHint && client.status === "pending" && <Button variant="primary" size="sm" onClick={onSetUp}>Set up this AI app</Button>}
      {!revoked && <Button variant="secondary" size="sm" onClick={onEdit}>Edit sharing</Button>}
      {client.tokenHint && !revoked && !client.sharesKeyWith && <Button variant="ghost" size="sm" disabled={busy} onClick={onRotate}>Make a new key</Button>}
      {!revoked && <Button variant="ghost" size="sm" className="is-danger" disabled={busy} onClick={onRevoke}>Revoke</Button>}
      <Button variant="ghost" size="sm" disabled={busy} onClick={onRemove}>Remove</Button>
    </footer>
  </article>;
}

/** Each kind of access with what happens when the app asks for it: a word, an icon and the range it covers. */
function AccessList({ title, rows, help, children }: { title: string; rows: [McpScope, ScopeAccess][]; help?: ReactNode; children?: ReactNode }) {
  const titleId = useId();
  return <div className="agent-access" role="group" aria-labelledby={titleId}>
    <h3 id={titleId}>{title}</h3>
    <dl>
      {rows.map(([scope, { access, grant, expired }]) => {
        const { icon: Icon, word } = ACCESS_LOOKS[access];
        const range = access === "allow" && grant?.maxRange && scope !== "profile" && scope !== "projects" ? `, last ${RANGE_LABELS[grant.maxRange].replace(/^1 /, "")}` : "";
        return <div key={scope} className={`is-${access}`}>
          <dt>{SCOPE_NAMES[scope]}{help}</dt>
          <dd><Icon size={15} aria-hidden="true" /><span>
            {word}{range}
            {access === "allow" && grant?.expiresAt && <small>until {shortTime(grant.expiresAt)}</small>}
            {access === "allow" && grant?.includeSearchQueries && scope !== "profile" && scope !== "projects" && scope !== WRITE_SCOPE && <small>with what you searched for</small>}
            {expired && <small>expired {shortTime(expired.expiresAt!)}</small>}
            {grant && !grant.clientId && <small>rule for all AI apps</small>}
          </span></dd>
        </div>;
      })}
      {children}
    </dl>
  </div>;
}

/** `listed`: the page shown already lists the waiting requests, each with its own Review button. */
export function McpApprovals({ listed = false }: { listed?: boolean }) {
  /** Requests closed without an answer: they wait behind a button instead of opening again. */
  const [deferred, setDeferred] = useState<string[]>([]);
  /** The request the user picked on the page. */
  const [picked, setPicked] = useState<string>();
  const { mcp } = useAppStatus();
  useEffect(() => {
    const review = (event: Event) => {
      const id = (event as CustomEvent<string>).detail;
      setPicked(id);
      setDeferred((ids) => ids.filter((other) => other !== id));
    };
    window.addEventListener(REVIEW_REQUEST_EVENT, review);
    return () => window.removeEventListener(REVIEW_REQUEST_EVENT, review);
  }, []);
  // Anonymous callers must first be bound to a fresh token in the wizard.
  const waiting = mcp.data?.pending.filter((entry) => entry.status === "pending" && mcp.data?.clients.some((client) => client.id === entry.clientId && client.tokenHint)) ?? [];
  const request = waiting.find((entry) => entry.id === picked) ?? waiting[0];
  const client = mcp.data?.clients.find((entry) => entry.id === request?.clientId);
  if (!request || !client?.tokenHint) return null;
  if (deferred.includes(request.id)) return listed ? null : <Button variant="primary" className="mcp-review-request" onClick={() => setDeferred(deferred.filter((id) => id !== request.id))}>Review request</Button>;
  return <ApprovalModal key={request.id} request={request} client={client} onClose={() => setDeferred([...deferred, request.id])} onDecided={() => void mcp.reload()} />;
}

export function ApprovalModal({ request, client, onDecided, onClose = () => undefined }: { request: McpRequest; client: McpClient; onDecided: () => void; onClose?: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const raw = request.kind !== "connect" && (request.kind === "raw" || request.scope === "raw_activity");
  const writes = request.kind !== "connect" && request.scope === "project_updates";
  const decide = async (decision: McpDecision) => {
    setBusy(true); setError("");
    try { await api.decideMcpRequest(request.id, decision); onDecided(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  const choices: [McpDecision, string][] = raw ? [["allow_hour", "Allow for 1 hour"], ["deny", "Deny"]]
    : request.kind === "connect" ? [["allow", "Allow connection"], ["deny", "Deny"]]
    : [["allow_once", "Allow once"], ["allow", "Always allow"], ["deny", "Deny"], ["always_deny", "Always deny"]];
  const name = clientDisplayLabel(client);
  const reported = reportedClientName(client.reportedName);
  const allowed = client.grants.filter((grant) => !grant.revokedAt && !isExpired(grant) && grant.mode === "allow");
  // Before it connects, what the user chose for it in setup is what it gets.
  const readsProfile = request.kind === "connect" ? allowed.some((grant) => grant.scope === "profile") : request.scope === "profile";
  return <Modal title={request.kind === "connect" ? `Connect ${name}?` : writes ? `Let ${name} report to Memoprism?` : `Share with ${name}?`} onClose={onClose}><div className="agent-dialog">
    <p className="agent-ask">{name} {requestSentence(request)}.</p>
    {reported !== name && <p className="status-detail">{reported ? `The app says it is ${reported}.` : "The app hasn't said what it is."}</p>}
    {request.kind === "connect" && <p>{allowed.length ? `You chose to let it use: ${allowed.map((grant) => SCOPE_NAMES[grant.scope]).join(", ")}.` : "It can't read anything yet. It asks you first."}</p>}
    {request.kind === "connect" && client.sharesKeyWith && <p>It uses a key you set up for another Claude connection. That one's permissions don't apply to it.</p>}
    {readsProfile && <SharedProfileList clientId={client.id} />}
    {raw && <p>This includes individual titles and web addresses. Access ends after 1 hour.</p>}
    {request.kind !== "connect" && request.scope === "recent_activity" && <p>{RECENT_ACTIVITY_COPY}</p>}
    <p className="agent-terms"><Share2 size={16} aria-hidden="true" /><span>{writes ? PROJECT_UPDATES_COPY : SHARING_COPY}</span></p>
    {error && <p className="error-message" role="alert">{error}</p>}
    <div className="modal-actions">{choices.map(([decision, label], index) => <Button key={decision} variant={index === 0 ? "primary" : "secondary"} disabled={busy} onClick={() => void decide(decision)}>{label}</Button>)}</div>
  </div></Modal>;
}

export function ConnectWizard({ client, onClose, onCreated }: { client?: McpClient; onClose: () => void; onCreated: (value: McpClientSetup[]) => void }) {
  // An anonymous caller is preset to the agent it reported, not its raw client id.
  const preset = reportedClient(client?.reportedName)?.kind ?? (client?.kind === "other" ? undefined : client?.kind);
  const [app, setApp] = useState<AppChoice>(preset === "codex" || preset === "cursor" ? preset : "claude");
  const [uses, setUses] = useState<McpClientKind[]>(preset && isClaude(preset) ? [preset] : []);
  const kinds: McpClientKind[] = app === "claude" ? CLAUDE_USES.map((use) => use.kind).filter((kind) => uses.includes(kind)) : [app];
  const [label, setLabel] = useState("");
  const [step, setStep] = useState(1);
  const [scopes, setScopes] = useState<McpScope[]>(["profile", "projects"]);
  const [range, setRange] = useState<McpRange>("30d");
  const [searchQueries, setSearchQueries] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  /** Kept when a second connection fails, so trying again doesn't make the first one twice. */
  const created = useRef<McpClientSetup[]>([]);
  const next = () => {
    setLabel(client && kinds[0] === preset ? clientDisplayLabel(client) : CLIENT_NAMES[kinds[0]]);
    setStep(2);
  };
  const create = async (event: FormEvent) => {
    event.preventDefault(); setBusy(true); setError("");
    const grants: McpGrantInput[] = scopes.map((scope) => ({ scope, mode: "allow", maxRange: ["recent_activity", "search"].includes(scope) ? range : undefined, includeSearchQueries: searchQueries }));
    // The app that already asked becomes the connection of its kind, else the first one.
    const asked = preset && kinds.includes(preset) ? preset : kinds[0];
    try {
      for (const kind of kinds.slice(created.current.length)) {
        created.current.push(await api.createMcpClient(kind, kinds.length > 1 ? CLIENT_NAMES[kind] : label.trim(), grants, kind === asked ? client?.id : undefined));
      }
      onCreated(created.current);
    }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  // What was already made still needs its key, which is shown only once.
  const close = () => (created.current.length ? onCreated(created.current) : onClose());
  return <Modal title="Connect an AI app" onClose={close}><div className="agent-dialog">
    {step === 1 ? <div className="stack-form">
      <Select label="AI app" options={APP_OPTIONS} value={app} onChange={(value) => setApp(value as AppChoice)} />
      {app === "claude" && <fieldset className="check-group"><legend>Where do you use Claude?</legend>
        {CLAUDE_USES.map(({ kind, label: name, description }) => <Checkbox key={kind} label={name} description={description} checked={uses.includes(kind)} onChange={(event) => setUses(event.target.checked ? [...uses, kind] : uses.filter((value) => value !== kind))} />)}
      </fieldset>}
      <Button variant="primary" disabled={!kinds.length} onClick={next}>Continue</Button>
    </div> : <form className="stack-form" onSubmit={(event) => void create(event)}>
      {kinds.length > 1
        ? <p>This sets up {kinds.map((kind) => CLIENT_NAMES[kind]).join(" and ")} as two connections. Both start with what you choose here, and you can change each one later.</p>
        : <TextField label="Name" value={label} required maxLength={80} onChange={(event) => setLabel(event.target.value)} />}
      <fieldset className="check-group"><legend>What {kinds.length > 1 ? "both" : "it"} can read</legend>{WIZARD_SCOPES.map((scope) => <Checkbox key={scope} label={SCOPE_NAMES[scope]} checked={scopes.includes(scope)} onChange={(event) => setScopes(event.target.checked ? [...scopes, scope] : scopes.filter((value) => value !== scope))} />)}</fieldset>
      <p className="agent-hint">{PROFILE_COPY}</p>
      <Select label="How far back" options={RANGE_OPTIONS} value={range} onChange={(value) => setRange(value as McpRange)} />
      <Checkbox label="Include what you searched for" checked={searchQueries} onChange={(event) => setSearchQueries(event.target.checked)} />
      <p className="agent-terms"><Share2 size={16} aria-hidden="true" /><span>{SHARING_COPY}</span></p>
      {error && <p className="error-message" role="alert">{error}</p>}
      <Button type="submit" variant="primary" disabled={busy || (kinds.length === 1 && !label.trim())}>{kinds.length > 1 ? "Create connections" : "Create connection"}</Button>
    </form>}
  </div></Modal>;
}

/** How to finish setting up what was just created: one part for each connection. */
export function SetupSnippet({ setups, onClose }: { setups: McpClientSetup[]; onClose: () => void }) {
  const { mcp } = useAppStatus();
  const [only] = setups;
  const several = setups.length > 1;
  return <Modal title={`Connect ${several ? "Claude" : clientDisplayLabel(only.client)}`} onClose={onClose} wide><div className="agent-dialog">
    {only.undoId && <KeepOldToken undoId={only.undoId} onUndone={() => { void mcp.reload(); onClose(); }} />}
    {several ? setups.map((setup) => <SetupPart key={setup.client.id} setup={setup} titled />) : <SetupPart setup={only} />}
    <Button variant={setups.some((setup) => setup.client.kind === "claude_desktop") ? "secondary" : "primary"} onClick={onClose}>Done</Button>
  </div></Modal>;
}

function SetupPart({ setup, titled = false }: { setup: McpClientSetup; titled?: boolean }) {
  const { mcp } = useAppStatus();
  const titleId = useId();
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState("");
  const snippet = setup.snippets[setup.client.kind] ?? setup.snippets.claude_desktop;
  const destination = {
    claude_desktop: "Add this entry to ~/Library/Application Support/Claude/claude_desktop_config.json, then quit the Claude app and open it again.",
    claude_code: "Run this command in your terminal, then restart Claude Code. It works in the terminal, in editors and in the Claude app's Code tab.",
    cursor: "Add this entry to ~/.cursor/mcp.json, then enable Memoprism in Cursor’s MCP settings.",
    codex: "Add this entry to ~/.codex/config.toml, then restart your Codex session.",
    other: "Add this to your AI app’s MCP settings.",
  }[setup.client.kind];
  const client = mcp.data?.clients.find((row) => row.id === setup.client.id);
  const name = clientDisplayLabel(setup.client);
  const copy = async () => {
    try { await navigator.clipboard.writeText(snippet); setCopied(true); }
    catch (cause) { setError(errorMessage(cause)); }
  };
  const byHand = <div className="agent-by-hand">
    <p>{destination}</p>
    <p className="agent-terms"><KeyRound size={16} aria-hidden="true" /><span>This includes a private key that is shown only once. Keep it to yourself.</span></p>
    <pre className="mcp-snippet">{snippet}</pre>
    <Button variant="secondary" onClick={() => void copy()}>{copied ? "Copied" : "Copy setup text"}</Button>
    {error && <p className="error-message" role="alert">{error}</p>}
  </div>;
  return <section className="agent-setup" aria-labelledby={titled ? titleId : undefined}>
    {titled && <h3 id={titleId}>{name}</h3>}
    {setup.client.kind === "claude_desktop"
      ? <><AddToClaude setup={setup} /><details className="fact-why"><summary>Set it up by hand instead</summary>{byHand}</details></>
      : byHand}
    <p className={`agent-connection${client?.status === "approved" ? " is-active" : ""}`} role="status" aria-label={titled ? `${name} connection` : "Connection"}>{client?.status === "approved" ? <CircleCheck size={16} aria-hidden="true" /> : <Hourglass size={16} aria-hidden="true" />}{client?.status === "approved" ? "Connected and approved" : "Waiting for first connection…"}</p>
  </section>;
}

/** Puts the connection into the Claude app's settings on one press, so nobody edits a hidden file. */
function AddToClaude({ setup }: { setup: McpClientSetup }) {
  const [state, setState] = useState<"idle" | "busy" | "added">("idle");
  const [error, setError] = useState("");
  const add = async () => {
    setState("busy"); setError("");
    try { await api.connectClaudeDesktop(setup.client.id, setup.token); setState("added"); }
    catch (cause) { setError(errorMessage(cause)); setState("idle"); }
  };
  return <div className="connect-now">
    {state === "added"
      ? <p role="status">Added. Quit the Claude app and open it again. When it first connects, Memoprism asks you before it can read anything.</p>
      : <>
        <p>Memoprism adds itself to the Claude app's settings. Your other connections stay as they are, and a copy of the old settings is kept.</p>
        <Button variant="primary" disabled={state === "busy"} onClick={() => void add()}>Add to Claude</Button>
      </>}
    {error && <p className="error-message" role="alert">{error}</p>}
  </div>;
}

/** The earlier token stopped working when this one was made; for a short time it can come back. */
function KeepOldToken({ undoId, onUndone }: { undoId: string; onUndone: () => void }) {
  const [shown, setShown] = useState(true);
  const [error, setError] = useState("");
  useEffect(() => {
    const timer = window.setTimeout(() => setShown(false), KEEP_TOKEN_MS);
    return () => window.clearTimeout(timer);
  }, []);
  if (!shown) return null;
  return <div className="notice info undo-inline" role="status">
    <span>{error || "The earlier key stopped working. Pressed this by mistake?"}</span>
    {!error && <Button size="sm" variant="secondary" onClick={() => void undo({ undoId, onUndone }).catch((cause) => setError(errorMessage(cause)))}>Undo and keep the earlier one</Button>}
  </div>;
}

function GrantEditor({ client, onClose, onSaved }: { client?: McpClient; onClose: () => void; onSaved: () => void }) {
  const { mcp } = useAppStatus();
  const rules = (client?.grants ?? mcp.data?.globalGrants ?? []).filter((grant) => !grant.revokedAt);
  const [scope, setScope] = useState<McpScope>("profile");
  const [mode, setMode] = useState<McpGrantInput["mode"]>("ask");
  const [range, setRange] = useState<McpRange>("7d");
  const [queries, setQueries] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const raw = scope === "raw_activity";
  // Agent reports are allowed only for one agent; a rule for all agents can only deny them.
  const writes = scope === WRITE_SCOPE;
  const modes = (["allow", "ask", "deny"] as const).filter((value) => !((raw || writes) && !client && value === "allow") && !(writes && !client && value === "ask"));
  const chosen = modes.includes(mode) ? mode : modes[0];
  const save = async (event: FormEvent) => {
    event.preventDefault(); setBusy(true); setError("");
    try {
      await api.setMcpGrant(client?.id, { scope, mode: chosen, maxRange: ["profile", "projects", "project_updates"].includes(scope) ? undefined : raw ? "1h" : range, includeSearchQueries: writes ? false : queries, expiresAt: raw && chosen === "allow" ? Math.floor(Date.now() / 1000) + 3600 : undefined });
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
  return <Modal title={client ? `Sharing with ${clientDisplayLabel(client)}` : "Rules for all AI apps"} onClose={onClose}><div className="agent-dialog">
    {client && <ProjectAccess client={client} projects={mcp.data?.projects ?? []} onSaved={() => { onSaved(); onClose(); }} />}
    {rules.length > 0 && <div className="agent-rules"><h3>Rules</h3>{rules.map((grant) => <p key={grant.id}>{grantText(grant)} <Button variant="ghost" size="sm" disabled={busy} onClick={() => void revoke(grant.id)}>Remove rule</Button></p>)}</div>}
    <form className="stack-form" onSubmit={(event) => void save(event)}>
      <h3>Add or change a rule</h3>
      <Select label="Kind of access" options={ACCESS_OPTIONS} value={writes ? "write" : "read"} onChange={(value) => setScope(value === "write" ? WRITE_SCOPE : "profile")} />
      {writes ? <p>What it can write: {SCOPE_NAMES[WRITE_SCOPE]}</p> : <Select label="What it can read" options={READ_OPTIONS} value={scope} onChange={(value) => setScope(value as McpScope)} />}
      <Select label="Permission" options={modes.map((value) => ({ value, label: value === "ask" ? "Ask each time" : value === "allow" ? raw ? "Allow for 1 hour" : "Allow" : "Always deny" }))} value={chosen} onChange={(value) => setMode(value as McpGrantInput["mode"])} />
      {!raw && ["recent_activity", "search"].includes(scope) && <Select label="How far back" options={RANGE_OPTIONS} value={range} onChange={(value) => setRange(value as McpRange)} />}
      {!writes && <Checkbox label="Include what you searched for" checked={queries} onChange={(event) => setQueries(event.target.checked)} />}
      {raw && <p className="agent-hint">This ends by itself after 1 hour.</p>}
      {writes && <p className="agent-hint">{PROJECT_UPDATES_COPY}{client ? "" : " Allow it for one AI app from that AI app’s sharing settings."}</p>}
      {error && <p className="error-message" role="alert">{error}</p>}
      <Button type="submit" variant="primary" disabled={busy || (raw && !client && chosen === "allow")}>Save rule</Button>
    </form>
  </div></Modal>;
}

/** Per-agent project allowlist: all projects (the default) or only those checked. */
function ProjectAccess({ client, projects, onSaved }: { client: McpClient; projects: McpProjectChoice[]; onSaved: () => void }) {
  const allowlist = client.projectAllowlist ?? null;
  const stale = allowlist ? staleKeys(allowlist, projects) : [];
  const [mode, setMode] = useState<"all" | "selected">(allowlist ? "selected" : "all");
  const [selected, setSelected] = useState<string[]>(() => allowlist ? coveredProjects(allowlist, projects).map((project) => project.key) : []);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const save = async () => {
    setBusy(true); setError("");
    try { await api.setMcpProjectAllowlist(client.id, mode === "all" ? null : selected); onSaved(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  return <section className="stack-form agent-projects" aria-label="Project access">
    <Select label="Projects this AI app can see" options={[{ value: "all", label: "All projects" }, { value: "selected", label: "Only selected projects…" }]} value={mode} onChange={(value) => setMode(value as "all" | "selected")} />
    {mode === "selected" && <fieldset className="check-group"><legend>Projects</legend>{projects.length ? projects.map((project) => <Checkbox key={project.key} label={project.name} checked={selected.includes(project.key)} onChange={(event) => setSelected(event.target.checked ? [...selected, project.key] : selected.filter((key) => key !== project.key))} />) : <p>No projects yet. This AI app will see none until you select some.</p>}</fieldset>}
    {mode === "selected" && stale.length > 0 && <p className="agent-hint">No longer a project, so not shared: {stale.join(", ")}. Saving removes {stale.length === 1 ? "it" : "them"}.</p>}
    <p className="agent-hint">{PROJECT_ACCESS_COPY}</p>
    {error && <p className="error-message" role="alert">{error}</p>}
    <Button variant="secondary" disabled={busy} onClick={() => void save()}>Save project access</Button>
  </section>;
}

/** What the log counts, as one and as several. */
const KIND_WORDS: Record<string, [string, string]> = {
  facts: ["fact about you", "facts about you"], decisions: ["decision", "decisions"], notes: ["note", "notes"], memories: ["fact or note", "facts or notes"],
  projects: ["project", "projects"], workflows: ["workflow", "workflows"], goals: ["goal", "goals"], apps: ["app", "apps"], sites: ["site", "sites"], editors: ["code editor", "code editors"],
  searchQueries: ["search you made", "searches you made"], events: ["page or app visit, with title and address", "page and app visits, with titles and addresses"], openItems: ["pending item", "pending items"],
  recentProgress: ["progress entry", "progress entries"], resources: ["file or page label", "file and page labels"], sharedResources: ["resource you share", "resources you share"],
  uncertainties: ["uncertainty", "uncertainties"], matches: ["match for its task", "matches for its task"], about: ["project description", "project descriptions"],
  instructions: ["set of project instructions", "sets of project instructions"], objective: ["objective", "objectives"], lastSession: ["last session summary", "last session summaries"],
  projectName: ["project name", "project names"], earlierNames: ["earlier project name", "earlier project names"], otherProjects: ["other project's name", "other projects' names"],
  currentWork: ["summary of current work", "summaries of current work"], narrative: ["summary of a work session", "summaries of work sessions"], sessions: ["work session headline", "work session headlines"],
  newItems: ["new item", "new items"], resolvedItems: ["resolved item", "resolved items"], replacedItems: ["replaced item", "replaced items"],
  activityTotals: ["activity total", "activity totals"], savedTotals: ["count of facts and notes", "counts of facts and notes"], other: ["other detail", "other details"],
  aboutSuggestions: ["description suggested", "descriptions suggested"],
  created: ["entry added", "entries added"], merged: ["entry updated", "entries updated"], resolved: ["entry resolved", "entries resolved"],
};
const kindText = ([kind, count]: [string, number]) => `${count} ${KIND_WORDS[kind]?.[count === 1 ? 0 : 1] ?? kind}`;
const NO_CONTENT_TOOLS = new Set(["hello", "get_capabilities", "project_access"]);
/** An answer logged before Memoprism kept what kinds of things it held. */
const lacksDetail = (row: McpAuditEntry) => row.decision === "allowed" && !row.details && !NO_CONTENT_TOOLS.has(row.tool);

/** What one request got, from what the log holds. */
function auditResult(row: McpAuditEntry): string {
  if (row.tool === "project_access") return row.reason === "user_allowed_all_projects" ? "All projects" : `${row.itemCount} ${row.itemCount === 1 ? "project" : "projects"} selected`;
  if (row.decision !== "allowed" || NO_CONTENT_TOOLS.has(row.tool)) return "Nothing about you";
  if (!row.details) return `${row.itemCount} ${row.itemCount === 1 ? "item" : "items"}, kind not recorded`;
  const kinds = Object.entries(row.details.kinds);
  if (kinds.length) return kinds.map(kindText).join(", ");
  if (row.tool === "report_project_update") return "Changed nothing";
  return row.bytes > 0 ? "No entries, only details about the answer" : "Nothing matched";
}

function AuditResult({ row }: { row: McpAuditEntry }) {
  const projects = [...(row.projectNames ?? []), ...(row.projectsGone ? [`${row.projectsGone} no longer in Memoprism`] : [])];
  return <>
    {auditResult(row)}
    {projects.length > 0 && <small>{projects.length === 1 ? "Project" : "Projects"}: {projects.join(", ")}</small>}
    {row.queryPreview && <small>Its search: “{row.queryPreview}”</small>}
    {row.bytes > 0 && <small>{row.bytes < 1024 ? `${row.bytes} bytes` : `${(row.bytes / 1024).toFixed(1)} KB`} sent</small>}
  </>;
}

/** An audit row as it is stored: a one-time approval is recorded by its request, a standing rule by its grant. */
type AuditRow = McpAuditEntry & { requestId?: string | null; grantId?: string | null };
const DECISION_ICONS: Record<string, LucideIcon> = { allowed: CircleCheck, once: TicketCheck, denied: Ban, pending: Clock, error: TriangleAlert, unavailable: CircleSlash };

/** One request: the decision, who asked, what for, what it got and when. Explicit roles keep it a table while it reflows. */
function AuditEntry({ row }: { row: AuditRow }) {
  const decision = row.decision === "allowed" && row.requestId && !row.grantId ? "once" : row.decision;
  const Icon = DECISION_ICONS[decision] ?? CircleSlash;
  return <tr role="row" className={`is-${decision}`}>
    <td role="cell" className="log-decision"><span className="log-icon" aria-hidden="true"><Icon size={16} /></span><span><strong>{decision === "once" ? "Allowed once" : DECISION_WORDS[row.decision] ?? row.decision}</strong>{row.reason && <small>{row.reason.replace(/_/g, " ")}</small>}</span></td>
    <td role="cell" className="log-app">{clientDisplayLabel({ label: row.clientLabel, reportedName: row.reportedName })}</td>
    <td role="cell" className="log-asked"><strong>{TOOL_WORDS[row.tool] ?? row.tool}</strong><small>From: {row.scope ? SCOPE_NAMES[row.scope] : "Connection"}{row.range ? `, last ${RANGE_LABELS[row.range]}` : ""}</small></td>
    <td role="cell" className="log-got"><AuditResult row={row} /></td>
    <td role="cell" className="log-time"><time dateTime={new Date(row.at * 1000).toISOString()} title={new Date(row.at * 1000).toLocaleString()}>{shortTime(row.at)}</time></td>
  </tr>;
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
  const client = mcp.data?.clients.find((entry) => entry.id === filter.clientId);
  const period = `in the last ${RANGE_LABELS[filter.range]}`;
  const chosen = [filter.clientId && (client ? clientDisplayLabel(client) : "this AI app"), filter.decision && `“${DECISION_WORDS[filter.decision]}”`, filter.tool && `“${TOOL_WORDS[filter.tool]}”`].filter(Boolean);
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
  return <section className="agent-log" aria-label="What AI apps asked for">
    <div className="agent-log-head">
      <h2>What AI apps asked for</h2>
      <div>
        <Button variant="ghost" size="sm" icon={<Download size={14} />} onClick={() => void exportLog("csv")}>Export CSV</Button>
        <Button variant="ghost" size="sm" icon={<Download size={14} />} onClick={() => void exportLog("json")}>Export JSON</Button>
      </div>
    </div>
    <div className="agent-log-filters">
      <Select size="sm" label="AI app" options={[{ value: "", label: "All AI apps" }, ...(mcp.data?.clients.map((client) => ({ value: client.id, label: clientDisplayLabel(client) })) ?? [])]} value={filter.clientId ?? ""} onChange={(value) => change({ clientId: value || undefined })} />
      <Select size="sm" label="Decision" options={DECISION_FILTERS} value={filter.decision ?? ""} onChange={(value) => change({ decision: value || undefined })} />
      <Select size="sm" label="Asked for" options={TOOL_FILTERS} value={filter.tool ?? ""} onChange={(value) => change({ tool: value || undefined })} />
      <Select size="sm" label="Date" options={AUDIT_RANGES} value={filter.range} onChange={(value) => change({ range: value as McpAuditFilter["range"] })} />
    </div>
    {error && <p className="error-message" role="alert">{error}</p>}{notice && <p className="agent-log-notice" role="status">{notice}</p>}
    <ResourceState {...audit}>{() => rows.length ? <>
      <table role="table" className="log"><thead role="rowgroup"><tr role="row">{["Decision", "AI app", "Asked for", "What it got", "Time"].map((name) => <th key={name} role="columnheader" scope="col">{name}</th>)}</tr></thead><tbody role="rowgroup">{rows.map((row) => <AuditEntry key={row.id} row={row} />)}</tbody></table>
      {rows.some(lacksDetail) && <p className="agents-note">Older entries say less. Memoprism now also records what kinds of things an app got and which projects. It never records the answer itself.</p>}
    </> : chosen.length ? <p className="agent-log-empty">No requests match {chosen.join(", ")} {period}. There may be others. <Button variant="secondary" size="sm" onClick={() => change({ clientId: undefined, decision: undefined, tool: undefined })}>Clear filters</Button></p>
      : <p className="agent-log-empty">No AI app asked for anything {period}.</p>}</ResourceState>
    {rows.length >= 200 && !exhausted && <Button variant="secondary" disabled={busy} onClick={() => void more()}>Load more</Button>}
  </section>;
}
