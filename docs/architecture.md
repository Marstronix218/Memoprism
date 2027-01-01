# Architecture

Memoprism is a single-user, local-first macOS application. React renders the UI,
Rust owns native and privacy-sensitive operations, and SQLite stores local
context. The optional Chrome companion adds active-tab timing. The app has no
hosted backend.

| Component | Location | Responsibility |
| --- | --- | --- |
| React/Vite | `apps/desktop/src` | Setup, Now (cross-project ask, continue working, attention), Search, Projects (overview, context, resources, history, agents, workflows), About you, AI apps, Activity, Settings, and under Labs: read-only Workflows, Workflow Discovery and Predictions |
| Rust/Tauri | `apps/desktop/src-tauri/src` | Native IPC, collection, scheduling and application lifecycle |
| `db.rs`, `exclusions.rs`, `capture.rs` | Rust core | SQLite, backups, shared exclusion and pause rules, preview and purge |
| `model/` | Rust core | Pinned model manifest, resumable download, verified model, local inference tasks, llama-server supervision |
| `agent/` | Rust core | Semantic normalization, workflow mining and goal inference |
| `project_registry.rs`, `projects.rs` | Rust core | Project registry (stable `prj_…` ids, names and aliases, status, user-authored context, associations, merge, history, project-linked workflows); the one project list every reader uses |
| `project_resources.rs` | Rust core | Notes, pasted text, imported text files, folder and link references attached to a project; limits, secrets denylist, refresh and removal |
| `project_agents.rs` | Rust core | Per-project agent access (read and report), allowlist edits, and the side-effect-free preview of what an agent would receive |
| `intelligence/` | Rust core | Evidence loading, work sessions, validated session summaries, project memory lifecycle, project understanding, scoped search, briefs and agent context |
| `progress/` | Rust core | Project time, deliverables, task lists, questions about finished work, review and hand-off for the app's own screens. `snapshot.rs` measures once per state of the database for all of them; `review.rs` alone decides whether a confirmed outcome still holds |
| `mcp/` | Rust core | Tool catalog, wire framing, consent evaluation, storage, payload minimization, audit and Unix transport |
| `commands.rs` (`search_work`) | Rust core | Local, model-free search over activity, on-device screen summaries, approved facts and decisions, and Memory for Now; honors exclusions, strips URL query strings, applies the same redaction as chat |
| `bin/memoprism-mcp.rs` | Separate binary | MCP stdio server, forwarding to Memoprism on its protected Unix socket |
| `undo.rs` | Rust core | What it takes to reverse a removal, in memory for up to 60 seconds; the removal itself is committed first |
| `tray.rs`, window handling in `lib.rs` | Rust core | Menu bar status, pause and quit; closing the window hides it and capture goes on |
| `mcp/claude_desktop.rs` | Rust core | Adds the one `memoprism` entry to Claude Desktop's settings on the user's press; atomic, with the previous file kept |
| `diagnostics.rs` | Rust core | Opt-in local crash counts, aggregate usage and mail draft creation |
| `discovery/`, `prediction/` | Rust core | Optional Labs workflow interviews and prediction evaluation |
| `apps/extension` | Optional Chrome extension | Active-tab timing and desktop policy synchronization |
| `bin/memoprism-native-host.rs` | Optional helper | Chrome Native Messaging framing and local socket forwarding |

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
                                                                memoprism-mcp / stdio / agent
```

The frontend uses typed Tauri commands. It does not open SQLite or contact
remote model endpoints directly. Browser preview uses sample data. The local
collector samples every five seconds by default and uses macOS System Events
for foreground app and title metadata. Chrome history databases are read-only and only selected profiles are queried.
For Chrome’s exclusive rollback-journal lock, a stable and validated database
image can be read into memory. WAL changes participate in backfill detection. Editor metadata is limited to safe local
paths and timestamps. Current exclusions and pause spans apply to every
collector and the SQLite activity write path.

## Projects

The registry is the single project list. Every project has a stable id
(`prj_…`); `project_names` maps each name key (current name, aliases, model
names) to one id, so tables keyed by `project_key` resolve through it.
Model-inferred names become `suggested` projects (used for session
attribution, never shown to agents) until the user accepts them; user-created
projects are `active` at once; archived projects keep their data but are not
served to agents. Merge and delete rewrite names, memory, sessions, resources
and allowlists in one transaction.

```text
user (create, rename, context, resources, associations)   model names
        │                                                       │
        └───────────── project_registry ◄── sync_in ────────────┘
                            │ ids + name keys
   work_sessions / memory / reports / resources (by project_key or id)
                            │
            intelligence::understanding (one canonical view)
       ┌────────────┬───────────────┬────────────────┬─────────────┐
   Overview     brief (local,    search_work     chat(project)   MCP get_project_context
   (UI)         copy only)       (project or all) (Agent purpose) (allowlist + grants)
