# Claude Code implementation prompt · Memoprism as automatic work memory

You are the lead engineer and product designer in the existing Memoprism repository. **Implement, test and review these changes end to end using Claude Code's native subagents.** Start with a short plan, then carry it through. The deliverable is working software, revised tests and an evidence-based release assessment. This is a follow-up to the project progress implementation and audit fixes already on this branch.

## The product decision

**You do the work. Memoprism remembers it.**

Memoprism is a local-first work memory for people juggling multiple projects on a Mac. A user can add a project after starting work, recover relevant history, compare time across projects, reopen useful materials and prepare an accurate update. They should get value with no task list, model, AI account, browser extension or cloud integration.

Design for someone returning to a project after three weeks. Within 30 seconds they should be able to identify the latest meaningful work, find the relevant artifact, see how time was spent and recognize any known outstanding commitment. Treat that as a usability goal to validate with people. Automated tests alone cannot prove it.

**Stop inferring a user's objective from activity. Stop generating open questions to fill gaps in the model's knowledge.** Activity establishes what was observed. The user can supply intent. External tools can provide explicit status under existing permissions. Evidence that someone visited a page, edited a file or spent an hour in an app does not establish why they did it, whether they finished, or what they owe someone.

This brief supersedes older product guidance that encouraged guessed objectives or speculative open questions. Keep the working project progress features and the seven earlier audit fixes. Read `CLAUDE.md`, `AGENTS.md`, `DESIGN.md`, `README.md`, `docs/privacy-model.md`, `docs/data-migrations.md` and `docs/testing.md`. Use the earlier prompts in `docs/project-progress/` as history. Do not replay their changes, apply their audit patch or follow their older instructions about launching the app.

## Coordinate the implementation

Check the working tree and current branch. Preserve unrelated edits. The reference revision is `bf12d77`. Verify the live code before editing. Stay on the current branch. No commits, publishing, real user histories, new dependencies, new collectors, external writes or changes to the parked extension.

Keep this local-first. Preserve opt-in screen context, selected browser profiles, exclusions, retention, redaction, deletion, per-project sharing grants and separate consent for `report_project_update`. Keep imported sources private by default. Claude or ChatGPT can combine an authorized project handoff with cloud context they already have. Do not add Gmail, Drive, GitHub or Notion connectors, automatic tracker edits, new permission requests or a second task manager. Keep the weekly review and per-project update editable before copying.

Use the Agent tool to run three independent read-only investigations in parallel. Ask for concrete file paths, symbols, risks and regression tests.

1. Trace session summarization through validation, storage, legacy rows, prompt feedback, search, chat, project briefs and MCP.
2. Trace progress, task identity, review eligibility, contradictions, time attribution, snapshots, correction locks and the three reproduced defects below.
3. Trace first-use and returning-user flows across Projects, Now, project detail, source imports, preview data, keyboard navigation and desktop tests.

As lead, reconcile the results into one source policy and a small Rust/TypeScript contract. Assign implementation subagents explicit, disjoint ownership. A practical split is native memory and model, native progress, project UI, and frontend invalidation. Give the memory owner `intelligence/summary.rs`, including the headline fix. Give the progress owner the browser attribution fix. Keep shared types, fixture coordination, integration and final verification with the lead. Sequence dependent edits and shared test files. Have each subagent report files, checks and unresolved risks. Do not let agents run competing full builds or benchmarks. After integration, use fresh independent reviewers for privacy and product correctness. Resolve findings and retest.

## 1. Establish one rule for what may appear

| Information | Required behavior |
| --- | --- |
| Activity and resources | Show eligible observations, timestamps, source links and measured durations. Use precise verbs. A browser visit supports “Viewed”, a recorded edit supports “Edited”. |
| Project, work type and deliverable attribution | Keep evidence-backed, correctable grouping. Keep uncertain time unassigned when appropriate. |
| Project objective | Optional, explicitly set or accepted by the user. The saved project context takes precedence. Preserve eligible earlier user-confirmed objectives. An attached brief, project description or milestone can supply wording if the user deliberately adopts it. Never promote text automatically. |
| Pending work | Show explicit user-added or user-confirmed commitments, unfinished items from the latest eligible imported list, or specific unresolved items explicitly reported by an authorized agent. Preserve attribution and the date of the source. |
| Confirmed progress | Keep confirmed outcomes separate from observed work and externally reported status. Show who supplied a claim. An imported task marked done is a dated source statement. Time, a save, a PDF or a commit alone never proves completion. |
| Unknown intent or status | Omit the claim. A lack of known obligations does not mean a project is complete. Preserve genuine error, missing-coverage and privacy states. |

