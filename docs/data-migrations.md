# Data migrations

Memoprism stores its data in `memoprism.sqlite3` inside the app data directory
(on macOS: `~/Library/Application Support/<bundle id>/`). The schema is
versioned with SQLite's `PRAGMA user_version`; each entry in `MIGRATIONS`
(`apps/desktop/src-tauri/src/db.rs`) moves the database up one version.

## Upgrading from Hushprism

Memoprism uses a new macOS bundle identifier. To keep your history and settings,
quit both apps, disable the old login item, and run this before launching
Memoprism for the first time. The copy leaves the original installation intact
and stops if the destination database already exists.

```sh
(
  set -eu
  umask 077
  cd "$HOME/Library/Application Support"
  old=com.hushprism.desktop
  new=com.memoprism.desktop
  test -f "$old/hushprism.sqlite3"
  mkdir -p "$new"
  test ! -e "$new/memoprism.sqlite3"
  sqlite3 -readonly "$old/hushprism.sqlite3" ".backup '$new/memoprism.sqlite3'"
  if [ -d "$old/models" ] && [ ! -e "$new/models" ]; then
    cp -R "$old/models" "$new/models"
  fi
)
```

Grant Memoprism macOS permissions when prompted. Rebuild and reload the
browser companion and update your MCP clients with the new helper path and
`MEMOPRISM_CLIENT_TOKEN` as shown in the [setup guide](../README.md). Existing
MCP client tokens keep working. Existing backups remain in the old directory.

## Upgrading from Knov

Memoprism uses a new macOS bundle identifier. To keep your history and settings,
quit both apps, disable the old login item, and run this before launching
Memoprism for the first time. The copy leaves the original installation intact
and stops if the destination database already exists.

```sh
(
  set -eu
  umask 077
  cd "$HOME/Library/Application Support"
  old=com.knov.desktop
  new=com.memoprism.desktop
  test -f "$old/knov.sqlite3"
  mkdir -p "$new"
  test ! -e "$new/memoprism.sqlite3"
  sqlite3 -readonly "$old/knov.sqlite3" ".backup '$new/memoprism.sqlite3'"
  if [ -d "$old/models" ] && [ ! -e "$new/models" ]; then
    cp -R "$old/models" "$new/models"
  fi
)
```

Grant Memoprism macOS permissions when prompted. Rebuild and reload the
browser companion and update your MCP clients with the new helper path and
`MEMOPRISM_CLIENT_TOKEN` as shown in the [setup guide](../README.md).
Existing backups remain in the old directory.

## Automatic backup

Before any schema change to an existing database (one that already has
tables), Memoprism writes a consistent copy with `VACUUM INTO`. A change means
pending migrations, or the schema repair that runs on every open (a
database written by another build or a newer version that is missing a
table):

```
<app data>/backups/memoprism-v<old version>-<UTC timestamp>.sqlite3
```

- The `backups` directory is created with mode `0700`, each backup with `0600`.
- After a successful backup, Memoprism keeps the newest 3 plus the earliest backup
  for each schema version, so repeated failed starts never remove the only
  copy taken before a version's first migration. Empty files are ignored.
- If the backup cannot be written, the migration is not applied and the app
  reports an error instead of starting.
- Fresh installs and databases that are already in shape take no backup.

## Restoring a backup manually

1. Quit Memoprism completely (including the menu bar/tray icon).
2. In the app data directory, delete `memoprism.sqlite3-wal` and `memoprism.sqlite3-shm`
   if present.
3. Copy the chosen backup over `memoprism.sqlite3`, for example:
   `cp backups/memoprism-v9-20261220T101500123Z.sqlite3 memoprism.sqlite3`
4. Start Memoprism. It will migrate the restored database again (taking a new backup first).

Restoring loses any data recorded after the backup was taken.

## Context intelligence migrations

- **v14** (`MIGRATION_CONTEXT_INTELLIGENCE`) adds `work_sessions`,
  `work_session_events`, `project_memory_items`, `project_memory_evidence`,
  `project_memory_tombstones`, `agent_project_reports` and
  `intelligence_state`. Existing rows are untouched; sessions are backfilled
  from retained activity on the first scheduler tick.
- **v15** (`MIGRATION_MCP_PROJECT_UPDATES`) rebuilds `mcp_grants` so its scope
  check admits `project_updates` (rangeless, client-specific allow only, never
  from the setup wizard). All existing grant rows are copied unchanged.
- **v16** (`MIGRATION_MCP_PROJECT_ALLOWLIST`) adds the nullable
  `mcp_clients.project_allowlist` (a JSON array of project keys; `NULL` means
  every project; since v18 it holds project ids). Existing agents keep seeing
  every project.
