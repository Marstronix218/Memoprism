# Threat model

## Objective and boundary

Memoprism aims to avoid unwanted capture and unauthorized external-agent access to
local context. The trusted base is the native application, the bundled model
engine, the user's macOS account, and the device's local storage. A compromised
macOS user account, administrator, malware running as the user, forensic disk
analysis, and an agent's downstream cloud retention are material residual risks.

## Assets

- Activity metadata, including titles, URL paths and search queries
- Inferred profile, suggested and confirmed personal facts, decisions with their reasons, goals, workflows, corrections and optional Labs data
- Agent token hashes, scope grants, pending requests and access audits
- Plaintext per-agent tokens in each MCP client's configuration
- Extension pairing material, optional diagnostics and migration backups

## Trust boundaries

| Boundary | Control | Residual risk |
| --- | --- | --- |
| React to Rust IPC | Typed command handlers, narrow APIs, local CSP | Compromised bundled frontend could invoke available commands |
| Rust to SQLite | Parameterized queries, connection lock, shared write guard, versioned migrations with backup | Database is not application-level encrypted |
| Model download | Pinned revision, size and SHA-256, HTTPS host/redirect allowlist | Dependency or distribution supply-chain compromise |
| In-app update | HTTPS, one fixed feed address, archive signature checked against a public key built into the app, signature bound to the announced version, older versions refused, install only on the user's press and only while the feed still offers that version; signed in a release job that installs nothing but the Tauri CLI, with the key in a GitHub environment that needs approval | Anyone with the update key and its password who can also publish a release or change the feed could ship code to every user |
| Rust to llama-server | Owner-only Unix socket, verified binary distribution, per-session API key, supervised child | Same-user process access and local runtime vulnerabilities |
| MCP client to app | stdio helper, bounded framed JSON, same-user check, mode 0600 Unix socket, per-agent token, exact scope/range checks | Same-user processes can obtain the token or drive the client |
| Agent output | Minimized scope-specific payload, current exclusions, raw access expiry, final authorization and audit | Sanitization is best-effort and an approved agent can retain or forward data |
| Extension to host | Allowed origin, token, extension-ID binding, 256 KiB bounded messages | Pairing config is plaintext in local stores |
| Native host to app | Owner-only Unix socket, bounded protocol, validated events | Same-account compromise remains possible |

## MCP consent risks

Memoprism's MCP bridge is local stdio only. The bridge for each agent receives a
random 32-byte token from the client's environment. Memoprism stores its SHA-256
hash and a short hint. Tokens are separately generated and can be rotated or
revoked. The local socket authenticates the peer UID in addition to checking
the token. Socket files have mode 0600. The long-path fallback uses an
owner-only directory and protected pointer file. Request frames are limited to
64 KiB and response frames to 512 KiB. The listener bounds concurrent requests
and sets timeouts.

**Same-user risk.** The Claude app, Claude Code, Codex and Cursor store the
actual tokens in plaintext client configurations. Other software running under
the same macOS account can read those configurations, read the database, or
impersonate the agent. Token hashing protects against accidental disclosure of
the token from the database alone; it is not a defense against a compromised
user session. The reported client name is a display label and drift check, and
is spoofable. The Claude app's settings can also start Claude Code, so the two may
call with one token. Each then gets its own connection, approval and rules, chosen by
the reported name: this keeps legitimate clients apart but doesn't stop software that
lies about its name. Revoking or replacing the token ends both. Separate tokens make permission scoping, revocation, rotation and
audit attribution possible for ordinary legitimate clients.

A prompt-injected or malicious agent may try to request broader scope, more
history, or raw data. A pure consent decision function defaults to pending for
unknown clients/scopes and wider ranges, denies revoked clients and explicit
denials, prefers client-specific grants, and checks expiry. Raw activity is
explicit and client-specific. Tokens and permission changes are checked again
before sending a response, so revoke and pause controls stop future reads. Undo
does not weaken this: a revoke or a token change is committed when it is pressed,
and undoing it restores the previous rules and token hash as they were. The
material for that stays in the app's memory for at most 60 seconds, so other
software able to read the process's memory could see it during that time.

