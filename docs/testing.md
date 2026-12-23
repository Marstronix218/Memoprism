# Testing and beta verification

Run all checks from the repository root. Each renewal phase is gated on these
commands before the next phase begins.

```sh
M=apps/desktop/src-tauri/Cargo.toml
cargo fmt --manifest-path "$M" --check
cargo clippy --manifest-path "$M" --all-targets -- -D warnings
cargo clippy --manifest-path "$M" --all-targets --features chrome-extension -- -D warnings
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
KNOV_TEST_MODEL_PATH=/path/to/Qwen3-4B-Instruct-2507-Q4_K_M.gguf \
  cargo test --manifest-path "$M" --lib llama_server_answers -- --ignored
```

## Context-intelligence evaluation

Deterministic synthetic scenarios (no real user history) measure the current
pipeline against the pre-milestone baseline with identical scoring. See
[evaluation](evaluation.md).

```sh
cargo test --manifest-path "$M" eval_ -- --nocapture
# optional, real on-device model over the same synthetic scenarios:
KNOV_TEST_MODEL_PATH=/path/to/Qwen3-4B-Instruct-2507-Q4_K_M.gguf \
  cargo test --manifest-path "$M" --lib eval_real_model_report -- --ignored --nocapture
```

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
- Desktop onboarding, local model, capture controls, agents and scopes,
  approval modals, audit/export, workflow review, Now ask/search and brief, and reporting controls.
- Extension policy, active-tab tracking, transport and automatic resume.

## Native smoke test

Launch using `npm run dev:desktop`. This command uses the existing app-data
folder and may back up the current database before migration. Do not delete or
replace real data to simulate a first run. Use a fresh test macOS account for a
fully isolated onboarding test when needed.

1. Complete the collection, exclusions, model and agent steps on a fresh setup.
2. Start model download. Check progress, integrity verification, and Ready state.
3. On Now, ask a question with the model ready and confirm search results and a chat answer appear. Repeat without the model and confirm results appear with a note. Then test **Refresh understanding** on Memory.
4. Pause from the menu bar and verify the sidebar and activity history. Resume
   and let a timed pause expire. Verify exclusions on each active collector.
5. Connect a real MCP client from Knov, approve its first connection, request
   capabilities, approve a new scope/wider range, and check the audit log. Revoke
   the client and confirm further reads fail.
6. Verify diagnostics are off by default. Opt in, review a report, open a mail
   draft without sending it, and disable diagnostics afterward if desired.
7. Quit via the menu bar and confirm the llama-server child is stopped. The MCP
   helper should list its local tools and report that the app is closed on calls.
8. For the optional Chrome lane, follow [manual setup](alpha-setup.md) and verify
   policy updates, excluded domains and automatic pause/resume.

Browser preview and unit tests do not establish native permission, menu bar,
real download progress or external client setup behavior. Record any native
checks not exercised for the specific build separately.
