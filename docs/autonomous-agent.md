# Agent context sharing (MCP)

Memoprism's earlier local execution system has been retired. Workflow mining and
goal inference remain local context sources. There are no Skills, action
executors, workspace test runners, or draft-generating tools in the current
agent interface.

## Architecture

```text
MCP client ── stdio ── memoprism-mcp ── framed JSON / owner-only Unix socket ── Memoprism
                                                                        │
                                                         consent + minimized output
                                                                        │
                                                                   local SQLite
```

The bridge is separately linked and can list tools while the app is closed.
Only Memoprism evaluates identity, permission and ranges. The binary is packaged as a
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
7. Before delivering a payload, Memoprism checks current policy and identity again.
   Revocation, token rotation, rule changes and sharing pause synchronize with
   the final socket write. Audit records contain metadata and sizes only.

## Tools

| Tool | Scope | Notes |
| --- | --- | --- |
| `get_capabilities` | connection approval | Current rule per scope and the tool list |
| `get_profile` | profile | `{query?}`, rangeless; only what matches the query |
| `get_projects` | projects | Rangeless |
| `get_recent_activity`, `search_context` | recent_activity, search | 24h, 7d or 30d |
| `get_raw_activity` | raw_activity | 1h or 24h, client-specific expiring rule |
| `get_project_context` | recent_activity (range), then projects | `{project?, range?, query?}`, default 7d |
| `report_project_update` | project_updates (write) | `{project, summary?, completed?, decisions?, open_items?, resolved?, constraints?, about_suggestion?}` |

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
matches nothing. Such a stale key is also deleted from every agent's list
(`mcp_prune_project_allowlists`) when the Agents overview loads (including
after each save) and when a restricted agent's call finds one, so a later
project that reuses the name is not shared without the user selecting it
again. Pruning only removes keys that grant nothing, so it is not audited.
The AI apps page shows any stale key it still receives as "no longer a
project" instead of counting it.

"Hidden" below means every project name Memoprism knows that the allowlist does
not cover: hidden, retired, suppressed and renamed-away projects, names in
typed project corrections, and names stored in work sessions, project memory,
agent reports and every saved profile version (so a project the model dropped
still counts). Matching is by whole words after folding: Latin diacritics and
full-width forms removed, lowercase, split at punctuation, camelCase and
letter–digit boundaries ("PayrollExport", "Payroll2026"), with a trailing
"s"/"es" allowed ("Payrolls"); CJK names match anywhere in the text. Data
scoped to a shared project (its context and its activity) keeps a hidden name
that is part of the shared project's own name ("Memoprism" inside "Memoprism app"),
because the two cannot be told apart.

| Tool | Effect of an allowlist |
| --- | --- |
| `get_projects` | Only covered projects (and their aliases); only workflows and goals whose thread is a covered project, and none naming a hidden project |
| `get_project_context` | Hidden projects do not exist for the call: naming one gives the unknown-project error; the default project and `otherRecentProjects` come from covered projects only |
| `report_project_update` | A hidden project is rejected with the same message as an unknown one, before a one-time approval is consumed |
| `get_recent_activity`, `search_context`, `get_raw_activity` | Only events that work sessions attribute to a covered project (direct or contextual, as for project context) and to no other project's session; unassigned activity is excluded; an event whose app, title, URL or search query names a hidden project is dropped. Aggregates, matches and search memories are computed from what is left |
| `get_profile`, `search_context` (memories) | Approved facts, decisions and notes naming a hidden project in any field are dropped |

`get_profile` returns `facts` (text, category and confirmation date), `decisions`
(choice, confirmation date, and `reason` and `ruledOut` when the user gave them),
`notes` and `selection`: only what the user approved or wrote, for every agent.

- With `query` (2 to 200 characters), up to 10 entries that match it, best first.
- Without one, or with one that names no topic ("what do you know about me"), up
  to 10 confirmed preferences and 10 notes. These can apply to any answer.
- `selection` says which of the two it was (`basis`: `query` or `general`), how
  many entries were left out (`notShown`) and what to do next. The general
  answer adds counts by kind (`confirmedByKind`), never the text left out.

