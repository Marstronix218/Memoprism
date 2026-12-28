# Build self-updating project progress in Memoprism

You are the lead engineer and product designer working in the existing Memoprism repository. **Implement this feature end to end using Claude Code’s native subagents.** Deliver working Mac app behavior, tested native data flows, a polished UI and updated documentation. Start with a short plan and continue through implementation, review and verification in this session. A proposal, static dashboard or mocked backend alone is incomplete.

## Product goal

“Know where all your projects stand without having to keep track of them yourself.”

Design for a designer, developer, consultant or founder juggling several projects on one Mac. On Monday morning they should see where their time went, which deliverables moved forward, what is waiting and where to resume. On Friday they should be able to produce an accurate update without reconstructing the week from memory. They may already use Notion or Linear. Avoid making them keep a second task list.

Memoprism owns local work history, project associations, corrections and approved project knowledge. Users can work without any AI account, downloaded model, browser extension or cloud connector. An authorized assistant can combine a specific project's context with the cloud sources it already has access to.

Use `docs/project-progress/concept.html` as an interactive visual reference. Open it locally if possible. Try **By work type**, **By deliverable**, **Week over week**, expanding a row, reviewing the pricing draft and undoing a decision. It uses synthetic data. The examples of a merged pull request and a due date assume supporting sources. Only show those facts in the app when real evidence exists. Build on the actual app’s components, navigation and theme.

### The journey to prove

Use one deterministic scenario throughout development. A freelancer creates Acme after work has already begun. From retained, eligible activity, Memoprism finds 90 minutes on Pricing and 30 on Homepage. Another 45 minutes belong to Atlas and 15 remain unassigned. Projects shows 2h for Acme, 45m for Atlas, 2h 45m assigned in total and 15m separately. No one had to start a timer. Correcting a 10-minute session from Acme Pricing to Atlas changes the projects to 1h 50m and 55m while keeping the total unchanged. After reopening the app, that correction still holds.

The freelancer reviews one uncertain pricing draft, confirms it is finished, and sees that client approval is still open. The weekly review includes that distinction. An Acme-only handoff contains no Atlas detail or portfolio total. Undoing the confirmation updates every derived view. Build the equivalent journey with synthetic, timestamped inputs through the real data path. Do not hard-code the example in production.

## 1. Lead the work with native subagents

Read `CLAUDE.md`, `AGENTS.md`, `DESIGN.md`, `README.md`, `docs/privacy-model.md`, `docs/data-migrations.md` and `docs/testing.md` as relevant. Check the working tree and current implementation. Preserve user edits. Follow existing conventions, avoid new dependencies and keep changes scoped. Stay on the current branch. Do not commit, publish, deploy or use personal data for tests.

Use the Agent tool to actually delegate. Use the built-in `Explore` and `general-purpose` subagent types or equivalent installed agents. The roles below are assignments. No agent installation or permission changes are needed. Give each agent the goal, relevant requirements, file boundaries and validation commands explicitly. Tell it to read the repository instructions, respect concurrent edits and report findings, changed files, tests and remaining risks. Keep integration and final verification with the lead.

**Wave 1 — Discover in parallel.** Launch three read-only Explore subagents in one turn.

1. **Time and attribution.** Trace eligible foreground intervals through exclusions, sessions, project IDs and corrections. Find sources of double counting, truncated histories and existing aggregation utilities.
2. **Memory and privacy.** Trace completion, conflict handling, user corrections, imported resources, retention, MCP permissions and deletion. Identify safe reuse points and missing tests.
3. **Product and UI.** Map Projects, Now, project workspaces, progress, evidence, preview data and desktop click-through tests. Identify every existing action that must survive.

While they work, inspect the prototype and key files yourself. Resolve findings into a short implementation plan. Agree on one Rust/TypeScript contract before parallel edits. Specify period bounds, stable identities, seconds, previous-period data, attribution, coverage, source labels, evidence references, review mutations and errors. Keep it small. Record ownership in the session.

**Wave 2 — Build in parallel with distinct owners.** Launch general-purpose subagents for the following responsibilities. Sequence work that depends on unfinished contracts.

- **A. Time and classification** owns native aggregation, deliverable and work-type attribution, and focused Rust tests in its own modules.
- **B. Progress and memory** owns completion candidates, resolution, persistence logic, contradiction handling, weekly summary data and focused Rust tests in separate modules.
- **C. Projects UI** owns the comparison view, work breakdown, evidence and review components, responsive styles and focused React tests.
- **You, the lead**, own shared types, migrations, module registration, Tauri commands, API bindings, preview fixtures, cross-screen integration, brief and tracker handoff, e2e and documentation. Assign a shared file to exactly one writer. Reconcile interfaces early. Integrate a working path from real activity to a visible project row before building out the remaining interactions.

