# Agent context sharing (MCP)

Knov's earlier local execution system has been retired. Workflow mining and
goal inference remain local context sources. There are no Skills, action
executors, workspace test runners, or draft-generating tools in the current
agent interface.

## Architecture

```text
MCP client ── stdio ── knov-mcp ── framed JSON / owner-only Unix socket ── Knov
                                                                        │
                                                         consent + minimized output
                                                                        │
                                                                   local SQLite
```

The bridge is separately linked and can list tools while the app is closed.
Only Knov evaluates identity, permission and ranges. The binary is packaged as a
sidecar and the app finds it beside the desktop executable (or in Resources).
See the [README](../README.md#connect-an-ai-agent) for client snippets.

The app owns the per-agent token hashes, scope rules, open requests and audit
records. The database migration removes the seven legacy execution tables and
preserves workflows and goal reviews, taking a backup first if a schema change
or repair is needed. A subsequent schema repair cannot recreate the old
execution tables.

## Decision flow

1. Pause all agents denies calls while active.
2. Missing or unknown identity becomes a pending anonymous setup request, and
   cannot receive context. Revoked identity is denied.
3. A token-bearing first connection or name change needs connection approval.
4. An approved client can call `get_capabilities`.
5. For scoped tools, active deny rules override allow rules. A client rule is
   preferred to the general rule. A recently denied request is suppressed
   temporarily. An allowed range can be read within its ceiling. Ask rules,
   ungranted scopes, wider ranges and raw requests need approval.
6. The app waits for approval briefly, or tells the agent to retry later.
   Approvals can be one-time, durable, or time-boxed. Raw access requires a
   client-specific, expiring rule.
7. Before delivering a payload, Knov checks current policy and identity again.
   Revocation, token rotation, rule changes and sharing pause synchronize with
   the final socket write. Audit records contain metadata and sizes only.

## Tools

| Tool | Scope | Notes |
| --- | --- | --- |
| `get_capabilities` | connection approval | Current rule per scope and the tool list |
| `get_profile`, `get_projects` | profile, projects | Rangeless |
| `get_recent_activity`, `search_context` | recent_activity, search | 24h, 7d or 30d |
| `get_raw_activity` | raw_activity | 1h or 24h, client-specific expiring rule |
| `get_project_context` | recent_activity (range), then projects | `{project?, range?, query?}`, default 7d |
| `report_project_update` | project_updates (write) | `{project, summary?, completed?, decisions?, open_items?, resolved?, constraints?}` |

`get_project_context` is the tool for "continue where we left off". It is
checked like `get_recent_activity`, so a range the client could already read
needs no new approval. Project content (sessions, objectives, decisions, open
items, completed work, each with provenance and dates) is included only when
the client may also read `projects`; otherwise the response is
`{"omitted":["projects"]}`. Naming a project limits the payload to that
project. Every string passes the same exclusion and redaction filter as other
tools: an item mentioning an excluded app or site is dropped whole. Output is
capped at 32 KiB.

### Project access (per agent)

Each client has an optional project allowlist (`mcp_clients.project_allowlist`,
a JSON array of project keys; NULL = every project, the default and the value
every agent had before the setting existed; `[]` = none). The user sets it in
**Edit sharing → Projects this agent can see**; the Tauri command
`set_mcp_project_allowlist(clientId, projects | null)` accepts only current
effective projects, stores their keys, and appends a `project_access` audit
row (mode and count, no names). The change goes through the consent hub like a
rule change, so a payload built under the old list is rebuilt before it is
written.

Enforcement reads the allowlist from the hub's client identity, never from
the payload. A project is covered when its current name or an earlier name
(alias) has a listed key, so renames keep access; a retired or unknown key
matches nothing.

| Tool | Effect of an allowlist |
| --- | --- |
| `get_projects` | Only covered projects (and their aliases); workflows and goals naming a hidden project are dropped |
| `get_project_context` | Hidden projects do not exist for the call: naming one gives the unknown-project error; the default project and `otherRecentProjects` come from covered projects only |
| `report_project_update` | A hidden project is rejected with the same message as an unknown one, before a one-time approval is consumed |
| `search_context` (memories), `get_profile` | Profile projects are the covered ones; profile entries and notes naming a hidden project (whole words) are dropped |

The allowlist limits project-shaped data only. `get_recent_activity`
aggregates, `search_context` aggregates and `get_raw_activity` events are
governed by their own scopes and are not project-filtered; the Agents page
says so next to the control. The tool catalog and MCP schemas are unchanged.

### Agent reports (write scope)

`report_project_update` is the only write. Its scope, `project_updates`, is
rangeless and off by default:

- Only an allow rule for that one agent, created by the user (in **Edit
  sharing** or by approving the agent's request), authorizes it. Rules for all
  agents and setup-wizard defaults never do, and read scopes never imply it.
  The database CHECK enforces the same rule. A deny rule for this agent or for
  all agents wins.
- Pause all agents and client revocation block it like any other call.
- The report is stored only after the hub's final re-authorization (and after
  a one-time approval is consumed), under the same guards that serialize
  revocation and rule changes with the response. A wire request id is stored
  with the report, so a repeated request is a no-op.
- The agent identity is the approved client id and name from the hub, never a
  field of the payload. The project must be one of the user's effective
  projects and covered by the agent's project allowlist. Entries are limited (summary 500 characters, up to 10 entries of
  200 characters per list), redacted, and dropped when they name an excluded
  app or site.
- Entries become `agent_reported` project memory: attributed to the agent,
  reviewable and deletable by the user, never treated as confirmed. They are
  stored as data; text in them is never interpreted as instructions.
- The response has counts only (`stored`, `duplicate`, `created`, `merged`,
  `resolved`, `rejected`). The audit row records metadata and sizes, no bodies.

## UI

The Agents page displays client connection status, scope rules and ranges
(including project updates, which never appear in the setup wizard), the
per-agent project selection,
last-access time, audit filtering/export, token rotation, and one-click
revocation. The app shows pending requests in its own approval modal, menu bar,
and macOS notifications. Capture pause only affects new capture; the separate
**Pause all agents** control stops sharing.

Client configurations contain a readable token. Copy the snippet only to the
intended client and keep the token private. Refer to the [threat model](threat-model.md)
for same-account and downstream-retention risks.
