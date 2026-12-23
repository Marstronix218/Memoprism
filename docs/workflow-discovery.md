# Workflow intelligence: implementation slice

## Scope and privacy

Workflow Discovery is a Labs experiment that helps the user document and review
workflows through a local-model interview. It is separate from deterministic
activity-derived workflow mining. Interview answers, reviewed workflow
revisions, and graph provenance are stored locally in SQLite. Bounded interview
context and current permitted evidence go only to the bundled local model.

Activity metadata is evidence of observed behavior. Semantic thread groupings
and inferred descriptions are hypotheses that the user can correct. Only
explicit user review confirms a workflow. Model output is validated as data
and cannot authorize MCP sharing or execute actions.

## Running the application

Use `npm install`, then `npm run dev:desktop`. Download the local model in
Settings and enable Labs to open Workflow Discovery. Browser preview cannot
access the native database or run a real interview.

## User experience

Open **Workflow Discovery** to start from a description or a selected existing
work thread. Starting saves a local session and its first question. Answering
or skipping uses the bundled local model; pausing and finishing preserve the
current reconstruction locally. Saved sessions resume after restarting Hushprism.

Review the workflow document, edit its fields and ordered steps, and confirm it
only when its conclusions match your work. Saving a draft is distinct from
confirmation. **Knowledge → My workflows** displays interview-derived documents
with a step diagram and exposes their nodes, relationships, and provenance.
Activity-derived Workflows remain available for review and correction.

## Storage and schema

The existing database initializes additive, idempotent discovery tables:
`discovery_sessions`, `discovered_workflows`, `discovery_graph_revisions`,
`discovery_graph_nodes`, `discovery_graph_edges`, and
`discovery_graph_evidence`. No separate graph service or database is required.
Session documents and their graph snapshots are written in one transaction.
Nodes and edges are indexed for source, target, kind, and evidence lookup.
Updates append graph snapshots, preserving previous claims for review.

Session revision checks reject stale AI responses after a pause, correction,
or completion. Explicit user edits remain authoritative over future synthesis.
Model confidence and estimated duration remain estimates. Workflow documents
are validated natively for bounded size, unique steps, supported evidence
types, finite confidence, and dependencies on preceding steps.

## Major implementation files

| File | Responsibility |
| --- | --- |
| `apps/desktop/src-tauri/src/discovery.rs` | Interview lifecycle, validated documents, adaptive synthesis, authoritative corrections, and persistence |
| `apps/desktop/src-tauri/src/discovery/graph.rs` | Relational snapshots, provenance, historical queries, and deletion |
| `apps/desktop/src-tauri/src/db.rs` | Additive schema initialization and global deletion |
| `apps/desktop/src-tauri/src/commands.rs`, `lib.rs` | Typed discovery IPC and command registration |
| `apps/desktop/src-tauri/src/model/tasks.rs` | Local completion and structured JSON parsing |
| `apps/desktop/src/pages/DiscoveryPage.tsx` | Saved conversational interviews and controls |
| `apps/desktop/src/pages/WorkflowEditor.tsx` | Workflow correction, confirmation, and step diagram |
| `apps/desktop/src/pages/KnowledgePage.tsx` | Workflow list, graph evidence, and revision inspection |
| `apps/desktop/src/pages/discovery.css` | Existing design tokens and responsive discovery layout |
| `apps/desktop/src/App.tsx`, `types.ts`, `lib/api.ts` | Navigation, typed contracts, and native API calls |

## Validation boundaries

Synthetic native fixtures exercise structured model-response processing,
session resumption, corrections, provenance, graph updates and deletion.
Frontend tests use explicit API fixtures. See [testing](testing.md) for the
current automated gates and native verification checklist.