Keep explicit questions the user chose to track, including those added from a source. Preserve resolving, reopening, editing, dismissing, forgetting, undo and any existing data-management controls. Deduplicate by stable project, source and item identity. Keep stale or historical information available where appropriate without presenting it as a current obligation. Never manufacture an objective from an agent's summary. The existing agent report contract has no objective field. Leave its permissions and schema intact.

## 2. Remove the behavior throughout the data path

Fix the cause at generation, persistence and read time. A CSS change or a stricter model prompt alone fails this task.

- Start in `apps/desktop/src-tauri/src/model/tasks.rs`. Update the session summary prompt, examples, version, output schema and tests. Stop requesting objectives and open questions. Keep useful, supported factual extraction. Handle older or unexpected model responses safely, including a response containing both a good finding and a prohibited guess.
- In `intelligence/summary.rs`, inspect `validate_summary`, `validate_claim` and `validate_objective`. Reject unsupported claims. Remove the path that converts a weak blocker into a low-certainty question. A search for an error is insufficient to establish a blocker. An observed failure can remain useful as factual evidence or an internal warning against an incorrect completion.
- In `intelligence/mod.rs` and `intelligence/memory_store.rs`, trace `apply_session_summary`, `known_lines`, `apply_agent_report` and user mutations. Prevent fresh model guesses from being written or fed back to the model. Preserve the `OpenQuestion` kind where it stores genuine user or agent items. Use provenance, status, current source and permissions, not a keyword blacklist, a question mark or a minimum citation count.
- Handle existing databases. A prompt version bump alone only requeues rejected summaries in the reference build. Old successful `summary_json`, project memory, stale entries, cached narratives and derived recaps can still contain guesses. Prefer a shared read-time eligibility rule with targeted invalidation. If persisted derivations need migration, use the repository's reversible, idempotent migration and backup patterns. Do not wipe history, rewrite user text, lose genuine confirmations, revive forgotten items, force a full model rerun or require a fresh install. Preserve access needed to manage or delete old records.
- Inspect `intelligence/understanding.rs` for the learned-objective fallback and `inferred_objective`, open and stale items, direct memory readers, search, briefs, chat and agent context. Inspect `progress/facts.rs::open_items`, `progress/review.rs`, `progress/overview.rs`, `progress/report.rs`, `project_agents.rs` and MCP. Apply consistent eligibility to labels, counts, “next” suggestions, review candidates, copyable text and structured payloads. Preserve backward-compatible field shapes where required. Existing raw activity search must still find the actual issue or page. A retired guess must never return as a project fact, instruction or obligation.
- Preserve evidence used internally to block unsafe completion proposals. A newer private import can invalidate a completion without its text appearing in a handoff. Confirmations, source status, approval, and delivery are distinct. Preserve the current rules for conflicting, reopened, cancelled and already-finished tasks, including after merge, restart and undo.

## 3. Redesign the experience around resuming work

Start in `apps/desktop/src/components/projects/ProjectOverview.tsx`. Reuse the current navigation, components, typography, theme and accessibility patterns. Keep all existing useful actions reachable. Prefer removing redundant sections to adding a dashboard inside a dashboard.