- **v17** (`MIGRATION_COLLECTION_OFF_SINCE`) changes no schema. If the stored
  settings have collection off, it sets `collectionOffSince` to the migration
  time. This opens a collection-off span from then, never earlier, and
  backfills skip it like a pause. Settings with collection on, a span already
  set, or no settings row yet (a fresh install) are left unchanged. Builds
  without the field ignore it.
- **v18** (`MIGRATION_PROJECT_REGISTRY`) adds `projects`, `project_names`,
  `project_associations`, `project_resources`, `project_events` and
  `work_session_overrides`. The migration only creates tables (also re-run
  by schema repair). The rows are filled after migrations by
  `project_registry::sync_in`, which every `Database::open` runs (app and MCP
  helper): on the first sync every project the user could see becomes an
  `active` project (origin `migrated`, or `user` for user-added ones), each
  retired one `archived`, and earlier names stay as aliases. Agent
  allowlists are converted once from project keys to project ids; a key
  that names no active or archived project is dropped, so access only
  narrows. Existing sessions, memory and reports keep their `project_key`
  and resolve through `project_names`. The usual pre-migration backup is
  taken.
- **v19** (`MIGRATION_MCP_AUDIT_PROJECT`) adds the nullable
  `mcp_audit.project_id` and a partial index on it. Project tool calls
  (`get_project_context`, `report_project_update`) record the registry id of
  the project served or asked for, when the agent may see it; a project page
  shows each agent's last request from it. Older rows and other tools keep
  `NULL`. Schema repair adds the column when it is missing.
- **v20** (`MIGRATION_PROJECT_RESOURCES_EVENTS`) rebuilds `project_events`
  so its `kind` check also admits `resource` (added and removed project
  resources, shown in History). Every row is copied with its id.
- **v21** (`MIGRATION_PROJECT_RESOURCES_ASSOCIATION`) adds the nullable
  `project_resources.association_id`: the folder association a folder
  resource created, removed with the resource. Schema repair re-applies v20
  and v21 when their effect is missing.
- **v22** (`MIGRATION_PERSONAL_FACTS`) adds `personal_facts`,
  `personal_fact_evidence`, `personal_fact_tombstones` and
  `personal_fact_counters` for Facts about you. It only creates tables, and
  existing rows, including notes and the inferred profile, are untouched.
  Schema repair re-creates the tables when they are missing.
- **v23** (`MIGRATION_PERSONAL_DECISIONS`) rebuilds `personal_facts` and
  `personal_fact_evidence` to add `reason` and `ruled_out` and to admit the
  category `decision`, the origin `user` and the status `replaced`. Every fact
  is copied unchanged, with both new columns empty, and so is every evidence
  link that names an existing fact. A check refuses a reason, a ruled-out text
  or the decision category on a suggestion. Tombstones and counters are not
  touched. The usual pre-migration backup is taken, and schema repair re-applies
  the change when the columns are missing.
- **v24** (`MIGRATION_PROJECT_DECISION_DETAILS`) adds `project_decision_details`:
  the user's reason for a project decision, what they ruled out, and when they
  changed their mind about it. It only creates a table, so existing decisions are
  untouched. A row is deleted with its decision, and schema repair re-creates the
  table when it is missing.
- **v25** (`MIGRATION_PROJECT_PROGRESS`) adds `activity_corrections` (the project,
  deliverable or work type you gave a recorded event), `project_deliverables`
  (names, merges and dismissals), `progress_reviews` (answers to “is this
  finished?”, under keyed hashes) and `project_tasks` (imported task lists). It
  only creates tables, so existing rows are untouched. Time totals, suggested
  deliverables and open questions are computed from recorded activity and never
  stored. The usual pre-migration backup is taken, and schema repair re-creates
  the tables when they are missing. It also adds `project_tasks.previous_state`
  to a table an early development build of v25 made without it.
- **v26** (`MIGRATION_PRIVATE_ADDRESSES`) adds `private_addresses`, the email
  addresses in your own decisions. It only creates a table.
- **v27** (`MIGRATION_ABOUT_SUGGESTIONS`) adds `project_about_suggestions`:
  descriptions AI apps suggested for a project. A row holds text only while it
  waits for the user, then a hash. Schema repair also adds the nullable
  `agent_project_reports.about_waiting`, the answer a repeated request gets again.
  The migration only creates a table, so no project's text
  changes. The usual pre-migration backup is taken, and schema repair re-creates
  the table when it is missing.
- Objectives, open questions and blockers that earlier versions guessed are not
  migrated or deleted. They are left out when read, and session narratives saved
  before that version are hidden, so no session is summarized again. A guess that
  was marked resolved in an earlier version was stored like a confirmation and
  can't be told apart from one.
- Work sessions are rebuilt once from the kept activity, because browser windows
  can now join the project whose page they show. An earlier event can change a
  session's id; a session you moved by hand stays where you put it, also when a
  development build had already lost that move.
- Git commit evidence uses a new `activity_events.source` value
  (`git_commit`); `source` has no CHECK constraint, so no migration is needed.