A decision the user has changed is never returned. It no longer
returns `summary`, `interests`, `skills`, `patterns` or `preferences`. The
`search_context` memories follow the same rule and no longer include project
names; use the project tools for those. The scope checks are unchanged: `get_project_context` is still
approved as `recent_activity`, and the approval dialog names it "project
context" and says that recent activity also covers activity summaries. With
an allowlist that grant reveals only the covered projects' activity. Agents
without an allowlist are not filtered by project.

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
- Reports are refused while capture is paused, while collection is off, and
  during an excluded time window. The hub checks before a one-time approval
  is consumed and again when storing. The agent gets the same error as for
  any rejected report, so it learns nothing about the user's schedule.
- Limits per agent and project: 50 reports in 24 hours, 200 items created in
  24 hours (`daily_item_limit`; items later superseded or resolved still
  count), and 200 active agent-reported items per project
  (`project_item_limit`). A report past the 50-report limit, or arriving when
  either item limit is already reached, is refused. Nothing is stored and the
  response is `{stored: false, duplicate: false, refused, message}`, where
  `refused` is `daily_report_limit`, `daily_item_limit` or
  `project_item_limit`.
- Entries count against the item limits as they are stored, so one report
  never passes them. Entries past a limit are left out but the report itself
  is stored.
- A stored report's response has counts only (`stored`, `duplicate`,
  `created`, `merged`, `resolved`, `rejected`). If entries were left out it
  also has `truncated` (how many), `limit` (`project_item_limit` or
  `daily_item_limit`) and a `message` for the agent. The audit row records
  metadata and sizes, no bodies.

#### Suggested descriptions

`about_suggestion` (Markdown, 1 to 2,000 characters) suggests text for the
project's user-authored `about`. It can be sent alone or with a report and
passes every check above. `objective` and `instructions` cannot be suggested.

- It is a draft. Only the user's own project page shows it, and no agent, model
  prompt or brief receives it. Accepting it, edited or not, saves it as the
  user's `about`. The page shows the draft as plain source text, so links and
  HTML comments in it are readable before it is accepted.
- Invisible characters (tags, zero-width, bidi controls, private use and the
  like) are removed before the text is filtered and stored, and again when it is
  shown. Joiners and emoji selectors stay only where they change what is seen.
- The response adds `aboutSuggestion`: `waiting_for_review` or `not_stored`.
  `not_stored` gives no reason. It covers text that matches the current
  `about`, names an excluded app or site, contains a secret, or was turned down
  before, and updates refused by a limit.
- Each agent has at most one waiting suggestion per project; a newer one
  replaces it under a new id. After **Dismiss** the agent cannot suggest for
  that project for 30 days, and never the same text again.
- An update with only a suggestion creates no report and no memory items. It
  counts against the 50 reports in 24 hours, and its request id makes a repeat
  a no-op that gets the first answer again. For this, an empty `agent_project_reports` row with the status
  `deleted` is kept, which no list shows.
- `get_project_context` asks for one: when the project has no `about`, `data`
  holds `aboutRequest`, a fixed note from Memoprism. It is there only when this
  agent has an allow rule for `project_updates`, capture is not paused, no
  agent's suggestion is waiting, and the user dismissed none of this agent's in
  the last 30 days. It is dropped first when the answer is over its size cap.
- The audit row counts a stored suggestion as `aboutSuggestions`, without its
  text.

## UI

The AI apps page displays client connection status, scope rules and ranges
(including project updates, which never appear in the setup wizard), the
per-agent project selection,
last-access time, audit filtering/export, token rotation, and one-click
revocation. The app shows pending requests in its own approval modal, menu bar,
and macOS notifications. Capture pause only affects new capture; the separate
**Pause all agents** control stops sharing.

Client configurations contain a readable token. **Add to Claude** writes it
to the Claude app's settings on the user's press; elsewhere, copy the snippet only to the
intended client and keep the token private. Refer to the [threat model](threat-model.md)
for same-account and downstream-retention risks.
