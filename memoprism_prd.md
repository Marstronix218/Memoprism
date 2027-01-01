# Memoprism — Software Requirements Document

**A local-first personal context layer for AI agents**

Version 0.13 · Technical-user beta scope
Architecture: native Apple Silicon macOS collector, local inference, stdio MCP consent; optional experimental Chrome extension

---

## Contents

1. [Overview](#1-overview)
2. [Users and context of use](#2-users-and-context-of-use)
3. [System architecture](#3-system-architecture)
4. [Functional requirements](#4-functional-requirements)
5. [Data requirements](#5-data-requirements)
6. [Privacy and trust requirements](#6-privacy-and-trust-requirements)
7. [Non-functional requirements](#7-non-functional-requirements)
8. [Assumptions, dependencies, and risks](#8-assumptions-dependencies-and-risks)
9. [Success criteria](#9-success-criteria)
10. [Future directions (post-MVP)](#10-future-directions-post-mvp)
11. [MCP consent and beta requirements](#11-mcp-consent-and-beta-requirements)

---

## 1. Overview

### 1.1 Purpose

Memoprism is a local-first personal context layer that determines what AI agents may know about a user. It builds an editable understanding of device activity and exposes only user-approved, minimized context through a local MCP interface. A small local chat lets the user examine and ask about their own context.

### 1.2 Problem statement

Every AI assistant available today begins each relationship from zero. ChatGPT, Claude, and Gemini learn about a user only from what is typed into them or from a narrow set of connected accounts such as email and calendar. None of them perceive what a person actually does across their device throughout the day — which tools they live in, what they research, what they are working on right now. As a result, users repeatedly re-explain their context, and the assistance they receive is generic where it could be specific.

The behavioral signal that would close this gap — application usage, window titles, and browsing activity — exists on the user's own machine but is not captured in a lightweight, private, user-controlled way and made available to an AI assistant.

### 1.3 Hypothesis

When a person can share an accurate, continuously updated picture of their interests and current work with the AI agents they already use, they need less repeated explanation and can retain control of their personal information. Success is measured by the usefulness, repeat use, and trust of this context layer.

### 1.4 Solution summary

- Native collection of foreground app, active window title, selected Chrome history and safe editor metadata, with timestamps and durations.
- Shared app, site and recurring time exclusions and timed capture pause.
- On-device profile generation and minimal context chat through a verified, downloaded model and the bundled llama.cpp server.
- Local context inspection, corrections, workflow mining, and optional Discovery and Predictions under Labs.
- A consent hub exposing minimized context to approved AI agents through a stdio MCP sidecar and owner-only Unix socket.
- Optional Chrome extension for live-tab timing, and opt-in local beta diagnostics reviewed by the user before an email draft opens.

Raw event storage and inference take place on the device. Sharing occurs only through an authorized agent connection. An agent may subsequently forward its approved context to a cloud model; the UI discloses this before sharing.

### 1.5 Scope and non-goals

The following table sets the boundary of the MVP. Items marked out of scope are deliberately excluded from the first version and are not to be built unless re-prioritized.

| In scope (MVP) | Out of scope (MVP) |
|---|---|
| Foreground app + window title capture | Reading inside other apps' content |
| Apple Silicon application targeting macOS 26 | Intel Macs, Windows, and Linux |
| Local browser history ingestion | Screen recording or audio capture |
| Baseline operation without a browser extension | Browser page-body or DOM capture |
| Best-effort Safari and Firefox support when low-cost | Safari/Firefox work that delays required Chrome support |
| Local activity database | Mobile (iOS / Android) clients |
| Periodic profile generation via LLM | Social media in-app content (no API access) |
| Chat interface using the profile | Email, Spotify, and other OAuth sources |
| Activity dashboard, history and connection-approval notifications | Unsolicited behavioral nudges |
| In-app work-continuity and behavioral recommendations (suggestions in Activity → Attention) | Autonomous actions taken on the user's behalf |
| Activity insights and topical/media summaries | Medical, mental-health, or productivity diagnosis |
| Selection of one or more Chrome profiles during onboarding | Automatic ingestion from Chrome profiles the user did not select |
| Local downloaded model with integrity verification, and scoped MCP access | Remote model provider keys, Memoprism-hosted proxy, billing, or cloud activity accounts |
| User view + edit + delete of profile | Interruptive background notifications or coaching |
| Single device, single user | Multi-device activity sync |
| Chrome profile selection and local history bootstrap | Optional Chrome extension for active-tab URL, title, and duration |

**Note on recommendations and notifications.** Contextual next-step and behavioral recommendations are included inside the activity dashboard and local context UI. These may suggest continuing a project, following up on research, changing focus, or taking a break after a long uninterrupted session. Background, push, or interruptive nudges remain explicitly excluded from the MVP. Guidance must be optional, non-judgmental, grounded in visible evidence, and easy to dismiss or disable.

---

## 2. Users and context of use

### 2.1 Target user

The primary user of the alpha is a technically capable, AI-heavy knowledge worker using an Apple Silicon Mac running macOS 26: a developer, technical freelancer, researcher, or similar individual who already uses AI assistants daily and is frustrated at having to re-establish context each time. This user runs multiple parallel projects and interests, is comfortable installing development-stage desktop software, and is willing to grant system permissions in exchange for clear value. They are privacy-aware and will reject a product that feels like surveillance.

### 2.2 Why this user first

This user is reachable, feels the problem acutely, and can evaluate the result. They are also tolerant of the installation friction a native collector requires, which makes them suitable for validating the hypothesis before any attempt at a broader, lower-friction audience.

### 2.3 Primary use cases

1. Connect Claude (chat, Claude Code or both), Codex or Cursor with an individual token and approve its first connection and context scopes.
2. Request access to a new scope or wider time range. Review the request and approve once, grant permission, or deny.
3. Inspect or revoke sharing rules and audit previous agent access. Pause all sharing independently of capture.
4. Inspect, correct and suppress profile inferences, and review locally mined workflows.
5. Exclude sensitive apps, domains and recurring local times, purge matching historic data if desired, or pause capture from the menu bar.
6. Review activity and time allocation, or ask a question about past work from Now.
7. Complete collection, exclusions, model download and agent connection in onboarding, with optional Chrome history and Accessibility permission.
8. Provide feedback and optionally review crash or usage diagnostics before opening an email draft.

---

## 3. System architecture

### 3.1 Why native, not web

A web application runs inside the browser security sandbox and cannot read browser history files, query operating-system foreground-window APIs, see other applications, or run in the background after its tab is closed. Every behavioral signal central to this product is therefore invisible to a pure web app. The collector must be native.

This constraint is also strategically favorable: because the data requires a native agent with system permissions, the capability is not trivially replicable by a website, which contributes to the product's defensibility.

### 3.2 Component responsibilities

| Component | Responsibility | Runtime |
|---|---|---|
| Collector and exclusions | Capture permitted activity and enforce pause and exclusion rules | Native Rust |
| Local store | Persist activity, derived context, settings and grants/audit | Embedded SQLite |
| Local model | Profile generation, chat and optional Labs synthesis | Bundled llama-server via Unix socket |
| MCP consent hub | Identify client, evaluate scopes/ranges, wait for approval, redact and audit | Native Rust |
| MCP bridge | Serve the tool catalog and forward stdio calls to the app | Separate `memoprism-mcp` binary |
| Desktop UI | Collection controls, context inspection, local chat, approval and auditing | React/Tauri |
| Optional extension | Active-tab URL/title timing and local authenticated transport | Chrome Manifest V3 |

### 3.3 Recommended starting shape

The application uses Tauri 2: React and TypeScript bundled with Vite for the interface, a Rust core for collection and local orchestration, and embedded SQLite for persistent data. A narrowly scoped Swift helper may be added only for macOS APIs that cannot be implemented reliably through the Rust layer. The alpha is built and tested for the `arm64` architecture and macOS 26; Intel (`x86_64`) and universal binaries are not required. The deployment target may be lowered to support older Apple Silicon macOS releases only when the chosen dependencies and APIs work without a separate compatibility implementation, meaningful additional testing burden, or delay to the macOS 26 alpha. Baseline browser context comes from selected Chrome history plus foreground app/window collection. An implemented companion TypeScript Chrome extension can optionally add accurate active-tab metadata after MVP.

The technical-user alpha may use a development-stage Mac build. Chrome Web Store publication, polished installers, Apple notarization, and consumer-grade installation are deferred until the behavioral-context hypothesis is validated. The optional experimental extension may be loaded unpacked for developer testing, but installation and pairing are not onboarding requirements or release gates. Setup documentation must nevertheless be explicit, reproducible, and honest about every permission.

Memoprism bundles a pinned llama.cpp runtime and downloads a pinned Qwen3 4B Instruct Q4 model with SHA-256 verification. Runtime inference communicates over a Unix socket. Agent requests use stdio forwarding to a separate owner-only Unix socket. No HTTP MCP transport, tunnel or relay is in scope.

### 3.4 Data flow

1. The user reviews collection, chooses optional Chrome profiles and configures exclusions, then downloads the local model and can connect an agent.
2. After setup, collectors record permitted metadata. A shared matcher and database write guard enforce current exclusions and pauses. The optional extension receives policy via its local channel.
3. Chrome history uses read-only source databases. Up to 90 days may be temporarily imported when the first profile is generated; days 31–90 are purged once that profile succeeds.
4. The dashboard reads the local store. Nightly and manual profile refresh and chat use locally selected evidence with the bundled model. Workflow mining remains deterministic and local.
5. An MCP client connects through its stdio helper. The app evaluates token identity, connection status, scopes and requested range. Pending requests are shown to the user. Only approved minimized data is serialized and audited.
6. The app checks authorization again immediately before delivering data. Users may pause sharing, change grants or revoke a client.

---

## 4. Functional requirements

Requirements are identified as FR-n. Priority is Must (required for MVP), Should (valuable, include if feasible), or Could (defer if needed).

### 4.1 Collector

| ID | Requirement | Priority |
|---|---|---|
| FR-1 | Capture the current foreground application name at a configurable sampling interval. | Must |
| FR-2 | Capture the active window title alongside the app name. | Must |
| FR-3 | Record start time and duration for each continuous app-focus session. | Must |
| FR-4 | On first setup, ingest up to the previous 90 days of browser history (URL, page title, visit time) from the Chrome profile or profiles explicitly selected by the user for cold-start profile generation. | Must |
| FR-5 | Run continuously while enabled and support user-controlled launch at login. | Must |
| FR-6 | Enforce app, domain/subdomain and local weekday time-window exclusions before every activity write, including historical import and extension ingestion. | Must |
| FR-7 | Capture extracted search-query terms from browser history where present in the URL. | Should |
| FR-8 | Detect available Chrome profiles and ingest data only from the one or more profiles the user authorized. | Must |
| FR-9 | Support Safari and Firefox on a best-effort basis only when doing so introduces no separate substantial implementation path and no delay to required Chrome support. | Should |

### 4.2 Profiler

| ID | Requirement | Priority |
|---|---|---|
| FR-10 | Map raw app and URL activity into interest and topic categories. | Must |
| FR-11 | Generate a structured, human-readable profile (interests, skills, active projects, patterns) after bootstrap when the local model is ready. | Must |
| FR-12 | Regenerate the profile on a nightly local schedule using a minimized digest and the bundled local model. | Must |
| FR-13 | Filter, redact, deduplicate and aggregate recent activity locally for inference and scoped sharing. | Must |
| FR-14 | Express inferences with appropriate uncertainty; avoid stating weak guesses as fact. | Must |
| FR-15 | Store the profile in a format the user can read and edit directly. | Must |
| FR-16 | Preserve user edits and corrections as authoritative user-authored truth across all automatic profile regenerations until the user explicitly changes or removes them. | Must |
| FR-17 | Retrieve only the relevant portion of a large profile for a given query (deferred until profile size requires it). | Could |

### 4.3 Local context chat

| ID | Requirement | Priority |
|---|---|---|
| FR-18 | Provide one minimal ask/search input on Now, with scope set to all work or the current project. When the bundled local model is ready, it answers using the chat; when it is not, show retrieval-only results with a note. | Must |
| FR-19 | Load the current profile as context for every conversation. | Must |
| FR-20 | Offer a simple question composer. Each question also runs a local, model-free search over activity, on-device screen summaries, and Memory, honoring exclusions. The conversation is kept for the session only. | Must |
| FR-21 | Reference profile knowledge naturally, without restating raw logs or feeling intrusive. | Must |
| FR-22 | Allow the user to correct profile inferences when wrong, and reflect that correction. | Should |

### 4.4 Control and transparency

| ID | Requirement | Priority |
|---|---|---|
| FR-23 | Let the user view the full profile at any time. | Must |
| FR-24 | Let the user edit or delete any part of the profile. | Must |
| FR-25 | Let the user pause and resume capture from the sidebar and menu bar, including 1 hour, until tomorrow and until resumed. Close open activity at the pause instant. | Must |
| FR-26 | Let the user clear live collected data in a single action, with logical deletion limits disclosed. | Must |
| FR-27 | Let the user manage app, site and recurring time exclusions and preview and purge matching retained data. | Must |
| FR-28 | Show collected metadata, local storage, and what an approved external agent may receive and forward. | Must |
| FR-29 | During onboarding, show the detected Chrome profiles and import only explicitly selected profiles; selecting none is allowed. | Must |
| FR-30 | Let the user change the set of permitted Chrome profiles later from the control panel. | Must |

### 4.5 Activity dashboard and recommendations

| ID | Requirement | Priority |
|---|---|---|
| FR-31 | Show total tracked time and usage percentages by application and website for a user-selected time range. | Must |
| FR-32 | Provide a chronological, filterable history of applications, window titles, websites, and page titles captured during the selected period. | Must |
| FR-33 | Make clear which dashboard content is observed activity, which is inferred profile information, and which is a recommendation. | Must |
| FR-34 | Show optional recommendations for useful next steps based on recent activity and the current profile, in Activity → Attention rather than on Now. | Must |
| FR-35 | Let the user dismiss a recommendation and provide feedback when it is irrelevant or unwanted. | Should |
| FR-36 | Keep recommendations inside the app for the MVP; do not send background, push, or interruptive notifications. | Must |

### 4.6 Optional post-MVP Chrome extension

**Decision — development is paused.** The standalone Mac app is the product
path. Foreground tracking, optional Accessibility-based screen context, and
selected-profile history import help users recall what they worked on. The
companion adds more precise per-tab timing, but requires installation and
pairing for each profile and ongoing browser compatibility work.

Keep the implementation for compatibility testing. The requirements below
govern that experiment. Reopen development only if users report a recurring
recall problem that desktop collection misses and a comparison shows that
live-tab data materially improves recall.

| ID | Requirement | Priority |
|---|---|---|
| FR-37 | Capture the active Chrome tab's URL, title, focus start time, and focus duration while Chrome is the foreground application. | Could |
| FR-38 | If the extension is used, use browser tab metadata only; do not inject content scripts, inspect the DOM, read page bodies, capture form input, take screenshots, or record keystrokes. | Must |
| FR-39 | If the extension is used, send its events only to the paired local Mac application through an authenticated local communication channel. | Must |
| FR-40 | If the extension is used, propagate desktop collection policy and domain exclusions; enforce all rules again in Rust before storage. | Must |
| FR-41 | If the extension is used, show its connection and collection state in the extension UI; desktop diagnostics are optional developer tooling. | Could |
| FR-42 | Treat a missing or disconnected extension as normal baseline operation; history import and desktop collection remain available. | Must |
| FR-43 | Keep optional unpacked-extension setup documented and test it in a separate compatibility lane. | Should |

### 4.7 Local model

| ID | Requirement | Priority |
|---|---|---|
| FR-44 | Bundle a pinned llama.cpp server with Metal support behind a local ModelProvider interface. | Must |
| FR-45 | Download the pinned model with progress updates, retry and resume. | Must |
| FR-46 | Verify the pinned size and SHA-256 before model execution and supervise its process lifecycle. | Must |
| FR-47 | Send inference requests over a Unix socket with no remote provider implementation. | Must |
| FR-48 | Remove legacy provider-key UI and credentials, and keep local collection available without a model. | Must |
| FR-49 | Report actionable model download, verification, runtime and readiness status. | Must |

### 4.8 Platform support

| ID | Requirement | Priority |
|---|---|---|
| FR-50 | Build and run the alpha natively on Apple Silicon (`arm64`) Macs running macOS 26; Intel Mac, universal-binary, Windows, and Linux support are out of scope. | Must |
| FR-51 | Support older Apple Silicon macOS releases only when doing so requires no separate compatibility code path, no material additional testing burden, and no delay to the macOS 26 alpha. | Should |

### 4.9 Retention and deletion

| ID | Requirement | Priority |
|---|---|---|
| FR-52 | Retain detailed raw activity events and detailed dashboard history in a rolling 30-day local window. | Must |
| FR-53 | Automatically and permanently purge detailed events older than 30 days from the local store. | Must |
| FR-54 | Retain the editable generated profile and preserved user corrections until the user deletes them or invokes single-action deletion of all Memoprism data. | Must |
| FR-55 | Treat imported browser events between 31 and 90 days old as temporary cold-start data, use them for the first profile, and permanently delete them after successful initial profile generation. | Must |

### 4.10 Implementation stack

| ID | Requirement | Priority |
|---|---|---|
| FR-56 | Build the desktop application with Tauri 2 using a React and TypeScript frontend bundled with Vite. | Must |
| FR-57 | Implement collection, local orchestration, security-sensitive operations, and native command handling in the Tauri Rust core. | Must |
| FR-58 | Use a narrowly scoped Swift helper or native bridge only when required macOS APIs cannot be implemented reliably through the Rust layer; do not create a second general-purpose application backend. | Should |
| FR-59 | Use embedded SQLite with versioned migrations and a consistent owner-only backup before migrating or repairing an existing schema. | Must |
| FR-60 | Implement any optional Chrome extension in TypeScript using the current Chrome extension manifest format. | Could |
| FR-61 | Do not use Next.js server-side rendering, hosted Supabase, or a local Supabase service stack in the alpha. | Must |

### 4.11 Browser support boundary

| ID | Requirement | Priority |
|---|---|---|
| FR-62 | Treat Google Chrome local history import as the only required and release-blocking browser integration. Accurate live-tab timing is an optional post-MVP enhancement. | Must |
| FR-63 | Import up to 90 days of Safari or Firefox history when local access, schema handling, and testing can reuse the existing browser-ingestion pipeline without material schedule impact. | Should |
| FR-64 | Add live-tab timing for Safari or Firefox only when it does not require a substantial separate extension, distribution, permission, or maintenance effort; otherwise provide history import only or omit support. | Could |
| FR-65 | Clearly label each browser's support level and distinguish imported history from accurately timed live-tab activity in setup and diagnostics. | Must |

### 4.12 Profile and recommendation refresh

| ID | Requirement | Priority |
|---|---|---|
| FR-66 | Generate the first profile and next-step recommendations when bootstrap and the local model are ready. | Must |
| FR-67 | Refresh the profile and recommendations together in one automatic nightly run, no more than once per local calendar day. | Must |
| FR-68 | If the Mac is asleep, powered off, or the application cannot complete the nightly run, perform the missed refresh on the next available application start or collector wake without creating duplicate daily runs. | Must |
| FR-69 | Provide a visible manual “Refresh understanding” control in the Memory header that regenerates the profile and recommendations and shows progress, success, or an actionable local model error. | Must |

### 4.13 Activity insights and behavioral guidance

| ID | Requirement | Priority |
|---|---|---|
| FR-70 | Generate dashboard insights that summarize activity by application, website, inferred topic, content category, and focused-session length for the selected time range. | Must |
| FR-71 | Show count-based summaries where supported, such as the number of distinct video pages or resources active within an inferred topic, while avoiding claims that content was completed or understood without evidence. | Must |
| FR-72 | Provide optional in-app behavioral suggestions such as taking a break after sustained activity, changing focus, or reviewing an unusually concentrated activity pattern. | Must |
| FR-73 | Ground each behavioral suggestion in a concise, user-visible evidence summary and distinguish observed facts from inference. | Must |
| FR-74 | Use supportive, non-judgmental language; do not shame the user, assign productivity scores, diagnose medical or mental-health conditions, or present weak behavioral inferences as facts. | Must |
| FR-75 | Let the user dismiss individual behavioral suggestions and disable the behavioral-guidance category without disabling work-continuity recommendations. | Must |
| FR-76 | Keep all behavioral guidance inside the app for the alpha; do not generate push, system, or background notifications. | Must |

### 4.14 User-authored profile truth

| ID | Requirement | Priority |
|---|---|---|
| FR-77 | Store user-authored profile edits and corrections separately from automatically generated inferences. | Must |
| FR-78 | Give user-authored profile truth absolute precedence over conflicting automatic inferences in profiling, recommendations, local chat and approved agent context. | Must |
| FR-79 | Never overwrite, weaken, or silently remove a user-authored correction during nightly, manual, or bootstrap profile generation. | Must |
| FR-80 | Let the user view, edit, and remove each authoritative correction; automatic inference may resume for that subject only after the correction is removed or changed. | Must |
| FR-81 | When new activity appears to conflict with an existing correction, preserve the correction and optionally surface the conflict for review rather than changing the profile automatically. | Must |

---

## 5. Data requirements

### 5.1 Signal sources and quality

The following sources are in scope for the MVP. Signal quality varies and the design should weight sources accordingly: a raw duration on an ambiguous app carries little meaning, whereas a URL path or a descriptive window title carries a great deal.

| Source | What it yields | Signal strength | Access method |
|---|---|---|---|
| Browser history | URLs, page titles, search terms, visit times from user-selected Chrome profiles | High | Read from the selected local Chrome profile databases |
| Window titles | File names, document titles, page titles in app | High | OS foreground-window API |
| App usage | App name and time spent | Medium | OS foreground-window API |
| OS screen-time store | App durations, site categories | Medium | Local system database read |

**Design implication.** Window titles and URL paths are the richest available signal and the product's sharpest differentiator. The profiler should treat them as primary and treat bare app durations as weak, corroborating evidence only.

### 5.2 The activity event

Each captured event should record at minimum: a timestamp, the application name, the window title (where available), and for browser activity the source browser profile, URL, page title, and any extractable search terms, together with the duration of the focus session. The exact schema is left to technical design. The source browser profile is control metadata and must be visible enough for the user to understand which authorized profile produced an event.

### 5.3 The profile

The profile is one of the context artifacts. It is a structured but human-readable summary — interests, apparent skills and expertise level, active projects, and behavioral patterns such as working rhythm. It must be small enough to supply to a language model as context and legible enough that the user can read and edit it directly.

The stored profile must distinguish three provenance layers: observed activity facts, automatically generated inferences, and authoritative user-authored truth. User-authored edits and corrections always win when layers conflict and remain locked until the user changes or removes them. Automatic regeneration may update non-conflicting inferred content but cannot rewrite the authoritative layer. Retrieval over a larger profile store is deferred until profile size demands it.

### 5.4 Retention

Detailed raw activity events and detailed dashboard history are retained locally for a rolling 30-day window. Events older than 30 days must be purged automatically and permanently during normal operation.

The first-run bootstrap may import up to 90 days of history from the browser profiles selected by the user. Imported events between 31 and 90 days old are temporary: they may be used to generate the first profile but must be deleted permanently after that profile succeeds. If initial profiling does not complete, the application must identify the temporary bootstrap state clearly and must not silently convert it into ongoing retention.

The editable generated profile and preserved user corrections remain available beyond the event window until the user deletes them. Dashboard history must be backed by the local activity store and cannot expose purged detailed events. Local inference uses ephemeral minimized context. MCP servers must filter current exclusions and cap responses. Single-action deletion includes live activity, derived context, settings, legacy credentials, MCP permissions and audit, and local crash records. Migration backups and user exports remain separate recovery artifacts.

### 5.5 Local storage technology

SQLite is the beta's embedded local database. It stores activity events, browser-profile source metadata, profile versions, authoritative user corrections, provenance metadata, recommendations, settings that are not secrets, and retention state. Schema changes must use versioned migrations.

The private beta uses email-code accounts for invitations and activation only.
The first Mac activation starts 14 days of offline access with a signed
installation license. Expiry stops collection and inference and leaves
export and deletion available. No activity or model context is synced.

---

## 6. Privacy and trust requirements

Privacy is not a feature of this product; it is a precondition for it existing at all. The product asks the user to let it observe their behavior, which is among the most sensitive things software can do. A single breach of trust ends the product. These requirements therefore carry the same weight as core functionality.

### 6.1 Mandatory principles

1. Raw activity, derived profile, local model inference and policy remain on the Mac.
2. An external agent can read only the scope and range authorized by the user. Current exclusions and output minimization apply before delivery. Raw detail requires explicit time-boxed approval.
3. Collection starts after the user understands and configures the sources and exclusions. Capture can stop independently of agent sharing.
4. Tokens are stored hashed in SQLite; client config files contain readable tokens. Same-account process access is an accepted residual risk.
5. Users can inspect profile, activity, agent grants and an audit log, change or revoke permissions, and delete matching activity. Logical deletion is distinct from recovery backups or downstream retention.

### 6.2 Framing requirement

Present Memoprism as a personal context layer that lets users control what AI agents may know. Onboarding and Settings should make local capture, filtering, inference, and externally shared context understandable.

### 6.3 Sensitive-content caution

Behavioral data will sometimes reveal sensitive matters — health concerns, finances, personal difficulties. The profiler must avoid surfacing confident conclusions about such topics, since an incorrect or unwelcome inference ("I see you've been researching a serious illness") is a severe failure even when the underlying data is accurate. When in doubt, the system should hold back rather than presume.

Behavioral guidance must not turn observed activity into a diagnosis or moral judgment. Suggestions such as taking a break may be based on sustained active time, but the product must not claim that the user is addicted, unhealthy, distracted, unproductive, or experiencing a condition. Topic and media summaries must describe the available signal accurately—for example, “12 video pages about local AI were active” rather than “you watched 12 complete videos.”

### 6.4 Agent data handling

The user is told that approved context goes to the connected agent and may leave the Mac through its cloud model under its own terms. Token rotation, sharing pause and revocation stop future reads. They cannot recall context already received. Local inference uses the bundled model and never sends user prompts to a cloud provider.

---

## 7. Non-functional requirements

| ID | Category | Requirement |
|---|---|---|
| NFR-1 | Performance | The collector must run continuously with negligible CPU and memory impact; the user should not perceive system slowdown. |
| NFR-2 | Reliability | The collector must recover automatically after sleep, reboot, or crash without losing the local store. |
| NFR-3 | Footprint | The local store must enforce the 30-day detailed-event window and must not grow without bound. |
| NFR-4 | Security | Local data must be protected at rest using the operating system's available protections. |
| NFR-5 | Usability | A technical alpha user must be able to follow documented setup, grant permissions, download the local model, connect an MCP agent and generate the first profile without undocumented steps. |
| NFR-6 | Transparency | Privacy-relevant state (collecting / paused, what is stored) must be visible at a glance. |
| NFR-7 | Portability | Architecture should not unnecessarily preclude later Intel Mac, Windows, or Linux support, but no cross-platform implementation work is required for the alpha. |
| NFR-8 | Distribution | The technical alpha may use an Apple Silicon-only development build; universal binaries, code signing, notarization, Chrome extension distribution, and Chrome Web Store publication are not MVP release gates. |
| NFR-9 | Setup | Baseline technical-user setup must be documented and reproducible, including Mac permissions, Chrome-profile selection, and local model download and MCP approval. Optional extension installation and pairing must be documented separately. |
| NFR-10 | Baseline operation | The Mac app must provide onboarding, history bootstrap, and foreground app/window collection without the extension; optional live-tab timing must be labeled separately. |
| NFR-11 | Credential security | Agent tokens must be generated per client and stored hashed, with plaintext shown only in the configuration snippet. Never include tokens or response content in audits or diagnostics. |
| NFR-12 | OS compatibility | macOS 26 is the required and fully tested target. Any older Apple Silicon support is best-effort and must not introduce alternate product behavior or delay the required target. |
| NFR-13 | Technology footprint | Normal application use must not require Docker, a local Postgres server, a Supabase stack, Python, Node.js, or other separately installed runtimes. Required runtimes must be packaged into the application or compiled into the native bundle. |
| NFR-14 | Browser compatibility | Chrome local history import is the browser release gate. Extension-based live timing and Safari or Firefox compatibility are optional and must not delay baseline collection, privacy controls, or verification. |
| NFR-15 | Scheduling | Nightly and catch-up refreshes must be idempotent: interruptions, sleep/wake cycles, and application restarts must not produce duplicate profiles or duplicate recommendation sets for the same run. |

---

## 8. Assumptions, dependencies, and risks

### 8.1 Assumptions

- The target user will grant the system permissions a native collector requires, given clear value and control.
- Required alpha users have an Apple Silicon Mac running macOS 26; Intel Macs are not supported.
- Older Apple Silicon macOS releases may work when compatibility is effectively free, but they are not allowed to block or delay the required macOS 26 release.
- Window titles and browser URLs provide sufficient signal to produce a profile the user finds accurate and useful.
- A profile that fits within a language model's context window is sufficient for the MVP; retrieval over a larger store is not yet needed.

### 8.2 Dependencies

- Operating-system APIs for foreground-window and app-usage information.
- An Apple Silicon Mac running macOS 26 and an `arm64`-capable macOS development toolchain.
- Tauri 2, Rust, React, TypeScript, Vite, and embedded SQLite.
- Read access to the local browser history store.
- Optional Chrome extension APIs for post-MVP active-tab metadata and a secure local pairing/communication mechanism.
- Optional local Safari and Firefox history access when their schemas and permissions can be supported without material additional work.
- Bundled llama.cpp and a pinned, downloaded GGUF model.
- A supported stdio MCP client for external agent sharing.
- Local access to the history databases for the Chrome profile or profiles selected by the user.

### 8.3 Key risks

| Risk | Impact | Mitigation |
|---|---|---|
| Screenpipe already covers desktop recall and agent handoffs. | High — users may have little reason to switch. | Run the [proposed handoff comparison](docs/screenpipe-comparison.md) to test whether editable project memory reduces repeated explanation across agents. |
| Cold start: profile too thin in the first days to feel valuable. | High — early churn | Generate a useful profile from minimal data; set expectations during onboarding; show value quickly from browser history, which is rich immediately. |
| Incorrect or creepy inference erodes trust. | High | Express uncertainty; hold back on sensitive topics; make correction and deletion trivial. |
| Privacy perception: product reads as surveillance. | High — non-adoption | Local-first architecture, transparent onboarding, visible control, honest framing. |
| Approved agent sharing exposes personal context downstream. | High | Explain scope and range, minimize and redact outputs, audit reads, and provide immediate revocation and sharing pause. |
| The wrong Chrome profile is ingested or personal profiles are mixed unintentionally. | High | Require explicit multi-profile selection during onboarding, ingest only selected profiles, label profile sources in activity history, and allow the selection to be changed later. |
| Browser-extension permissions feel invasive or cause abandonment. | Medium | Keep the extension optional and post-MVP; when evaluated, request tab metadata only, prohibit page-content access, explain every captured field, provide immediate pause/exclusions, and keep all extension events local. |
| Manual extension installation or native-app pairing creates setup friction. | Low for MVP | Exclude pairing from baseline onboarding and release acceptance; retain exact setup instructions for the optional compatibility lane. |
| Apple Silicon-only support reduces the available tester pool. | Low for alpha | Recruit alpha testers with Apple Silicon Macs and revisit Intel or other platforms only after the core hypothesis is validated. |
| Supporting older macOS releases expands compatibility work and delays the alpha. | Medium | Treat macOS 26 as the only release gate; lower the deployment target only when the implementation and dependencies already work without separate code paths or material extra testing. |
| A mixed Rust/TypeScript stack creates maintenance overhead for a primarily web-stack developer. | Medium | Keep native commands narrow, document the frontend/native boundary, use React and TypeScript for product UI, and introduce Swift only for APIs that demonstrably require it. |
| Temporary 90-day cold-start data persists after its intended use. | High | Track bootstrap state explicitly, purge days 31–90 immediately after successful first-profile generation, expose incomplete cleanup in diagnostics, and include bootstrap data in single-action deletion. |
| Safari, Firefox, or live-tab extension work fragments browser ingestion and delays the alpha. | Medium | Keep Chrome local history import as the only browser release gate; omit optional compatibility work when it requires meaningful additional effort. |
| Scheduled profiling is missed during sleep or produces duplicate runs after wake. | Medium | Track the last successful refresh and an idempotent run identifier, perform one catch-up refresh when needed, and update the profile and recommendations atomically. |
| Behavioral guidance feels judgmental, paternalistic, or medically suggestive. | High | Make guidance optional, show the evidence behind it, use neutral language, separate facts from inference, prohibit diagnosis and productivity scoring, and let users disable the category independently. |
| Activity summaries overstate what the system observed, such as claiming a video was watched completely. | Medium | Report active pages, foreground duration, and counts precisely; never infer completion, comprehension, or intent without supporting evidence. |
| Automatic regeneration overwrites or contradicts an explicit user correction. | High | Store corrections separately, give them absolute merge precedence, test every generation path against locked corrections, and surface conflicts for review instead of mutating user-authored truth. |
| Plaintext client tokens are read by same-user processes. | High | Separate tokens per agent, store hashes, allow rotation and revoke, disclose same-account risk. |
| Model download, verification or runtime fails. | Medium | Surface status and retry, preserve local collection and permissions, avoid remote fallback. |
| Next-step recommendations feel judgmental, distracting, or incorrect. | Medium | Keep them inside the app, distinguish recommendations from observed facts, make them dismissible, and collect relevance feedback. |
| Weak signal from duration-only apps. | Medium | Weight window titles and URLs as primary; treat bare durations as corroborating only. |
| Platform incumbents add comparable behavioral context. | Medium — long term | Compete on cross-app breadth and local-first control, which incumbents are structurally less inclined to offer. |
| Permission and code-signing friction at install. | Medium | Invest in a smooth, well-explained onboarding; target a single OS first. |

---

## 9. Success criteria

Because the MVP exists to test the central hypothesis, success is defined in terms of validated learning rather than shipped features.

### 9.1 Primary signal

- After the novelty period (roughly the first week), users continue to use Memoprism as the consent layer for real tasks with their existing AI agents. Retention beyond novelty is the single most important signal.

### 9.2 Supporting signals

- Users report that the approved shared context is accurate and that it saves them from re-explaining context.
- Users inspect their profile and find it recognizable rather than wrong or unsettling.
- Users understand their time allocation from the dashboard and find the activity history accurate.
- Users find at least some next-step recommendations relevant and useful rather than intrusive.
- Users recognize activity and topical summaries as accurate descriptions of the available signal.
- Users who enable behavioral guidance find at least some suggestions supportive rather than judgmental and can disable the category independently.
- User-authored profile corrections survive bootstrap, nightly, and manual regeneration unchanged until the user explicitly edits or removes them.
- Technical alpha users can follow the baseline setup documentation, select Chrome profiles, download the model and connect an agent, and reach a populated dashboard without installing or pairing an extension.
- The alpha runs natively on Apple Silicon macOS 26 test Macs without requiring Rosetta.
- Older Apple Silicon macOS releases are supported only when they pass the existing implementation without delaying macOS 26 delivery.
- Chrome history import and foreground app/window collection work as required; optional extension live-tab timing and any Safari or Firefox support are reported accurately without delaying the baseline alpha.
- Users do not uninstall over privacy discomfort after seeing what is collected.

### 9.3 Explicit anti-goal

*Feature count is not a success measure. A small system that proves behavioral context changes user behavior is a success; a feature-rich system that does not is not.*

---

## 10. Future directions (post-MVP)

These are recorded to show direction. None are part of the MVP and none should influence MVP scope decisions.

- **Additional signal sources.** Email and music-service integrations via OAuth add topical and emotional signal that behavioral data alone cannot supply.
- **Proactive assistance.** Goal-aware nudges, once the interaction-design problem of avoiding notification fatigue can be addressed responsibly.
- **Additional MCP transports.** Consider a modular Streamable HTTP transport and ChatGPT Web support later, subject to separate authorization and privacy design. Neither is required for the beta.
- **Consumer-ready distribution.** Signed and notarized Mac builds, Chrome Web Store publication, automatic updates, and onboarding designed for non-technical users.
- **Live-tab timing (parked).** Apply the evidence criteria in §4.6 before resuming work on the companion.
- **Additional platforms and sync.** Adding Intel Mac support if justified, extending to Windows or Linux, and later synchronizing across a user's devices.

**Deliberately excluded.** Capturing in-app content from social media platforms is not a viable direction: their APIs are closed and provide no access to what the user sees or does inside them. The roadmap must not depend on it.

---

## 11. MCP consent and beta requirements

The earlier autonomous execution system is retired. Activity-derived workflow mining, goals and optional Labs experiments remain context features. No Skills, actions, executor or drafts are part of the beta.

| ID | Requirement | Priority |
|---|---|---|
| MCP-1 | Provide stdio MCP through the bundled `memoprism-mcp` binary forwarding to a mode-0600 Unix socket. Authenticate the same UID and bound frames/connections. | Must |
| MCP-2 | Generate independent random tokens per agent, store hashes and show plaintext snippets once. Support create, rotate, revoke and remove. | Must |
| MCP-3 | Support Claude chat, Claude Code, Codex and Cursor configuration snippets. Copy only; do not modify other client config files. | Must |
| MCP-4 | Require first-connection approval and name-drift reapproval, deny revoked identities, and request new/wider scope approval. | Must |
| MCP-5 | Support profile, projects, recent_activity and search scopes, with 24h, 7d and 30d range ceilings for activity/search. | Must |
| MCP-6 | Require client-specific, explicit, expiring raw_activity approval with 1h or 24h requested range. Search queries require an explicit grant flag. | Must |
| MCP-7 | Apply deny-first, most-specific-grant policy, bounded one-time approvals, request deduplication/expiry and final authorization before writing responses. | Must |
| MCP-8 | Provide in-app approvals, system notifications, audit filtering/export and independent sharing pause. Audit metadata only; retain audit for 90 days, decided requests for 30 days. | Must |
| MCP-9 | Filter historic exclusion matches and sensitive text. Cap summary responses at 32 KiB and raw responses at 256 KiB. | Must |
| MCP-10 | Drop legacy action execution tables with pre-migration backup and preserve workflow and goal review data. | Must |
| BETA-1 | Display a Beta badge and open the website's feedback page from Feedback. | Must |
| BETA-2 | Crash and usage reporting are opt-in and off by default. Crash records and usage counts remain local, contain no titles, URLs or paths in reports, and are reviewed before the user opens a mail draft. | Must |
| BETA-3 | No automatic reporting uploads, pricing, payment collection or subscription code. Beta activation is free. | Must |

The detailed behavior and threat boundaries are documented in [MCP consent](docs/autonomous-agent.md), [privacy](docs/privacy-model.md), and [threat model](docs/threat-model.md). Validation requires the complete Rust and frontend/extension checks plus native smoke verification.
