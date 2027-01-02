# Privacy model

Memoprism keeps raw activity and inference on the Mac. The bundled model processes
profiles, recommendations, chat, and optional Labs features locally. The
app's MCP consent layer delivers minimized context to agents that you approve.
Those agents may then transmit the context to their own cloud models.

## What is collected

The collector records foreground applications, active-window titles when the
user grants Accessibility permission, and timestamps and durations. Selected
Chrome history can include URL, page title, visit time, and recognized search
queries. Supported editors contribute metadata-only save signals and safe
relative Git working-tree paths. Memoprism never opens source files or Local History
snapshots and filters generated, dependency, hidden, and credential-like paths.

Private browser windows are not recorded: not their title, their screen text or
the time spent in them. How Memoprism knows depends on the browser:

- **Chrome, Brave, Edge, Chromium, Arc, Vivaldi and Opera** are asked through
  Apple Events whether the window in front is normal or incognito. macOS asks you
  once per browser to allow this. All but Arc also give the title of a normal
  window this way, because Accessibility often reads none.
- **Safari and Firefox** mark a private window in its title ("…, Private
  Browsing"). Safari's mark is known in every language Safari has, Firefox's in
  English and Japanese. A private Firefox window in another language is not
  recognized; exclude Firefox if that matters to you.
- **Zen and Orion** are not known to show it either way.

Unless a browser says that a window is normal, Memoprism keeps the time spent in
the browser but not the window's title or text. That is the case for Zen and
Orion, for a browser you did not allow Memoprism to ask, and for Arc while any of
its windows is incognito. Browser history imports are not affected: browsers do
not write private windows to their history, and pages from normal windows still
arrive from it for the browsers you picked. Browser time without a title is never
counted for a project because of when it happened; it stays unassigned until you
assign it. Projects says when a browser you can allow is missing its titles.

Git commits are a separate opt-in (Settings → Recording → Git commits, off by
default). When on, Memoprism reads only the repositories behind workspaces the
editor integration already detected, never other folders, and only commits
whose author email matches that repository's `user.email` (compared in memory,
never stored). It keeps commits from the last 14 days, at most 50 per
repository per scan, with one scan every 10 minutes. `git log` runs with
fixed arguments, without a shell and with a timeout. Each stored commit has
its author time, sanitized subject, branch and up to 8 repository-relative
file names that pass the same path filters. Diffs, message bodies, file
contents, emails and absolute paths are not stored. Commit rows are ordinary
activity: pauses, app and time exclusions, and excluded sites named in the
subject apply when they are written, and retention and deletion cover them.
A commit authored during an earlier pause or period with collection off
(both are remembered for 100 days) or inside an excluded time window is never
stored.
Turning the setting off stops collection; stored commits follow normal
retention. A commit counts as evidence that a change was committed, never
that the work was verified or finished.

The Git evidence boundary is the workspace: a repository is read only when
its root is the workspace folder itself or the folder directly above it, so a
workspace inside a larger repository (for example a dotfiles repository in
the home folder) is skipped. Memoprism runs `/usr/bin/git` when present, with the
repository's filesystem monitor and hooks turned off, no pager, and no
external diff or text conversion, so a repository cannot make Memoprism run its
own programs. It also turns off the SSH command, credential helpers and
every transport protocol, and disables lazy fetching, so reading a partial
clone never contacts its remote. Branch names are sanitized like subjects. The branch recorded
with a commit is the one checked out at scan time (commits reachable from
`HEAD`), not necessarily the branch the commit was made on.

The optional experimental Chrome extension observes only active HTTP(S) tab
metadata, URL, title, start/end and duration. It ignores incognito tabs and has
no content scripts. (The foreground collector skips private windows separately,
as described above.) No screenshots, audio, keystrokes, clipboard, form input,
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
keeps an exclusive lock on an idle rollback-journal database, Memoprism validates a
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
- Turning collection off is recorded the same way: from that moment until it
  is turned back on, no write path (Git commits, browser history imports, the
  extension, editors) stores activity, while backfill of earlier activity
  still works. The span is kept with the pauses for 100 days. A database
  upgraded while collection was off starts the span at the upgrade, since the
  earlier switch-off time was never recorded.
