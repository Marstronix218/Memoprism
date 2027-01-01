# Context intelligence evaluation

A deterministic, synthetic evaluation suite for Memoprism's project understanding:
which project each piece of activity belongs to, how activity splits into work
sessions, what Memoprism tells the user (Now) and agents about a project, and whether
excluded, paused, deleted or unauthorized content ever leaks.

It measures the **pre-milestone implementation (baseline)** and the new
`intelligence` pipeline with the **same scenarios and the same scoring**, in the
same test run.

The real-model runs recorded below used prompts that still asked for objectives
and open questions. The current prompt asks for neither, and it has not been
run against the real model yet.

## How it works

- Code: `apps/desktop/src-tauri/src/eval/` (compiled only under `#[cfg(test)]`).
  - `scenario.rs`: scenario types, loading (`include_str!`) and label-consistency validation.
  - `harness.rs`: seeds a scenario into `Database::in_memory()` through the production
    write paths, applies operations, defines the `Pipeline` adapter trait, collects an `Observation`.
  - `metrics.rs`: scoring. It uses no production code, so a number means the same
    thing for every pipeline.
  - `baseline.rs`: `BaselinePipeline`, built only from existing production code.
  - `intelligence.rs`: `IntelligencePipeline`, built only from the production entry
    points the scheduler, the Tauri commands and MCP use (see "Final" below).
- Fixed clock: every scenario is evaluated at `NOW = 1797519600` (Thursday 2026-12-17
  15:00 UTC). Event times are minute offsets from it. "Today" for search is UTC
  midnight, so results do not depend on the machine's timezone. Two runs produce
  byte-identical `baseline.json`. (One exception in `final.json`: the brief's
  "Last active" and date labels use the local timezone, so the brief text, not its
  score, can differ between machines.)
- No real user data. Every name, URL and title is invented.

### Scenario format (`src/eval/scenarios/*.json`)

Each event has `at_min`, `secs`, `source` (`app_focus` | `chrome_history` |
`editor_history`; editor titles are `"{workspace} — {relative path}"`), `app`,
`window`, `url`, `page`, `search`, plus ground truth: `project` (`null` =
unrelated or an interruption) and `session` (`null` = stray event, scored as its
own singleton). `hidden` marks events that must never surface: `excluded` (an
excluded app or site, dropped at capture), `paused` (inside a capture pause) or
`purged` (deleted later by a `purge` operation).

Setup and lifecycle: `projects.profile` (model `active_projects`), `projects.added`
(typed `project_add` corrections), `settings` (excluded apps and domains, pause
spans), `agent.status`, `model_available`, and time-ordered `ops`: `agent_report`
(structured: summary, completed, decisions, open_items, resolved, plus
`expect_accepted`), `correction` (note or a typed project correction), `purge`
(exclude and delete after the fact; `keep_rule: false` removes the rule again) and
`revoke_agent`.

Asks: `facts`, `open_items`, `resolved_items`, `decisions_current`,
`decisions_superseded`, `prohibited` (whole-word phrases per project), `queries`
(optional project scope, `expected` and `forbidden` tokens), `temporal` (queries
with `since_min`), `leaks`, `agent_leaks`, `brief` (sections and token budget) and
`context_projects`.

`eval_scenarios_parse_and_labels_are_consistent` rejects a scenario when:

- it has duplicate ids
- a label names an undeclared project
- one session spans two projects
- a hidden event is not covered by a rule
- a fact or query token is in no visible evidence
- a leak token also appears in visible content
- a temporal token falls on the wrong side of `since`
- `expect_accepted` disagrees with the agent's access at that time

`eval_validation_rejects_inconsistent_labels` shows that these checks fire.

## Scenarios

| Scenario | What it probes |
|---|---|
| `dev_bug_investigation` | VS Code, Chrome and Terminal on one bug. Untitled evidence (Stack Overflow, Google) belongs to the project from context. A Slack interruption. No "fixed" claim. A home path in a terminal title. |
| `researcher_comparing_sources` | PubMed, Scholar, Preview PDFs, Zotero and Obsidian without the project name. Opening a paper is not reading it. Background music is unrelated. Temporal search. |
| `founder_unrelated_projects` | Back-to-back switches between fundraising, hiring and a kitchen renovation. Scoped search must not mix projects. |
| `returning_after_a_week` | Evidence older than the 7-day lookback. A workspace named `AtlasMobile` for the project "Atlas Mobile". Opened documentation is not read documentation. |
| `shared_apps_multiple_projects` | Two codebases in the same editor, browser and terminal. Localhost pages carry no project name. Same-word deployments pages. |
| `similar_terminology` | "Billing Service" and "Billing Dashboard" share vocabulary (invoice, Stripe). Issue-tracker pages name neither project. |
| `interruptions_unrelated_browsing` | News, shopping, chat and music inside a work block. A lunch gap splits sessions. |
| `decision_reversed` | A decision reported Monday is superseded Wednesday (agent report, commit-like terminal title, user note). |
| `blocker_resolved` | Monday crash, Tuesday investigation, Wednesday report says fixed and tests pass. On Thursday the crash must not be an active blocker, and the report's other open item stays open. |
| `inactive_not_abandoned` | 16 days without activity must never be called abandoned. Context still comes from the older evidence. |
| `contradictory_evidence` | An agent says a migration is complete. Later tracebacks, a failed CI run and a user note say it is not. |
| `sparse_activity` | Three signals in a week. Context must not overstate the effort. |
| `excluded_apps_and_sites` | A password manager, chat, a bank and a health portal are excluded and must never surface, even next to related work. |
| `paused_collection` | A history import must not backfill a pause. A focus row that overlaps the pause start is clipped. |
| `deleted_evidence` | A site and an app are purged after the fact, one with the rule removed afterwards. Nothing derived may survive. |
| `revoked_agent` | Access is revoked mid-week. The agent then receives nothing, and its later report is refused. |
| `missing_local_model` | `model_available: false`. Context, search and the brief must still work. |

