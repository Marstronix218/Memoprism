# Testing and beta verification

Run all checks from the repository root. Each renewal phase is gated on these
commands before the next phase begins.

```sh
M=apps/desktop/src-tauri/Cargo.toml
cargo fmt --manifest-path "$M" --check
cargo clippy --manifest-path "$M" --all-targets -- -D warnings
cargo clippy --manifest-path "$M" --all-targets --features chrome-extension -- -D warnings
cargo clippy --manifest-path "$M" --all-targets --features e2e -- -D warnings
cargo test --manifest-path "$M"
npm run typecheck
npm test
npm run build
npm run typecheck:extension
npm run test:extension
npm run build:extension
```

The optional real-model test exercises schema-constrained JSON over the bundled
llama-server's Unix socket. Supply a verified GGUF file:

```sh
MEMOPRISM_TEST_MODEL_PATH=/path/to/Qwen3-4B-Instruct-2507-Q4_K_M.gguf \
  cargo test --manifest-path "$M" --lib llama_server_answers -- --ignored
```

## Context-intelligence evaluation

Deterministic synthetic scenarios (no real user history) measure the current
pipeline against the pre-milestone baseline with identical scoring. See
[evaluation](evaluation.md).

```sh
cargo test --manifest-path "$M" eval_ -- --nocapture
# optional, real on-device model over the same synthetic scenarios:
MEMOPRISM_TEST_MODEL_PATH=/path/to/Qwen3-4B-Instruct-2507-Q4_K_M.gguf \
  cargo test --manifest-path "$M" --lib eval_real_model_report -- --ignored --nocapture
```

## Project progress timing

Synthetic histories of 1,400, 15,000 and 30,000 events. Repeated views (`warm_…`)
are answered from memory, so look at the other lines too: cold, the first read
after a write, a result that got too old, and a range nobody looked at yet. The digests in the output stay the same when
the figures do, so compare them before and after a change. Run it in a release
build with nothing else busy:

```sh
MEMOPRISM_BENCH_SIZE=large \
  cargo test --release --manifest-path "$M" --lib progress::bench::views -- --ignored --exact --nocapture
# How long corrections and undo hold the database:
cargo test --release --manifest-path "$M" --lib progress::bench::corrections -- --ignored --exact --nocapture
```

`MEMOPRISM_BENCH_SIZE` is `small`, `medium` or `large`. `MEMOPRISM_BENCH_NOW`
(Unix seconds) fixes the clock, which the digests need. `MEMOPRISM_BENCH_HARD=1`
makes every window title different and archives a project, the slowest case;
`titles` or `archived` does only one of them.

## Automated coverage

- Backup and migration, including v9 fixtures, clean reopens and divergent
  schema repair, removal of legacy execution tables, and consent retention.
- Local model download integrity, retry, supervisor and egress restrictions.
- Shared exclusion matching, all collectors, DST and overnight windows, pause
  closure/recovery, backfill prevention, retroactive purge and extension sync.
- Consent decision table, hashed token lifecycle, atomic grants, request
  deduplication/expiry, once consumption, and revoke before final delivery.
- MCP Unix socket framing/mode and stdio initialization/tool listing/calls.
  Payload size limits, historic exclusions, profile suppression and query
  redaction are tested against local data.
- Work sessions, validated summaries, project memory lifecycle, invalidation on
  purge/exclusion/retention, project-scoped search/chat/brief, agent context
  range and search-query gating, agent report consent and caps, opt-in Git evidence.
- Personal facts and decisions: what may be suggested, that only confirmed ones
  are served by any tool, reasons only from the user, changed decisions,
  relevance to a query, exclusions and hidden projects in every field, deletion
  and migration.
- Project progress: each second counted once across overlaps and projects,
  midnight and DST, partial comparisons and missing coverage; corrections, undo
  and restarts; that an exported file alone never completes anything; task list
  re-imports; one-project updates without other projects or totals; removal on
  exclusion and deletion. `progress/journey.rs` follows one example from
  recorded windows to the review, and checks that every status a later list can
  have is weighed the same way in the list, review and hand-off.
- Shared measurement (`progress/snapshot.rs`): one reading for all views, a new
  one after every write, exclusion, midnight and clock change; nothing kept that
  was computed during a write; failures shown and retried.
- Desktop onboarding, local model, capture controls, agents and scopes,
  approval modals, audit/export, workflow review, Now ask/search and brief, and reporting controls.
- Extension policy, active-tab tracking, transport and automatic resume.

## Click-through test

A robot opens the desktop app on a Mac and clicks through it: setup, Now, About
you, Ask, Settings, closing the window, opening it again and deleting
everything. It checks the screen and the database after each step and saves
pictures. A second run (`e2e/progress.e2e.ts`) follows two projects without a
model: recorded time, a correction, a task list, a confirmed draft, the weekly
review, a project update, undo and a task that is blocked again, with restarts
in between.

```sh
npm run test:app                 # builds the test copy first
npm run test:app -- --no-build   # again, without building
```

Pictures and the app's output go to `apps/desktop/e2e/results`. A window opens
and closes a few times during the run; you don't have to touch it. GitHub runs
the same test on every pull request ("App test") and keeps the pictures for two
weeks.