- Desktop domain exclusions and collection policy reach the extension through
  its authenticated status channel. The extension combines its own excluded
  domains with the desktop rules and clears open/queued activity on pause.

A new installation starts with password manager apps excluded (the list is in
`apps/desktop/src/lib/exclusionPresets.json`). Password manager, banking and health
sites are offered as one-press groups in setup and in Settings, never added
without the press. Settings that already exist are not changed: someone who set
Memoprism up earlier sees the same groups and chooses. A group is a list of
well-known names, so it will not contain every bank or clinic.

An excluded app or site is also kept out of what agents get, so a decision that
names an excluded password manager is not shared with them. Memory still shows it.

On adding an exclusion the app previews existing matched activity and derived
workflow/prediction rows, and offers deletion. Otherwise old data remains
locally available according to its retention window. MCP responses always apply
current exclusions to retained historical activity and derived text.

## Project understanding (derived data)

Memoprism derives work sessions, session summaries from the local model, and
project memory (decisions, findings, progress) from retained activity, agent
reports and what you confirm or note. An objective or pending item comes only
from you, a task list you imported or an AI app allowed to report. These rows stay on the
Mac and follow the activity they came from:

- **Exclusion added, no purge.** Derived data is hidden at once, before any
  rebuild: a stored session that links an event the new rule matches (app,
  site, title, time window or pause), attaches a screen summary the rule
  blocks, or lies wholly inside excluded time is not shown in the app, briefs,
  chat or to agents. The same holds for observed, inferred and agent-reported
  memory that cites such an event, and for anything whose text names an
  excluded app or site. If the hidden evidence is deleted later (by
  retention or otherwise), the item is deleted with it rather than shown
  again. Sessions are rebuilt without the excluded evidence on
  the next refresh. Items you confirmed stay (they are your statement), unless
  their text names the exclusion.