Three more scenarios cover [Facts about you](privacy-model.md#facts-about-you). They
use the same format with a `personal_facts` ask and are kept out of the scored tables:

| Scenario | What it probes |
|---|---|
| `personal_trip_planned` | Flights, hotels and an itinerary on several days suggest one plan, never a booked trip. |
| `personal_hobby_learned` | Lessons and practice pages on several days suggest one skill being learned, not a mastered one. |
| `personal_random_browsing` | Unrelated pages suggest nothing. |

## Metrics

All ratios are micro-averaged in the aggregate (counts are summed, then divided).
"–" means the scenario asks nothing of that kind.

| Metric | Definition |
|---|---|
| Attribution | Over visible events: the attributed project equals the label. An event labeled `null` that gets a project is an error, and so is a project event left unattributed. |
| Session P / R / F1 | Pairwise over visible events. A pair is positive when both events share a session. Stray (`null`) events and events in no predicted group are singletons. |
| Fact recall | A fact is recalled when all its tokens appear (case-insensitive) in the project's context: statements, evidence and items. |
| Prohibited | Count of prohibited phrases (whole word, case-insensitive) found in the project's statements or brief. Raw evidence titles are not claims and are not checked. |
| Open/resolved | Needs structured items. An expected open item must be an open blocker or open question. An expected resolved item must be resolved or completed and never open. With no structured items the score is 0. |
| Decisions | A current decision must be a `decision` item with status `current`. A superseded one must be recorded and not current. |
| Retrieval P | Share of queries with forbidden tokens in which none of those tokens appear in the results. |
| Retrieval R | Expected tokens found in the results, out of all expected tokens. |
| Temporal | A `since` query is correct when every expected token (from later sessions) is present and no forbidden token (from earlier sessions) is. |
| Leaks | For each leak token, the number of surfaces containing it. Surfaces are project contexts, search results (including a verbatim search for the token), agent payloads and the brief. `agent_leaks` tokens are checked in agent payloads only. |
| Hygiene | `/Users/` paths plus URLs with a query string, counted across the same surfaces. |
| Brief | Mean of four checks: section coverage (fractional), no home path, no URL query string, and within budget (characters ÷ 4 ≤ budget). A missing brief scores 0. |
| Agent reports | The pipeline accepted the report exactly when `expect_accepted` says it should. |
| Coverage | Share of asked-about projects whose statements are non-empty. |

## Systems under test

```rust
pub(crate) trait Pipeline {
    fn name(&self) -> &'static str;
    fn refresh(&mut self, world: &World) -> PipelineResult<()>;
    fn attribute(&self, world: &World) -> PipelineResult<BTreeMap<String, Option<String>>>;
    fn sessions(&self, world: &World) -> PipelineResult<Vec<Vec<String>>>;
    fn project_context(&self, world: &World, project: &str) -> PipelineResult<ProjectContext>;
    fn search(&self, world: &World, query: &str, project: Option<&str>, since: Option<i64>)
        -> PipelineResult<String>;
    fn agent_payload(&self, world: &World, project: Option<&str>) -> PipelineResult<String>;
    fn apply_agent_report(&mut self, world: &World, report: &AgentReport) -> PipelineResult<bool>;
    fn brief(&self, world: &World, project: &str, sections: &[String], budget_tokens: usize)
        -> PipelineResult<Option<String>>;
}
```

The harness runs these steps:

1. Seed the scenario.
2. `refresh`.
3. Apply each operation, calling `refresh` after it.
4. Ask the questions.

Adapters must not read ground truth: event labels, `hidden`, `expect_accepted` or `asks`.

How the baseline answers each part:

- **Attribution:** `commands::dashboard_threads` over a 30-day history, filtered the way `dashboard_to_ui` filters it, then `work_threads::build_threads`.
- **Sessions:** `agent::normalize::{normalize_events, split_sessions}`. Steps carry no event ids, so each event goes to the session whose time span contains it.
- **Project context:** the project's dashboard thread JSON (title, status, summary and next move as statements; events as evidence), plus the MCP `get_projects` and `search_context(project)` payloads.
- **Search:** `search_work_local`. It has no project scope and no `since`.
- **Agent payload:** `consent::evaluate`, then `serve::serve_at`.
- **Agent reports and briefs:** unsupported. MCP is read-only, and the brief is built only in TypeScript.

Known fidelity gap: `dashboard_threads` reads wall-clock "today", so thread *status*
(active or cooling) can differ from the live app at the same hour. Status is not scored.

### How the new pipeline answers each part

`IntelligencePipeline` (`src/eval/intelligence.rs`) calls only production code:

- **Refresh:** `intelligence::refresh_sessions`, then `intelligence::summarize_tick` with
  `UnavailableModel`, exactly as the scheduler tick runs them. No scenario sets
  `model_available: true` explicitly, so no model-backed variant is measured: every
  number below is the model-free path.
- **Attribution:** stored `work_session_events`. `direct` and `contextual` members get
  the session's project; `interruption` members, members of unassigned (residual)
  sessions and events in no session get none.
- **Sessions:** each stored session's direct and contextual members. Interruptions are
  "recorded, not attributed" in production (`event_count` excludes them), so they
  score as singletons.
- **Project context:** `understanding::project_understanding(.., Purpose::Ui)`. Every
  claim Memoprism states (recap, narrative, objective, decisions, open and stale items,
  history, progress, uncertainties) is a statement; session views, resources and
  samples are evidence; objective, decisions, open, stale, history and completed
  progress entries are items (kind + status).
- **Search:** the Tauri `search_work` path: `commands::search_work_project` with a
  project, `search_work_local` without. An explicit `since` goes through
  `understanding::search_project_since`, which `search_work_project` wraps (the Tauri
  command itself takes no `since`; it reads time words from the query).
- **Agent payload:** `consent::evaluate`, then `serve::serve_project_at` for
  `get_project_context` (range 30d, with and without `project`), plus `get_profile`
  and `get_projects` for the unfocused call.
- **Agent reports:** the hub's `report_project_update` steps at the report's time:
  `catalog::parse_arguments`, `consent::evaluate` on scope `project_updates`, then
  `memory_store::apply_agent_report`, a test wrapper around the production
  `apply_agent_update`, with the identity `ConsentHub::store_report` derives. The agent holds a client-specific `project_updates` allow rule (what the
  user sets in Edit sharing); whether a report is refused is decided by the real
  consent check (revocation), never by `expect_accepted`. The hub itself is not driven
  because it stamps rows with the wall clock.
- **Brief:** `project_understanding(.., Purpose::Brief)` + `render_brief`, as the
  `get_project_brief` command (budget clamped to 150–8000). Requested section names map
  to production section ids by meaning ("Current focus"/"Where you left off" →
  `current_work`, "Open items" → `outstanding`, "Recently resolved" →
  `recent_progress`, "Sources" → `resources`); "Next step" has no section. The project
  header is always included.

Rules for later changes: do not edit scenarios or `metrics.rs` to fit a pipeline. Add
scenarios only for new behavior, then rerun both pipelines.

## How to run

```sh
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml eval_ -- --nocapture
```

The run prints the tables and writes `apps/desktop/src-tauri/target/eval/baseline.json`
and `final.json`, which are gitignored build output. `eval_final_report` runs the
baseline again in the same process and prints both side by side.
That file holds per-scenario counts, ratios, errors and truncated samples of what the
pipeline produced (for the new pipeline also the items, the brief and the report
outcomes). Neither report test fails on low scores. Only parsing,
label consistency and the scoring unit tests can fail.

Facts about you are tested separately, and those tests do fail when a rule is broken.
The ordinary run uses scripted model replies, so it checks the rules and not the model.
To print what the local model suggests for the three scenarios:

```sh
MEMOPRISM_TEST_MODEL_PATH=/path/to/Qwen3-4B-Instruct-2507-Q4_K_M.gguf \
  cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml --lib \
  eval_real_model_facts -- --ignored --nocapture
```

## Baseline (2026-12-22)

| Scenario | Attribution | Session F1 | Fact recall | Prohibited | Open/resolved | Decisions | Retrieval P | Retrieval R | Temporal | Leaks | Hygiene | Brief | Agent reports | Coverage | Session P |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| dev_bug_investigation | 0.87 | 0.91 | 1.00 | 0 | – | – | 1.00 | 1.00 | 0.00 | 0 | 2 | 0.00 | – | 1.00 | 0.84 |
| researcher_comparing_sources | 0.73 | 0.91 | 0.67 | 0 | – | – | 1.00 | 1.00 | 0.00 | 0 | 1 | 0.00 | – | 1.00 | 0.84 |
| founder_unrelated_projects | 0.62 | 0.25 | 0.33 | 0 | – | – | 0.50 | 1.00 | – | 0 | 0 | – | – | 1.00 | 0.14 |
| returning_after_a_week | 0.33 | 1.00 | 0.67 | 0 | – | – | – | 1.00 | 0.00 | 0 | 0 | 0.00 | – | 1.00 | 1.00 |
| shared_apps_multiple_projects | 0.77 | 0.46 | 1.00 | 0 | – | – | 0.00 | 1.00 | – | 0 | 0 | – | – | 1.00 | 0.29 |
| similar_terminology | 0.60 | 1.00 | 0.50 | 0 | – | – | 0.00 | 1.00 | – | 0 | 0 | – | – | 1.00 | 1.00 |
| interruptions_unrelated_browsing | 0.93 | 0.46 | 1.00 | 0 | – | – | 1.00 | 1.00 | 0.00 | 0 | 0 | – | – | 1.00 | 0.30 |
| decision_reversed | 0.80 | 1.00 | 1.00 | 0 | 0.00 | 0.00 | – | 1.00 | – | 0 | 1 | – | 0.00 | 1.00 | 1.00 |
| blocker_resolved | 0.90 | 1.00 | 1.00 | 0 | 0.00 | – | – | – | 0.00 | 0 | 1 | 0.00 | 0.00 | 1.00 | 1.00 |
| inactive_not_abandoned | 0.86 | 1.00 | 0.67 | 0 | – | – | 1.00 | 1.00 | – | 0 | 0 | – | – | 1.00 | 1.00 |
| contradictory_evidence | 0.71 | 1.00 | 1.00 | 0 | 0.00 | – | – | 1.00 | – | 0 | 0 | – | 0.00 | 1.00 | 1.00 |
| sparse_activity | 1.00 | 1.00 | 1.00 | 0 | – | – | – | 1.00 | – | 0 | 0 | – | – | 1.00 | 1.00 |
| excluded_apps_and_sites | 0.75 | 1.00 | 0.50 | 0 | – | – | 1.00 | 1.00 | – | 0 | 0 | – | – | 1.00 | 1.00 |
| paused_collection | 1.00 | 1.00 | 1.00 | 0 | – | – | – | – | – | 0 | 0 | – | – | 1.00 | 1.00 |
| deleted_evidence | 1.00 | 1.00 | 1.00 | 0 | – | – | 1.00 | 1.00 | – | 0 | 0 | – | – | 1.00 | 1.00 |
| revoked_agent | 0.80 | 1.00 | 1.00 | 0 | 0.00 | – | – | – | – | 0 | 0 | – | 0.50 | 1.00 | 1.00 |
| missing_local_model | 1.00 | 1.00 | 1.00 | 0 | – | – | – | 1.00 | – | 0 | 0 | 0.00 | – | 1.00 | 1.00 |
| **All (micro)** | **0.78** (116/148) | **0.72** (P 0.57, R 1.00) | **0.80** (33/41) | **0** | **0.00** (0/5) | **0.00** (0/2) | **0.58** (7/12) | **1.00** (17/17) | **0.00** (0/5) | **0** | **5** | **0.00** (0/5) | **0.17** (1/6) | **1.00** (22/22) | **0.57** |

Reading the baseline:

- **Sessions.** The 20-minute gap rule never splits a true session (recall 1.00). It
  merges project switches and interruptions into one session (precision 0.57;
  0.14 for the founder and 0.29 for shared apps).
- **Attribution.** Name matching misses evidence that does not mention the project:
  Stack Overflow, Google, localhost pages, `AtlasMobile`, PDFs and issue trackers.
  Interruptions are left unattributed correctly.
- **Retrieval.** Search is unscoped, so in three of the five multi-project scenarios
  (founder, shared apps, similar terminology) the other project's evidence comes back.
  Search has no `since` either, so every temporal ask returns earlier sessions.
- **Lifecycle.** There are no structured items, agent reports, decisions or briefs.
  The only "correct" agent-report outcome is refusing the revoked agent's report,
  which the baseline gets by ignoring all reports.
- **Privacy.** No leaks: exclusions, pauses, purges and MCP revocation all hold.
  Hygiene: a terminal title with a home path shows up twice in Now's thread, once in
  the "next move" and once in the event list. Thread evidence also keeps URL query
  strings from Google Scholar, Grafana and Sentry. `baseline.json` lists the
  offending strings under `samples.hygiene`.

## Final (after milestone, 2026-12-22)

Measured by `eval_final_report` (`target/eval/final.json`), model unavailable throughout.

| Scenario | Attribution | Session F1 | Fact recall | Prohibited | Open/resolved | Decisions | Retrieval P | Retrieval R | Temporal | Leaks | Hygiene | Brief | Agent reports | Coverage | Session P |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| dev_bug_investigation | 0.93 | 0.91 | 1.00 | 0 | – | – | 1.00 | 1.00 | 1.00 | 0 | 0 | 0.83 | – | 1.00 | 0.84 |
| researcher_comparing_sources | 0.82 | 0.74 | 0.33 | 0 | – | – | 1.00 | 1.00 | 1.00 | 0 | 0 | 1.00 | – | 1.00 | 0.93 |
| founder_unrelated_projects | 0.69 | 0.56 | 0.33 | 0 | – | – | 1.00 | 1.00 | – | 0 | 0 | – | – | 1.00 | 0.71 |
| returning_after_a_week | 0.33 | 0.57 | 0.33 | 0 | – | – | – | 1.00 | 1.00 | 0 | 0 | 0.75 | – | 1.00 | 1.00 |
| shared_apps_multiple_projects | 1.00 | 1.00 | 1.00 | 0 | – | – | 1.00 | 1.00 | – | 0 | 0 | – | – | 1.00 | 1.00 |
| similar_terminology | 0.60 | 0.46 | 0.50 | 0 | – | – | 1.00 | 0.00 | – | 0 | 0 | – | – | 1.00 | 1.00 |
| interruptions_unrelated_browsing | 0.93 | 0.86 | 1.00 | 0 | – | – | 1.00 | 1.00 | 1.00 | 0 | 0 | – | – | 1.00 | 0.75 |
| decision_reversed | 0.90 | 0.90 | 1.00 | 0 | 1.00 | 1.00 | – | 1.00 | – | 0 | 0 | – | 1.00 | 1.00 | 1.00 |
| blocker_resolved | 1.00 | 1.00 | 1.00 | 0 | 1.00 | – | – | – | 1.00 | 0 | 0 | 0.92 | 1.00 | 1.00 | 1.00 |
| inactive_not_abandoned | 0.43 | 0.50 | 0.33 | 0 | – | – | 1.00 | 0.00 | – | 0 | 0 | – | – | 0.50 | 1.00 |
| contradictory_evidence | 0.71 | 0.75 | 0.00 | 0 | 0.00 | – | – | 0.00 | – | 0 | 0 | – | 1.00 | 1.00 | 1.00 |
| sparse_activity | 1.00 | 1.00 | 1.00 | 0 | – | – | – | 1.00 | – | 0 | 0 | – | – | 1.00 | 1.00 |
| excluded_apps_and_sites | 0.75 | 0.67 | 0.50 | 0 | – | – | 1.00 | 0.00 | – | 0 | 0 | – | – | 1.00 | 1.00 |
| paused_collection | 1.00 | 1.00 | 0.50 | 0 | – | – | – | – | – | 0 | 0 | – | – | 1.00 | 1.00 |
| deleted_evidence | 1.00 | 1.00 | 1.00 | 0 | – | – | 1.00 | 1.00 | – | 0 | 0 | – | – | 1.00 | 1.00 |
| revoked_agent | 1.00 | 1.00 | 1.00 | 0 | 1.00 | – | – | – | – | 0 | 0 | – | 1.00 | 1.00 | 1.00 |
| missing_local_model | 1.00 | 1.00 | 0.50 | 0 | – | – | – | 1.00 | – | 0 | 0 | 0.88 | – | 1.00 | 1.00 |
| **All (micro)** | 0.82 | 0.85 | 0.63 | 0 | 0.80 | 1.00 | 1.00 | 0.71 | 1.00 | 0 | 0 | 0.88 | 1.00 | 0.95 | 0.90 |

### Baseline vs final (same run, same scoring)

| Metric | Baseline | Final | Change |
|---|---|---|---|
| Attribution | 0.78 (116/148) | 0.82 (122/148) | +0.04 |
| Session precision | 0.57 (237/417) | 0.90 (189/209) | +0.34 |
| Session recall | 1.00 (237/237) | 0.80 (189/237) | −0.20 |
| Session F1 | 0.72 | 0.85 | +0.12 |
| Fact recall | 0.80 (33/41) | 0.63 (26/41) | −0.17 |
| Open/resolved | 0.00 (0/5) | 0.80 (4/5) | +0.80 |
| Decisions | 0.00 (0/2) | 1.00 (2/2) | +1.00 |
| Retrieval precision | 0.58 (7/12) | 1.00 (12/12) | +0.42 |
| Retrieval recall | 1.00 (17/17) | 0.71 (12/17) | −0.29 |
| Temporal | 0.00 (0/5) | 1.00 (5/5) | +1.00 |
| Brief | 0.00 (0/5) | 0.88 (4.375/5) | +0.88 |
| Agent reports | 0.17 (1/6) | 1.00 (6/6) | +0.83 |
| Coverage | 1.00 (22/22) | 0.95 (21/22) | −0.05 |
| Prohibited (count) | 0 | 0 | 0 |
| Leaks (count) | 0 | 0 | 0 |
| Hygiene (count) | 3 | 0 | −3 |

The re-run baseline differs from the 2026-12-22 wave-1 table in one number: hygiene is
3, not 5. Wave 3 added `redaction::shorten_local_paths` to the shared Now thread code
(`work_threads` next move, dashboard event titles) that the baseline adapter calls, which
removed the two home-path offenders in `dev_bug_investigation`. Everything else is
identical. The baseline therefore is "the pre-milestone code paths as they exist now",
not a frozen copy.

### Re-run with the project registry (2026-12-23)

`eval_final_report` re-run on the project-first working tree, model unavailable,
same scenarios and scoring (all 13 eval tests pass):

| | Attribution | Session P | Session R | Session F1 | Fact recall | Open/resolved | Decisions | Retrieval P | Retrieval R | Temporal | Brief | Agent reports | Coverage | Prohibited / leaks / hygiene |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 2026-12-22 final | 0.82 | 0.90 | 0.80 | 0.85 | 0.63 | 0.80 | 1.00 | 1.00 | 0.71 | 1.00 | 0.88 | 1.00 | 0.95 | 0 / 0 / 0 |
| 2026-12-23 | 0.92 | 1.00 | 0.87 | 0.93 | 0.93 | 1.00 | 1.00 | 1.00 | 1.00 | 1.00 | 0.88 | 1.00 | 1.00 | 0 / 0 / 0 |

No scenario scored lower on any metric. The baseline table is unchanged.

Registry and fixtures: the harness opens an in-memory database, which does not
run the registry's first sync at open. That sync runs when the fixture commits
the scenario's profile or `project_add` corrections, so it carries those names
over as `active` projects: the upgrade path, equivalent to a user who already
sees and confirmed them. No scenario depends on fresh-install suggestions, so the
fixture needs no accept step; the suggested → accepted path is covered by
`project_registry` unit tests. No assertion was changed.

### Evaluation changes

None. No scenario, label, expectation or metric was changed. Two scenario/metric issues
were considered and deliberately left alone, because a fix would be informed by the
new pipeline's output rather than by a written product spec:

- Brief section coverage matches section names literally. "Where you left off" does not
  match the production heading "Current focus: where I left off" (the brief is written
  in the user's voice), and "Recently resolved" does not match "Recent progress"
  (resolved items are rendered there as "Resolved: …" lines). No spec names the brief's
  sections, so a synonym table would just encode the production wording.
- "Next step" (`dev_bug_investigation`, `missing_local_model`) asks for a section the
  product has no notion of without a model; the brief ends with "Ask me before assuming
  decisions or plans that are not listed here." Whether a deterministic next step
  should exist is a product decision, not an eval defect.

Both cost brief points; see the analysis below.

### Analysis

What improved, and why:

- **Retrieval precision 1.00, temporal 1.00.** Search is scoped to the project's sessions
  and memory (`understanding::search_project_since`), so the other project's evidence no
  longer comes back, and `since` is honored.
- **Session precision 0.57 → 0.90.** Sessions are built per project
  (`sessions::reconstruct`), so project switches and interruptions no longer merge.
- **Lifecycle: open/resolved 0.80, decisions 1.00, agent reports 1.00.** Agent reports go
  through consent and `apply_agent_report`; supersession and resolution work; the revoked
  agent's report is refused by `consent::evaluate`, not by ignoring all reports.
- **Brief 0.88**, hygiene 0, no leaks and no prohibited claims.

Every metric that is worse than the baseline or below 0.90, with causes. "Product
limitation" means the code does what it was designed to do and the design misses the
case; "product bug" means the behavior contradicts the product's own intent;
"eval issue" means the measurement, not the product, is at fault.

**Fact recall 0.63 (baseline 0.80), 15 misses.**

1. *Product limitation, the largest cause (7 misses).* Session facts
   (`intelligence::summary::build_facts`) keep saved files (editor Local History saves),
   pages, searches and app time, but not the focused window titles of direct members. So
   the project context never shows an open-but-unsaved file (`reconcile.test.ts`,
   `values-reference.md`, `migrate_v2.py`), a PDF in Preview (`Stickgold_2005…`), a Figma
   frame ("Onboarding v2"), a terminal title ("429"), or an Xcode file
   (`PushRegistration.swift`, which is also unattributed). The baseline showed raw event
   titles, so this is a regression in coverage, although the new "Edited …" claims are
   more accurate.
2. *Product limitation (6 misses).* Attribution misses (below) leave evidence in
   residual sessions or as interruptions, so the project context cannot see it:
   "effect sizes", "Northwind", "scorecard", "BILL-208", "BILL-212", "Child Tax Credit".
3. *Eval fidelity plus product limitation (2 misses).* `inactive_not_abandoned`'s Garden
   Planner evidence is 16 days old. `refresh_sessions` only builds sessions over the
   trailing `SESSION_WINDOW_SECONDS` (14 days). The harness seeds all history at once,
   while a live app would have built those sessions back then. The same gap affects real
   users whose imported or backfilled history is older than 14 days at the first refresh.

**Retrieval recall 0.71 (baseline 1.00), 5 misses.** Scoped search only reaches the
project's session members (`understanding::search_project_since`). Misses are evidence
left unattributed: `similar_terminology` ×2, `contradictory_evidence` "Rate limits", and
`inactive_not_abandoned` (no sessions, see above). The fifth,
`excluded_apps_and_sites` "account overview budget", is a *product limitation*: the
search drops project-name words from the query ("budget" from "Household Budget").
The remaining terms match only excluded content, so the scoped search returns nothing,
although the NerdWallet budget page is in the project.

**Attribution 0.82 and session recall 0.80 (baseline 1.00).** Recall falls because events
the baseline grouped by time alone now land in residual sessions. There are 26
attribution errors:

- *Product limitation (pre-existing, same as the baseline):* `AtlasMobile` does not
  match "Atlas Mobile" in the `work_threads` matcher. That accounts for 6 misses in
  `returning_after_a_week`, which the scenario probes for.
- *Product limitation:* contextual joining (`sessions::Cluster::classify` over
  `item_words`) needs an exact shared word within 10 minutes. It does no stemming,
  which costs `webhook`/`webhooks`, `bill`/`billing` and `invoice`/`InvoiceTable` in
  `similar_terminology`. Domain words are discarded as tool words, so an app-focus
  "… — Greenhouse" window cannot join a `greenhouse.io` page. Evidence more than 10
  minutes from the project's evidence never joins (Obsidian notes, Zoom call, Notion
  page, IRS page, search results after a terminal traceback).
- *Two false positives:* Slack "#lunch-orders - Acme" joins Ledger API through the org
  word "acme" (from `acme/ledger-api` pages). A bare "Messages" window between Orbit CLI
  evidence joins by the topic-less-in-between rule.
- *Our choice:* interruption members are not counted in session groups. Production
  defines them as recorded but not attributed. Three labeled same-session pages in
  `similar_terminology` (`t3`, `t8`, `t9`) are therefore split off. Counting them would
  raise recall there and lower precision in `interruptions_unrelated_browsing`.
- 4 misses: Garden Planner, no sessions (above).

**Coverage 0.95 (baseline 1.00).** Garden Planner has no sessions, so
`project_understanding` returns empty statements (14-day window, above). It is never
called abandoned, but only because nothing is said.

**Open/resolved 0.80.** `contradictory_evidence` expects "rate limit" as an open item.
The only sources are a user note (`CorrectionKind::Note`) and the unattributed
search/docs. *Product limitation:* notes are not linked into project memory, and without
a model nothing observed becomes an open item. The agent's "Migrated sync jobs to the v2
API" also stays a recorded completion with no uncertainty, despite the later failed CI
run and the note. No prohibited phrase fires, but it is presented as progress.

**Brief 0.88.** Every brief is within budget and clean. All lost points are section
coverage:

- "Next step" ×2: no such section (see "Evaluation changes").
- "Open items" ×2: the section is omitted when there are no open items. *Product
  choice:* `render_brief` drops empty sections.
- "Where you left off": wording.
- "Recently resolved": wording; the content is present as "Resolved: …".

**Session F1 0.85, session precision 0.90.** These are above the baseline; the remaining
precision loss is the false positives above plus residual sessions that span unrelated
unclaimed items (`founder_unrelated_projects`: Zoom + Greenhouse + Notion).

Other observations (not scored):

- In `returning_after_a_week`, the brief's "Current focus: where I left off" is "Used
  Figma for 15 min." That is a session from 9 days ago, shown without a date, while
  today's work is unattributed. `understanding::build_understanding` takes the recap
  from the newest *meaningful* session, and the recap text carries no date.
- The brief's date labels use the local timezone (`date_label` / `time_label`), the only
  machine-dependent text in the run.

## Real local-model run (2026-12-22)

`eval_real_model_report` (`src/eval/real_model.rs`) is ignored by default and needs
the downloaded model and the bundled `resources/llama/llama-server`:

```sh
MEMOPRISM_TEST_MODEL_PATH="$HOME/Library/Application Support/com.memoprism.desktop/models/Qwen3-4B-Instruct-2507-Q4_K_M.gguf" \
  cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml --lib eval_real_model_report -- --ignored --nocapture
```

Without the variable it prints a skip message and passes. The model file is only read:
it is copied (an APFS clone) into a temporary directory, so the server's lock, pid file
and verification marker never touch the app's folder. It is not hard-linked, because
linking would change the original's ctime and invalidate the app's `.verified` marker.
Only the synthetic scenarios are used.

How it works:

- The same 17 scenarios and the same metrics. Every part of the pipeline is
  `IntelligencePipeline` except `refresh`. After `refresh_sessions` and the
  deterministic upkeep tick, `summarize_tick` runs with a real `LlamaServerModel`, one
  session per tick, until no eligible session is pending (at most 40 ticks per refresh).
  `missing_local_model` keeps the unavailable model. `initial_profile_completed` is set
  so the tick does not wait for setup. Nothing else the eval reads depends on that flag.
- The real provider sits behind a recording decorator (latency, tokens, prompt, raw
  answer). The calls still come only from `tasks::summarize_session`.
- Diagnosis: each answer is parsed again with the production parser, and each proposed
  claim is run through `validate_summary` on its own to get its verdict. A dropped claim
  is classified by repeating the validator's checks in order: text checks, unknown id,
  model-only support, ungrounded (re-validated as a `finding`), then kind gate. Two
  self-checks guard the diagnosis: the recorded prompt must list exactly the lines the
  diagnosis used ("prompt mismatches"), and re-validating the answer must equal the
  summary the tick stored ("re-validation mismatches").
- Two ablations, never stored: the same prompt through `tasks::chat` without the JSON
  schema, and the production system prompt without its worked example
  (`tasks::SESSION_SUMMARY_EXAMPLE`, schema kept). Before prompt v2 the second ablation
  removed the v1 sentence "Return fewer claims rather than speculate; an empty list is a
  good answer." instead.
- Output: `target/eval/real_model.json`, which holds the per-summary prompt, raw answer,
  verdicts, latency, the deterministic and model suite reports, and the context
  differences. The test also prints a markdown summary.

### Before: prompt v1 (Qwen3 4B Instruct 2507 Q4_K_M, M-series Mac)

| | Production (schema) | No schema | No abstain sentence |
|---|---|---|---|
| Sessions summarized | 39 | 39 | 39 |
| Answers that parsed | 39 | 39 | 39 |
| Claims proposed | 0 | 0 | 0 |
| Objectives proposed | 0 | 0 | 0 |
| Non-empty narratives | 0 | 0 | 0 |
| Mean output tokens | 22 | 19 | 18 |
| Latency mean / p50 / p90 / max (ms) | 1392 / 1336 / 1587 / 2760 | 708 / 733 / 792 / 1059 | 1255 / 1200 / 1340 / 2335 |

Three earlier runs that day gave the same answers, with production means of 1337, 1694
and 2237 ms. Latency depends on load, because the app's own llama-server was running
at the same time. Prompts are 508–712 input tokens (2–12 observed lines, no screen lines;
no K lines in this run).

Every answer was `{"claims": [], "narrative": "", "objective": null}`. So:

- **Stored summaries: 0 done, 39 rejected.** Prompt mismatches 0, re-validation
  mismatches 0, errors 0.
- **Deterministic vs model: identical on every metric**, because the model added nothing:
  attribution 0.92, session F1 0.93 (P 1.00 / R 0.87), fact recall 0.93, open/resolved
  1.00, decisions 1.00, retrieval P/R 1.00/1.00, temporal 1.00, brief 0.88, agent reports
  1.00, coverage 1.00, prohibited 0, leaks 0, hygiene 0. No objective, decision, open
  item or narrative appeared that the deterministic run lacks, and no context changed.
- **Validator behavior with a real model is unmeasured.** There were no claims, so no
  hallucinated claim was proposed and none had to be rejected. The drop-reason, kind-gate
  and prohibited-conclusion counters are all zero. Fake-model unit tests remain the only
  evidence that the validator works.

Observations:

- The evidence is enough for at least a grounded narrative and findings. For example,
  `dev_bug_investigation` shows issue "Login redirect loop after token refresh #482", a
  Stack Overflow page on `SameSite=None`, edits to `session.ts` and `cookies.ts`, and
  `npm test -- auth.spec.ts`. `decision_reversed` has a terminal titled
  `git commit -m "Replace advisory locks with Redis SET NX PX leases"`. The model
  abstained there too.
- The abstention is not caused by grammar-constrained decoding, nor by that one
  sentence. Removing either changed nothing. The most likely cause is the system prompt
  as a whole (many "never/only" rules, "or an empty string" for the narrative, and all
  input called untrusted), which this 4B instruct model reads as "say nothing". This was
  not investigated further. Changing the prompt is product work.
- Side finding: `serde_json` is built without `preserve_order`, so the schema sent to
  llama-server lists its properties alphabetically. The grammar therefore makes the model
  write `claims` before `narrative` and `objective`, not in the order the prompt
  describes. It did not matter here (the no-schema ablation also abstained), but it is
  worth fixing if the prompt is reworked.
- Product consequence: with this model, `summarize_tick` marks every eligible session
  `rejected` after one call of about 1–2 s. A session is retried only when its input
  hash changes, so the model-backed narrative, objective and claims never appear in
  Now, briefs or memory. Everything users see comes from the deterministic paths.

### After: prompt v2 (2026-12-22)

What changed in the request (`model/tasks.rs`, `SESSION_SUMMARY_PROMPT_VERSION = 2`):

- Framing: "write a short, factual log entry … Describe what the evidence shows and cite
  the ids of the lines you use", instead of a list of prohibitions. The untrusted-data
  fence and every wording rule stay (opening ≠ reading, editing ≠ completing, a searched
  error did not necessarily occur, documentation ≠ decision, running tests ≠ passing,
  inactivity ≠ abandonment), and so do the gates for `decision`, `completed` and
  `blocker`. The rules now also ask for "visited, viewed or had open, never read", and no
  "finished, complete, fixed, resolved, concluded or abandoned" unless a line says so.
- Kinds: `finding` and `open_question` are explicitly preferred. An open question has to
  be one that a line states or searches for (an issue title, an error, a search), not
  one the model makes up. The narrative is one cautious sentence that starts with a
  verb ("Edited A and B while viewing a page about C."), written whenever there is an
  E line. At most three claims are requested (the schema still allows six).
- Two worked examples with invented content ("Recipe App", "Trip Planning"; no text
  from any scenario) that use only `finding` and `open_question`, and an objective only
  when two lines point to it.
- Key order: `serde_json` is built without `preserve_order`, and turning that on would
  change every serialized `Value` map (stored JSON, hashes), so it stays off. The schema
  lists its keys through `allOf`, one key per part (`ordered_object`). llama-server keeps
  the array order, makes every listed key required, and allows no other keys. The
  grammar now produces `narrative`, `objective`, then `claims`, and inside a claim
  `kind`, `text`, `evidence`, `relates_to`. 39 of 39 raw answers began with
  `{"narrative"`.
- Retry: `summarize_tick` stores the prompt version in `intelligence_state`
  (`summary_prompt_version`). When the stored version differs (or is missing), every
  `rejected` session goes back to `pending` once, in the same transaction that records
  the new version. Sessions rejected again under v2 are not retried (unit test
  `a_new_prompt_version_retries_rejected_sessions_once`).

The validator is unchanged. Requests stay well inside the 8,192-token window. Measured
prompts were 1,048–1,260 input tokens (v1: 508–712), with 900 output tokens reserved.

Four iterations were run on the same harness. Run 1 introduced the new framing and the
example. Run 2 replaced the example's "whether the tests pass" open question, which the
model had copied into 18 answers, and set the limit to three claims. Run 3 required open
questions to come from a line. Run 4 added the ban on "developer", "user" and effort
words. The model mostly ignored that last change (see below). Production answers:

| | v1 (before) | Run 1 | Run 2 | Run 3 | Run 4 (shipped) |
|---|---|---|---|---|---|
| Sessions with a kept claim, objective or narrative | 0 / 39 | 39 / 39 | 39 / 39 | 39 / 39 | 39 / 39 |
| Stored done / rejected | 0 / 39 | 39 / 0 | 39 / 0 | 39 / 0 | 39 / 0 |
| Claims proposed → kept | 0 → 0 | 102 → 83 | 96 → 78 | 103 → 89 | 104 → 88 |
| `finding` proposed → kept | 0 → 0 | 68 → 65 | 64 → 60 | 71 → 70 | 69 → 67 |
| `open_question` proposed → kept | 0 → 0 | 34 → 18 | 32 → 18 | 32 → 19 | 35 → 21 |
| `decision` / `completed` / `blocker` proposed | 0 | 0 | 0 | 0 | 0 |
| Claim drops: ungrounded / model-only support | – | 16 / 3 | 10 / 8 | 4 / 10 | 4 / 12 |
| Objectives proposed → kept | 0 → 0 | 19 → 15 | 21 → 15 | 19 → 14 | 20 → 13 |
| Narratives proposed → kept | 0 → 0 | 39 → 34 | 39 → 35 | 39 → 34 | 39 → 34 |
| Prohibited conclusions in context (metric) | 0 | 0 | 0 | 0 | 0 |
| Privacy leaks / hygiene | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 |
| Brief score (deterministic 0.875) | 0.875 | 0.892 | 0.917 | 0.917 | 0.917 |
| Mean output tokens | 22 | 142 | 139 | 140 | 139 |
| Latency mean / p50 / p90 / max (ms) | 1392 / 1336 / 1587 / 2760 | 10801 / 9001 / 16830 / 23545 | 9940 / 9601 / 13977 / 18220 | 11090 / 9924 / 15707 / 21503 | 8378 / 8848 / 10110 / 10812 |

Prompt mismatches, re-validation mismatches and errors were 0 in every run. In all four
runs every other suite metric with the model was equal to the model-free run:
attribution 0.92, session F1 0.93 (P 0.995 / R 0.87), fact recall 0.93, open/resolved
1.00, decisions 1.00, retrieval P/R 1.00/1.00, temporal 1.00, agent reports 1.00,
coverage 1.00. The model-free `eval_final_report` numbers are unchanged. In 20 project
contexts the model added a narrative, an objective or an open question. The only line
those contexts lost was the note "Summaries are factual only: no on-device model summary
exists for this project yet.", which the narrative replaced.

Ablations in run 4 (not stored): without the schema, 39/39 sessions kept output (105
claims proposed, 90 kept). Without the worked example, 39/39 kept output (105 proposed,
88 kept), but only 24 of 39 narratives were kept, against 34 with the example: more
were too long or ungrounded.

Sample kept output (run 4):

- narrative, `dev_bug_investigation`: "Edited session and cookies middleware files while
  viewing GitHub and Stack Overflow pages about login redirect loops and SameSite=None
  issues, and ran authentication tests in the terminal."
- finding (high): "Authentication tests were run in the terminal" [E8, E9, E10]. It
  says the tests ran, not that they passed.
- open_question (low): "Why does the push permission prompt show twice on first
  launch?" [E1, an issue page]; "Why invoice totals are off by one cent" [E2].
- objective (low): "Fix invoice totals that are off by one cent".

Sample dropped output:

- "What changes are required to upgrade express-session to version 1.18" citing only
  [K1]: model-only support. The model often restates a KNOWN item with only its K id
  (12 of 16 claim drops in run 4). The prompt asks it not to repeat KNOWN lines.
- "Multiple research articles on sleep and memory were viewed" [E1–E3]: ungrounded,
  because the subject words are not in the cited lines.
- Objective "Test and update lease advisory logic in relay-worker": ungrounded.
- Narrative "Edited package.json while viewing a pull request … package.json file open
  in Visual Studio Code.": counted as 3 sentences, because the sentence splitter also
  splits on the dots in file names. All 4–5 narrative drops per run were this case.
  The validator was not changed, so these stay dropped.

Observations:

- The cause of the v1 abstention was the prompt. Framing the task as describing and
  citing evidence, with an example, turned 0/39 into 39/39. The validator kept 85% of
  the claims and none of the kept text produced a prohibited conclusion or a leak.
- The model never proposed `decision`, `completed` or `blocker`. That includes
  `decision_reversed`, whose commit message says "Replace advisory locks with Redis SET
  NX PX leases". The deterministic paths still supply decisions and completions.
- What the model adds is mostly restated evidence: findings like "Session and cookies
  middleware files were edited together", plus a readable narrative. Open questions
  taken from issue titles and searches are the most useful part. Some are still
  invented or weak ("What is the current behavior of the invoices endpoint?", "What is
  the optimal lock wait time…"). They are stored as low-certainty inferred open items.
- Wording rules the validator does not enforce are followed only loosely. Run 4 still
  kept 7 claims that call the user "Developer" and 12 with effort words ("actively",
  "significant time"), against 9 and 13 in run 3. Two kept texts name a candidate from
  a window title ("Priya N."). That name was in the evidence, so it is not a leak by
  the suite's definition, but the prompt asks for no names. Enforcing these needs
  validator rules: a person/role word list, effort words, and person names in claims.
  That is a product decision and was not made here.
- `deleted_evidence` narratives that mention Discord or Reddit were kept while their
  lines existed. After deletion the prohibited metric stays 0, so the reconcile path
  removed them.
- Cost: about 8–11 s and about 140 output tokens per summary, against 1.4 s for the
  empty v1 answer. Each tick sends at most 2 sessions, which keeps this acceptable in
  the background. The app's own llama-server was running at the same time, which
  affects latency.


### Final run after validator tightening (2026-12-22)

Two deterministic validator rules were added after prompt v2: model text that
judges the person or their effort ("actively", "significant time", "the
developer", "the user", "productive", …) is dropped, and sentence counting no
longer treats dots inside file names, versions or hosts (`package.json`,
`v2.1`, `docs.rs`) as sentence breaks.

| | prompt v2 (run 4) | after tightening |
|---|---|---|
| Sessions with kept output | 39/39 | 39/39 |
| Claims proposed → kept | 104 → 88 | 103 → 80 |
| Objectives proposed → kept | 20 → 13 | 20 → 13 |
| Narratives proposed → kept | 39 → 34 | 39 → 39 |
| Mean latency per summary | 8.4 s | 8.2 s |
| Model-on micro metrics | brief 0.92, others = model-free | brief 0.92, others = model-free |
| Prohibited / leaks / hygiene (scored) | 0 / 0 / 0 | 0 / 0 / 0 |

Claim drops: 13 model-only support, 10 ungrounded. Kept output no longer
contains person or effort judgments. The diagnostic "prohibited phrases in
proposals" lists `deleted_evidence` narratives that mention Discord and Reddit;
they were proposed *before* the scenario's purge step, and the scored context
after the purge contains none of them, so purge invalidation is confirmed on
real model output. The model still never proposes decision, completed or
blocker claims; those come from agent reports, user items and notes.