```

- **User-authored context** (`about`, `objective`, `instructions`) lives on the
  project row, never passes through the model, and is never overwritten by
  inference. Only an objective the user wrote or confirmed is ever shown or
  shared; clearing it leaves none.
- **Resources** are private by default. Search and the user's brief read them;
  agents and chat read only those marked shared with agents. Links are stored,
  never fetched; folders are associations, never scanned.
- **Agent access** is an allowlist of project ids per agent plus the existing
  consent grants. `preview_agent_project_context` calls the same
  `mcp::hub::prepare_call` as a real request and writes nothing.
- **Briefs** (`get_project_brief`) render the canonical understanding with the
  sections, length and resources the user picks. They are only copied to the
  clipboard by the user; nothing is sent, and they are separate from what an
  agent is authorized to read.
- **Workflows** stay global. `list_project_workflows` links a workflow to a
  project when at least two, and at least half, of its recorded occurrences
  overlap that project's work sessions. It is read only.

## Context intelligence

`intelligence/` is the single owner of project understanding. React, chat,
briefs and MCP all read the same Rust representation with purpose-specific
filtering; no project understanding is computed in TypeScript (the old
`workRecap.ts` recap remains only as a fallback for topic threads and the
browser preview).

```text
activity_events + screen_segments
  → evidence::load        read-side exclusions, Memoprism's own windows dropped,
                          titles cleaned, URLs without query, no absolute paths
  → sessions::reconstruct deterministic; project attribution via the
                          work_threads matcher, contextual joins (shared
                          distinctive words, same site, within 10 min of the
                          project's own evidence; only shared words can bring
                          in more, and a long stretch needs the project's own
                          words; everyday words in a project's name, like
                          "global", never match or join alone),
                          interruptions, 30-min gaps, per-project so
                          parallel work stays separate; games (`games.rs`)
                          join only through a linked site or a correction
  → work_sessions (+ work_session_events)   incremental refresh every
                          scheduler tick; full rebuild only on first run or
                          when exclusions/projects change
  → summary               deterministic SessionFacts + headline; optional
                          local-model claims (summarize_session), validated
                          against cited evidence before persisting
  → memory_store          project_memory_items with provenance (observed,
                          inferred, user_confirmed, agent_reported) and
                          per-kind lifecycle (current/superseded/historical,
                          open/resolved/stale, recorded, disputed)
  → understanding         ProjectUnderstanding, project-scoped search,
                          brief rendering, agent_context
  → Projects / Now / Search | get_project_brief | chat(project) | MCP get_project_context
```

Refresh cost (release, `cargo test --release refresh_benchmark -- --ignored --nocapture`, 14 days, 4 projects + browsing): ≈10.5k events → active tick 2.5 ms, idle tick 0.3 ms, first full refresh 0.19 s; ≈20k → 4.8 ms / 0.6 ms / 0.39 s; ≈20k with the open session spanning the whole day → 20 ms (rebuild covers that day).

Rules enforced in code and tests:

- A claim needs at least one directly observed evidence line; screen
  summaries (model output) never support a model claim alone. `decision` and
  `completed` need explicit markers in observed, non-search
  evidence; file saves and commits never count as verified completion.
- The model is not asked for objectives, open questions or blockers, and any it
  still returns are dropped. Rows an earlier version guessed stay stored, but
  `MemoryItem::is_retired_guess` (provenance and standing agent reports, never
  wording) keeps them out of every view, count, draft, prompt and agent answer.
  They can be deleted under Earlier guesses, and can still hold back a
  completion without being quoted.
- Weaker sources never overwrite user-confirmed items; conflicts are kept and
  shown as uncertainties. Disputed and forgotten claims are tombstoned (hashed
  words) so inference does not recreate them.
- Open items unsupported for 21 days become `stale`, never "abandoned".
- Deletion, retention and exclusion purges call `intelligence::reconcile` /
  `purge_derived`, which repair or drop sessions and drop derived items whose
  supporting evidence is gone. Exclusions added without a purge hide derived
  text at read time.
- Model work runs in the 60 s scheduler, at most two closed sessions per tick,
  idempotent by input hash, with backoff. Without a model everything except
  inferred claims and narratives keeps working.

Opt-in Git evidence (`platform/git_commits.rs`, setting `git_context_enabled`,
off by default) reads commit subjects, branch and changed file names only
from repositories the editor integration already discovered, and stores them
as `git_commit` activity so retention, exclusions and purges apply unchanged.

Agents read the same understanding through `get_project_context` (range from
`recent_activity`, project content only with `projects`, search queries only
with the grant's flag) and may report progress through
`report_project_update` with a separate, client-specific `project_updates`
grant. Reports are stored as agent-reported, never promoted to confirmed, and
reviewable/deletable in the project. An agent may also suggest the project's
`about`. `project_registry/about_suggestions.rs` keeps it as a draft for the
project page only, and accepting it saves it like the user's own edit.
See [evaluation](evaluation.md) for measured
quality.

### Facts about you

`intelligence/personal_facts.rs` owns personal facts, stored apart from project
memory because they belong to no project. It runs after a profile refresh with
its own numbered, dated digest of the last 30 days; a failure there never fails
the profile refresh.

```text
activity_events → digest by topic and day → local model proposals
  → checks in Rust: wording, evidence on 2+ days, relevance, sensitive topics,
                    duplicates and rejected facts, limits (drops are counted)
  → suggested ── user: Yes / Edit ──► confirmed ──► relevance ──► get_profile, search_context
              └─ user: No ──► rejected (text erased, hashed tombstone)