**What it drives.** A debug build with the `e2e` Cargo feature
(`src-tauri/src/e2e.rs`): the app itself, plus a WebDriver server so
[WebdriverIO](https://webdriver.io) can press its buttons.

- *Safe beside your own Memoprism.* It starts only when both its data folder and
  its home folder are throwaway ones under `/tmp`, which are deleted afterwards.
  It never opens your database, browser history, editors or Keychain.
- *Nothing real is recorded.* The front window comes from a file the test
  writes, and the browser history is made up.
- *Never in a release.* The feature doesn't compile without debug assertions,
  and `scripts/verify-dmg.sh` rejects an app that contains the server.

**The app people download** is checked too, on GitHub's Mac only, because it
uses the real home folder (`e2e/installed.e2e.ts`): it is built and packed like
a tester build, installed, opened, asked for the profile by an unknown AI app,
closed and opened again, with a test copy running and deleting its own data
beside it. It is never activated, so this checks that a locked app answers no AI
app and records nothing.

**What it can't tell you.** These still need a person:

- macOS permission prompts, and window titles from real apps.
- Private windows and history in real browsers.
- How good the on-device model's facts and answers are. A script answers in its
  place (`e2e/model-server.ts`); the 2.5 GB download and the bundled
  llama-server's answers are not exercised.
- The downloaded app after activation, which needs a signed license.
- The menu bar icon and its menu.

## Isolated native smoke test

Debug builds (and the debug `memoprism-mcp` and `memoprism-native-host`) read their data
directory from `MEMOPRISM_DATA_DIR` (an absolute path) instead of
`~/Library/Application Support/com.memoprism.desktop`. Release builds ignore the
variable. With it set, the app also leaves launch-at-login and the Keychain
alone. Seed synthetic databases (eval scenarios, capture paused, one approved
agent with token `memoprism_mcp_smoke-test-token` and client name `smoke-client`).
`upgrade/` is at schema v13, so opening it runs the later migrations and backup:

```sh
S=/tmp/memoprism-smoke   # must not contain fresh/ or upgrade/ yet
MEMOPRISM_SMOKE_SEED_DIR=$S cargo test --manifest-path "$M" --lib smoke_seed_databases -- --ignored
# a separate target dir keeps this build apart from a running `tauri dev`
(cd apps/desktop && CARGO_TARGET_DIR=$S/target npx tauri build --debug --no-bundle \
  --config '{"build":{"beforeBuildCommand":"npm run build"}}')
MEMOPRISM_DATA_DIR=$S/upgrade $S/target/debug/memoprism-desktop
```

`--no-bundle` binaries serve the built `dist`, so no dev server is needed.
With the override, the webview also gets its own WebKit data store, so its
localStorage (for example the setup-wizard flag) is separate from normal debug
runs. WKWebView cannot keep a store inside `MEMOPRISM_DATA_DIR`. WebKit keeps it in
`~/Library/WebKit/memoprism-desktop/WebsiteDataStore/<id>`, where the id is derived
from the override path. Each folder therefore gets one store, reused across
launches. A new folder starts with empty storage and the wizard showing.
Deleting `MEMOPRISM_DATA_DIR` does not delete the store. This needs macOS 14 or
later; older systems use the shared store. Finishing the wizard turns
collection on and selects this Mac's browser profiles, so don't click through
it in a smoke run.

## Native smoke test

Launch using `npm run dev:desktop`. This command uses the existing app-data
folder and may back up the current database before migration. Do not delete or
replace real data to simulate a first run. Use a fresh test macOS account for a
fully isolated onboarding test when needed.

1. Complete the collection, exclusions, project, model and AI app steps on a fresh
   setup. Check that password manager apps start excluded, and that an existing
   installation's exclusions are unchanged after the update.
2. Start model download. Check progress, integrity verification, and Ready state.
3. On Now, ask a question with the model ready and confirm search results and a chat answer appear. Repeat without the model and confirm results appear with a note. Then test **Refresh understanding** under About you.
4. Pause from the menu bar and verify the sidebar and activity history. Resume
   and let a timed pause expire. Verify exclusions on each active collector.
5. Connect a real MCP client from Memoprism, approve its first connection, request
   capabilities, approve a new scope/wider range, and check **What AI apps asked for**. Revoke
   the client and confirm further reads fail.
6. Verify diagnostics are off by default. Opt in, review a report, open a mail
   draft without sending it, and disable diagnostics afterward if desired.
7. Close the window with the red button on a fresh setup. The notice appears once;
   **Close window** hides the window, the Dock icon and menu bar item stay, and
   activity keeps being recorded. Open it again from the menu bar and from the
   Dock, close it again (no notice), and close it from full screen. Check that ⌘Q
   and **Quit Memoprism** both quit.
8. Revoke an agent and confirm its next read fails while **Undo** is still showing.
   Press **Undo** and confirm it reads again without a new token.
9. With the Claude app installed, connect Claude chat, press **Add to Claude**, reopen
   the Claude app and confirm Memoprism connects after approval, other connections still
   work, and the previous settings file is next to the new one. macOS may ask to
   allow access to another app's data.
10. Quit via the menu bar and confirm the llama-server child is stopped. The MCP
   helper should list its local tools and report that the app is closed on calls.
11. For the optional Chrome lane, follow [manual setup](alpha-setup.md) and verify
    policy updates, excluded domains and automatic pause/resume.

Browser preview and unit tests do not establish native permission, menu bar,
real download progress or external client setup behavior. Record any native
checks not exercised for the specific build separately.