**Wave 3 — Independent review.** After integration, use two fresh read-only reviewers in parallel. Have one challenge math, privacy, lifecycle and data loss. Have the other challenge misleading completion claims, unnecessary manual upkeep, accessibility and regressions against the prototype. Ask for reproducible findings with file references. Resolve material findings and rerun affected checks. If delegation is unavailable, report that limitation honestly and complete the same work sequentially where possible.

## 2. Build the experience

### Projects at a glance

Make the existing Projects page the home for comparison. Default to the last seven local calendar days including today. Offer Today, Last 7 days and Last 30 days. Show exact dates. Compare with the preceding equivalent period through the same local time of day. Make partial periods clear. Keep the selection consistent across rows, details and review.

- Show recorded project time, a supported change in the selected period, the current state with source and date, and the next open item where known. Distinguish present state from changes during the period. Keep project lifecycle values active, suggested and archived separate from work states such as waiting or testing.
- Provide the three comparison modes from the prototype. Adapt “Week over week” to the selected range, for example “Today vs yesterday”. Use a common scale across visible rows, readable durations, a clear legend and text equivalents. Make totals, filters and unassigned time unambiguous. Let users compare by time or recency while preserving pins.
- Keep search, creation, existing filters, suggestions, merge, archive, restore, unassigned work and navigation to the project workspace. Expand a row to inspect evidence, time breakdowns, open items and the next step. Provide separate controls for expanding, opening a project and preparing a brief.
- Use the existing design tokens, typography and components. Keep the first screen scannable. Use native accessible controls, visible focus, sensible keyboard order, sufficient contrast and usable narrow layouts. Avoid relying on color alone. Handle loading, failure, empty results, first use, capture gaps, missing permissions and unavailable models honestly.

### Work types and deliverables

Classify observed work automatically using allowed app, file, folder, page, session and project information. A work type describes the activity, such as design, development, research or planning. A deliverable describes the thing being produced, such as a pricing page, login fix or research report.

- Suggest recurring deliverables from specific, repeated evidence in a project. Reuse known project resources and explicit task names. Let people inspect why, rename, merge, dismiss and reassign misclassified work. Persist corrections and prefer explicit assignments over heuristics.
- Keep uncertain time in **Other project work** or **Unclassified**. Activities with no reliable project stay **Unassigned**. A single generic browser title is insufficient to establish a task. Avoid requiring manual setup or a timer.
- Show each deliverable’s recorded time, last supported change and open issue. Each breakdown must reconcile to the same project total. Work type and deliverable are separate views of the same seconds.

### Automatic progress with minimal review

Distinguish observed work, agent reports, supported external events, inferred suggestions and user-confirmed outcomes. Make the source inspectable. Reuse the existing project memory and review conventions.

| Evidence | Expected behavior |
| --- | --- |
| A design file was open for 90 minutes | Attribute eligible recorded time. Leave completion unknown. |
| A known draft task matches a design session followed by a matching PDF | Suggest “Is the draft finished?” only if the link is strong. Leave delivery and approval open. |
| An authorized agent reports a fix complete | Display the report with its source and respect later conflicting evidence. |
| A matched source explicitly records a task completed or a pull request merged | Record that specific event with source and timestamp. Never infer a release or client approval. |
| No activity was captured for a week | Say “No recorded activity” and surface known coverage gaps. Avoid inferring delay or abandonment. |

Collect only meaningful uncertain updates in a compact review queue. Support confirm, edit, dismiss or still working, and undo. Never treat silence as confirmation. Avoid repeated prompts for unchanged evidence, including after restart. Handle later failures, reopened work and corrections without silently overwriting user decisions. Keep changes consistent across Projects, Overview, the weekly review and authorized briefs. A review decision in Memoprism must never silently change a third-party tracker.

Use milestone counts only with a known task set. Explain any denominator. Never derive a completion percentage, productivity score, quality rating or billable hours from elapsed time. Surface a missed deadline only with a real date and supporting task status.

### Daily use, weekly review and AI handoff

1. In Now, surface a compact way to resume work or review pending suggestions. Keep the existing search, recall and project continuation paths intact.
2. In each project, connect its recent work, outcomes, unresolved items and deliverables to the same underlying data as the comparison. Make it easy to resume a relevant existing file or safe link through current app actions.
3. Automatically prepare a local daily or weekly review from the selected period. Include time distribution, outcomes, outstanding questions, waiting items and projects without recorded activity. Link claims to evidence. Provide an editable preview with project and section selection before copying. No automatic transmission.
4. Let people reuse an existing task list through the current private import flow. Support mapping a small exported task table or pasted list to a project, reviewing task names, source identifiers, statuses and optional due dates. Avoid duplicates on repeat import. Flag ambiguous matches and label snapshots with their age. Do not require cloud sign-in.
5. Prepare an editable, project-scoped update for a connected assistant or clipboard. Show the intended task, proposed change, supporting facts and uncertainties. Keep unconfirmed suggestions separate from approved updates. Use existing brief and MCP permissions. An assistant with the user's tracker connection can reconcile the latest remote state and request authorization before applying changes. A copied draft is never evidence that the tracker changed. Keep this first release useful without direct OAuth, background sync or new cloud infrastructure.