confirmed plan past its last day (`ends_on`)       → "Still true?" (not shared)
confirmed, nothing for 30 days (plan), 90 (interest, skill, routine) or
          180 (preference); never a decision       → "Still true?" (not shared)
confirmed + reason / ruled out (user only) = decision
decision ── user: Changed my mind ──► replaced (history, not shared) + new decision
```

A decision is a confirmed fact with the user's `reason` or `ruled_out`, or one
the user entered (`category` `decision`), in the same table. So approval,
exclusions, purges, facts going quiet, deletion and the sharing rule need no
second implementation. Project decisions stay in project memory: they are
observed, inferred or reported by agents, belong to one project, and reach
agents only through `get_project_context`. A personal decision is never copied
into a project or the other way round. Project decisions keep the user's reason
and what was ruled out in `project_decision_details`. One the user changed their
mind about stays history: it is left out of agent context, and neither new
evidence nor deleting its successor revives it.

`intelligence/relevance.rs` picks what fits a topic by shared words, without the
model: the same question gives the same answer, and it works before the model
is downloaded. A shared name outranks a related everyday word ("hotel" and
"trip"), which counts only when no name matches. A kind ("what are my plans")
counts only when no subject is named. Agents are told to send related words, and
an empty answer says that nothing matched.

The sharing rule is applied where the MCP payload is built, including the
checks for plans that ended and facts that went quiet, so it does not depend on scheduled upkeep. In-app chat
and work search use the same approved facts and decisions (`for_question`), before
the inferred profile. They run on the Mac only and do not change what an agent
gets.

Ask goes one step further (`for_question_by_meaning`): the on-device model reads the
approved facts, says what the question is part of, and picks the facts that help,
because words cannot tell that Kyoto is in Japan. Facts sharing a name with the question
stay whatever it picks; loose matches need its pick. If it fails, matching by words is
used. It is given the same approved facts and nothing else. A question about what was
seen or done ("When did I read about zebras?", `period::asks_what_happened`) skips the
pick: the activity answers it, and only facts it names come along.

An answer is shown while it is written. `chat` sends each piece to the window over a
channel; what it returns, and what the next question sees, is the whole answer. A server
that answers in one piece still works. Before the first word the model reads the facts,
picks, and reads the evidence. When the user starts typing, `prepare_chat` has it read
what every question shares (Ask's instructions, then the facts), and llama-server keeps
that for the question, in a prompt cache of at most 1 GB. `eval/ask_speed.rs` measures the
wait with and without it:
`MEMOPRISM_TEST_MODEL_PATH=<model.gguf> cargo test --lib eval_real_model_ask_speed --
--ignored --nocapture`. After preparing, the pick still writes 20 to 45 tokens and the
answer still reads its evidence, up to about 2,500 tokens, which is most of the wait.

A shorter form for the pick (one line instead of JSON, 18 tokens on average) was measured
and not used: it found 99 of 110, but brought an unrelated fact into 24 of 150.

`eval/question_facts.rs` holds three made-up people with 150 labeled questions, 40 of
which no fact answers. Matching by words finds 20 of 110; the bundled model finds 100 and
brings an unrelated fact into 14 of 150 (31 of 33 and 2 of 45 for the person whose
questions were never used to adjust the prompt). Measure again with
`MEMOPRISM_TEST_MODEL_PATH=<model.gguf> cargo test --lib
eval_real_model_question_facts -- --ignored --nocapture`.

A time in the question says where to look. `intelligence/dates.rs` reads named dates
("on December 3", "in September", "last Friday", "3 days ago", "between December 3
and 5") by rule, in English; a date without a year is the latest one that has begun,
and a question that looks ahead names none. `asked::span` turns it into the range that
search, Ask and project search use. When that range is older than the 30 days activity
is kept, the result says that the activity was deleted and lists the decisions saved
then that still hold; Ask answers a first question with that, without the model.
`eval/date_questions.rs` holds the test questions, twenty of which nothing can answer.

## Local inference

`ModelProvider` isolates inference tasks from runtime implementation. The only
production implementation supervises the bundled llama.cpp server. The GGUF
file is downloaded from a pinned revision, verified by length and SHA-256, and
loaded through a Unix socket with a per-session key. The server has no cloud
implementation. Ready status activates profile/chat and model-assisted Labs
features. Normal collection, agent consent, and deterministic workflow mining
work while the model is absent. The child process exits on app shutdown.

## Storage and migration

SQLite holds raw event metadata, work sessions, the project registry
(projects, names, associations, resources, events, session overrides),
project memory (items, evidence links, tombstones, and what the user says about decisions), personal facts and decisions (same three parts, plus counts), agent project reports, retained profiles and corrections, workflows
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
