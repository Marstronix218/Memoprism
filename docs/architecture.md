# Architecture

Knov is a single-user, local-first macOS application. React renders the UI,
Rust owns native and privacy-sensitive operations, and SQLite stores local
context. The optional Chrome companion adds active-tab timing. The app has no
hosted backend.

| Component | Location | Responsibility |
| --- | --- | --- |
| React/Vite | `apps/desktop/src` | Setup, Now (ask/search, where you left off, context brief), Agents, Memory, read-only workflows, Threads, Activity, Settings |
| Rust/Tauri | `apps/desktop/src-tauri/src` | Native IPC, collection, scheduling and application lifecycle |
| `db.rs`, `exclusions.rs`, `capture.rs` | Rust core | SQLite, backups, shared exclusion and pause rules, preview and purge |
| `model/` | Rust core | Pinned model manifest, resumable download, verified model, local inference tasks, llama-server supervision |
| `agent/` | Rust core | Semantic normalization, workflow mining and goal inference |
| `mcp/` | Rust core | Tool catalog, wire framing, consent evaluation, storage, payload minimization, audit and Unix transport |
| `commands.rs` (`search_work`) | Rust core | Local, model-free search over activity, on-device screen summaries and Memory for Now; honors exclusions, strips URL query strings, applies the same redaction as chat |
| `bin/knov-mcp.rs` | Separate binary | MCP stdio server, forwarding to Knov on its protected Unix socket |
| `diagnostics.rs` | Rust core | Opt-in local crash counts, aggregate usage and mail draft creation |
| `discovery/`, `prediction/` | Rust core | Optional Labs workflow interviews and prediction evaluation |
| `apps/extension` | Optional Chrome extension | Active-tab timing and desktop policy synchronization |
| `bin/knov-native-host.rs` | Optional helper | Chrome Native Messaging framing and local socket forwarding |

## Data flow

```text
foreground app + window ──┐
selected Chrome history ──┼── shared exclusions + pause ── DB guard ── SQLite
metadata-only editor ─────┤                                             │
optional Chrome extension ┘                                             │
                                                                        ├── workflow mining
                                                                        ├── local model (Unix socket)
                                                                        └── MCP consent + minimized data
                                                                                │
                                                                   protected Unix socket
                                                                                │
                                                                knov-mcp / stdio / agent
```

The frontend uses typed Tauri commands. It does not open SQLite or contact
remote model endpoints directly. Browser preview uses sample data. The local
collector samples every five seconds by default and uses macOS System Events
for foreground app and title metadata. Chrome history databases are read-only and only selected profiles are queried.
For Chrome’s exclusive rollback-journal lock, a stable and validated database
image can be read into memory. WAL changes participate in backfill detection. Editor metadata is limited to safe local
paths and timestamps. Current exclusions and pause spans apply to every
collector and the SQLite activity write path.

## Local inference

`ModelProvider` isolates inference tasks from runtime implementation. The only
production implementation supervises the bundled llama.cpp server. The GGUF
file is downloaded from a pinned revision, verified by length and SHA-256, and
loaded through a Unix socket with a per-session key. The server has no cloud
implementation. Ready status activates profile/chat and model-assisted Labs
features. Normal collection, agent consent, and deterministic workflow mining
work while the model is absent. The child process exits on app shutdown.

## Storage and migration

SQLite holds raw event metadata, retained profiles and corrections, workflows
and goal reviews, prediction/Discovery state, configuration, agent client
hashes/grants/requests/audit and optional local usage events. App-data schema
changes have a protected consistent backup before migration or repair.
The old autonomous execution tables are dropped without removing workflows or
goal reviews. Reopening an already-current database requires no backup. See
[data migrations](data-migrations.md), [privacy](privacy-model.md) and
[MCP consent](autonomous-agent.md).

## Consent transport

The app listens on a mode-0600 Unix socket. The same-user check, per-agent
random tokens, frame limits and concurrency cap guard the transport. The
stdio server owns tool schemas and forwards calls. The consent hub is the
sole authority for identity, grants, connection approval, scope checks and
audit. Payload generation filters current exclusions and redacts/caps output.
Final authorization and identity are checked under locks through the response
write. There is no MCP HTTP or relay server.

The optional extension uses its existing Native Messaging/Unix socket path.
A loopback HTTP development mode exists only in the compatibility feature.
It is separate from MCP. See the [optional setup](alpha-setup.md#optional-chrome-extension-setup).