1. **Where you left off.** Lead with the latest meaningful eligible artifact or session, its application, when it was last seen, and a safe action. Reuse existing recap, discovery, source, resource and activity-link logic. Prefer the last useful project item over a generic tab title. Never describe viewed content as changed without evidence. Eliminate speculative narratives about purpose.
2. **What you worked on.** Show recorded time, work type and deliverable breakdowns. Make evidence and correction easy to find. On the comparison page, replace generic “Recorded work” filler with useful facts when available. For example, “Pricing · 1h 30m across two Figma versions” and “Last viewed Homepage v2”. Avoid inventing a next action.
3. **Recent work and resources.** Keep a short dated trail with an expandable history and deduplicated relevant files, pages, designs and issues. Preserve existing imports, match review and exclusion controls. Reopen an exact artifact only when a permitted, validated target is available. If only an app can be opened, say “Open Figma”. If neither is safe, offer the corresponding activity record. Never fabricate paths or URLs from titles.
4. **Confirmed progress and Pending work.** Show these only when eligible content exists. Replace the noisy “Still open” presentation with a concise list of actual outstanding items. Do not display empty obligation cards, zero-value questions or “nothing left” claims. Retain a discoverable Add action outside any conditionally hidden section. Keep source labels and dates, corrections, resolve and undo.
5. **Optional objective.** Move editing into the existing project context controls. When explicitly set, it may appear as a compact secondary line on Overview. When unset, remove the entire objective card, including the empty call to action. Clear means clear. Do not restore a guess. Keep project creation frictionless.

Review `ProjectContextTab.tsx`, `ProjectSources.tsx`, `ProjectDiscoveries.tsx`, `ProjectProgress.tsx`, `ProjectMemory.tsx`, `AgentPayload.tsx`, `NowPage.tsx`, `App.tsx`, `progress/ProjectRowDetail.tsx`, `lib/workRecap.ts`, previews, sample data and relevant copy. In particular, `ProjectOverview` merges two feeds, project understanding and progress. Fix both and keep the same eligibility rules across views. Check fallback history grouping and the Preview and Copy paths. Reuse `useContextField`, `reopenableWebUrl` and existing source confirmation controls. Avoid a blanket rename of unrelated prompts or user-entered questions. Keep user-initiated Q&A.

On Projects, retain Today, Last 7 days, Last 30 days, work type, deliverables, supported comparisons, common scales, sorting, filters, expansion and weekly review. Keep the impossible previous-30-day comparison unavailable. Consolidate the redundant empty Unassigned work panel with “See and assign” while preserving useful discovery when there are no active projects. At 920 × 640, aim to show two project names and comparable totals before scrolling in the standard two-project fixture. Check 1180 × 780, long Japanese and English titles, keyboard traversal, focus restoration, screen readers and wrapping. Do not shrink type to hide layout problems.

## 4. Make review optional and worth the interruption

Keep the existing review and undo workflow distinct from Pending work. Every proactive question needs a specific, material consequence the user can understand before answering.

- Allow a concrete conflict with a previously confirmed outcome, or a known task with strong matching work evidence and a meaningful status decision. An uncertain attribution belongs in the existing correction flow when correcting it would materially change project totals. Never ask the user to explain an arbitrary page, tell the app what an untitled file contains, or infer a team's purpose.
- Inspect `progress/review.rs` for `Finished`, `Guessed` and `Recheck`. A model guess alone must not generate a review. Preserve evidence-based confirmation and conflict handling. Do not label the first item “Next” merely because a sorting rule put it first.
- Surface at most one compact review at a time and at most two distinct unsolicited prompts per local day across Now and Projects. Treat this as a tunable starting limit. Deduplicate across views, refreshes and relaunches. Reuse existing state where possible. If needed, store only minimal stable identifiers and dates, respecting deletion and retention. Preserve dismissal and avoid repeat prompts without materially new evidence. Zero questions is a valid outcome.
- Keep the complete eligible review list available on demand. Apply the limit to proactive presentation only. Unresolved conflicts must always withhold unsafe proposals, even when the question is hidden, dismissed or over budget. No new notifications or blocking modals.

## 5. Fix the three reproduced defects

Write regression tests that demonstrate each problem before changing the corresponding production behavior. Use synthetic data and controlled promises or clocks. The cases below are self-contained.

### P0 · Remove withdrawn private data immediately