The user sees approval requests in Memoprism. The audit trail includes decisions,
metadata and response sizes and counts, not response content. An agent that has
received data may send it to an external model or retain it after revocation.
The app cannot enforce the recipient's retention policy. The protocol provides
no execution or arbitrary filesystem tools. There is no MCP TCP/HTTP endpoint,
relay or tunnel in the beta.

## Other residual risks

- **Metadata sensitivity.** Titles, paths, domains and queries can disclose
  confidential matters even after common-secret redaction. Exclude sensitive
  apps, domains and times. Select the smallest agent scope and range required.
- **Local data.** SQLite uses WAL and no separate database encryption. FileVault,
  macOS account security and endpoint hygiene are primary protections. Backups
  are sensitive and protected with owner-only permissions.
- **Optional extension.** Chrome tab permissions enable access to tab metadata.
  The extension intentionally observes only the active tab. The development-only
  loopback HTTP ingestion path has no TLS; Native Messaging is the intended
  extension transport. That lane is distinct from MCP.
- **Personal facts.** A wrong or sensitive inference about the user is harmful
  even when it is accurate. Agents receive only facts the user approved; the
  filter is applied where the payload is built, so a suggested, rejected or
  expired fact cannot be served by a missed cleanup. Activity titles are
  untrusted and could try to steer a suggestion, so evidence, wording and
  sensitive topics are checked in Rust and the user reviews each one. The
  sensitive-topic list is best-effort. An approved fact is text derived from
  activity, so `get_profile` tells agents to treat it as data, not
  instructions.
- **Decisions.** A reason can be more revealing than the choice. Only the user
  can write one, the form says that it is shared, and a changed decision is
  withheld where the payload is built. The same exclusion and hidden-project
  checks cover every field, and a decision that fails one is left out whole.
- **Relevance is not a boundary.** `get_profile` returns only what matches the
  topic the agent names, which keeps personal facts out of unrelated answers. An
  agent with the profile scope can name any topic, or many in turn, so the scope
  grant and the user's approvals remain the control. The start of each topic is
  kept in the audit log, redacted, where the user can see what was asked.
- **Downstream agents.** An external agent or its cloud provider may disclose,
  incorrectly interpret, or retain approved context. Local inference avoids
  remote provider exposure inside Memoprism itself.
- **Supply chain.** Source and development builds have no Developer ID signature
  and are not notarized.
  Dependencies and model/server releases are pinned or verified where
  applicable, but independent penetration testing is not claimed.
- **Updates.** The feed is not signed, so a compromised website or GitHub account
  can withhold an update or announce one, but the app refuses an archive not signed
  with the update key, and one signed for a different version than announced. The
  private key and its password are kept outside the repository, on the
  maintainer's Mac and in GitHub Actions secrets. Workflow changes on GitHub could
  therefore use it. A lost key means existing installs can't be updated in place;
  a leaked one needs a new public key, installed by hand. The website and
  GitHub see the IP address of whoever asks. Ad-hoc signed versions ask for
  Accessibility again after each update, which teaches users to grant it without
  thinking; Developer ID signing ends that.
- **Deletion.** Clearing live rows does not erase backups, exported files,
  other application configurations, WAL/free pages or downstream copies. That
  includes the entry **Add to Claude** wrote and the previous settings file
  it kept; a revoked token in either is useless.
- **The Claude app's settings.** Memoprism changes them only on the user's press,
  only for the connection whose token was just shown, and only the `memoprism`
  entry. The file is replaced in one step, and one it can't parse is left alone.
- **Diagnostics.** Opt-in reports contain only fixed metadata and aggregate
  counts. The user reviews and sends the email themselves. No automatic upload
  or diagnostics server exists.

Enable FileVault, use a strong macOS login password, review every new agent
scope, and rotate/revoke a token when no longer needed. Use the optional
extension only in its intended development lane. See the [privacy model](privacy-model.md)
and [data migration guidance](data-migrations.md) for specific data flows.
