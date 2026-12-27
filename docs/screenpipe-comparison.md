# Screenpipe and the case for Memoprism

23 December 2026 · Product assessment · Proposed direction, pending validation

**What do we still have to explain to a new AI agent after using Screenpipe?**
The answer should guide our next investment. I recommend pausing expansion of
desktop capture for a week while we test whether Memoprism makes it easier to
continue a project across agents.

## Why the original premise needs revisiting

[PRD §1.2](../memoprism_prd.md#12-problem-statement) assumes that assistants
lack access to day-to-day computer activity. Screenpipe already gives agents
access to that history. Its scope also reaches into our newer project work.

| User need | Screenpipe | Memoprism |
|---|---|---|
| Find something I saw or heard | Searchable screen text, images, browser URLs and audio transcripts | Foreground apps, window titles, selected Chrome history and editor metadata |
| Control collection | Local storage, exclusions, pause and retention controls | Local processing, selected browser profiles, exclusions and pause |
| Resume a project | Agent skills for handoffs, decision history and resuming work | Editable briefs, decisions, open items and attached resources |
| Share context across agents | MCP access to recorded history | Per-agent project access and a separate grant for reporting updates |

Screenpipe has richer evidence when the answer depends on what a document
said or what someone said in a meeting. Local storage, searchable history,
MCP access and handoff summaries alone give users little reason to switch.

This comparison draws on Screenpipe’s [search documentation](https://docs.screenpipe.com/search-screen-history),
[privacy model](https://docs.screenpipe.com/privacy-data-flow) and
[bundled agent skills](https://github.com/screenpipe/screenpipe/blob/main/packages/screenpipe-mcp/src/bundled-skills.ts),
plus [Memoprism’s beta documentation](../README.md#memoprism-beta) and
[agent permissions](../README.md#approval-and-scopes). The installed Screenpipe
version was 2.7.226. We have yet to benchmark the two apps or verify whether
Screenpipe offers equivalent project-level permissions and correction controls.

## What could make Memoprism worth keeping?

An agent should be able to pick up a project with its current decisions,
rejected alternatives, instructions and open questions intact. When the user
corrects a decision, that correction should survive the next handoff. An agent
authorized for one project should receive nothing from another.

For example, a fresh coding session should know that we parked the browser
extension, why we did so and what evidence would justify revisiting it.
Finding a week of extension-related activity could otherwise lead the agent
to recommend work we already ruled out.

## Proposed one-week trial

1. Use both products during ordinary development. Pick real handoffs between
   fresh Codex and Claude sessions. Give each the same repository and prompt,
   with only one memory source enabled per run.
2. Before each comparison, write down the current decision, its rationale,
   the next action and any superseded instructions. Check what the agent adds
   beyond what it could read directly from the repository.
3. Record time to the first useful action, facts the user had to repeat,
   stale decisions and effort spent maintaining memory. Use a harmless marker
   in a separate test project to check for unintended disclosure.
4. Review recurring failures. Treat any cross-project disclosure as a
   privacy issue to investigate separately from speed or convenience.

If Memoprism consistently saves more explanation than it costs to maintain,
prioritize editable project memory and cross-agent handoffs. If richer capture
would help, consider Screenpipe as an optional source while preserving
standalone Mac use. If Screenpipe already handles the handoffs well and no
recurring gap emerges, consider shelving Memoprism.
