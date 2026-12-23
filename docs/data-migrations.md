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
  every project). Existing agents keep seeing every project.
- **v17** (`MIGRATION_COLLECTION_OFF_SINCE`) changes no schema. If the stored
  settings have collection off, it sets `collectionOffSince` to the migration
  time. This opens a collection-off span from then, never earlier, and
  backfills skip it like a pause. Settings with collection on, a span already
  set, or no settings row yet (a fresh install) are left unchanged. Builds
  without the field ignore it.
- Git commit evidence uses a new `activity_events.source` value
  (`git_commit`); `source` has no CHECK constraint, so no migration is needed.
