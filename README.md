# Memoprism Beta

Memoprism helps you pick up where you left off on an Apple Silicon Mac.
Find a page you closed, look up the document you were editing before a
meeting, or turn a project's decisions and pending work into a brief for
your next AI chat. You do the work; Memoprism remembers it.

## Watch the demo

https://github.com/user-attachments/assets/6d452ad1-fc1a-4e6a-afee-15fcc76e95be

[Download the 57-second demo](docs/media/memoprism-demo.mp4).

## How Memoprism works

Search works on your Mac without a browser extension or an AI account.
The on-device model can answer questions about your work. If you connect
an AI app, you decide what it can read.

Memoprism records foreground app names, window titles, selected browser URLs and
page titles, timestamps, durations, and supported editor metadata. You can
exclude apps, sites, and recurring time windows before collection, pause from
the menu bar, inspect your history, and revoke an agent's access at any time.

Memoprism also gets to know you. It suggests short facts, such as "Planning a trip
to Tokyo", and you answer yes or no. Only a yes, a decision you saved or a note
you wrote is ever shared with an agent. Ask and Search on your Mac use them too.

Work is organized around projects. Create a project (or accept one Memoprism
suggests from your activity), write its description, objective and
instructions if you like, and attach notes, text files, folders or links. Each
project page shows where you left off, what you worked on, decisions, pending
work you or a connected source stated, and history. Memoprism doesn't guess your
objective or make up open questions from your activity. The page also lets you
search and ask within the project, and prepares an editable context brief you
copy into a new AI session. Attached resources stay private unless you share
them with agents, links are never fetched, and you choose per project which
agents may read it.

Testing a build someone sent you? Start with the [tester guide](TESTERS.md).

## Private beta access

Release builds require an invited email and one-time code before setup.
The first activation starts a 14-day period shared across Macs. Verification
after activation is offline. See [tester instructions](TESTERS.md) and the
[privacy model](docs/privacy-model.md). Development and automated test builds
with debug assertions run without an account. Never distribute those builds.

## Start a project with work you already have

1. Create a project and open its **Overview**. Memoprism looks for matches in
   retained activity and refreshes as you work. Use **Match work** to add a
   folder or project web address. Use **Review matches** to unlink a misplaced
   session or save selected page addresses as private references.
2. When you settle something, choose **Add decision** on Overview. Write what
   you decided and, if you like, why. It appears as **Chosen** under **Recent
   decisions** and in the project's AI brief when you include decisions. AI apps
   granted project access may read it. A choice an AI app reported is labelled
   **Reported choice** until you confirm it.
