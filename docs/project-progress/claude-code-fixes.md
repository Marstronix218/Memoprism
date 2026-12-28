# Claude Code · Fix Memoprism project progress and verify performance

Act as the lead engineer in this existing repository. Use Claude Code’s native subagents to **fix all seven audit findings, measure the improvements and verify the Mac app**. Start with a short plan and proceed through implementation and verification. Work on the existing feature. The product goal is to show users where each project stands, with minimal manual upkeep and credible evidence behind every claim.

## Scope and coordination

The audit covers the implementation committed as `7cdaf80`. Inspect the current checkout and preserve subsequent fixes and user edits. Read `CLAUDE.md`, `AGENTS.md`, `docs/testing.md` and the relevant parts of `docs/privacy-model.md`. Use `docs/project-progress/claude-code-prompt.md` and `docs/project-progress/concept.html` for original product intent. This remediation brief controls the work.

Use the Agent tool. Give each subagent its own context, instructions, files, tests and deliverables. Use `Explore` for read-only investigation and `general-purpose` for implementation or equivalent installed agents. Do not invent agent results. If delegation is unavailable, state that and carry on locally.

1. Launch three independent investigators in parallel to trace task reconciliation and private data, native computation and database locks, and frontend refresh and comparison states. While they work, establish the baseline below.
2. Agree on data contracts and failure handling before parallel edits. Assign one writer per file. Pass each agent the relevant failing tests. Have them return changes, evidence and risks. Run the expensive suites centrally.
3. **Agent A** owns task reconciliation and handoff in `progress/review.rs`, `tasks.rs`, `facts.rs`, `report.rs` and `journey.rs`. **Agent B** owns native measurement and refresh in `progress/mod.rs`, `overview.rs`, `time.rs` and related performance tests. **Agent C** owns React privacy, Now freshness and comparison UX with frontend regressions. Coordinate A and B on shared inputs. Sequence changes to shared functions.
4. **You** own integration, shared interfaces, undo cost in `progress/deliverables.rs`, end-to-end tests, docs and final measurements. Once integrated, ask two fresh read-only subagents to challenge correctness/privacy and performance/UX independently. Fix substantive issues and rerun affected checks.

Keep the Mac app functional offline with no model, assistant or extension. Preserve project-specific permissions, opt-in sharing, exclusions, retention, undo and existing task imports. Do not add dependencies, extend activity retention, connect cloud services, change permissions, touch personal data or modify the parked extension. Stay on the current branch and leave the changes uncommitted.

## Establish the baseline first

Inspect `docs/project-progress/audit-probes.patch` and run `git apply --check docs/project-progress/audit-probes.patch`. It contains four diagnostic probes only. If it applies cleanly and the probes are absent, apply it once before delegating writes. If the tree has moved, port the probes to the current APIs without overwriting work. Keep equivalent regression coverage after cleanup.

Run from the repository root, sequentially. Record versions and use the locked frontend dependencies. If the installed tree differs, validate a fresh install in a separate copy that includes the current changes. The paths below assume the supplied probe names. Adapt them if the tests were ported.

```sh
M=apps/desktop/src-tauri/Cargo.toml
npm run test --workspace @memoprism/desktop -- --maxWorkers=1 -t 'AUDIT ' src/progress.test.tsx src/pages/NowPage.test.tsx
cargo test --release --manifest-path "$M" --lib audit_reopened_task -- --nocapture
cargo test --release --manifest-path "$M" --lib audit_timings_synthetic -- --nocapture --test-threads=1
```

The two React probes failed in the audit. The Rust status probe prints contradictory proposals while exiting successfully. Turn those observations into assertions before changing the logic. The timing probe is a benchmark. Keep a reproducible opt-in version outside routine test runs, plus fast, deterministic tests for repeated work. Remove temporary logs and replace arbitrary waits with observable UI conditions or controlled timers. If any probe already passes, investigate before editing.

## P0 · Restore trust in the results

**1. Reconcile changed task states before proposing completion.** Confirm “Pricing draft” (ACM-1), then reimport that task as Blocked. Today the same update can say “Approved by me — mark as done” and “Still open”. See `review.rs` near line 1512, `TaskState::is_unfinished` and `report.rs` near lines 674–729.

- Use stable project, source and task identities, state transition times and explicit matching decisions. An unchanged reimport must preserve a valid confirmation. A genuinely newer contradictory state must suppress the proposal everywhere, including when task details are omitted or the review queue is truncated.
- Cover Blocked, Waiting, Testing, In review, Reopened, Open and In progress. Ask for a recheck where appropriate. Suppress cancelled and already-complete tasks. Unknown or ambiguous matches cannot authorize completion. Preserve historical outcomes separately. A later user reconfirmation must resolve the conflict correctly.
- Test same-title tasks, identical IDs in different projects, restart and undo. Check the actual draft text, structured proposals, milestone counts and open items. A private list can invalidate a stale proposal without its contents appearing in the draft. No automatic external edits.