In a visible project, expand an imported “Launch plan” list containing “Write image captions”. Remove the list through the actual control. Hold the next progress request unresolved. The audit found the source was empty while the text remained visible for the entire delay. Assert that the text and accessible names are absent **before** resolving or rejecting the request.

Inspect `src/hooks/useProjectProgress.ts`, `useResource.ts`, `lib/privacyEvents.ts` and the separate project-understanding resource in `ProjectOverview.tsx`. The current drop is conditional on `document.hidden`. Clear affected mounted data and derived state on withdrawal in both visible and hidden windows, invalidate earlier in-flight responses and prevent a pre-mutation reload from restoring private text. Check cached details, expanded rows, review labels, Now, generated drafts and copy actions. Test removal, exclusion, purge, delayed success, failure, retry, switching projects and remount. Preserve safe updates during benign corrections and protect user-authored edits from unexpected loss.

### P1 · Match a headline's duration to its scope

In `intelligence/summary.rs::display_headline`, the current code selects two windows and sums the time of every app. Reproduce a session with Pricing v2 and v3 totaling 90 minutes and Homepage totaling 30. The headline must never imply two hours on Pricing. Use a verified split when available, or label the full duration as session time and titles as examples. Omit an unreliable duration. Reuse the existing interval accounting. Test overlapping windows, several apps, corrections and excluded evidence. Verify `project_registry.rs::latest_activity`, Now, project detail and exported summaries agree.

### P1 · Honor explicit browser-site links conservatively

Extend `intelligence/sessions.rs::a_game_joins_only_a_project_that_links_its_site`. Its linked branch currently drops the foreground window. Use the same zero-duration history visit and matching three-minute Chrome focus window in both branches. Also test a non-overlapping interval through the actual time report. See `games.rs`, `projects.rs`, `work_threads.rs`, `intelligence/sessions.rs` and `progress/time.rs`.

A uniquely corroborated nearby visit to an explicitly included domain should allow its matching foreground interval to count once. A history visit adds zero seconds. Never use title similarity alone to override exclusions, profile boundaries, private browsing or ambiguous evidence. Test common titles, multiple possible sites/projects, unrelated tabs, chained pages, unlinked games and explicit manual correction. Preserve the current game filtering and standalone behavior without the extension.

## 6. Keep performance improvements and investigate the remaining slow paths

Use `progress/bench.rs` and synthetic databases. Baseline before editing and repeat after integration on the same machine without competing builds. Preserve the shared snapshot, invalidation on writes, exclusions, retention and day boundaries, and scoped undo. Avoid per-project model calls, full-history work per expanded row and additional polling.

The reference 15-project, 30,000-event run measured about 633 ms cold, 112 ms after expiry, 115 ms on the first weekly read after a write and 106 ms for that dashboard with three expanded rows. The combined unique-title and archived-project case took 422–500 ms on routine refreshes. A cached list alone took 0.1 ms. Use these as reference observations, not universal guarantees.

- Preserve the existing warm targets of under 150 ms for the list, 100 ms for one detail, 200 ms for the list with three open rows, and 100 ms for period switches. Verify one full activity scan after a new event for the list plus three details and zero for immediate repeats and range changes on the same snapshot.
- Measure cold, expired, after-write and warm paths separately. A 15-second snapshot normally expires before a 60-second UI refresh. Separate unique titles from archive matching in the stress test. Profile and address the measured bottleneck where safe. Preserve exact results and prompt privacy invalidation. Simply extending cache lifetime is insufficient.
- Exercise `progress/deliverables.rs` when repeated revision conflicts force full classification inside an immediate transaction. Measure database wait separately from correction latency, including moves of evidence cited by memory with 0 and 25,000 unrelated rows. Reduce expensive work under lock where measured. Preserve atomicity, rollback, undo and unrelated records. Report any remaining trade-offs.

## 7. Acceptance journeys

Run these through the real native data path and relevant components. Use controlled sample fixtures for model responses, including an older response that still emits prohibited fields. Never hard-code example text in production.