3. To bring in existing text, open the project's **About** tab and choose
   **Import a copy**. Then choose **Paste text**, **Choose file** or **Read
   selected email in Apple Mail**. A file can be a [Gmail message](https://support.google.com/mail/answer/9261412?hl=en)
   (`.eml` with a plain text body), a [Google Docs or Sheets export](https://developers.google.com/workspace/drive/api/guides/ref-export-formats)
   (`.txt`, `.md`, `.csv`, `.tsv`) or an unzipped
   [Notion export](https://www.notion.com/help/export-your-content) (Markdown or CSV).
   Pasted text can be meeting notes or rows copied from a spreadsheet.
   For a table, include column names in the first row. Files are limited to
   1 MB and stored text to 200,000 characters.
4. Edit the draft and choose **Review import**. Keep the full text or just
   selected lines. **Import privately** saves one local copy in **About**.
   This is a one-time import. Memoprism doesn't sign in to Google or Notion,
   watch a mailbox, or sync changes back.
5. Overview highlights possible decisions, deadlines, requests, questions and
   blockers in the six most recent text sources. These are English and Japanese
   wording matches. They work without a model and can miss context. Choose a
   line number to check the stored copy. To make a separate project memory
   entry, review the wording and confirm **Add to project memory**. AI apps
   granted project access may read that entry.

## See where your projects stand

**Projects** compares your projects without a timer. It adds up how long each
app was in front, and counts every moment once. To go straight to one project,
click the arrow beside **Projects** in the sidebar and pick it from the list.

1. Choose **Today**, **Last 7 days** or **Last 30 days**, then **By work type**,
   **By deliverable** or a comparison with the time before. All bars share one
   scale. Time that belongs to no project is shown separately, never added to
   one. If your latest activity can't be matched to projects, the page says so
   and offers **Try again**.
2. Open a row's details to see what the time and each statement rest on. Click
   a work type for the windows and pages behind it, and any outcome based on
   them. Put misplaced time in another project, deliverable or work type; the total stays
   the same. Rename, merge or dismiss a suggested deliverable. Undo takes any
   of it back.
3. **Review updates** asks when something may be finished, such as a planned
   draft you exported after working on it. Nothing counts as finished until you
   say so. A confirmed draft leaves its approval open unless you tick that too.
   If a later task list says otherwise, such as “Blocked” or “Reopened”, it no
   longer counts as finished and Memoprism asks you again.
   The same evidence is never asked about twice.
4. In a project's **About** tab, **Import a copy → Import task list** reads a CSV
   export or pasted rows from your tracker. Check the columns and matches before
   saving. The saved list is on the project's **Overview** under **Imported
   tasks**, where you can remove it. Import the list again later to update it.
   Memoprism doesn't connect to the tracker or change it.
5. **Weekly review** drafts a daily or weekly review to edit and copy. Choose
   the projects and sections. **Prepare an update** on a project's Overview does
   the same for one project, for an assistant that can update your tracker.
   Your task list and time stay out unless you include them. Nothing is sent.

Time is what this Mac recorded, not billable hours. Work away from it, and
anything paused or excluded, is missing. Activity is kept for 30 days, so the
last 30 days have no earlier period to compare with and no comparison there.

## Memoprism screenshots

Now shows sample history from the Mac click-through test. Activity uses
sample data from the browser preview.

![Memoprism’s Now view with search, recent work and a project brief shortcut](docs/screenshots/now.png)

<details>
<summary>View the Activity timeline</summary>

![Memoprism’s Activity timeline shows file saves, app usage, and browser visits with timestamps and durations](docs/screenshots/activity.png)

</details>

## Build and run

Requirements:

- Apple Silicon Mac running macOS 26 (the beta target)
- Xcode Command Line Tools, Git, and a current stable Rust toolchain
- Node.js 22.23.4+ (or 24.22.1+ / 26.12.1+) and npm
- Google Chrome for optional selected-profile browser history
- Approximately 2.5 GB for the default model, plus application/build space

**Hushprism is now Memoprism.** To keep your history and settings, follow the
migration guide for [Hushprism](docs/data-migrations.md#upgrading-from-hushprism)
or [Knov](docs/data-migrations.md#upgrading-from-knov) before launching Memoprism
for the first time.

```sh
git clone https://github.com/Marstronix218/Memoprism.git
cd Memoprism
npm install
npm run dev:desktop
```

The dev command fetches the pinned llama.cpp distribution, validates its
checksums, builds the `memoprism-mcp` stdio helper, and opens the native Tauri app.
Keep the terminal open while using the development build. `npm run dev` alone
opens a browser preview using sample data.

To build an installable application:

```sh
npm run build:desktop
open apps/desktop/src-tauri/target/release/bundle/macos
```

Move `Memoprism.app` into Applications. Local builds are ad-hoc signed. To make a
DMG for testers, optionally signed and notarized, see
[tester builds](docs/releasing.md). Once installed, Memoprism says when a new
version is published and installs it when you choose **Update and restart**.
Copies run with `npm run dev:desktop` never check.

## First-time setup

1. **Collection.** Review the captured fields, optionally grant Accessibility
   permission for window titles, and select any browser profiles to import.
   App tracking works without either, but most facts about you come from window
   titles and browser history.
2. **Exclusions.** Password manager apps start excluded. Exclude password
   manager, banking or health sites with one press each, and add your own apps,
   domains, and local-time weekday windows that Memoprism must never record. You
   can also purge existing matching activity.
3. **First project.** Optional. Name what you are working on, or skip it.
4. **Local model.** Download the model to enable profiles and the local
   chat on the Now page. The app shows download progress and verifies
   the model file before loading it. You can continue setup during download.
5. **Review.** Confirm your choices for app capture and history import. You can
   connect an AI app here or later from **AI apps**. Review what it can read
   and approve its first connection in Memoprism.

On **Now**, search across your work or use **Recent work** to find up to three
recent pages, files and windows from the past week. Click a title to see it in
**Activity**. **Open** revisits a page and **Open app** activates the application.
**Hide** keeps the list hidden across launches. Search and recent work are
available while the local model downloads.

Closing the window keeps Memoprism recording in the menu bar, and the app says so
the first time. Choose **Quit Memoprism** from the menu bar icon, or press ⌘Q, to
stop it.

### Local model

The bundled inference engine is llama.cpp `llama-server` b13545 using Metal.
The default model is Qwen3 4B Instruct 2507 Q4_K_M (Apache-2.0, approximately
2.5 GB). Its exact revision and SHA-256 are pinned in
[`model/manifest.rs`](apps/desktop/src-tauri/src/model/manifest.rs). Downloads
resume after interruption and are verified before use. The model is built in:
Memoprism downloads it on the first activated launch without asking, and resumes or repairs it
on later launches. **Settings** shows its status and a retry button only while it
isn't ready.

Memoprism sends inference requests to the bundled model over a Unix socket. The
model is stopped when Memoprism exits. Collection, exclusions, context sharing, and
workflow mining work without a downloaded model. Profile refresh and local
chat require a ready model.

## Connect an AI app

Memoprism supports MCP over stdio with Claude, Codex and Cursor. Start Memoprism and
open **AI apps → Connect an AI app**. Choose the app and select what it can read. For
Claude, also choose where you use it: **Claude chat**, **Claude Code** or both. They
keep separate settings, so each gets its own connection and its own permissions. For
Claude chat, press **Add to Claude**. For the others, copy the generated configuration. The
private key in it is shown once. Keep it to yourself and use a separate
configuration for each app.

ChatGPT and other apps that can't connect can still use what you approved:
press **Copy my profile** under **About you** or **AI apps**, check the text, and
paste it into your chat. **See what an app gets**, also under **About you**, shows
the exact text a connected app would get for a topic, without sending it.

The snippets below illustrate the configuration format. Use the actual absolute
binary path and token generated by Memoprism. Apart from the Claude app's
settings, and only when you press the button, the app never edits another
application's configuration.

### Claude chat

Press **Add to Claude**, then quit the Claude app and open it again.
Memoprism adds one entry to the Claude app's settings, keeps everything else in
the file, and saves the previous version next to it as
`claude_desktop_config.before-memoprism.json`. If the file isn't in the expected
form, nothing changes.

To do it by hand, add the `memoprism` entry to the `mcpServers` object in
`~/Library/Application Support/Claude/claude_desktop_config.json`, preserving
existing entries, and restart the Claude app.

```json
{
  "mcpServers": {
    "memoprism": {
      "command": "/Applications/Memoprism.app/Contents/MacOS/memoprism-mcp",
      "args": [],
      "env": { "MEMOPRISM_CLIENT_TOKEN": "<token from Memoprism>" }
    }
  }
}
```

The Claude app's Code tab also reads this file. If Claude Code calls with the Claude
chat key, it appears as **Claude Code in the Claude app** and needs its own approval
and permissions.

### Claude Code

Run the generated command, which quotes paths and values as needed:

```sh
claude mcp add --transport stdio --scope user --env 'MEMOPRISM_CLIENT_TOKEN=<token from Memoprism>' memoprism -- '/Applications/Memoprism.app/Contents/MacOS/memoprism-mcp'
```

Reconnect or restart Claude Code. The same command covers the terminal, editors and
the Claude app's Code tab.

### Cursor

Add the same JSON `mcpServers.memoprism` entry to `~/.cursor/mcp.json`. Enable the
server in Cursor's MCP settings and reconnect it.

### Codex

Add the generated TOML entry to `~/.codex/config.toml`, preserving existing
servers. Restart the Codex session (CLI, IDE extension, or desktop).

```toml
[mcp_servers.memoprism]
command = "/Applications/Memoprism.app/Contents/MacOS/memoprism-mcp"
args = []

[mcp_servers.memoprism.env]
MEMOPRISM_CLIENT_TOKEN = "<token from Memoprism>"
```

### Approval and scopes

The first connection appears in Memoprism's approval dialog and system
notification. Approve the connection to enable access under the initial scopes.
An unfamiliar client without a valid token can request setup, but receives no
context. Ask the agent to call `get_capabilities` first. New scopes or wider
ranges prompt for approval in Memoprism.

| Tool | Scope | Range |
| --- | --- | --- |
| `get_capabilities` | Connection approval | — |
| `get_profile` | profile | — |
| `get_projects` | projects | — |
| `get_recent_activity` | recent_activity | 24h, 7d, 30d |
| `search_context` | search | 24h, 7d, 30d |
| `get_raw_activity` | raw_activity | 1h, 24h |
| `get_project_context` | recent_activity (project content also needs projects) | 24h, 7d (default), 30d |
| `report_project_update` | project_updates (write) | — |

An agent limited to some projects (**Edit sharing → Projects this agent can
see**) reads only those projects in every tool: activity tools return only
activity attributed to them (no unassigned activity), text naming any other
project is left out.

`get_profile` returns only facts and decisions you approved and notes you wrote,
listed in **About you** under **Shared with your AI apps**. The agent names a topic and gets up to 10 that match;
without a topic it gets only your preferences and notes, and a count of the
rest. Suggestions, decisions you have changed and the inferred profile stay on
your Mac.

Raw activity requires explicit time-boxed approval. Project updates are off
until you allow them for one agent; reports are stored as agent-reported, never
as confirmed. An app with this permission can also suggest a project's
description, which is used only if you accept it. Search queries are excluded
unless specifically allowed. In **AI apps**, edit or revoke sharing rules,
make a new key, pause all AI apps, or filter and export the record of what they
asked for. Pausing capture and pausing sharing are independent.

What you share goes to the connected agent and may leave your Mac through that
agent's cloud model. Revocation stops future reads. Copies already received by
an agent remain subject to its terms and retention practices. ChatGPT Web,
remote transports, tunnels and relays are deferred.

## Privacy controls and diagnostics

- Pause capture for an hour, until tomorrow at 06:00, or until you resume.
  Both the sidebar and menu bar reflect the state.
- Exclude apps, domains plus subdomains, and recurring local-time windows.
  On adding a rule, choose whether to purge previous matches.
- Undo, for a few seconds, after revoking or removing an AI app, making it a
  new key, saying No to a fact, clearing your summary, removing a note or hiding
  something Memoprism learned. The change takes effect at once either way.
- View history and add notes about you that always win over a guess. Detailed activity
  is normally retained for 30 days. A first profile may temporarily use up to
  90 days of selected Chrome history.
- Workflows, Workflow Discovery and Predictions are unfinished. Turn on
  **Settings → Advanced → Labs** to see them.
- Crash and usage reporting default to off. If enabled, diagnostics are kept
  locally. Usage counts cover the days you used Memoprism, the days you opened
  past work from it, how often you searched and asked, and a few other actions,
  never the words, titles or links. Review the report and choose **Open email draft** to share it.
  The app never sends reports automatically. The Feedback button opens
  https://memoprism.com/feedback in the browser and passes nothing along. Builders can
  set `MEMOPRISM_FEEDBACK_EMAIL` at build time to prefill the report's recipient. When omitted, the recipient field is blank.
- Memoprism asks memoprism.com for a new version shortly after it opens and about
  once a day. The request holds nothing about you. Turn it off, or check by
  hand, under **Settings → Advanced → Updates**.
- **Delete everything** clears live app-owned data and permissions. Migration
  backups remain available for manual recovery, as documented below.

The database is normally located at
`~/Library/Application Support/com.memoprism.desktop/memoprism.sqlite3`. Read the
[privacy model](docs/privacy-model.md), [threat model](docs/threat-model.md), and
[data migrations](docs/data-migrations.md) for retention, local risks, backup
and recovery behavior.

## Optional Chrome companion

The native desktop collector and Chrome-history import work without an
extension. For the optional experimental live-tab timing integration, follow
[the developer setup and manual Native Messaging registration](docs/alpha-setup.md#optional-chrome-extension-setup).
Run `npm run dev:with-extension` for this compatibility lane. The extension
syncs desktop pause and domain exclusions through its authenticated policy
channel and merges these with its local exclusions.

## Verification

Run from the repository root:

```sh
M=apps/desktop/src-tauri/Cargo.toml
cargo fmt --manifest-path "$M" --check
cargo clippy --manifest-path "$M" --all-targets -- -D warnings
cargo clippy --manifest-path "$M" --all-targets --features chrome-extension -- -D warnings
cargo test --manifest-path "$M"
npm run typecheck
npm test
npm run test:app   # opens the desktop app and clicks through it, on made-up data
npm run build
npm run typecheck:extension
npm run test:extension
npm run build:extension
```

The optional model integration test requires a verified copy of the model:

```sh
MEMOPRISM_TEST_MODEL_PATH=/path/to/Qwen3-4B-Instruct-2507-Q4_K_M.gguf \
  cargo test --manifest-path "$M" --lib llama_server_answers -- --ignored
```

See [testing](docs/testing.md) for the native beta verification checklist and
[architecture](docs/architecture.md) for implementation details.

## License

This repository is currently `UNLICENSED`. The bundled model and llama.cpp
licenses are documented in their distributions.