## 3. Make the data trustworthy

Start with these repository landmarks and verify them against the current checkout.

- Frontend under `apps/desktop/src/` — `pages/ProjectsPage.tsx`, `pages/ProjectWorkspace.tsx`, `pages/NowPage.tsx`, `components/projects/ProjectOverview.tsx`, `components/projects/ProjectDiscoveries.tsx`, `components/projects/ProjectImportDialog.tsx`, `types.ts` and `lib/api.ts`.
- Native code under `apps/desktop/src-tauri/src/` — `project_registry.rs`, `projects.rs`, `intelligence/sessions.rs`, `intelligence/evidence.rs`, `intelligence/understanding.rs`, `intelligence/memory_store.rs`, `db.rs`, `commands.rs`, `lib.rs` and `mcp/`.

**Time accounting.** Aggregate complete eligible evidence in Rust with a bounded batch query. The current overview exposes at most five sessions, and Recent progress mixes session headlines with completion records. Neither is a valid source for total hours or a completed-task count. Avoid loading every full workspace or running inference per row. Use stable project IDs, aliases and existing merge and unlink rules. Clip intervals to half-open local date ranges, merge overlaps, honor idle and pause boundaries, and resolve competing assignments deterministically. Count each eligible second once across projects. Imported browser visits, commits and editor events can help attribution but add no duration on their own. Round only for display.

**Privacy and persistence.** Reuse existing redaction, exclusions, selected profiles, retention and agent consent. Recompute or invalidate affected totals, labels, evidence and summaries on correction, exclusion, purge, deletion, merge and retention expiry. Keep imported text private under existing rules. Avoid raw paths, query strings, secrets and unrelated project names in shared material. Preserve the distinction between local UI and agent output. Preserve the separate opt-in for `report_project_update`. Do not expose portfolio totals through a single-project grant. Use existing migration and backup patterns for durable state.

**Reliability.** Keep the core deterministic and functional offline. Optional on-device inference can improve wording. Never require it to compute time or make the dashboard usable. Use synthetic data only in preview and tests. Preserve current capture boundaries. Leave the parked extension alone.

## 4. Demonstrate correctness

Add regression tests for the real behavior. At minimum cover the following cases.

- Seven distinct ten-minute eligible sessions total 70 minutes even when Overview displays five. Two overlapping intervals from 09:00–09:30 and 09:20–09:50 total 50 minutes. Cross-project overlaps never inflate the total. Include a session crossing midnight, daylight-saving changes, partial comparisons, idle periods and missing coverage.
- Work types and deliverables each reconcile independently to a project total. Correct a misclassification and verify all affected rows, totals and summaries update and survive restart.
- A PDF alone never completes a task. Confirm, edit, dismiss, undo, reopen and receive conflicting evidence. Re-import a task list without duplicates. A private import and an out-of-scope project cannot leak into an authorized handoff. Excluding or deleting evidence removes derived information according to policy.
- Exercise all comparison modes, time ranges, disclosure, review actions, weekly preview, keyboard use, error and empty states, existing project actions and a no-model, no-agent, no-extension workflow. Test a realistic multi-project dataset and check that opening Projects does not trigger per-project inference or unbounded queries.

Run targeted checks during development. Then run the repository checks from the root, including the applicable compatibility variants documented in `docs/testing.md`.

```sh
M=apps/desktop/src-tauri/Cargo.toml
cargo fmt --manifest-path "$M" --check
cargo clippy --manifest-path "$M" --all-targets -- -D warnings
cargo clippy --manifest-path "$M" --all-targets --features chrome-extension -- -D warnings
cargo clippy --manifest-path "$M" --all-targets --features e2e -- -D warnings
npm run check:rust
npm run test:rust
npm run typecheck
npm test
npm run build
npm run typecheck:extension
npm run test:extension
npm run build:extension
git diff --check
```

On a Mac, update `apps/desktop/e2e/first-days.e2e.ts` for intentional UI changes and add the new journey. Run `npm run test:app` with a fresh build. **Inspect every image in `apps/desktop/e2e/results`**, fix visual or functional issues and rerun. Use `-- --no-build` only if just the test changed since the build. Never weaken checks to pass. If you cannot run the Mac test, explain the gap. Scripted model responses do not establish real model quality.

## 5. Finish the build

Update relevant user and privacy documentation to reflect actual behavior. Review the integrated diff and remove temporary scaffolding. Report what changed, subagent assignments and results, key files, how to try the feature, tests and screenshot findings, and any genuine limitations. Distinguish working functionality from deferred integrations. Continue through recoverable failures. Do not claim completion with placeholders or unexplained missing requirements.
