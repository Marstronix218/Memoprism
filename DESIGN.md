# Design

## Source of truth

- Status: Active
- Last refreshed: 2026-12-24
- Primary product surfaces: macOS desktop app, Chrome companion, first-run setup, contextual assistant
- Evidence reviewed: `README.md`, `memoprism_prd.md`, `docs/architecture.md`, `docs/privacy-model.md`, `docs/screenshots/now.png`, `docs/screenshots/chrome-companion-settings.jpg`, `docs/brand/memoprism-logo-concept.png`, `apps/desktop/src/App.tsx`, `apps/desktop/src/pages/NowPage.tsx`, `apps/desktop/src/App.css`, `apps/desktop/src/lib/mockData.ts`, `apps/desktop/src/types.ts`, and the extension UI sources
- Observed product state: the alpha collects foreground activity and selected Chrome metadata and organizes work around a project registry. Now is a cross-project home (ask, continue working, items needing attention, recently remembered); Search covers all work or one project; each project has Overview (project-scoped ask, where you left off, objective, decisions, open items, editable context brief), Context (user-authored about, objective and instructions, learned memory, private-by-default resources), History, Agents (per-project read access and a side-effect-free context preview) and Workflows. Threads is absorbed into Projects. About you holds the personal profile, notes and Facts about you: short personal facts Memoprism suggests and the user approves, the only personal inferences agents ever receive, and decisions with the user’s own reason and what they ruled out. Attention analytics remain available as secondary evidence.
- Design inference: project identity, merges and corrections now live in the native registry; topic threads remain dashboard-derived and appear only as Unassigned work.
- Assumption: the first commercial audience remains AI-heavy, multi-project knowledge workers on Mac. This should be validated with 5–8 weekly users before widening the audience.

## Product thesis

### Use case

Memoprism helps a knowledge worker return to a project, understand what changed, and continue with an AI assistant that already has the relevant context.

The highest-value moment is not “show me how many hours I spent in Chrome.” It is:

> “I am back. What was I doing, why did it matter, and what do I need to hand my AI to keep going?”

Primary jobs to be done:

1. **Recover your train of thought:** recover the documents, tools, and recorded decisions behind a recent work session.
2. **Brief an AI:** make relevant behavioral context available without copying a long explanation into every new chat.
3. **Find past work:** ask in natural language and get matching activity, on-screen summaries, and memory.
4. **Understand attention:** see where effort went in terms of projects and outcomes, not only applications and websites.
5. **Inspect memory:** know what Memoprism believes, why it believes it, and correct or remove it.
6. **Protect boundaries:** capture less than screen-recording products while making pause, exclusion, retention, and egress unmistakable.

Secondary jobs:

- Prepare a daily or weekly reflection.
- Find a recently visited resource by project or approximate time.
- Notice abandoned or repeatedly resumed work.
- Export a concise context packet to another AI tool.

### Problem statement

AI assistants remember what users explicitly tell them inside their own chat histories, while activity trackers know what applications were used but not why that work mattered. Screen-memory products can reconstruct more, but they do so by capturing far more sensitive content than many people are willing to record.

As a result, multi-project knowledge workers repeatedly reconstruct the same context: what they were doing, which resources mattered, what they decided, and what they intended to do next. This creates task-switching cost, generic AI responses, and abandoned threads.

Memoprism should solve this with a user-owned context layer that derives useful continuity from the minimum necessary behavioral signal, keeps detailed history local, shows its evidence, and can serve more than one AI assistant.

### Positioning

**Category:** private work-context layer

**One-line promise:** Pick up where you left off—without recording everything.

**Expanded promise:** Memoprism quietly turns app and browser activity into reviewable project context, then helps you resume work or brief the AI you already use.

**Positioning contrast:**

