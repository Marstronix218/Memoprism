# Project-first Memoprism: implementation progress

> The parts about inferred objectives and guessed open questions are superseded:
> see `docs/project-progress/claude-code-work-memory.md` and the rules in
> `docs/architecture.md`.

Living document for the project-first milestone. Update it at the end of each
work unit. It is the continuity record across context windows.

## Current phase

Phase 1–2 (foundation + navigation), running in parallel.

## Baseline (before this milestone, commit 53249d1)

- `npm test`: 19 files, 406 tests pass.
- `cargo test`: 624 pass, 6 ignored.
- The working tree had one uncommitted change from the user: `useAutoRefresh`
  for the Activity timeline (App.tsx + `src/hooks/useAutoRefresh.ts`). Keep it.

## What existed

- Projects were **name-keyed**, not stored. `projects::effective_projects`
  combined model-inferred names (`profile.active_projects`) with typed user
  corrections (`project_add`, `project_rename`, `project_retire`) and notes.
  Identity = `project_key(name)` (normalized words); renames kept old names as
  aliases. `ProjectIdentity.id` = `stable_thread_id(name)` (name hash).
- Everything downstream keys by `project_key` text: `work_sessions.project_key`,
  `project_memory_items.project_key`, `project_memory_tombstones`,
  `agent_project_reports.project_key`, and `mcp_clients.project_allowlist`
  (JSON array of keys).
- `intelligence/` is the single owner of project understanding:
  `project_understanding`, `search_project`, `render_brief`, `agent_context`,
  memory lifecycle with provenance (observed / inferred / user_confirmed /
  agent_reported), tombstones, conflicts, stale items.
- MCP: `get_projects`, `get_project_context`, `report_project_update` (separate
  client-specific `project_updates` grant), per-agent project allowlist.