**A. Ambiguous activity, no plan.** A user browses a sample GitHub issue about reminder ordering, an attendance Slack channel, an unrelated feed, a generic Claude tab and an untitled Figma page. Include Japanese titles. Create the project afterwards. Show only eligible related work. The issue may be shown as viewed. No inferred objective about identifying GitHub members, no “What does Untitled contain?”, no invented blocker, automatic task, assumed completion or question about why a page was visited. No empty objective or pending card. Test without a model, with a model emitting those guesses and after reopening an upgraded database.

**B. Explicit context survives.** Set, edit and clear an objective. Add a real question manually and another from a confirmed source excerpt. Import an unfinished item and receive an authorized agent-reported blocker. Verify provenance and deduplication. Resolve, undo, remove sources, revoke access where applicable, merge and reopen. No legacy inference returns. A manually tracked question survives even if its wording matches an earlier guess. Verify both rendered text and serialized agent responses, including a different project's denied scope.

**C. Accurate progress.** Acme has 90 minutes of Pricing and 30 of Homepage, Atlas has 45 minutes and 15 minutes are unassigned. The assigned total is 2h 45m. Move ten minutes from Acme to Atlas. Verify 1h 50m and 55m, the unchanged total, restart and undo. Confirming a draft leaves client approval pending. Reimport the same stable task as Blocked. “Mark done” must be withheld with and without the private task list included, including after the review limit is reached. Verify weekly review, scoped handoff and refresh-failure recovery.

**D. Returning user.** Seed a project with retained work three weeks ago and other unrelated recent work. Verify the user can find the last relevant artifact without changing global time settings. Label older context separately from current-period totals. Check safe reopening, app-only fallback, missing resources, expired or excluded data and an empty history.

## 8. Verification and handoff

Update product copy, previews, docs and tests that intentionally encoded the retired behavior. Replace superseded assertions with equally specific new ones. Keep coverage for user questions, task identity, privacy, conflicts, negatives and error recovery. Update the affected native journeys in `apps/desktop/e2e/first-days.e2e.ts` and `progress.e2e.ts`. Run focused checks first, then the repository's windowless checks from the root. Use lockfile-compatible dependencies and isolate noisy reruns.

```sh
M=apps/desktop/src-tauri/Cargo.toml
cargo fmt --manifest-path "$M" --check
cargo clippy --manifest-path "$M" --all-targets -- -D warnings
cargo clippy --manifest-path "$M" --all-targets --features chrome-extension -- -D warnings
cargo clippy --manifest-path "$M" --all-targets --features e2e -- -D warnings
npm run test:rust
npm run typecheck
npm run test --workspace @memoprism/desktop -- --maxWorkers=2
npm run build
npm run typecheck:extension
npm run test:extension
npm run build:extension
git diff --check
```

Run release timings separately, using the same fixed clock for both builds. Include small and medium histories in the normal run. Save medians, ranges, scan counts, peak process memory, database wait and output digests. Explain intended output differences.

```sh
M=apps/desktop/src-tauri/Cargo.toml
export MEMOPRISM_BENCH_NOW=1797462000
cargo test --release --manifest-path "$M" --lib progress::bench::views -- --ignored --exact --nocapture
MEMOPRISM_BENCH_SIZE=large MEMOPRISM_BENCH_HARD=1 cargo test --release --manifest-path "$M" --lib progress::bench::views -- --ignored --exact --nocapture
cargo test --release --manifest-path "$M" --lib progress::bench::corrections -- --ignored --exact --nocapture
```

Follow the current `AGENTS.md` rule for the disruptive Mac click-through. Because this changes screens, finish all windowless work first. At the end ask once before running `npm run test:app`, explaining that it opens and closes the app. With approval, run without the extension and inspect every screenshot in `apps/desktop/e2e/results`. Fix failures and ask before any repeat. If unavailable or unapproved, clearly mark the native visual check outstanding for CI. A scripted model response does not establish real-model quality.

Finish with a concise report of what changed for the user, the old-data strategy, files changed, subagent contributions, test results, before/after timings, unresolved risks and a release recommendation. Distinguish measured results from goals. Call out any unsupported requirement explicitly. The final product should help the user return to work without asking them to explain their own activity.