**2. Remove stale private question text.** Inspect the module-level `questions` map in `src/components/projects/progress/ReviewQueue.tsx`. A dismissed question can reappear after clearing the resource cache and remounting with a redacted decision. Prefer generic answer labels when authorized wording is no longer available. Clear affected state on privacy changes, deletion and undo. Cover dismissal and Still working, visible text and accessible labels, both mounted and remounted views. Test a real task-list removal or exclusion path as well as the simulated cache reset.

**3. Make matching failures visible.** `progress/mod.rs::refresh` currently logs failures and continues. Propagate a typed error or return an explicit incomplete state. Apply it consistently to Projects, details, unassigned time, Now, reviews and handoffs. Prevent stale results from becoming fresh claims or copyable recommendations. Never redisplay excluded data during recovery. Inject a refresh failure, verify the warning, retry successfully and verify totals recover without duplication.

## P1 · Keep updates fresh and make them cheaper

**4. Share native work across consumers.** Trace `overview::load_all`, `overview::detail`, `review::look`, `time::measure`, the report paths and Tauri commands. Each detail currently rebuilds the portfolio. An eligible open task can trigger a second month-wide measurement. A dashboard with three expanded rows can perform eight measurements per refresh.

Reuse eligible interval resolution, task lists, facts and candidate inputs across requests for the same database revision. Preserve month-wide review evidence when displaying a shorter range. Derive project details from consistent data while keeping global overlap accounting exact. Inspect `view_cache.rs` first. Coalesce concurrent misses, bound memory and avoid holding the database mutex while waiting or doing expensive classification. Invalidate on relevant writes, privacy changes, session refreshes, date boundaries, time zone changes and retention. Reject obsolete in-flight results. Test that three expanded rows do not cause three more full scans, including after a new event arrives. Keep UI-only data out of MCP responses.

**5. Keep Now current without excess polling.** `src/pages/NowPage.tsx` loads progress once. Use a shared subscription or lightweight summary. Verify new next steps and reviews appear after refocus or a relevant update without remounting. Coalesce duplicate events, pause background refresh when hidden and avoid overwriting newer state with slower requests.

**6. Reduce lock time during corrections.** Inspect `progress/deliverables.rs::changing` and `snapshot`. Scope undo capture to affected rows and related evidence. Move expensive computation outside immediate transactions with a revision check where needed. Prove atomicity, rollback, undo and unrelated-row preservation. Compare one correction before and after with growing unrelated history, measuring lock duration separately from overall latency.

## P2 · Make period controls honest

**7. Resolve the impossible 30-day comparison.** Keep Last 30 days for totals and review. Hide or disable the previous-30-day comparison when retention cannot support it. Explain why and handle switching from an already selected comparison. Keep valid Today and weekly comparisons, common scales, keyboard navigation and partial-coverage labels. Never convert missing evidence to zero activity.

## Performance acceptance

These were the audit’s optimized backend observations on an Apple silicon MacBook Air. First load is one observation before task import. Other columns are medians of five calls with an open task per project. Single list and detail timings include JSON serialization. The final column measures concurrent requests with only the list serialized. Keep that distinction for comparison. Add a separate fully serialized measurement if useful.

| Projects / events | First weekly load | Weekly with tasks | One detail | List + 3 details |
| --- | ---: | ---: | ---: | ---: |
| 4 / 1,400 | 29 ms | 21 ms | 21 ms | 32 ms |
| 15 / 15,000 | 372 ms | 213 ms | 213 ms | 317 ms |
| 15 / 30,000 | 693 ms | 459 ms | 421 ms | 786 ms |

Run comparable before/after tests on the same machine with no competing builds. At 30,000 events aim for warm dashboard under 150 ms, detail under 100 ms, three expanded rows plus the list under 200 ms, and period switches under 100 ms. Add a true alternating-period test. Report cold, warm and first-after-write times separately. Measure full scans, peak memory and contention as well as wall time. Keep identical data, overlap handling and serialization boundaries. Verify outputs match except for intentional fixes. Do not satisfy a target by measuring only cache hits, removing evidence, weakening privacy or changing workload size. If a target remains unmet, identify the measured bottleneck and report the gap.

## Final verification and delivery

Run focused regressions, formatting, Clippy variants, Rust tests, frontend typecheck, tests, build, extension compatibility checks and `git diff --check` per `docs/testing.md`. Use `npm run test --workspace @memoprism/desktop -- --maxWorkers=2` for the full frontend suite. Separate heavy suites from benchmarks.

On a Mac run a fresh `npm run test:app` with no extension. Inspect **every** screenshot in `apps/desktop/e2e/results`. Update the relevant `first-days.e2e.ts` and `progress.e2e.ts` assertions for intentional behavior changes. Repeat the sidebar expansion and restart scenario that previously timed out once. Investigate any recurrence without weakening checks. If Mac verification is unavailable, state that gap.

Verify the original Acme and Atlas workflow. Moving ten minutes must leave 1h 50m and 55m, 2h 45m assigned and 15m unassigned after restart. Confirming a draft must leave client approval open. Weekly review, undo and project-scoped assistant handoff must agree.

Return a seven-row findings table with the fix, files, regression evidence and remaining risks. Include before/after measurements, test results, screenshots inspected, subagent review conclusions and a clear release recommendation. Continue until every fix is implemented and verified or a concrete blocker remains.