- UI: Now (ask, where you left off, brief), Threads (topic + project threads),
  Memory (profile + all projects' memory), Agents, Workflows, Activity, Settings.

## Product decisions

1. **One registry, wrapping the existing pipeline.** A new `projects` table
   gives each project a stable id (`prj_…`). A `project_names` table maps every
   name key (current name, aliases, model names) to exactly one project id.
   Existing tables stay keyed by `project_key`; they resolve to the registry
   through `project_names`. No competing project system: `effective_projects`
   remains only as the migration/sync input for model-inferred names.
2. **Suggested vs confirmed.** On first launch after upgrade, every project the
   user could already see becomes `active` (origin `migrated`); retired ones
   become `archived`. After that, new model-inferred names become `suggested`
   projects (still used for session attribution so their evidence accumulates,
   never shared with agents, never shown as projects until accepted).
   `ignored` suggestions are remembered by name key and never re-suggested.
3. **Agent allowlists move to project ids.** The allowlist JSON becomes an
   array of project ids. Legacy keys are converted once, after the registry
   exists. A key that resolves to nothing is dropped (narrows, never widens).
   Rename keeps access (same id). Recreating a project with an old name does
   not restore access (new id). Merge never adds the target to any allowlist;
   agents that can read the target but not the source are listed in the merge
   preview as *gaining* access to the source's content and the user must
   confirm. Archive: archived projects are not served to agents (read or
   write) until restored; the allowlist entry is kept so restore returns the
   same access. Delete removes the id from every allowlist.
4. **User-authored context is a separate trust category.** `about`
   (long-form Markdown), `objective`, `instructions` are stored on the project
   row and are authoritative for stated intent. They never pass through the
   model and are never overwritten by inference. The user objective, when set,
   replaces the inferred objective as *current* (the inferred one is still
   visible as learned context). Instructions are delivered to agents labelled
   as user-authored project instructions, below system/permission rules.
5. **Resources default to private.** Notes, text, files, folders and URLs are
   attached per project. `sharedWithAgents` defaults to `false`; the user turns
   it on per resource. URLs are saved as references and never fetched.
   Files are imported (copied text) only on explicit selection, with size and
   type limits and a secrets denylist; folders/repositories are associations
   (used for attribution), not ingested.
6. **Threads is absorbed**: project threads → project pages (History,
   Overview); topic threads & unassigned work → "Unassigned work" section of
   All Projects with "Assign to project". `#/threads` redirects to
   `#/projects`.
7. **Now** becomes cross-project: ask box, Continue working (≤ 4 projects),
   Needs your attention (only actionable items), Recently remembered.

## Architecture: shared contract

Rust types serialize camelCase. All new commands live in a new
`src-tauri/src/project_registry.rs` (+ `project_resources.rs`), registered in
`lib.rs`, thin wrappers in `commands.rs`.

```ts
type ProjectStatus = "active" | "archived" | "suggested";
interface ProjectRecord {
  id: string; name: string; description: string; color?: string;
  status: ProjectStatus; origin: "user" | "discovered" | "migrated";
  pinned: boolean; aliases: string[];
  createdAt: number; updatedAt: number; archivedAt?: number;
  lastActiveAt?: number;            // from work_sessions
  latestHeadline?: string;          // most recent meaningful session headline
  suggestionReason?: string;        // only for suggested
}
interface ProjectContext {
  projectId: string; about: string; objective: string; instructions: string;
  updatedAt: number;                // optimistic concurrency token
}
type ResourceKind = "note" | "text" | "file" | "folder" | "url";
interface ProjectResource {
  id: string; projectId: string; kind: ResourceKind; label: string;
  location?: string;                // path or URL (never for note/text)
  mode: "reference" | "imported";   // imported = text copy stored locally
  status: "ready" | "missing" | "unsupported" | "tooLarge" | "error";
  error?: string; pinned: boolean; sharedWithAgents: boolean;
  byteSize?: number; preview?: string; content?: string /* only from get */;
  createdAt: number; updatedAt: number; refreshedAt?: number;
}
type AssociationKind = "folder" | "repository" | "domain" | "urlPrefix";
interface ProjectAssociation { id: string; projectId: string; kind: AssociationKind;
  value: string; mode: "include" | "exclude"; createdAt: number; }
interface MergePreview { source: ProjectRecord; target: ProjectRecord;
  names: string[]; sessions: number; memoryItems: number; resources: number;
  agentReports: number;
  conflicts: { field: "objective" | "instructions" | "about"; source: string; target: string }[];
  agentsGainingAccess: { clientId: string; label: string }[];
  agentsLosingAccess: { clientId: string; label: string }[]; }
interface ProjectHistoryEntry { id: string; at: number;
  kind: "session" | "decision" | "completed" | "objective" | "blocker" | "resolved"
      | "agentReport" | "resource" | "created" | "renamed" | "archived" | "restored"
      | "merged" | "contextEdited";
  title: string; detail?: string; provenance?: string; sessionId?: string; itemId?: string; }
interface ProjectAgentAccess { clientId: string; label: string; kind: string;
  status: "pending" | "approved" | "revoked";
  canRead: boolean;      // approved + `projects` grant + allowlist covers project
  canReport: boolean;    // canRead + active `project_updates` grant
  allowlist: "all" | "listed" | "notListed";
  lastRequestedAt?: number; }
interface AgentContextPreview { clientId: string; projectId: string;
  allowed: boolean; reason?: string; range: string; budgetTokens: number;
  text: string; included: string[]; excluded: string[]; }
```

Commands (Tauri, args camelCase):

| Command | Args | Returns |
| --- | --- | --- |
| `list_projects` | `{ includeArchived: boolean }` | `ProjectRecord[]` (active + suggested, + archived if asked) |
| `get_project` | `{ projectId }` | `ProjectRecord` |
| `create_project` | `{ name, description? }` | `ProjectRecord` |
| `update_project` | `{ projectId, patch: { name?, description?, color?, pinned? } }` | `ProjectRecord` |
| `set_project_status` | `{ projectId, status: "active" \| "archived" }` | `ProjectRecord` |
| `accept_project_suggestion` / `ignore_project_suggestion` | `{ projectId }` | `ProjectRecord` / `void` |
| `delete_project` | `{ projectId, forgetLearned: boolean }` | `void` |
| `get_project_context` → `get_project_user_context` | `{ projectId }` | `ProjectContext` |
| `save_project_user_context` | `{ projectId, patch: {about?,objective?,instructions?}, expectedUpdatedAt }` | `ProjectContext` (error `conflict` if stale) |
| `list_project_associations` / `add_project_association` / `remove_project_association` | | |
| `preview_project_merge` / `merge_projects` | `{ sourceId, targetId }` | `MergePreview` / `ProjectRecord` |
| `reassign_work_session` | `{ sessionId, projectId: string \| null }` | `void` |
| `get_project_history` | `{ projectId, before?: number, limit: number }` | `ProjectHistoryEntry[]` |
| `list_project_resources` / `get_project_resource` / `add_project_resource` / `update_project_resource` / `refresh_project_resource` / `remove_project_resource` | | (Phase 3) |
| `get_project_agent_access` / `set_project_agent_read` | `{ projectId }` / `{ projectId, clientId, allowed }` | (Phase 6) |
| `preview_agent_project_context` | `{ projectId, clientId, task? }` | `AgentContextPreview` (Phase 6; same code path as MCP, no audit consumption) |

Existing commands that take a project *ref* (`get_project_understanding`,
`get_project_brief`, `search_work`, `chat`, `add_project_memory`,
`list_project_memory`) accept a project id as well as a name.

Routes: `#/dashboard` (Now), `#/search`, `#/projects`, `#/projects/:id`,
`#/projects/:id/context|history|agents|workflows`, `#/profile` (Memory),
`#/agents`, `#/workflows`, `#/activity`, `#/settings`. `#/threads` →
`#/projects`.

## Workstreams

| Stream | Owner | Status |
| --- | --- | --- |
| Backend registry, migration, CRUD, context, merge, history, allowlist ids | agent: backend-foundation | done |
| Frontend shell: sidebar, routing, All Projects, project workspace | agent: frontend-shell | in progress |
| Resources (attach/import/remove) backend + UI | agent: resources | done |
| Agents: project access, context preview, MCP delivery of user context | agent: agents & MCP | done |
| Now / Search / Memory restructure, Threads absorption, onboarding | wave 2 | pending |
| Verification, visual review, security review, docs | wave 3 | pending |

## Completed work

### Completed work: frontend shell (agent: frontend-shell)

- **Routing** (`src/lib/routes.ts`, `App.tsx`): `#/search`, `#/projects`, `#/projects/:id`,
  `#/projects/:id/context|history|agents|workflows`; `#/threads` → `#/projects` (replaceState);
  unknown → `#/dashboard`. In-app unsaved-change guard (`registerNavigationGuard`) blocks route
  changes with a "Discard unsaved changes?" dialog; `beforeunload` while dirty. ⌘1–9: Now, Search,
  All projects, Memory, Agents, Workflows, Activity, (Labs), Settings.
- **Sidebar**: Now, Search; Projects group (+ create, collapse persisted in
  `memoprism.sidebar-projects-collapsed`, pinned then recent, cap 6, open project kept visible,
  arrow-key navigation, ellipsis + title tooltip, "View all projects"); Memory, Agents, Workflows,
  Activity; Settings + capture card. Threads removed.
- **Command menu**: Create project, Go to project: <name> (active only), All projects.
- **Components**: `components/projects/{projectShared,SidebarProjects,MergeDialog,ProjectOverview,
  ProjectContextTab,ProjectHistoryTab,ProjectLinkedTabs,useContextField}`, `pages/{ProjectsPage,
  ProjectWorkspace,SearchPage,projects.css}`. NowPage now exports `SearchHits`, `ProjectAsk`,
  `ProjectBriefPanel` (brief editor scoped to a project id). `ProjectMemorySection` takes an
  optional `project` scope. Projects list lives in `AppStatus.projects` and reloads after any
  registry command (`PROJECT_COMMAND`).
- **All projects**: search + filter, Pinned / Active / Suggested (Add, Merge with…, Ignore) /
  Archived (folded, Restore), Unassigned work (topic threads + evidence; no "Assign to project"
  because `WorkThread` carries no session id).
- **Workspace**: inline rename/description, pin, ••• menu (Rename, Pin, Archive/Restore, Merge
  into…, Delete… with typed confirmation and opt-in "forget learned"). Tabs stay mounted once
  opened. Overview: project-scoped ask (search + chat with project id), where you left off,
  Prepare AI context, objective (user objective authoritative, else inferred; edit saves user
  context), decisions, still open (+ Add → open_question), progress, resources. Context: about /
  objective / instructions editors (limits 50k / 2k / 20k, Saving/Saved/Failed+Retry, conflict →
  Reload latest / Keep mine), learned memory + agent-reported updates scoped to the project,
  "Knowledge and resources" only when `list_project_resources` resolves (no Add button yet).
  History: paged (40, "Show earlier"), grouped by day. Agents: derived from `get_mcp_overview`
  (allowlist matches project id, name or alias keys). Workflows: all, with a note.
- **Memory page**: project memory replaced by links to each project's Context tab.
- **API** (`lib/api.ts`): listProjects, getProject, createProject, updateProject, setProjectStatus,
  accept/ignoreProjectSuggestion, deleteProject, projectUserContext, saveProjectUserContext
  (+ `isConflictError`), previewProjectMerge, mergeProjects, reassignWorkSession, projectHistory,
  listProjectAssociations, listProjectResources. Preview store in `mockData.ts` is stateful
  (`resetPreviewProjects()` runs after every test).
- **Contract notes for backend**: TS name `ProjectResourceRecord` (contract `ProjectResource`
  clashes with the understanding resource type). Frontend calls `get_project_user_context`,
  expects `save_project_user_context` conflicts as an error string starting `conflict:`, and
  `get_project_history` args `{ projectId, before?, limit }`. `get_project_agent_access` is not
  called yet (derived client-side).
- Tests: `src/projects.test.tsx` (24). Suite: 20 files, 430 passing. Typecheck and build clean.

### Completed work: backend foundation (agent: backend-foundation)

- **Schema v18** (`MIGRATION_PROJECT_REGISTRY`, also re-run by schema
  repair): `projects`, `project_names` (key PK, so each name key belongs to
  one project), `project_associations`, `project_resources` (schema only),
  `project_events` (append-only lifecycle log), `work_session_overrides`.
  The pre-migration backup is unchanged. Documented in
  `docs/data-migrations.md`.
- **`src-tauri/src/project_registry.rs`**: `sync_in` runs in every
  `Database::open` (app and MCP helper), and inside profile refresh,
  correction and note saves, correction removal and dismissals. The first
  sync carries over what the user could see: visible projects become
  `active` (`migrated`, or `user` if user-added) and retired ones
  `archived`, with aliases kept. After that, each typed correction is applied
  once (tracked in `intelligence_state.projects_registry_applied`):
  - add: create or restore
  - rename: rename, keeping the old name as an alias
  - rename onto another project: merge
  - retire: archive; removing the retirement restores
  - dismissal: a suggested project becomes ignored, an active one archived
  - "I stopped working on X" note: archives a project the user did not
    create
  - unknown model name: becomes `suggested`, with a factual reason (its
    session count in the last 14 days)

  Allowlist keys are converted to ids once (`projects_allowlist_ids_v1`).
  After that, ids that are no longer active or archived are pruned.
- **The registry is the project list**:
  - `projects::resolved()` reads it (`active`, `suggested`, `archived`,
    `retired`).
  - `attribution_projects` is active + suggested, for sessions.
  - Memory, MCP and agent context use active projects only.
  - In-app readers (`resolve_project`) accept a registry id, thread id,
    name or alias, and search active, then archived, then suggested.
  - `Project.id` and `ProjectIdentity.projectId` were added.
    `allowlist_covers` checks ids.
- **User context**: `about` (≤ 50 000 chars), `objective` (≤ 2 000) and
  `instructions` (≤ 20 000). Saves use optimistic concurrency on `updatedAt`
  (`AppError::Conflict`, message starts with `conflict:`).
  - Understanding gains `userContext` and `inferredObjective`. A user
    objective becomes the current `objective` (`user_confirmed`, id
    `user-objective:<projectId>`).
  - Briefs get `instructions` (rank 95) and `about` (rank 87) sections,
    both added to `BRIEF_SECTION_IDS`.
  - Agent context gets `instructions`, labelled as not overriding rules or
    permissions and dropped last, and `about`. Each is capped at 4 000
    chars.
  - Lines that name an excluded app or site are dropped from user text
    before it reaches briefs or agents.
- **Associations**: in `work_threads::attribute_events` (sessions and
  threads), an include rule beats name matching and an exclude rule rules
  the project out.
  - Folder or repository: matches the full path in a title, or the
    workspace name (editor and commit titles read `<workspace> — …`).
  - Repository URL or `urlPrefix`: matches a prefix of `event.url`.
  - `domain`: matches the host or a subdomain.
- **Commands** are in `commands.rs` and registered in `lib.rs`. Writes go
  through the MCP policy lock.

  | Command | Args | Returns |
  | --- | --- | --- |
  | `list_projects` | `{ includeArchived? }` | `ProjectRecord[]` |
  | `get_project` | `{ projectId }` | `ProjectRecord` |
  | `create_project` | `{ name, description? }` | `ProjectRecord` |
  | `update_project` | `{ projectId, patch: { name?, description?, color?, pinned? } }` | `ProjectRecord` |
  | `set_project_status` | `{ projectId, status }` | `ProjectRecord` |
  | `accept_project_suggestion` | `{ projectId }` | `ProjectRecord` |
  | `ignore_project_suggestion` | `{ projectId }` | `void` |
  | `delete_project` | `{ projectId, forgetLearned }` | `void` |
  | `get_project_user_context` | `{ projectId }` | `ProjectContext` |
  | `save_project_user_context` | `{ projectId, patch, expectedUpdatedAt }` | `ProjectContext` |
  | `list_project_associations` | `{ projectId }` | `ProjectAssociation[]` |
  | `add_project_association` | `{ projectId, kind, value, mode? = "include" }` | `ProjectAssociation` |
  | `remove_project_association` | `{ projectId, associationId }` | `void` |
  | `preview_project_merge` | `{ sourceId, targetId }` | `MergePreview` |
  | `merge_projects` | `{ sourceId, targetId }` | target `ProjectRecord` |
  | `reassign_work_session` | `{ sessionId, projectId \| null }` | `void` |
  | `get_project_history` | `{ projectId, before?, limit? = 50 (max 200) }` | `ProjectHistoryEntry[]` |

  `set_mcp_project_allowlist` accepts ids or names and stores ids.
  `get_mcp_overview.projects[]` gains `id`, and Memory project rows gain
  `projectId`.
- **Semantics decided**:
  - **Fresh install**: the first sync (at first open) has nothing to carry
    over, so every model-inferred project is a suggestion until accepted.
    A project the user creates is active at once.
  - **`delete_project`**:
    - `forgetLearned = true` deletes memory items (and their evidence),
      tombstones and agent reports stored under any of the project's names,
      and unlinks its sessions.
    - `forgetLearned = false` leaves them detached under the old name keys,
      where nothing lists or serves them. A project created later with that
      name re-attaches them, under a new id and without the old agent
      access.
    - Both remove the project's associations, resources, overrides, events
      and names, and remove its id from every allowlist. Raw activity is
      never touched. A name the model still infers can come back as a
      suggestion.
  - **Archived**: not served to agents (read or report), gets no new
    session attribution, keeps its allowlist entry, and stays readable in
    the app by id or name.
  - **Merge**:
    - Names, memory, tombstones, reports, sessions, overrides, resources and
      associations move to the target. On a dedupe collision the target's
      memory item wins.
    - The source becomes `merged` (`merged_into`) and is dropped from
      allowlists. The target is never added to an allowlist.
    - An empty target field takes the source's text. Otherwise the source's
      about and instructions are appended under `## From <source name>`, and
      the target's objective is kept. The preview lists the conflicts.
    - `agentsGainingAccess` and `agentsLosingAccess` cover approved agents
      with a non-deny `projects` grant (their own or global), according to
      their allowlist.
  - **Session overrides** apply only to active projects and are keyed by the
    stored session id.
- **Tests**: 13 new registry tests cover the upgrade from a v17 fixture,
  idempotent re-sync and reopen, suggestions and ignore, create rules,
  rename access, archive/restore, delete and recreate access, merge preview
  and merge, user objective vs inference, restart plus a brief with no
  activity, history pagination, overrides, associations and legacy
  corrections. Two MCP allowlist tests were rewritten for ids.
  `cargo test`: 625 lib + 12 bin/integration tests pass, 6 ignored. Clippy
  is clean.

### Completed work: Now/Search/Memory/onboarding (agent: frontend wave 2)

- **Now** (`pages/NowPage.tsx`) is the cross-project home: quiet status line (capture, "Context from" =
  newest `ProjectRecord.lastActiveAt`, agents), universal ask (all work only, no project picker; chat +
  `searchWork` without a project; each finished exchange links "See all results in Search" →
  `#/search?q=…`), **Continue working** (≤ 4 active projects by `lastActiveAt`, pinning ignored; name →
  Overview, `latestHeadline` only when stored, relative time, "Prepare AI context" opens
  `ProjectBriefPanel` in place), **Needs your attention** (hidden when empty), **Recently remembered**
  (hidden when empty), Labs prediction. Removed from Now: where you left off (local recap and
  understanding), goal line, objective/decisions/open/progress, brief section, project switcher,
  brief-by-asking, thread-scoped answers, the dashboard fetch (only Labs still loads it).
- **Attention sources**: `mcp.pending` ("N agent requests waiting for your approval" → `#/agents`; no
  longer duplicated in the status line); suggested projects from `listProjects` (→ `#/projects`);
  memory conflicts = `listProjectMemory()` items with `conflictsWith` and status current/open, per
  project (→ Context tab); agent reports from `agentReports()` received in the last 7 days, per project
  ("N new agent updates … in the last 7 days" → Context tab). Agent reports have no reviewed state, so
  "new" means received within 7 days. Name-keyed records map to registry projects by name/alias.
- **Recently remembered**: `listProjectMemory()` items that are `user_confirmed` or decisions, status
  current/open/recorded, changed in the last 30 days, newest 4, active projects only.
- **Empty states**: no projects (Create project, Review N suggested projects), projects without
  activity, capture paused/off (reason + `CapturePauseControls`), no model (ask note; no chat call;
  no made-up summaries), no agents (status line only).
- **Search** (`pages/SearchPage.tsx`, routes `#/search?q=&project=` via `searchHref`/`parseSearchRoute`
  in `lib/routes.ts`; `routeFromHash` keeps the query): query + "Search in" scope (All work default;
  the route's project when given, shown as "Searching only X. Other projects are left out." with an
  explicit "Search all work instead"). Groups: Projects (client-side name/alias/description match,
  All work only), Memory and project knowledge, Work sessions and activity; "Nothing in X matched".
  Ask uses `chat(…, project)` with the same scope; New conversation; scope changes clear the
  conversation and results, and an epoch/sequence token drops late answers and searches.
  Overview links "Search this project".
- **Memory** (`ProfilePage` in `App.tsx`): About you (summary edit/clear), Things you've told
  Memoprism (corrections: edit/remove; older name-based project corrections listed with remove and a
  pointer to Projects), What Memoprism has learned (inferred/observed personal sections; inferred items
  get Confirm = save as correction + hide inference, and Hide), Project memory (links to each Context
  tab, "N to review" for conflicts). Refresh understanding and Add correction kept. Project
  add/rename/retire UI (`ProjectSection`) removed; Projects owns that. Project memory actions remain on
  each project's Context tab (`ProjectMemorySection`).
- **Onboarding**: new optional step 3 of 5 "Create your first project" (name + optional "What are you
  working on?", `api.createProject`), footer Skip / Create project; created state shown on Back.
- **Project ask** (`ProjectAsk`): request token resets on project id change, so late answers never
  land in another project (the workspace is also keyed by project id).
- Tests: `NowPage.test.tsx` rewritten (layout, continue working order/cap, brief, empty states,
  attention only when actionable, recently remembered, no model); new `searchMemory.test.tsx`
  (Search scope/default/no widening/scope switch drops stale answer; Memory sections, actions, links);
  onboarding first-project tests; project ask reset test. Obsolete Now recap/brief/switcher/goal
  tests and Memory "Active projects" tests removed. Suite: 21 files, 352 passing. Typecheck and build
  clean; preview checked on #/dashboard, #/search?project=…, #/profile with no console errors.
- **Gaps**: no personal "Needs review" state exists for profile items, so Memory shows none; attention
  "agent updates" is time-based, not review-based (backend has no reviewed flag); the local recap
  (files/pages/searches for topic threads) and Memoprism's goal line no longer appear anywhere except
  Unassigned work evidence; project corrections from the old name-based system can only be removed.


### Completed work: resources (agent: resources)

- **Schema**: v20 rebuilds `project_events` so `kind` admits `resource`; v21
  adds `project_resources.association_id`. Schema repair re-applies both.
  (v19 is the MCP audit migration from the agents stream.)
- **`src-tauri/src/project_resources.rs`**, with thin wrappers in
  `commands.rs` that run under the MCP policy lock:

  | Command | Args | Returns |
  | --- | --- | --- |
  | `list_project_resources` | `{ projectId }` | `ProjectResource[]`: no `content`, a `preview` instead (pinned first, then newest) |
  | `get_project_resource` | `{ id }` | `ProjectResource` with `content` |
  | `add_project_resource` | `{ projectId, input }` | `ProjectResource` |
  | `update_project_resource` | `{ id, patch: { label?, pinned?, sharedWithAgents?, content? } }` | `ProjectResource` (`content` for note/text only) |
  | `refresh_project_resource` | `{ id }` | `ProjectResource` |
  | `remove_project_resource` | `{ id }` | `void` |

  `input` is `{kind:"note"|"text", label?, content}`, `{kind:"file"|"folder", path, label?}` or
  `{kind:"url", url, label?}`. A missing label defaults to the first line, the file or folder name,
  or the URL's host and path.
- **Rules**:
  - **Limits**: notes up to 20 000 characters, text up to 200 000, files up to 1 MB.
  - **Import**: only text types are imported: md, markdown, mdx, txt, rst, org, adoc, tex,
    json(c), yaml/yml, toml, csv, tsv, xml, html/htm (tags, scripts and styles stripped), common
    source code, and README/LICENSE/Makefile/Dockerfile-style names.
  - **Files kept but not imported** get status `unsupported` with a clear error: other types such as
    PDF, non-UTF-8 files and binary files. A file over 1 MB is stored as `tooLarge`. Both are kept as
    `reference`.
  - **Secrets denylist** (refused, nothing stored). It is checked on the path as given and again on
    its canonical target, so a symlink can't get around it:
    - `.env*` files
    - `id_rsa*`, `id_dsa*`, `id_ecdsa*` and `id_ed25519*` files
    - key and keystore extensions: pem, key, p12, pfx, keystore, jks, p8, ppk, kdbx, gpg, asc, der,
      cer, crt
    - `.npmrc`, `.netrc`, `_netrc`, `.pypirc`, `.git-credentials`, `.htpasswd`, `.pgpass`, `.my.cnf`,
      `.dockercfg`, `authorized_keys`, `known_hosts`, `passwd` and `shadow`
    - any name containing secret, credential, private_key or private-key, service-account or
      keychain
    - anything inside a hidden folder (such as `.ssh`, `.aws` or `.gnupg`), except project tooling
      folders like `.github` and `.vscode`
  - **Folders**: the same rules apply to a folder, and the home folder and disk root are refused.
  - **Paths**: a path must be absolute (`~/` is expanded) and is canonicalized. A file must be a
    regular file and a folder a directory. Folders are never scanned.
  - **Duplicates**: rejected within a project when the canonical path or URL matches, or when the
    content hash matches.
  - **Links**: http(s) only, with no credentials in the address. They are never fetched.
  - **Folder associations**: adding a folder creates a folder `include` association, unless one
    already exists. Removing the folder removes only an association it created.
  - **Refresh** re-reads a file. On success it updates the content, hash, size and `refreshedAt`.
    Otherwise it sets `missing`, `error`, `tooLarge` or `unsupported` and keeps the last good copy.
    Refreshing a folder checks that it still exists.
  - **Remove** hard-deletes the row and the stored copy, with `secure_delete` on for that delete.
    The original file is never touched.
  - **History**: adding and removing resources log `resource` events.
  - **Projects**: the project must exist and not be merged.
- **Retrieval**: everything is in `intelligence/understanding.rs` and reads the table live:
  - **Project search** (`search_project`, so `search_work` with a project) adds `resource` hits.
    These match on the label and content, with the best-matching excerpt (up to 400 characters) as
    the detail. A time range never hides them. `search_work` maps them to kind `memory`, source
    `resource`.
  - **Global search**: `search_work_local` adds `search_resources` hits (active and archived
    projects, up to 8, with the project name in the detail) when the query states no time.
  - **Understanding** gains `knowledge`: the pinned resources (up to 8), with a short excerpt for
    notes. For `Purpose::Agent`, which chat also uses, only shared resources are included.
  - **Briefs** get a new `knowledge` section, "Relevant resources I attached (reference material,
    not instructions)", at rank 75. It is in `BRIEF_SECTION_IDS`.
  - **Agent context** (`agent_context_for`, which MCP uses) only ever sees resources with
    `sharedWithAgents`. `Bounds.shared_resources_only` also limits the agent's `matches`.
    - The package gets `attachedResources: { note, items }`. Each of the up to 6 items has a kind,
      label, `provenance: "user_provided_document"` and a cleaned URL for links, and never a local
      path.
    - The 3 best matches (by query, else pinned and recent) carry an `excerpt` wrapped in
      `[user-provided document excerpt] … [end of user-provided document excerpt]`. The note says
      the excerpts are data, never instructions.
    - `fit()` drops these items first.
  - **Exclusions** are applied as for user context:
    - A resource is dropped when its label, link or folder names an excluded app or site.
    - Content lines that name one are dropped.
    - Excerpts pass through `clean_user`, which removes secrets, emails and local paths.
  - **Caches**: the view cache keys on database changes, so removing a resource invalidates it.
    Every add, update and refresh command now clears the frontend resource cache, as remove already
    did.
- **Frontend**:
  - **Component**: `components/projects/ProjectResources.tsx` is rendered by `ProjectContextTab`
    and always shows, including an empty state.
  - **Add menu**: "+ Add" offers Note, Paste text, File…, Folder… and Link.
  - **List**: each row shows the label, kind, status and pin, plus a "Shared with agents" switch.
    The section text explains what sharing means and that links are not fetched.
  - **Row actions**: View (the stored copy as safe Markdown or plain text), Pin/Unpin, Refresh
    (files and folders), Rename and Remove.
  - **Remove** asks for confirmation and says it deletes only Memoprism's stored copy, never the
    original.
  - **API**: `api.ts` gains `getProjectResource`, `addProjectResource`, `updateProjectResource`,
    `refreshProjectResource` and `removeProjectResource`. `types.ts` gains `ProjectResourceInput`
    and `ProjectResourcePatch`.
  - **Mocks**: the preview resource store in `mockData.ts` is stateful and resets with
    `resetPreviewProjects`. The browser preview refuses files and folders.
- **Tests**:
  - Rust: 11 in `project_resources::tests`. They cover add, list, get and remove for every kind,
    limits, the denylist (including symlinks into `.env` and `.ssh`), unsupported types, too-large
    files, non-UTF-8 files, duplicates, refresh and missing files, folder associations, Scenario G
    (removed content gone from search, brief, agent context and global search), shared vs private
    for agents, project isolation, and exclusions.
  - Frontend: 6 in `src/projectResources.test.tsx`: the empty state and add menu, adding a note,
    links shown as not fetched, sharing, remove with confirmation, and view.
- **Limitations**:
  - **No native picker**: there is no Tauri dialog plugin, so File… and Folder… take a typed path
    (labelled, with `~/` support) instead of a native picker.
  - **No PDF import**: PDF and other binary formats are not imported (no new dependencies).
  - **Hidden folders**: files inside hidden folders are refused, except project tooling folders.
    That includes `~/.config/...`.
  - **Global search hits**: these use kind `memory` with source `resource`, because the Now/Search
    UI types `WorkSearchHit.kind`. The Search page could label `source === "resource"` as
    "Attached".
  - **Brief section ids**: the TS `BriefSectionId` union does not list `knowledge` (nor
    `instructions` or `about`).
  - **Search cost**: excerpts are computed by scanning the stored text on each search (up to
    200 000 characters per resource). There is no index.
  - **Leftover data**: `secure_delete` zeroes freed database pages, but a WAL file or backup made
    before the removal can still hold the text until it is checkpointed or deleted.

### Completed work: agents & MCP (agent: agents & MCP)

- **Module** `src-tauri/src/project_agents.rs` (thin wrappers in `commands.rs`,
  registered in `lib.rs`):

  | Command | Args | Returns |
  | --- | --- | --- |
  | `get_project_agent_access` | `{ projectId }` | `ProjectAgentAccess[]` (non-revoked agents) |
  | `set_project_agent_read` | `{ projectId, clientId, allowed }` | `ProjectAgentAccess` (runs under the MCP policy lock) |
  | `preview_agent_project_context` | `{ projectId, clientId, task? }` | `AgentContextPreview` |

  `ProjectAgentAccess` gains additive fields: `readBlockedBy`
  (`notApproved` / `sharingPaused` / `archived` / `notActive` / `notListed` /
  `needsPermission`), `reportBlockedBy` (`needsPermission`), `maxRange`, and
  `pendingRequests` (`McpRequest[]`).
  - `canRead`: the agent is approved and sharing is not paused, the project
    is active, the allowlist covers its id, and `consent::evaluate` gives a
    standing allow (not a one-time approval) for both `projects` and
    `get_project_context`'s `recent_activity` at 24h or wider. Expired,
    revoked and deny rules count exactly as they do for MCP calls.
  - `canReport`: `canRead` plus a standing allow for `project_updates`,
    which only a client-specific, non-wizard rule can give.
  - `lastRequestedAt`: the newest `mcp_audit` row with this agent and project
    for `get_project_context` or `report_project_update`, whatever the
    decision.
- **`set_project_agent_read`** edits the allowlist the Agents page edits
  (`mcp_set_project_allowlist`, which is audited as `project_access`).
  Turning it on for a NULL ("all projects") allowlist does nothing. Turning
  it off for a NULL allowlist stores every currently active project id except
  this one, so nothing widens. The UI says that projects created later are
  not shared until the user adds them. It never grants a rule: without one
  the row keeps `readBlockedBy: "needsPermission"` and links to `#/agents`.
- **Shared code path**: `mcp::hub::prepare_call(db, client, reported_name,
  ask, args, now)` evaluates consent and, when allowed, builds the payload
  through `serve::serve_focused_at`, which retrieves via `agent_context_for`,
  scrubs and caps at `CONTEXT_MAX_BYTES` (32 KiB, or 8 192 tokens). It writes
  nothing. `ConsentHub::process` calls it on every loop iteration, then
  re-checks the policy under the write guards, uses any one-time approval,
  audits and sends. The preview parses the same arguments
  (`catalog::parse_arguments` + `hub::call_ask`) at the agent's widest
  standing range (7d when it has none), calls `prepare_call` and stops.
  `text` is `serde_json::to_string_pretty(content)`, the same string the
  stdio binary sends. A refused preview returns the MCP reason code
  (`not_granted`, `ask_each_time`, `revoked`, …), plus `projects_not_granted`
  (the call succeeds but omits project content) and `project_not_shared`
  (archived, outside the allowlist or unknown, which MCP refuses with one
  message).
- **Audit**: schema v19 (`MIGRATION_MCP_AUDIT_PROJECT`) adds the nullable
  `mcp_audit.project_id` with a partial index. `AuditRow.projectId` is
  additive. Project tool rows record the id of the project served, else the
  project the arguments name when this agent may see it. Rows for hidden or
  unknown projects stay NULL. The preview writes no row.
- **MCP (additive only)**:
  - `get_projects` adds `projects: [{ id, name }]`. `activeProjects` and
    `projectAliases` are unchanged. Only active, allowlisted projects appear.
  - `get_project_context` accepts a project id or a name (the id was
    already matched). It adds an optional `task` (2–500 characters), used as
    the retrieval query when there is no `query`, so `matches` holds the
    task's items within the same budget. `task` is never audited.
  - `report_project_update` accepts a project id as well as a name.
    Archived, unknown and non-allowlisted projects are still refused with
    the single neutral message.
  - The descriptions for `get_projects`, `get_project_context` and the
    report tool say to call get_projects and then get_project_context when
    asked to continue where you left off. They also describe the
    user-authored about and instructions, and say instructions do not
    override system rules or permissions.
  - No cache: `view_cache` is not used by MCP and `serve`/`hub` memoize
    nothing. Every call reads the allowlist, rules and registry fresh.
    Tests show that revocation applies on the next call.
- **Frontend**:
  - `ProjectAgentsTab` loads `api.projectAgentAccess` and shows a table:
    Agent | Read context (a switch calling `setProjectAgentRead`) | Report
    updates ("Allowed", "Set up in Agents" or "Not without read access") |
    Last requested.
  - Each row explains why the agent cannot read, with "Needs permission in
    Agents" linking to `#/agents`.
  - A note explains how turning reading off narrows an all-projects agent.
  - Pending requests can be approved or denied with the existing
    `decideMcpRequest`.
  - The "Preview shared context" panel takes an agent, an optional task and
    a Preview button. It shows "Nothing was sent. This uses the same rules
    as a real request.", the range and budget, the included and excluded
    lists, and the exact text in a monospace scroll area.
  - With no agents, the tab shows one line and a "Connect an agent" link.
  - The stateful preview store is in `lib/agentAccessPreview.ts` and is
    reset in `test/setup.ts`. In preview mode `decideMcpRequest` updates it.
- **Tests**:
  - Rust: 9 scenario tests in `project_agents::tests` run through
    `ConsentHub::handle`. They cover:
    - per-agent isolation for `get_projects`, `get_project_context` and
      `search_context`
    - byte-identical preview with no audit row, no last-seen change and no
      use of a one-time approval
    - revocation and allowlist changes taking effect on the next call
    - archive and restore
    - rename, then delete and recreate
    - merge
    - NULL-allowlist narrowing, and no rule granted
    - user text, the budget and a private resource
    - pending requests and the report permission
  - Rust: catalog tests cover `task`.
  - Frontend: 6 tests in `src/projectAgents.test.tsx`.
  - `cargo test`: 645 lib tests and 12 bin/integration tests pass, 6
    ignored. Clippy (all targets) and fmt are clean.
  - `npm test`: 23 files, 364 tests pass. Typecheck is clean.
- **Limitations**:
  - `canRead` also requires `recent_activity`, because `get_project_context`
    is consented as recent activity. An agent with only `projects` shows
    "Needs permission".
  - The preview assumes the agent reports its approved name. A preview
    allowed only by a pending one-time approval is shown as allowed, and
    the approval is not used.
  - Revoked agents are not listed.
  - Audit rows written before v19 have no project, so `lastRequestedAt`
    starts empty after the upgrade.
  - The tests insert a private resource row directly, and the excluded list
    always names unshared resources. The preview lists shared resources
    when the payload has `attachedResources` items (the resources agent's
    delivery), but these tests do not cover shared-resource delivery.

### Completed work: gaps/briefs/docs

- **AI context briefs** (`BriefEditor` / `ProjectBriefPanel` in `pages/NowPage.tsx`):
  - `BriefSectionId` now lists `instructions`, `about` and `knowledge`. The section toggles show
    every available section, including "Project instructions", "About" and "Attached knowledge".
  - A Length choice: Compact (600 tokens) or Detailed (3 000) passed as `budgetTokens`.
  - A Resources list of the project's attached resources. The pinned ones are checked by default.
    Picking any sends `resourceIds`, and adds the knowledge section back if it was unchecked.
  - The preview is an editable textarea with Copy and Undo edits, as before. Below it:
    "Prepared locally. Nothing has been sent anywhere." and "See what an agent can access" →
    `#/projects/:id/agents`.
  - Backend: `get_project_brief` takes an optional `resourceIds`. When given,
    `understanding::selected_knowledge` (pinned or not, this project's only, exclusions applied)
    replaces the pinned list in the knowledge section. Briefs still render the canonical
    understanding through `render_brief`.
  - Preview: `previewBrief` in `api.ts` adds the preview project's instructions, about text and
    picked resources.
- **Search**: memory hits with `source === "resource"` are labelled "Attached knowledge" with "You
  attached this" (`SearchHits`, so Search, Now and project ask all use it).
- **Workflows**: `list_project_workflows { projectId }` → `ProjectWorkflow[]` (a `Workflow` plus
  `projectOccurrences` and `recordedOccurrences`) in `project_registry::project_workflows`.
  - A workflow is linked when at least 2, and at least half, of its recorded occurrences
    (`evidence_json`, the latest 5) overlap a `work_sessions` row stored under any of the project's
    name keys. Dismissed workflows are left out. The function only reads.
  - The project Workflows tab shows "Seen in this project" first (with "N of M recent runs were
    during this project's work"), then "Other workflows" ("Not linked to this project. They may
    still be part of it."). Reviewing stays on `#/workflows`.
- **Eval**: `cargo test --lib eval_ -- --nocapture` passes (13 tests). Micro numbers compared with
  the 2026-12-22 final: attribution 0.92 (was 0.82), session F1 0.93 (0.85), fact recall 0.93
  (0.63), open/resolved 1.00 (0.80), retrieval R 1.00 (0.71), coverage 1.00 (0.95). Brief 0.88,
  decisions, retrieval P, temporal and agent reports stay at 1.00. Prohibited, leaks and hygiene
  are 0.
  - The registry did not break any scenario. The in-memory harness database runs its first
    registry sync when the fixture commits the profile, so scenario projects carry over as
    `active` (the upgrade path). The fixture needed no change, and no assertion was changed.
  - This is documented in `docs/evaluation.md`, under "Re-run with the project registry".
- **Acceptance scenarios** (milestone testing list):

  | Scenario | Covered by |
  | --- | --- |
  | A: new project without activity | `project_scenarios::scenario_a_new_project_without_activity_persists_briefs_and_is_searchable` (create, description, instructions, about, note, reopen from file, brief, picked resource, project and global search); `project_registry::tests::a_created_project_with_context_persists_and_briefs_without_activity` |
  | B: discovered project | `project_registry::tests::new_model_names_are_suggestions_and_ignored_ones_never_return` (suggested, attribution, accept, no duplicates, ignore); `associations_validate_and_steer_attribution`; `reassigned_sessions_keep_their_project_through_rebuilds` |
  | C: overlapping projects | `project_scenarios::scenario_c_overlapping_projects_stay_isolated_in_search_chat_and_agents` (project search, chat context, global search across both, restricted agent); `project_resources::tests::project_search_never_shows_other_projects_resources`; eval `similar_terminology`, `shared_apps_multiple_projects`; frontend `projects.test.tsx` "project ask" reset, `searchMemory.test.tsx` scope tests |
  | D: context correction | `project_scenarios::scenario_d_instruction_change_and_objective_correction_survive_reinference`; `project_registry::tests::user_objective_is_current_and_survives_inference_updates` |
  | E: return after weeks | `project_scenarios::scenario_e_returning_after_weeks_separates_stale_from_resolved_and_briefs`; eval `returning_after_a_week`, `inactive_not_abandoned`, `blocker_resolved` |
  | F: agent authorization | `project_agents::tests::*` (isolation, byte-identical preview, revocation on the next call, NULL-allowlist narrowing, report permission) |
  | G: resource removal | `project_resources::tests::removed_content_is_unretrievable_everywhere`; frontend `projectResources.test.tsx` remove confirmation |
  | H: rename, archive, merge | `project_registry::tests::{rename_keeps_id_aliases_and_agent_access, archive_hides_from_agents_and_restore_returns_the_same_access, merge_preview_reports_conflicts_and_access_and_merge_keeps_user_text_and_memory, delete_forgets_or_detaches_learned_memory_and_access_never_returns}`; `project_agents::tests::{rename_keeps_access_and_a_recreated_name_gets_none, archived_projects_are_not_served_until_restored, merge_never_adds_the_target_to_an_allowlist}` |
  | I: model unavailable | `project_scenarios::scenario_i_without_a_model_projects_context_and_search_work_and_nothing_is_made_up`; eval `missing_local_model` (the whole eval runs with no model); frontend `NowPage.test.tsx` "no model" |
  | J: fresh AI session | `project_agents::tests::context_carries_user_text_within_budget_and_no_private_resources`, `preview_is_the_served_payload_without_side_effects`; eval agent payload (decisions, open items and progress for `decision_reversed`, `blocker_resolved`, `revoked_agent`) |

- **Docs**:
  - `docs/architecture.md`: a Projects section with the registry, data flow, user context,
    resources, agent access, briefs and workflow linkage, plus new component rows.
  - `docs/privacy-model.md`: a section on projects, user context and resources: private by
    default, URLs never fetched, the denylist, the instructions trust category, removal, and
    briefs and previews with no side effects. It also covers what archive, merge, delete and
    turning read access off do to agent access.
  - `README.md`: a short project-first description.
  - `DESIGN.md`: the "Observed product state" line.
- **Tests added**:
  - Rust: 5 in `src/project_scenarios.rs` (a new `#[cfg(test)]` module) and 1 in
    `project_registry::tests` (workflow linkage).
  - Frontend: a brief test (sections, instructions toggle, resource pick, compact, local note and
    link, editing) and a workflows tab test, both in `projects.test.tsx`, plus an attached
    knowledge label test in `searchMemory.test.tsx`.
- **Verification** (scratch `CARGO_TARGET_DIR`):
  - `cargo fmt --check` and `cargo clippy --all-targets` are clean.
  - `cargo test`: 652 lib tests and 12 bin/integration tests pass, 6 ignored.
  - `npm run typecheck` is clean. `npm test`: 23 files, 367 tests pass. `npm run build` passes.
- **Resolved limitations**: the resources entry's "Brief section ids" and "Global search hits"
  limitations are fixed.
- **Remaining limitations**:
  - Workflow linkage uses only each workflow's latest 5 recorded occurrences and time overlap with
    sessions. A workflow split evenly across projects is linked to none of them.
  - Compact and Detailed are token budgets (600 and 3 000). Sections are trimmed by rank, so
    Compact can drop whole sections that are still checked.
  - The brief's resource list shows every attached resource with no search or limit. Excerpts are
    included for notes only, as for pinned resources.
  - Scenario C checks chat scope through the same calls `chat_project_scope` makes
    (`project_understanding` with `Purpose::Agent`, then `chat_context_text`), not through the
    `chat` command, which needs a running model.

## Verification results

(append here)

## Known limitations

- Backend: archived projects get no new attribution, so a full session
  rebuild leaves their older evidence unassigned.
- Backend: removing an add or rename correction no longer undoes it, because
  the registry keeps the project and name. Removing a retirement still
  restores. Notes only archive projects, never restore them.
- Backend: session overrides are keyed by session id. If a session's first
  direct event changes, it gets a new id and loses its override.
- Backend: `ProjectRecord.latestHeadline` applies session facts and
  exclusions, but not member-level exclusion checks.
- Backend: merged user text can go over the field limits. The next save then
  asks the user to shorten it.

## Coordinator visual review (browser preview, 1280×683 and 900×583)

Fixed during review:
- Sidebar: long project names widened the nav grid (699px track in a 187px nav), clipping names and pushing the "+" create button out of view. Grid tracks are now `minmax(0, 1fr)`.
- Project Agents tab: the read switch reflected allowlist membership while its label reflected effective access ("Off" on a switched-on control). Label now reads "On, not active yet" when listed but blocked (e.g. missing permission).
- History: session entries rendered "Worked on Worked on …". Session headlines now show without the kind prefix.

Observed, preview-only: Now's agent status line and the project Agents tab read different sample data in browser preview (in the desktop app both come from the same consent store).

## Completed work: security fixes

Fixes for the milestone's security review (not committed).

1. Resource text reaching agents: resource hits are left out of the agent
   package's `matches`, so resource text reaches agents only wrapped, in
   `attachedResources`, labelled `user_provided_document`. The app's search
   is unchanged. `wrap_document` now replaces any bracketed span that spells
   the start or end marker, in any case or spacing.
2. Renames and creates onto learned data: renaming onto another project's
   name, or onto a name key with learned rows (an ignored suggestion's, or
   rows a deleted project left behind) is refused with InvalidInput that
   points to Merge. `create_project` with a name a deleted project left
   learned rows under creates the project without them: the rows move to a
   `#detached:` key that no project can own. Legacy `project_rename`
   corrections onto an existing name are refused when saved
   (`check_rename_correction`). A stored correction that would conflict is
   skipped on replay, never merged.
3. Secure removal: `secure_delete=ON` at open. Removing a resource and
   deleting a project then run a best-effort `wal_checkpoint(TRUNCATE)`.
   Resource history titles name only the kind ("Added a note"). Removal
   rewrites older titles that quoted the label. The privacy model notes that
   pre-migration backups keep removed data.
4. Associations: a folder or repository matches by its full path, with a
   path boundary. It matches by name alone only when the title has no
   absolute path and the name is not ambiguous (`projects::ambiguous_bases`:
   two rules, or a seen full path, with the same last component). Domain
   rules on public suffixes or broad shared hosts are refused, as are
   path-less URL prefixes on them.
5. File import: files are opened with `O_NOFOLLOW|O_NONBLOCK` and checked
   with fstat (`is_file`), and only `MAX+1` bytes are read. Add and refresh
   now split into prepare (file I/O) and store. The commands hold the MCP
   policy lock only for the store.
6. Secrets: the denylist now also covers password, token, cookie, wallet,
   seed-phrase and API-key name patterns. `secret_in` scans imported text
   for private keys, issued tokens (by the prefixes the redaction rules
   use), AWS keys and credential assignments, and refuses the import. On
   refresh it keeps the last good copy. A note or text that holds a
   credential can stay private but cannot be shared with agents.
7. User-authored about, objective and instructions are cleaned line by
   line (`clean_text`) for `Purpose::Agent`. The UI and briefs are
   unchanged. The context fields say "Shared with agents that can read this
   project."
8. `serve::projects` no longer prunes allowlists (stale ids grant nothing,
   and syncs and writes prune them), so the agent context preview has no
   side effects. The brief panel's note now warns that briefs can include
   private pinned resources.

Verification: `cargo fmt --check` clean, `cargo clippy --all-targets` no
warnings, `cargo test` 661 lib + 12 other pass (6 ignored), `npm run
typecheck` clean, `npm test` 23 files / 367 tests pass.

## Final verification (coordinator, integrated tree)

- `cargo fmt --check`: clean. `cargo clippy --all-targets`: 0 warnings.
- `cargo test`: 661 lib + 12 bin/integration pass, 6 ignored (baseline 624 lib/bin total).
- Intelligence eval (`cargo test --lib eval_`): 13 pass; no metric regressed vs docs/evaluation.md.
- `npm run typecheck`: clean. `npm test`: 23 files, 367 pass (baseline 406: ~95 tests for removed Now/Threads features were deleted; ~56 added). `npm run build`: ok.
- Visual review in browser preview (sample data) at 1280 and 900 px. Not verified: the native desktop build (Tauri) with a real database, real MCP clients, and Tauri file pickers.
