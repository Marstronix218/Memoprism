# Privacy model

Knov keeps raw activity and inference on the Mac. The bundled model processes
profiles, recommendations, chat, and optional Labs features locally. The
app's MCP consent layer delivers minimized context to agents that you approve.
Those agents may then transmit the context to their own cloud models.

## What is collected

The collector records foreground applications, active-window titles when the
user grants Accessibility permission, and timestamps and durations. Selected
Chrome history can include URL, page title, visit time, and recognized search
queries. Supported editors contribute metadata-only save signals and safe
relative Git working-tree paths. Knov never opens source files or Local History
snapshots and filters generated, dependency, hidden, and credential-like paths.

The optional experimental Chrome extension observes only active HTTP(S) tab
metadata, URL, title, start/end and duration. It ignores incognito tabs and has
no content scripts. No screenshots, audio, keystrokes, clipboard, form input,
DOM, or page bodies are captured.

Titles, URLs and search terms can contain private information. Treat the local
SQLite database and backups as sensitive.

## Control before collection

The first-run wizard shows collection details, optional native permission and
Chrome-profile selection, then asks the user to configure exclusions before
collection begins. The shared Rust matcher applies to foreground sampling,
Chrome import and bootstrap, editor metadata and extension ingestion. The
SQLite activity write path provides a second guard. Chrome history is queried
read-only from the source database, including committed WAL data. If Chrome
keeps an exclusive lock on an idle rollback-journal database, Knov validates a
stable in-memory snapshot. Busy WAL databases and changing snapshots are
retried, with no unfiltered temporary disk copy.

- App names are compared case-insensitively.
- Domain exclusions match the domain and its subdomains. Host normalization
  accounts for www, trailing dots, ports, userinfo and internationalized names.
- Local weekday windows are start-inclusive and end-exclusive, including
  overnight windows and daylight-saving changes.
- Browser titles that name an excluded domain are filtered even without a URL.
- Pausing capture closes open foreground activity at the pause boundary. While
  paused, collectors stop and historical backfill cannot add paused intervals.
  Timed pauses resume automatically. Completed pauses remain recorded long
  enough to filter subsequent history imports.
- Desktop domain exclusions and collection policy reach the extension through
  its authenticated status channel. The extension combines its own excluded
  domains with the desktop rules and clears open/queued activity on pause.

On adding an exclusion the app previews existing matched activity and derived
workflow/prediction rows, and offers deletion. Otherwise old data remains
locally available according to its retention window. MCP responses always apply
current exclusions to retained historical activity and derived text.

## Local processing and network paths

| Activity | Data handling |
| --- | --- |
| Model setup | HTTPS download from the pinned model repository and allowed CDN redirects. File size and SHA-256 are verified. No activity is included. |
| Profiles, chat, prediction and discovery | The bundled llama.cpp server receives locally selected context over a Unix socket. No remote inference provider is contacted. |
| Chrome companion | Authenticated local Native Messaging/Unix socket, or development-only loopback HTTP when explicitly enabled. |
| Connecting an agent | Local stdio MCP helper forwards requests over the app's owner-only Unix socket. No MCP HTTP listener, tunnel or relay. |
| Opening a resource | A user-initiated action opens a URL or application. Rendering history does not fetch remote previews. |
| Feedback | Opens an email draft in the user's mail app. Diagnostics are attached only after the user reviews them. |

Developer tooling also downloads dependencies and the pinned llama.cpp release
before building. Normal inference requires no API keys. A one-time migration
attempts to remove legacy provider credentials from macOS Keychain.

## What agents can read

The app stores a SHA-256 hash and a short hint for each separately generated
agent token. Snippets show plaintext tokens once for configuration in client
software. First connection, reported-name changes, new scopes, and wider
ranges require approval. A deny rule overrides an allow rule. A user can pause
all agents or revoke a client or rule; final authorization is checked before
writing a response. See [MCP consent](autonomous-agent.md) for the protocol and
scope details.

| Scope | Typical returned content |
| --- | --- |
| profile | Inferred summary, interests, skills, patterns and user corrections |
| projects | Active projects, workflow titles and step summaries, goals |
| recent_activity | Counts and durations by app and domain, editor counts |
| search | Query-matched aggregates, and relevant memories only when profile is allowed |
| raw_activity | Individual event times, app, sanitized title, and sanitized URL |

Search queries are included only when the grant permits them. Raw URL query
and fragment details are stripped by default. Text is filtered for common
credentials, email-shaped tokens and local paths. Redaction is pattern-based and
cannot reliably detect every private detail. Use exclusions and narrow scopes to
control what agents receive. Raw access has explicit per-client expiry and a
1-hour or 24-hour history range. Output is capped at 32 KiB for summary tools
and 256 KiB for raw activity before framing.

When a connection is approved, context leaves Knov for that agent's process.
Claude, Cursor and Codex may send it to their cloud models. Their own terms
apply. Revoking access stops future reads; it cannot recall prior copies.

## Retention and deletion

- Normal detailed activity is kept for a rolling 30 days. Up to 90 days of
  selected history can be used temporarily for a first profile when the local
  model is ready. Older bootstrap events are purged on successful profiling.
- Profiles, corrections, workflows and other derived documents remain until
  changed, purged or deleted. Workflow mining follows the recent activity
  window and preserves user reviews.
- The MCP audit log records time, agent, tool, scope, range, decision and counts.
  Returned response bodies and plaintext tokens are omitted. Audit rows are
  retained for 90 days, decided requests for 30 days.
- Diagnostics default to off. Local crash reports contain a timestamp with no
  panic message, source location, or backtrace. Usage recording, when enabled,
  stores allowlisted interaction types with no thread identifiers. Shared reports
  contain only version, platform, architecture, period and aggregate counts.
- Completed extension events are discarded after a delivery attempt instead of
  being stored as a persistent queue.

`Delete everything` clears live app-owned SQLite rows including sharing
permissions and audits, clears crash records and legacy drafts, resets settings,
rotates the extension pairing token and removes its Native Messaging manifest.
It also attempts to remove old provider credentials. The action does not clear
Chrome extension storage or model downloads. The model can be removed separately
in Settings.

Logical deletion does not promise forensic erasure. SQLite/WAL pages, APFS
snapshots, backups, exported files, and agent-held copies may persist. Database
migration backups in the protected `backups` directory are described in
[data migrations](data-migrations.md).
