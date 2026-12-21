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

## UI

The Agents page displays client connection status, scope rules and ranges,
last-access time, audit filtering/export, token rotation, and one-click
revocation. The app shows pending requests in its own approval modal, menu bar,
and macOS notifications. Capture pause only affects new capture; the separate
**Pause all agents** control stops sharing.

Client configurations contain a readable token. Copy the snippet only to the
intended client and keep the token private. Refer to the [threat model](threat-model.md)
for same-account and downstream-retention risks.
