# Data migrations

Knov stores its data in `knov.sqlite3` inside the app data directory
(on macOS: `~/Library/Application Support/<bundle id>/`). The schema is
versioned with SQLite's `PRAGMA user_version`; each entry in `MIGRATIONS`
(`apps/desktop/src-tauri/src/db.rs`) moves the database up one version.

## Automatic backup

Before any schema change to an existing database (one that already has
tables), Knov writes a consistent copy with `VACUUM INTO`. A change means
pending migrations, or the schema repair that runs on every open (a
database written by another build or a newer version that is missing a
table):

```
<app data>/backups/knov-v<old version>-<UTC timestamp>.sqlite3
```

- The `backups` directory is created with mode `0700`, each backup with `0600`.
- After a successful backup, Knov keeps the newest 3 plus the earliest backup
  for each schema version, so repeated failed starts never remove the only
  copy taken before a version's first migration. Empty files are ignored.
- If the backup cannot be written, the migration is not applied and the app
  reports an error instead of starting.
- Fresh installs and databases that are already in shape take no backup.

## Restoring a backup manually

1. Quit Knov completely (including the menu bar/tray icon).
2. In the app data directory, delete `knov.sqlite3-wal` and `knov.sqlite3-shm`
   if present.
3. Copy the chosen backup over `knov.sqlite3`, for example:
   `cp backups/knov-v9-20261220T101500123Z.sqlite3 knov.sqlite3`
4. Start Knov. It will migrate the restored database again (taking a new backup first).

Restoring loses any data recorded after the backup was taken.