- More useful than a time tracker because it reconstructs intent and continuity.
- Less invasive than a screen or audio recorder because it deliberately does not capture pixels, page bodies, keystrokes, clipboard contents, or audio.
- More portable than built-in assistant memory because the user owns and corrects the context independently of one model vendor.
- More automatic than a notes app because the first draft of memory comes from behavior rather than manual capture.

## Competitive landscape

The practical market is four overlapping categories. “All competitors” should be maintained as a living set; the products below are the strongest current reference points rather than an exhaustive directory.

| Category / product | What it does well | Gap Memoprism can own | Product implication |
| --- | --- | --- | --- |
| [Pieces](https://pieces.app/) | On-device long-term work memory, chronological activity, conversational search, integrations, and an MCP surface | Broader and more mature memory platform; Memoprism can be simpler, more legible, and explicitly metadata-minimal | Make continuity and evidence clearer; add a vendor-neutral context export/API before adding more capture |
| [screenpipe](https://screenpipe.com/about) | Local-first screen, app, browser, and audio memory; natural-language search; plugins and MCP | Captures much richer and more sensitive content with higher storage/compute cost | Turn “no screenshots, no audio, no page bodies” into a visible product advantage, not a footnote |
| Microsoft [Recall](https://support.microsoft.com/en-us/windows/privacy/privacy-and-control-over-your-recall-experience) | OS-level visual recall, local processing, natural-language retrieval, snapshot timeline, filters | Windows/Copilot+ specific and screenshot-based; optimized for finding rather than model-neutral context | Do not imitate a visual DVR; focus on Mac, project continuity, and portable context |
| [ActivityWatch](https://activitywatch.net/) | Free, open-source, local activity and browser tracking with strong privacy credibility | Primarily reports behavior; limited opinionated continuity and AI assistance | Basic app/site charts are commodity. Build the experience around threads, decisions, and next steps |
| [Timing](https://timingapp.com/features) | Polished native Mac tracking, projects, categorization, AI summaries, billing, reporting, integrations | Optimized for accounting for time rather than remembering and continuing work | Do not compete on timesheets, billing, or productivity scores |
| ChatGPT [Memory](https://help.openai.com/en/articles/8590148-memory-daq) | Automatically synthesized, editable memory from chats, files, and connected apps | Memory is rooted in what reaches ChatGPT and tied to its ecosystem | Let users generate a trusted context packet for any assistant and show behavioral evidence behind it |
| Claude [Memory](https://support.claude.com/en/articles/11817273-use-claude-s-chat-search-and-memory-to-build-on-previous-context) | Categorized memory, project separation, past-chat search, citations, and user editing | Memory remains conversation-derived and Claude-specific | Project boundaries, citations, and editable memory are table stakes; behavior-derived continuity is the wedge |
| Gemini [Personal Intelligence](https://support.google.com/gemini/answer/16836988?hl=en) | Personalization across Google services, past chats, and connected apps | Powerful but cloud/account-ecosystem dependent and less user-owned | Avoid a breadth race; win on local control, transparency, and cross-provider portability |
| [Mem](https://mem.ai/) / [Recall](https://www.recall.it/about) | Fast capture, AI-organized notes or saved content, retrieval, synthesis, and resurfacing | Depends on content the user deliberately saves or creates | Let users promote a behavioral thread into a durable note, but do not become another notes editor |

Historical note: Rewind/Limitless defined the “perfect memory” category, but the product’s move toward wearable/audio capture and later acquisition make it a strategic lesson more than the main product template. Memoprism should avoid promising omniscience; trustworthy selectivity is more defensible.

### Competitive feature posture

| Capability | Memoprism priority | Reason |
| --- | --- | --- |
| App/window/browser metadata capture | Keep and polish | Foundational signal with relatively low invasiveness |
| Screenshots, OCR, audio, page bodies | Explicit non-goal | Destroys the clearest trust and resource-use advantage |
| Project/thread reconstruction | Highest | Converts commodity telemetry into user value |
| Natural-language recall | High | Expected in the category and useful once evidence retrieval is strong |
| Cross-provider context handoff | Highest | Creates a defensible role outside any single assistant |
| Profile/memory inspection and correction | Highest | Essential for trust and better than opaque personalization |
| Time tracking reports and billing | Low / non-goal | Mature competitors already own this use case |
| Autonomous actions | Bounded, permissioned | Implemented as four local adapters with per-action approval, revocable grants, verification, undo, and a kill switch; external, destructive, and repository-changing actions remain unavailable |

## Brand

- Personality: perceptive, calm, private, precise, quietly optimistic
- Trust signals: concrete data labels, source and timestamp citations, local/remote boundary indicators, visible capture state, plain-language exclusions, reversible controls
- Avoid: surveillance language, quantified-self judgment, “knows everything,” productivity guilt, cyberpunk dashboards, generic AI sparkles, anthropomorphic certainty
- Brand idea: **a field guide to your working context**, not an omniscient observer
- Naming rule: use **Memoprism** consistently.

## Product goals

- Goals:
  - Make the user meaningfully ready to resume a recent project within 60 seconds of opening Memoprism.
  - Make context reuse across AI tools feel easier than re-explaining the work.
  - Make every inferred claim inspectable and correctable.
  - Make the product’s deliberately limited capture model obvious and desirable.
  - Create a repeated daily loop rather than a dashboard users admire once and stop opening.
- Non-goals:
  - Employee monitoring, scoring, billing, or managerial reporting.
  - Comprehensive screen/audio recall.
  - Replacing the user’s primary chat assistant, notes app, task manager, or browser.
  - Diagnosing focus, health, or productivity.
- Success signals:
  - Weekly active use after the novelty week.
  - At least two successful “resume thread” sessions per retained user per week.
  - Median time from launch to opening the relevant resource or sending a context-aware prompt under 60 seconds.
  - Users rate a majority of surfaced thread summaries as accurate enough to act on.
  - Context packets are reused in external assistants or the built-in assistant.
  - Low privacy-related disable/uninstall rate after onboarding.
  - Corrections reduce repeated bad inferences over time.

## Personas and jobs

- Primary persona: an AI-heavy developer, researcher, founder, designer, or freelancer on Mac who juggles 3–8 active work threads and frequently changes tools.
- Secondary persona: a privacy-aware professional who wants useful personal analytics but refuses continuous screen/audio recording.
- User jobs:
  - “Help me continue the thing I was doing yesterday.”
  - “Give Claude/ChatGPT/Cursor only the context it needs for this task.”
  - “Show me what I actually moved forward this week.”
  - “Show me why you think this is one of my projects.”
  - “Let me remove a sensitive or incorrect memory permanently.”
- Key contexts of use: start of day, return after a meeting or interruption, switching between projects, starting a new AI chat, end-of-day reflection, weekly review

## User workflow

### First-run workflow

1. **Say what it is for, then the boundary:** open with the facts Memoprism suggests and the user’s yes or no, then what it records, what it never records and what can leave the Mac. Name every exception (Screen context, the 90-day first read) where the promise is made.
2. **Choose sources:** say what each permission adds to the profile, and that few facts come without window titles or browser history. Password manager apps start excluded on a new installation; banking, health and password sites are one press each. Existing users’ exclusions never change on their own.
3. **Choose intelligence and capture:** offer a local model and optional agent connection. Review history import and ongoing capture separately before finishing setup.
4. **Build first context:** show progressive status and useful raw facts while the first profile is generated instead of blocking on a blank setup screen.
5. **First reveal:** present 3–5 detected work threads with evidence and ask the user to confirm, rename, merge, or discard them.
6. **Aha action:** let the user choose one thread and immediately generate a “resume brief” or context packet.

### Daily workflow

1. Open Memoprism to **Now**.
2. Read the **Where you left off** section: project, last active time and apps, the goal (labelled as Memoprism’s guess or confirmed by the user), files, pages, searches, and anything still open. Say so when only app-level evidence exists instead of padding.
3. Ask a question in the input at the top to find something from past work, or copy the **Context for your AI** brief into a new chat.
4. The full page row opens its named destination, so the user sees the destination before leaving. Keep local evidence available under **What this is based on** and allow private details to be edited out before copying a brief.
5. Memoprism learns from explicit corrections and later behavior, without treating silence as confirmation.

### Facts about you

1. Memoprism suggests a short fact ("Planning a trip to Tokyo") only when activity on at least two different days supports it.
2. The user answers **Yes**, **Edit** or **No** on Now or under About you. **Why this?** shows the activity and its dates. Ignoring a suggestion never counts as yes.
3. Yes shares the fact with agents allowed to read the profile, and the card says so before the user answers.
4. No is durable: the same fact, or a reworded one, is not suggested again.
5. An approved fact that went quiet stops being shared and asks **Still true?**: a plan after 30 days without supporting activity, an interest, skill or routine after 90, a preference after 180. A plan also asks the day after the last day the user gave it. Decisions stay until the user changes or removes them.
6. There is one way to approve something. **Confirm** on an inferred Memory item also creates a confirmed fact. Notes are only what the user types.
7. After a Yes to a plan or preference, one optional question asks “Why did you choose this?”, and for a plan also “When does it end?”. Once there is a reason, a second field asks what they decided against. Skills are not asked about, since learning something is rarely a choice between options; a reason can still be added by editing. The fields start empty and are never prefilled, because activity cannot show why. **Skip** is as easy as Save, and Memoprism does not ask again.
8. A fact with a reason or something ruled out is a **decision**, listed under Decisions in the same shared part. The user can also add one directly. **Changed my mind** replaces it: agents get only the new one, and the old one moves to a folded **Earlier decisions**. Edit is for wording, Changed my mind is for a new choice.
9. Personal decisions are about the user. Decisions about a project stay on that project’s page, with the same reason, ruled out and **Changed my mind**, and the Decisions note says so.
10. AI apps get what fits their question, not the whole list, and **See what an app gets** shows the exact text for one app and topic. Ask and Search in the app use the same approved facts and decisions.
11. Before the first fact, Now says what will appear, when, and what it depends on.

### Weekly workflow

1. Review “What moved” by project/thread, not by app.
2. Inspect completed, advancing, stalled, and newly discovered threads.
3. Confirm or correct durable memory.
4. Export a short weekly brief if desired.

### Failure and trust workflow

1. Every inferred statement has a **Why this?** affordance.
2. Evidence shows source type, timestamp, and exact included metadata.
3. The user can correct, exclude source, forget item, or lower its scope to one project.
4. Corrections are visibly durable and never silently overwritten by regeneration.
5. A one-press removal (revoke, remove, rotate, No, clear, delete, hide) happens at once and offers **Undo** for about ten seconds. Sharing stops immediately; Undo restores it.
6. Closing the window keeps recording. The app says so the first time, with **Quit Memoprism** in the same dialog and always in the menu bar.

## Information architecture

- Primary navigation:
  - **Now** — use and retrieve current context: where you left off, ask/search, and a brief for your AI
  - **About you** — the profile, second in the sidebar, in three parts with one sharing rule each: Waiting for you (not shared), Shared with your AI apps, Only on this Mac
  - **Search** — one box that lists what matches and answers when the local model is ready
  - **Projects** — each project’s page, with everything Memoprism knows about it
  - **AI apps** — which apps are connected, what each can read, and what they asked for
  - **Activity** — raw observations, plus the Attention tab for suggestions and patterns
  - **Settings** — grouped into Recording, Privacy and Advanced
  - **Labs** (off by default) — Workflows, Workflow Discovery and Predictions
- Core routes/screens:
  - Replace current **Overview** with **Now**.
  - Fold the standalone **Assistant** and **Ask** page into Now. `#/ask` and `#/assistant` redirect to Now. Chat is an action on context, not the product’s separate destination.
  - The profile is called **About you**. Project memory stays on each project’s About tab; About you links to it, folded.
  - Keep Activity as the factual ledger rather than the home experience.
- Content hierarchy on Now:
  1. Quiet status line: capture state, context freshness, which agents can use your context, pending agent requests
  2. Is this right about you?: up to 3 facts to answer, first while any wait and hidden when none do
  3. Ask/search input. Project selection adds context to the answer. Search covers all projects. Asking opens a chat; the project summary folds below it until the chat is cleared.
  4. Continue working
  5. Before the first fact: what will appear, when, and what it depends on
  6. Needs your attention and recently remembered
  7. Likely next, Labs only
- Recommendations and patterns live in Activity → Attention. Suggested facts are the one exception on Now, because nothing is shared until the user answers and the question is quick to settle. Thread cards live in Threads. “Refresh understanding” lives in the About you header.

## Design principles

1. **Continuity before analytics.** Lead with what the user can continue, not telemetry about the past.
2. **Minimum necessary signal.** Product value must not depend on screen, audio, keystroke, or page-body capture.
3. **Evidence before confidence theater.** Show why an inference exists; avoid unexplained percentages and certainty labels.
4. **User truth outranks model inference.** Corrections persist and remain visually distinct.
5. **Specifics over suggestions.** Show what the evidence supports (files, pages, searches, open items) and say when there is little. No generic next-move recommendations.
6. **Context is portable.** The user’s memory should help across assistants and tools, not trap them in Memoprism chat.
- Tradeoffs:
  - Less captured content means some recall questions cannot be answered; Memoprism should state that plainly.
  - Strong privacy controls add setup complexity; staged consent and progressive value should reduce the burden.
  - Project inference will sometimes be wrong; low-friction merge/rename/correct controls are core product interactions, not settings cleanup.

## Visual language

- Iris uses midnight (#10111c) with lavender (#bdaaff) for actions, focus and selection. Use mint (#79dbd4) for evidence, amber for uncertainty and coral for risk.
- The Memoprism icon pairs a folded midnight-purple M with a faceted mint diamond on a lavender tile. Use the monochrome M in the macOS menu bar. The master artwork lives in `apps/desktop/public/memoprism-icon.svg`.
- Typography: use a strong editorial display face only for large moments if licensing and bundle size permit; otherwise use the native system family with more generous body sizes. Minimum routine body text should be 13–14 px in the desktop UI; current 8–11 px metadata is too small for a product built on trust and close reading.
- Spacing/layout rhythm: 8 px base, 16–24 px card spacing, 32–48 px section spacing. Reduce the number of simultaneously bordered boxes.
- Shape/radius/elevation: 12–16 px surfaces, hairline borders, shallow layered elevation, one luminous focal surface per view.
- Motion: use slow, purposeful transitions for thread formation, evidence expansion, and resume state. Avoid ambient pulsing except for the capture-status indicator. Respect reduced motion.
- Imagery/iconography: use the folded M mark and simple line icons. Introduce a restrained “context constellation” motif—resources and sessions connected around a thread—but never obscure chronology or evidence.
- Data visualization: default to project threads, temporal bands, and evidence trails. App/site charts move to a secondary Attention view.

### Signature Now composition

- A single reading column. The ask/search input is the one raised surface.
- A quiet status line: capture on, “Context from 12 minutes ago,” agents that can use your context, pending requests.
- The input: “Ask about your work…” with optional project context for the answer. Results show activity, on-screen summaries, and memory. When the on-device model is ready, an answer appears above them.
- **Where you left off** for the current project: goal labelled “Memoprism’s guess” or “Confirmed by you,” then files, clickable page titles and domains, searches, and still-open items. When no goal or screen summary is available, describe recent saves, searches or visits without inferring intent. Keep app names in the evidence disclosure. Files and pages sit side by side as single-line rows, five at a time with “Show N more”; only the newest screen summary shows until expanded. The project switcher sits under the header.
- **Context for your AI**: a readable markdown brief with section checkboxes, an editable text area, **Copy**, and **Undo edits**. No signal counts, token budgets, or raw telemetry.

## Components

- Existing components to reuse: capture status, range selector, activity rows, evidence disclosure, exclusions, profile corrections, modal primitives
- New/changed components:
  - WhereYouLeftOff (project, goal state, files, pages, searches, still open)
  - AskSearchInput with scope picker
  - ThreadCard and ThreadMap
  - EvidenceRail and EvidenceDrawer
  - ContextScopePicker
  - ContextBrief (section checkboxes, editable text, Copy, Undo edits)
  - MemoryClaim with observed/inferred/user-authored states
  - Facts about you: the review card on Now (Yes, Edit, No, Why this?) the optional why question after a Yes, and About you with suggested, confirmed and Still true? facts, decisions and earlier decisions
  - Copy my profile: for AI apps that can’t connect; shows exactly what will be copied, lets the user trim it, and copies on their press
  - FirstRevealReview for confirm/rename/merge/discard
  - Approval dialog: one sentence naming the app and what it wants, the facts it could read, one highlighted button (the narrowest answer)
  - UndoBar: at the bottom of the window, up to three offers, held open while the pointer or focus is on it
  - PrivacyBoundary strip showing Local facts → Minimized digest → Approved agent
- Variants and states:
  - Thread: active, cooling, stalled, completed, unknown
  - Claim: observed, inferred, user-authored, corrected, disputed
  - Fact: suggested, confirmed, still true?, removed
  - Decision: current, earlier (changed), removed
  - Context packet: built-in assistant, clipboard, MCP/API destination (future)
  - Evidence: locally available, excluded, expired, unavailable
- Token/component ownership: extend `apps/desktop/src/App.css` variables initially; do not add a second design-system dependency during alpha validation.

## Accessibility

- Target standard: WCAG 2.2 AA for the desktop webview and extension surfaces
- Keyboard/focus behavior: all navigation, thread actions, evidence drawers, filters, setup steps, and correction controls must work without a pointer; provide visible `:focus-visible` rings.
- Contrast/readability: increase metadata size and contrast; do not encode source, confidence, or collection state through color alone.
- Screen-reader semantics: use landmarks, real headings, labeled graphs with text summaries, table semantics for detailed activity, and explicit expanded/collapsed state.
- Reduced motion and sensory considerations: support `prefers-reduced-motion`; no mandatory animated graph; no persistent decorative flicker.

## Responsive behavior

- Supported breakpoints/devices: desktop-first from 900 px upward; functional compact view at 720–899 px for smaller windows; extension popup/options remain separate responsive surfaces.
- Layout adaptations: sidebar collapses to icons or a top rail; the ask/search input and Where you left off remain first; evidence rails become horizontally scrollable or vertical; analytics stack below continuity content.
- Touch/hover differences: never hide required explanation or controls behind hover; hover may preview evidence, while click/keyboard opens it.

## Interaction states

- Loading: show which local sources are being aggregated and allow Activity/Settings access while synthesis runs.
- Empty: offer a useful path—start collection, select a thread manually, or ask about existing raw activity—rather than “nothing here.”
- Error: say in plain words what happened and what to do, never the technical text (`lib/errors.ts`), with **Try again** wherever a view could not load.
- Success: show the generated context packet or opened resource and preserve an undoable recent action where appropriate.
- Disabled: explain why an action is unavailable and whether raw local data is still present.
- Offline/slow network: raw timeline, thread browsing, corrections, and existing memories remain usable; mark model-backed synthesis as waiting rather than failed. Without the on-device model, ask/search still returns results with a note.

## Content voice

- Tone: calm, specific, provisional when inferred, never judgmental
- Terminology:
  - Use **thread** for a reconstructed stream of work.
  - Use **memory** for durable, reviewable context.
  - Use **activity** for raw observed events.
  - Use **context brief** or **context packet** for portable AI-ready summaries.
  - Avoid “productivity score,” “distraction,” “wasted time,” and “Memoprism knows.”
- Microcopy rules:
  - State evidence and uncertainty directly: “Likely related because…”
  - Pair every capture statement with its boundary: “Window titles on; screenshots never captured.”
  - Suggest facts as something the user seems to be doing, never as something they finished, bought or read. Never suggest facts about health, money, religion, politics, sexuality, relationships or other people.
  - Ask why, never state why. A reason appears only in the user’s words.
  - Show suggestion quality as plain local counts, never as a score or percentage.
  - Prefer action language: “Resume this thread” over “Recommendation.”
  - Use the user’s words on screen: AI app (not agent), what it can read (not context or scope), Memoprism’s guess (not inferred), Seen in your activity (not observed), key (not token), 7 days (not 7d). Code, routes and the MCP interface keep their own names.
  - Suggestions are about the work. No break, rest or focus advice.

## Implementation constraints

- Framework/styling system: Tauri 2, React, TypeScript, Rust, SQLite, plain CSS variables, Lucide icons
- Design-token constraints: evolve the current variables and component classes before introducing a token framework.
- Performance constraints: the daily Now view should render from local cached thread/profile data immediately; provider refresh should be asynchronous and never block navigation.
- Compatibility constraints: Apple Silicon macOS 26 alpha, Chrome companion, Accessibility permission optional for richer window titles
- Privacy constraints: preserve current local raw storage, explicit provider egress, 30-day detailed retention, exclusions, pause, and deletion boundaries.
- Test/screenshot expectations: add component tests for new workflow states, keyboard/focus checks, responsive screenshots at primary widths, and regression coverage for durable corrections and provider-offline behavior.

## Recommended product sequence

### Phase 1 — Prove continuity (highest priority)

1. [Implemented] Replace Overview’s first screen with Now: Where you left off, generated from existing activity/profile data.
2. [Partial] Add explicit thread grouping and evidence review. Durable rename, merge, confirm, and discard require the native thread model.
3. [Implemented] Generate an inspectable context brief with Copy, and ask/search over past work on Now.
4. [Next] Measure resume actions, context reuse, correction rate, and next-day/next-week return.

### Phase 2 — Become model-neutral

1. Add a local read-only context API or MCP server with explicit scopes and per-request approval/logging.
2. Provide presets for current thread, today, last seven days, and selected memories.
3. Preserve provider-specific built-in chat as a convenient client, not the only destination.

### Phase 3 — Strengthen recall without broader surveillance

1. Add natural-language search over locally retained metadata and derived threads.
2. Improve resource reopening and link/file resolution.
3. Add optional calendar/task metadata only when it materially improves thread boundaries and can follow the same consent model.

### Defer

- Screenshot/OCR/audio capture
- Team monitoring
- Billing/timesheets
- Broad autonomous actions
- More dashboard charts

## Open questions

- [ ] Validate whether recovering context, briefing an AI, or searching past work produces the stronger repeated habit / product owner / determines what Now puts first after the ask/search input.
- [ ] Test whether users understand and value metadata-minimal capture without assuming Memoprism can search page contents / product owner / affects promise and onboarding.
- [ ] Define the first thread-clustering quality threshold and correction UX / engineering + product / affects trust.
- [ ] Decide whether local-model inference is required for the first non-technical release / product + privacy / affects onboarding and operating cost.
- [ ] Define MCP/API permission scopes and audit log before implementation / security + product / affects model-neutral positioning.
- [ ] Recruit 5–8 target alpha users for a two-week diary study focused on resume moments and re-explanation / product / validates the central hypothesis.