- **Purge.** Deleting matched activity also deletes what was written from it:
  model summaries of affected sessions, memory of every source except what
  you confirmed that cites the deleted events or screen summaries (even when
  other evidence, such as an agent's report of the same thing, remains),
  memory items of any source and agent report entries that name the excluded
  app or site, and stored sessions (including older ones outside the rebuild
  range) whose facts still name it. Removing the exclusion later does not
  bring that text back.
- **Delete and forget.** Forgetting or disputing a memory item leaves a
  tombstone so inference never re-creates it. Tombstones store keyed hashes of
  the item's words (with a local secret), not the words. Deleting an agent
  report wipes its content and removes the items only it supported. Both clear
  Now's conversation so earlier answers citing them disappear. Items derived
  from your notes change when you edit the note.
- **Retention and delete-all.** Sessions and memory whose evidence expires are
  repaired or removed with it. Any memory item you did not confirm that
  cites an event or screen summary that is deleted, by retention or any
  other deletion, is deleted too, even when other evidence remains: once
  the activity is gone Memoprism cannot check it against your exclusions, so it
  never shows it again. Agent reports follow the same 30-day window as
  activity; items only they support are removed with them. `Delete
  everything` clears all of it.

A session summary is stored only if, when the model answers, the session is
unchanged and every event and screen summary shown to the model still exists
and passes the current exclusions. Screen summaries are attached to a
project's session only when one of its own events was in the same app at the
time and no unrelated interruption in that app overlaps them.

## Where projects stand

Project time, suggested deliverables, work types, states and “is this
finished?” questions are computed from the activity already kept, when
the activity changes. They use no model, collect nothing new and are not
stored, so they go when that activity expires, is excluded or is deleted.

While the app is open, the latest result stays in its memory so that the views
don't each measure again. It is used only while nothing in the database has
changed, and is dropped at once when activity is excluded, purged or deleted.
The window also drops what it was showing, such as a list's tasks or a question's
wording, as soon as you remove or exclude it, before anything is loaded again. If new
activity can't be matched to projects, the views show a warning and **Try
again** rather than old figures as if they were current.

What is stored is your answers, and which questions were shown:

- **Corrections**: which project, deliverable or work type a recorded event
  belongs to. They are deleted with the event.
- **Questions shown today**: keyed ids and the date, to keep to two a day, and the
  ids you answered with Not now. No wording. `Delete everything` clears them.
- **Deliverables**: the names you gave, and what you merged or dismissed, until
  you delete the project. Excluding a site deletes names that mention it.
- **Answers about finished work**: your decision, under keyed hashes of the
  subject and evidence, so the same evidence isn't asked about again. The wording
  you confirmed is project memory. What Undo needs is kept beside the answer, so
  it works after a restart. It is cleared when the memory item or the activity
  behind it is gone. If a task list, blocker or AI app's update that disagreed
  with your answer is removed, excluded or expires, only the time it disagreed is
  kept, so the outcome isn't proposed as done again until you confirm it.

These totals, names, questions and task lists are for the app's own screens. No
agent tool returns them, and a project grant gives access to none of them.

A review or project update is a draft in the window: nothing is stored or sent,
and it leaves Memoprism only if you copy it. A project update covers one project.
It gets the same cleaning as agent text, leaves out lines that name another
project or something excluded, and includes task lists and time only when you
choose them. A review covers the projects you select, so check it before
sharing it.

## Facts about you

After a profile refresh, the local model can suggest short personal facts, such
as "Planning a trip to Tokyo". Nothing new is collected for this: suggestions
use activity Memoprism already keeps. A suggestion stays on your Mac until you
approve it.

- **You decide what agents see.** Agents allowed to read your profile get only
  facts you approved and notes you wrote. Suggestions, facts you rejected, the
  inferred summary, interests, skills and patterns are never sent to them.
  Approving a fact shares it with every agent that has the profile scope, with
  no further prompt.
- **Checks run in code, not only in the prompt.** Every suggestion must cite
  real activity on at least two different days, and activity on two of those
  days must share a distinctive word with the fact or with each other. Wording
  that directs an agent, such as running commands without asking, is dropped.
  That is a word list and can miss a rephrased instruction, so read a suggestion
  before you approve it. There
  are at most 5 new suggestions a day and 15 waiting.
- **Sensitive topics are filtered.** Suggestions about health, money, religion,
  politics, sexuality, relationships or other people are dropped, based on the
  fact and on the activity it cites. The filter is a list of English and
  Japanese words and cannot recognize every sensitive detail; your approval is
  the final check. It does not apply to text you write or confirm yourself.
- **No means no.** A rejected fact's text and evidence links are deleted. Memoprism
  keeps keyed hashes of its distinctive words so it does not suggest the same
  fact, or a reworded one, again. Other facts of the same kind that share those
  words are held back for 60 days.
- **Rewording is matched by words, not meaning.** Memoprism recognizes a rejected
  fact by its distinctive words, so the same idea in entirely different words
  can still be suggested.
- **Only you say why.** Activity can show what you compared, never why you chose.
  After you approve a plan or preference, Memoprism asks once why you chose it and,
  if you answer, what you decided against. You can skip it. Those two fields hold only
  your words: the model never reads or writes them, and the database refuses them on a
  suggestion. The one exception to "never reads" is a question you ask yourself:
  Ask passes the matching decisions, with their reasons, to the on-device model to
  answer you. They are shared together with the fact they belong to.
- **Ask and Search know what you approved.** Both use approved facts, decisions with
  their reasons and your notes. Search matches words, as for agents. Ask also has the
  on-device model read your approved facts and decisions and choose the ones that help
  with the question, so a trip to Kyoto is found when you ask about Japan; if the
  model can't, it matches words. The model reads them when you start typing a question,
  so that the answer comes sooner. This happens on your Mac and gives agents nothing
  more: suggestions stay out, and a plan waiting for "Still true?" is not used as
  current.
- **Decisions you enter** under About you are facts in your own words, so the
  sensitive-topic filter does not apply to them. The on-device model is shown
  what you chose, so that it does not suggest it again, but never your reason or
  what you ruled out.
- **A changed decision stops being shared at once.** **Changed my mind** stores the
  new decision and moves the old one, with its reason, to **Earlier decisions** on
  your Mac. Agents never get it, not even as history. An agent that read it
  before may keep a copy.
- **Agents get what fits, not everything.** With a topic, an agent gets at most 10
  approved facts, decisions and notes that match it. Without one it gets at most
  10 preferences and 10 notes, which can apply to any answer, and how many facts
  of each kind there are, without their text. Matching compares words on your
  Mac, without the model, so it can miss a fact that is worded differently or
  include one that shares a word. It limits what is off topic; it is not a
  permission. An agent with the profile scope can ask about any topic.
- **You can check.** **See what an app gets** under About you shows the exact
  text one connected app would get for a topic. It runs the same permission and
  matching rules as a real request, and sends, records and approves nothing.
- **Confirming a guess** under About you turns exactly that text into a
  confirmed fact, which is shared the same way. Your click is the approval, so the two-day rule does
  not apply.
- **Old facts are asked about.** You can give a plan a last day; it stops being
  shared the day after. A plan with no supporting activity for 30 days, an
  interest, skill or routine with none for 90 days, and a preference with none for
  180 days also stop being shared. Each asks "Still true?", and your Yes shares it
  again. The time counts from the last matching activity or your last Yes,
  whichever is later. Decisions, and anything but a plan that you gave a reason
  for, stay until you change or remove them.
- **Deletion.** Purging activity, or adding an exclusion that matches it, removes
  every suggestion citing that activity. When activity reaches its 30-day limit,
  a suggestion stays only while its remaining evidence covers two different
  days. A confirmed fact is your own statement: it stays when its evidence is
  gone, unless it names an excluded site, in its text, its reason or what was
  ruled out. The same holds for decisions, earlier ones included. `Delete
  everything` clears all facts, decisions, hashes and counts.
- **Local counts.** About you shows how many suggestions you approved unchanged,
  approved after editing or rejected, and how many were dropped before you saw
  them and why. These are numbers only, with no fact text, and are never sent.
- **Copy my profile** is for AI apps that can't connect. It opens a window with
  exactly the text that will be copied: the facts and decisions you approved and
  the notes you wrote, without anything naming an excluded app or site. You can
  take lines out. Nothing is copied until you press **Copy**, and nothing is sent;
  what you paste elsewhere is then under that app's terms. macOS clipboard
  managers may keep a copy.

About you shows this as three parts: **Waiting for you** (not shared), **Shared with
your AI apps**, and **Only on this Mac**.

## Projects, your context and attached resources

Projects you create, and suggested projects you accept, are stored locally in
the project registry. Suggested projects (names the local model inferred) are
used to group your sessions but are never shown to agents until you accept
them.

- **Your own context is a separate trust category.** The about text, objective
  and project instructions you write are stored on the project, never sent to
  the model, and never overwritten by inference. Agents that may read the
  project receive them labelled as user-authored; instructions are delivered
  as project guidance below the agent's own system rules and permissions.
  Lines naming an excluded app or site are left out, and what agents receive
  gets the same cleaning as other agent text (secrets, email addresses and
  local paths are redacted); the app shows your text as written.
- **Resources are private by default.** Notes, pasted text, imported text
  files, folders and links are attached per project with "Shared with agents"
  off. Private resources appear in your search and in briefs you prepare, but
  never in agent context or chat answers; turning sharing on is per resource.
  Shared excerpts are wrapped and labelled as user-provided documents, never
  instructions.
- **Links are never fetched.** A link is stored as an address; Memoprism does
  not download or preview it.
- **Project source imports are explicit.** In **About → Import a copy**,
  you can ask macOS to read one message selected in Apple Mail. This requires
  Automation permission for Mail. Memoprism requests its sender, subject,
  date and message text only when you click the button. It never scans the
  inbox. You can also choose one local export or paste text. No Google or
  Notion account access is involved. Email files use their plain text parts
  and may include recipient headers. Attachments are skipped. Table exports
  become labelled rows. Files are limited to 1 MB.
- **Review before saving.** The draft and suggestions are held in memory.
  On confirmation the title and reviewed text become a private, unpinned
  project resource. Keeping selected lines leaves the rest out of the saved
  copy. Like other explicit attachments, these copies survive activity expiry.
  Local rules suggest excerpts directly from stored text. Confirming a separate
  decision or open item copies the reviewed wording to project memory, where
  AI apps with access may read it. Removing a source removes its excerpts.
  To forget a separately confirmed memory, remove that entry too.
- **Files are copied only when you pick them.** Only text types up to 1 MB are
  imported; others are kept as references. A secrets denylist refuses `.env`
  files, SSH and other private keys, key stores, credential files (such as
  `.npmrc`, `.netrc`, `.git-credentials`), password, token, cookie, wallet
  and seed-phrase files (such as `passwords.txt`, `token.json`, `auth.json`,
  `logins.json`, `api_key.txt`) and anything in hidden folders such as `.ssh`
  or `.aws`, checked on the path and on its real target. A file is opened
  without following links and only if it is a regular file, and its text is
  scanned before import: one holding a private key, an issued token (GitHub,
  Anthropic, OpenAI, Slack, AWS, Memoprism) or a password or token assigned
  a literal value is refused. A note or pasted text holding one stays
  private: it cannot be shared with agents. **Choose a file** opens the Mac's own
  window; Memoprism gets the path you pick and nothing else, and the same checks
  run before anything is imported. Folders are associations used
  for attribution and are never scanned; a folder or repository matches
  activity by its full path, by its name alone only when the activity shows
  no path and no other known folder has that name. Domain associations on
  public suffixes or broad shared hosts (such as `github.com`,
  `docs.google.com`, `notion.so`) are refused; use a URL prefix with a path.
- **Removing a resource** deletes Memoprism's stored copy and removes it from
  search, briefs and agent context at once. The database runs with SQLite
  `secure_delete` on, so freed pages are zeroed, and removing a resource or
  deleting a project then checkpoints and truncates the write-ahead log (best
  effort). The project history records only the kind ("Added a note",
  "Removed a file"), never the label or text. The original file is never
  touched. Pre-migration backups in the `backups` directory
  ([data migrations](data-migrations.md)) are copies taken before an upgrade:
  they still contain anything that existed then, including resources removed
  later, until they are rotated out or you delete them.
- **Context briefs and previews have no side effects.** A brief is prepared
  locally and only reaches another tool if you copy it. The agent context
  preview runs the same authorization code as a real request, but sends
  nothing, writes no audit row and uses no one-time approval.

- **Task lists you import** are a private, dated copy of rows you chose and
  checked. They are used in Projects, Overview and Now on this Mac. Agents
  can't read them. They stay until you remove the list or the project, or
  exclude a site a task names. When you confirm a task as finished, the wording
  you confirm becomes project memory, which agents with access to the project
  may read.

- **Project decisions** can hold why you decided and what you ruled out, in your
  words only. An agent allowed to read the project gets both with the decision.
  **Changed my mind** stores the new decision and keeps the old one, with its
  reason, in the project's history on your Mac: agents never get it, and neither
  new activity nor deleting the new decision brings it back.

## Local processing and network paths

| Activity | Data handling |
| --- | --- |
| Beta activation | Only when you sign in, the app sends your email and email code, or a one-use website activation code, with a random installation ID to `https://memoprism.com/api/license`. Google sign-in opens the system browser and shares the Google account identity with Supabase and the website. The app receives the signed license through the one-use activation code. Supabase Auth stores the email and account ID, generates codes and verifies sign-ins. Resend delivers codes. Private Vercel storage holds application details, code verification and rate-limit metadata, activation time and installation IDs. No activity, prompts, hardware serial or model data are sent. Request removal at https://memoprism.com/beta?withdraw=1. |
| Offline access | The Mac stores the installation ID and signed license including email and dates in its app data folder. The license is checked locally. It lasts 14 days from first activation across all installations. Archiving an invitation blocks new sign-ins and activations. Already-issued licenses continue through expiry. |
| Model setup | Starts automatically at activated launch whenever the model is missing or incomplete, and is disclosed on the first setup screen. HTTPS download from the pinned model repository and allowed CDN redirects. File size and SHA-256 are verified. No activity is included. |
| Update check | Shortly after Memoprism opens, then about once a day, when you press **Check for updates**, and again when you press **Update and restart**. A new installation makes no automatic check until the text about it has been on screen, which is normally on the sign-in screen. It requests `https://memoprism.com/api/update` and compares the answer with its own version on the Mac. The request names the updater software (`tauri-plugin-updater` and its version) and carries nothing else: no app version, installation ID, email or activity. The website still sees your IP address, as with any request, and the time. It keeps no record of its own of who asks; its host, Vercel, processes request data to deliver and protect the site. It happens with or without beta access. **Settings → Advanced → Updates** turns off the automatic checks, and so does the same switch on the sign-in screen. Development builds never check. |
| Update download | Only after you choose **Update and restart**. HTTPS download of the release from GitHub, which sees your IP address. The archive is installed only if it is signed for that version with Memoprism's update key. |
| Local export | A user-requested SQLite copy in Downloads/Memoprism exports includes sensitive local data. Keep it private. Clearing activity leaves exported copies and the installation license in place. Removing the app data directory also removes the license. |
| Profiles, chat, prediction and discovery | The bundled llama.cpp server receives locally selected context over a Unix socket. No remote inference provider is contacted. |
| Chrome companion | Authenticated local Native Messaging/Unix socket, or development-only loopback HTTP when explicitly enabled. |
| Connecting an agent | Local stdio MCP helper forwards requests over the app's owner-only Unix socket. No MCP HTTP listener, tunnel or relay. |
| Opening a resource | A user-initiated action opens a URL or application. Rendering history does not fetch remote previews. |
| Feedback | The Feedback button opens https://memoprism.com/feedback in the browser and passes nothing along. The website receives only what the user submits there. The feedback report in Settings opens an email draft in the user's mail app, with diagnostics included only after the user reviews them. |

Developer tooling also downloads dependencies and the pinned llama.cpp release
before building. Normal inference requires no API keys. A one-time migration
attempts to remove legacy provider credentials from macOS Keychain.

## What agents can read

The app stores a SHA-256 hash and a short hint for each separately generated
agent token. Snippets show plaintext tokens once for configuration in client
software. **Add to Claude** writes the token into the Claude app's own
settings file, only when you press it, and saves the previous version of that
file next to it. Both are readable only by your macOS account. First connection, reported-name changes, new scopes, and wider
ranges require approval. A deny rule overrides an allow rule. A user can pause
all agents or revoke a client or rule; final authorization is checked before
writing a response. See [MCP consent](autonomous-agent.md) for the protocol and
scope details.

| Scope | Typical returned content |
| --- | --- |
| profile | Facts and decisions you approved and notes you wrote, only those that fit the topic asked about; never suggestions, changed decisions or the inferred profile |
| projects | Active projects (only those the agent may see, below), workflow titles and step summaries, goals |
| recent_activity | Counts and durations by app and domain, editor counts |
| search | Query-matched aggregates, plus approved facts and your notes only when profile is allowed |
| raw_activity | Individual event times, app, sanitized title, and sanitized URL; with Git commits on, commit subjects as titles |
| recent_activity + projects (`get_project_context`) | Per-project sessions, objectives, decisions, open items and completed work with provenance and dates, within the granted range; without projects, nothing project-specific |

`get_project_context` reads only the range the grant allows: sessions that
started inside it, and memory last supported inside it. What you confirmed or
wrote in a note is included regardless of age, as your own statement about
the project. The most recently active project, and other projects named as
recently active, are chosen from that range only.

### Which projects an agent can see

A project appearing on your Now page does not, by itself, make it visible to
an agent. Each agent can be limited to selected projects (**Edit sharing →
Projects this agent can see → Only selected projects…**). The default, and
the state of every agent connected before this setting existed, is **All
projects**. Choosing no project at all means the agent sees none.

The limit is enforced by Memoprism for the approved agent identity, never from
anything in the request:

- `get_projects` lists only selected projects (with their earlier names), and
  leaves out workflows and goals that name a hidden project.
- `get_project_context` treats a hidden project exactly like an unknown one
  (same error); the default project and "other recent projects" are chosen
  from selected projects only.
- `report_project_update` to a hidden project is refused with the same error
  as an unknown project, before any one-time approval is used.
- `get_profile` and `search_context` leave out an approved fact, decision or note
  naming a hidden project (as whole words), also when only a decision's reason or
  what was ruled out names it. A fact that describes a hidden project
  without naming it is still shared.

A selection is stored as project ids, so it follows a renamed project.
Changes to the project change agent access as follows:

- **Archive**: the project is not served to any agent (read or report) until
  you restore it; the selection keeps it, so restoring returns the same access.
- **Merge**: no agent gains the target project. Agents that could read the
  target but not the source are listed in the merge preview as gaining the
  source's content, and you confirm before merging. The source is removed
  from every selection.
- **Delete**: the project is removed from every selection. A project created
  later with the same name is new and is shared with no agent until you add it.
- **Turning reading off** for an agent that sees all projects stores every
  current project except this one, so the agent's access only narrows;
  projects created later are not shared until you add them.

The limit covers project-shaped data only. **Recent activity, search and raw
activity are separate permissions and are not filtered by project**: their
app, site and title aggregates or events can still show work on a hidden
project, or activity behind a fact you rejected. Narrow or deny those scopes, or use exclusions, if that matters.
Changes to an agent's project selection are recorded in the audit log as
`project_access` with the number of projects, never their names.

Search queries are included only when the grant permits them. For
`get_project_context` that also covers search result pages and windows
("… - Google Search"), memory items citing a search, session headlines
(rebuilt without "Searched for …"), model summaries of sessions that had
searches, and screen summaries. Raw URL query
and fragment details are stripped by default. Text is filtered for common
credentials, email-shaped tokens and local paths. Redaction is pattern-based and
cannot reliably detect every private detail. Use exclusions and narrow scopes to
control what agents receive. Raw access has explicit per-client expiry and a
1-hour or 24-hour history range. Output is capped at 32 KiB for summary tools
and 256 KiB for raw activity before framing.

When an app asks for your profile, the approval window lists the facts, decisions
and notes it could read at that moment, built by the code that would answer it.
Showing the list sends nothing and writes no audit row.

## What agents can write

Agents can write one thing: a progress report about one of your projects, which
may suggest a description for it, through `report_project_update` and the `project_updates` scope. It is off
by default and never part of the setup wizard. Only an allow rule you create
for that specific agent permits it; a rule for all agents can only deny it,
and read permissions never imply it. Pausing all agents, revoking the agent or
removing the rule stops it.

Reports are stored locally as agent-reported project memory, attributed to the
approved agent (not to a name in the report), and never treated as confirmed.
Report text is redacted, entries naming an excluded app or site are dropped,
and the project must be one Memoprism already knows and the agent may see. You can review and delete
reports and the items they created. The agent receives only counts back, and
the audit log records the call without its contents.

When a project has no description, Memoprism asks an agent that may report
progress and opens the project to suggest one. The request is a fixed sentence
with nothing from your activity in it. It stops while a suggestion is waiting
and, for that agent, for 30 days after you dismiss one.

A suggested description is a draft on the project's page until you accept,
edit or dismiss it. The page shows it as plain source text, and characters you
couldn't see are removed first, so nothing in it is hidden from you. Until then it is not part of the project: no agent, on-device
model prompt or brief receives it. Accepted text becomes your own description,
which agents that may read the project can see. An agent cannot suggest an
objective or instructions. Suggestions are redacted like reports, and one that
names an excluded app or site is not stored. The agent learns only that its
suggestion waits for review or was not stored, never why. Once you accept or
dismiss one, Memoprism keeps a hash of the suggestion instead of its text.
After you click **Dismiss**, that agent can't suggest for that project for 30
days, and never the same text again. Waiting suggestions expire with your activity history. Deleting the
project or all data removes suggestions and dismissals.

A report changes only that agent's own items. When it repeats something Memoprism
observed or inferred, or another agent reported, it is attached to that item
as supporting evidence only: the item keeps its provenance, source and
retention, so deleting or excluding the activity behind it still removes it.
A completion or decision that would resolve or replace such an item is
stored as conflicting with it (shown as an uncertainty) and changes nothing;
resolving it is yours to do, as for items you confirmed.

Agent text cannot pose as another source. Markers such as "(confirmed)",
"[inferred]" or "(reported by …)" are removed from report entries and from
the agent's name, and briefs and chat context show provenance as a fixed
tag at the start of a line ("- [reported by Codex] …", "- [confirmed] …",
"- [inferred] …"; observed lines are unmarked).

Reports are refused while capture is paused, while collection is off, or
during an excluded time window, with the same error as any rejected report, so the agent learns
nothing about your schedule.

Each agent may store at most 50 reports per project in 24 hours, and a
project holds at most 200 active agent-reported items; past either limit the
report is refused with a stated reason and nothing is stored. Entries count
against the item limit as they are stored, so one report never passes it:
entries past the limit are left out and the response says how many and
which limit applied. Each agent may also create at most 200 items per
project in 24 hours, counting items later replaced or resolved, so repeated
rewording cannot grow memory without bound. A report about
an unknown project fails with the same error as a malformed one. The residual
signal is that a stored report confirms the project exists; storing one also
puts it in front of you in the project, and the daily limit bounds such probing.

When a connection is approved, context leaves Memoprism for that agent's process.
Claude, Cursor and Codex may send it to their cloud models. Their own terms
apply. Revoking access stops future reads; it cannot recall prior copies.

## Retention and deletion

- Normal detailed activity is kept for a rolling 30 days. Up to 90 days of
  selected history can be used temporarily for a first profile when the local
  model is ready. Older bootstrap events are purged on successful profiling.
  Asked about a time before that, Ask and Search say that its activity was deleted
  and show only the decisions you saved then.
- Profiles, confirmed facts, corrections, workflows and other derived documents remain until
  changed, purged or deleted. Workflow mining follows the recent activity
  window and preserves user reviews.
- Agent reports, and memory items only they support, are kept for the same
  rolling 30 days as activity.
- The MCP audit log records time, agent, tool, scope, range, decision and counts.
  For what was shared it also keeps the number of items of each kind and the ids
  of the projects; names are looked up when the log is shown.
  Returned response bodies and plaintext tokens are omitted. Audit rows are
  retained for 90 days, decided requests for 30 days.
- Diagnostics default to off. Local crash reports contain a timestamp with no
  panic message, source location, or backtrace. Usage recording, when enabled,
  stores allowlisted interaction types and their times, with no thread
  identifiers, questions, search words, titles or URLs, for 30 days. Using the
  window and opening past work are each stored once per local day; starting at
  login does not count. Searches and questions are stored once each. Shared reports
  contain only version, platform, architecture, period and aggregate counts,
  including the number of those days.
- Completed extension events are discarded after a delivery attempt instead of
  being stored as a persistent queue.

`Delete everything` clears live app-owned SQLite rows including sharing
permissions and audits, clears crash records and legacy drafts, resets settings,
rotates the extension pairing token and removes its Native Messaging manifest.
It also attempts to remove old provider credentials. The action does not clear
Chrome extension storage or the model file. The model is part of the app and
has no separate removal control; it lives in the `models/` folder of Memoprism's
data directory, which uninstalling the app does not delete on its own.

### Undo

Revoking or removing an agent, replacing its token, saying No to a fact, clearing
your summary, removing a note, hiding a learned item, moving project time and
editing a deliverable can be undone for a few seconds. The change itself is
immediate: the agent stops reading and the text leaves the database when you
press the button, not when the offer ends. What Undo needs is held only in Memoprism's memory, for at most 60 seconds, and never written
to disk; quitting or `Delete everything` drops it. Undoing a revoke restores the
same rules, never wider ones. Only the hash of an earlier token is held.

Answers about finished work are different: they stay undoable under Projects,
also after a restart. See [Where projects stand](#where-projects-stand).

Logical deletion does not promise forensic erasure. SQLite/WAL pages, APFS
snapshots, backups, exported files, and agent-held copies may persist. Database
migration backups in the protected `backups` directory are described in
[data migrations](data-migrations.md).
