/**
 * Sample progress for the browser preview and tests. Everything shown is
 * computed from the blocks below, so corrections and answers change the
 * totals the way the app's own measurement does. Synthetic data only.
 */
import { previewListProjects } from "./mockData";
import { NOTHING_BEFORE_30_DAYS } from "./progressFormat";
import type {
  DeliverableEdit, LastArtifact, ProgressFact, ProgressHandoff, ProgressHandoffRequest, ProgressOpenItem, ProgressPeriod, ProgressRange, ProgressReport,
  ProgressReportRequest, ProjectProgressDetail, ProjectProgressRow, ProjectsProgress, ProjectWorkState, ReportSectionId, ReviewAnswer,
  ReviewCandidate, ReviewDecision, ReviewOffer, TaskImportPreview, TaskList, TaskRow, TaskState, TimeBlock, TimeCorrection, WorkType,
} from "../types";

interface Block {
  id: number;
  projectId: string | null;
  deliverable: string | null;
  workType: WorkType;
  /** Days before now, and minutes recorded. */
  days: number;
  minutes: number;
  title: string;
  app: string;
  corrected?: boolean;
}

const DAY = 86_400;
const now = () => Math.floor(Date.now() / 1000);
const DAYS: Record<ProgressRange, number> = { today: 1, "7d": 7, "30d": 30 };

const row = (projectId: string | null, deliverable: string | null, workType: WorkType, days: number, minutes: number, title: string, app: string): Omit<Block, "id"> =>
  ({ projectId, deliverable, workType, days, minutes, title, app });

const seedBlocks = (): Block[] => [
  row("prj_memoprism", "Collector", "development", 0, 95, "collector.rs — memoprism", "Cursor"),
  row("prj_memoprism", "Collector", "development", 1, 140, "permissions.rs — memoprism", "Cursor"),
  row("prj_memoprism", "Onboarding", "design", 2, 55, "Memoprism onboarding v3", "Figma"),
  row("prj_memoprism", "Onboarding", "design", 3, 40, "Memoprism onboarding v2", "Figma"),
  row("prj_memoprism", null, "research", 3, 35, "Memoprism: Tauri capabilities", "Safari"),
  row("prj_memoprism", "Collector", "development", 8, 210, "collector.rs — memoprism", "Cursor"),
  row("prj_portfolio", "Case study", "design", 0, 90, "Portfolio case study v4", "Figma"),
  row("prj_portfolio", "Case study", "design", 3, 60, "Portfolio case study v3", "Figma"),
  row("prj_portfolio", null, "planning", 4, 25, "Portfolio Website plan", "Notion"),
  row("prj_portfolio", "Case study", "design", 9, 95, "Portfolio case study v2", "Figma"),
  row("prj_research_copilot", "Clustering", "research", 0, 30, "Research Copilot: embedding models", "Safari"),
  row("prj_research_copilot", "Clustering", "development", 2, 75, "clustering.py — research-copilot", "Cursor"),
  row("prj_research_copilot", null, "unclassified", 4, 15, "Research Copilot", "Finder"),
  row("prj_research_copilot", "Clustering", "research", 10, 45, "Research Copilot: papers", "Safari"),
  row("prj_university", null, "research", 1, 45, "University Research: retrieval evaluation", "Zotero"),
  row(null, null, "unclassified", 0, 15, "Untitled", "TextEdit"),
  row(null, null, "communication", 2, 60, "Inbox", "Mail"),
].map((block, index) => ({ ...block, id: index + 1 }));

const REVIEW: Omit<ReviewCandidate, "at" | "evidence"> = {
  id: "review-case-study",
  projectId: "prj_portfolio",
  kind: "finished",
  question: "Is the case study draft finished?",
  text: "Case study draft finished",
  why: "You planned “Finish case study draft”. After 1h 30m in Portfolio case study v4 (Figma), Portfolio case study v4.pdf was open in Preview.",
  source: "observed",
  closes: [
    { id: "task:draft", text: "Finish case study draft", sameTask: true },
    { id: "item:approval", text: "Client approval of the case study", sameTask: false },
  ],
};

let blocks = seedBlocks();
let decisions: (ReviewDecision & { closed: string[] })[] = [];
let taskLists: TaskList[] = seedTasks();
let names = new Map<string, string>();
let undos = new Map<string, () => void>();
let hidden = new Set<string>();
let sequence = 0;

function seedTasks(): TaskList[] {
  const at = now() - 5 * DAY;
  const task = (id: string, title: string, state: TaskState, status: string) => ({ id, title, sourceId: null, status, state, dueOn: null, inLatest: true, stateSince: at });
  return [{ projectId: "prj_portfolio", source: "Launch plan", importedAt: at, tasks: [task("draft", "Finish case study draft", "in_progress", "In progress"), task("captions", "Write image captions", "done", "Done")] }];
}

export function resetPreviewProgress() {
  blocks = seedBlocks();
  decisions = [];
  taskLists = seedTasks();
  names = new Map();
  undos = new Map();
  hidden = new Set();
}

/** Undoes a preview correction; false when `undoId` is not one. */
export function previewUndoTime(undoId: string): boolean {
  const restore = undos.get(undoId);
  undos.delete(undoId);
  restore?.();
  return Boolean(restore);
}

function keepUndo(): string {
  const before = { blocks: structuredClone(blocks), names: new Map(names) };
  const id = `undo-time-${++sequence}`;
  undos.set(id, () => { blocks = before.blocks; names = before.names; });
  return id;
}

function period(range: ProgressRange): ProgressPeriod {
  const midnight = (back: number) => {
    const date = new Date();
    date.setHours(0, 0, 0, 0);
    date.setDate(date.getDate() - back);
    return Math.floor(date.getTime() / 1000);
  };
  const before = new Date();
  before.setDate(before.getDate() - DAYS[range]);
  return { range, start: midnight(DAYS[range] - 1), end: now(), previousStart: midnight(2 * DAYS[range] - 1), previousEnd: Math.floor(before.getTime() / 1000) };
}

const inside = (block: Block, range: ProgressRange) => block.days < DAYS[range];
const before = (block: Block, range: ProgressRange) => range !== "30d" && block.days >= DAYS[range] && block.days < 2 * DAYS[range];
const deliverableId = (projectId: string, name: string) => `dlv-${projectId}-${name.toLowerCase().replace(/\W+/g, "-")}`;
const endOf = (block: Block) => now() - block.days * DAY - 600;
const link = (block: Block) => ({ label: `${block.app} · ${block.title}`, at: endOf(block) });

/** Seconds of `list` by key, for both ranges, most time first. */
function group<K>(list: Block[], range: ProgressRange, key: (block: Block) => K) {
  const found = new Map<K, { seconds: number; previousSeconds: number; blocks: Block[] }>();
  for (const block of list) {
    const now = inside(block, range);
    if (!now && !before(block, range)) continue;
    const entry = found.get(key(block)) ?? { seconds: 0, previousSeconds: 0, blocks: [] };
    entry[now ? "seconds" : "previousSeconds"] += block.minutes * 60;
    entry.blocks.push(block);
    found.set(key(block), entry);
  }
  return [...found].sort(([, a], [, b]) => b.seconds - a.seconds || b.previousSeconds - a.previousSeconds);
}

const total = (list: Block[], test: (block: Block) => boolean) => list.filter(test).reduce((sum, block) => sum + block.minutes * 60, 0);

function openItems(projectId: string): ProgressOpenItem[] {
  const closed = new Set(decisions.flatMap((decision) => decision.closed));
  const items: ProgressOpenItem[] = projectId === "prj_portfolio"
    ? [{ id: "item:approval", text: "Client approval of the case study", kind: "waiting", source: "user_confirmed", sourceLabel: "Noted by you", at: now() - 3 * DAY, dueOn: null, overdue: false, also: [] }]
    : projectId === "prj_memoprism"
      ? [{ id: "item:device", text: "Test permissions on a clean Mac", kind: "question", source: "agent_reported", sourceLabel: "Reported by Claude Code", at: now() - 2 * DAY, dueOn: null, overdue: false, also: [] }]
      : [];
  for (const list of taskLists.filter((entry) => entry.projectId === projectId)) {
    for (const task of list.tasks) {
      if (task.state === "done" || task.state === "cancelled") continue;
      items.push({ id: `task:${task.id}`, text: task.title, kind: "task", source: "task_list", sourceLabel: `Task list · ${list.source}`, at: list.importedAt, dueOn: task.dueOn, overdue: false, also: [] });
    }
  }
  return items.filter((item) => !closed.has(item.id));
}

function outcomes(projectId: string, range: ProgressRange): ProgressFact[] {
  const found: ProgressFact[] = decisions
    .filter((decision) => decision.projectId === projectId && decision.decision === "confirmed" && decision.text)
    .map((decision) => ({ text: decision.text!, source: "user_confirmed", sourceLabel: "Confirmed by you", at: decision.decidedAt, evidence: [], itemId: decision.id }));
  if (projectId === "prj_memoprism") found.push({ text: "Permission check moved into the collector", source: "agent_reported", sourceLabel: "Reported by Claude Code", at: now() - DAY, evidence: [] });
  if (projectId === "prj_research_copilot") found.push({ text: "Committed “Group papers by topic (#12)”", source: "external", sourceLabel: "Git commit", at: now() - 2 * DAY, evidence: [] });
  const start = period(range).start;
  return found.filter((fact) => fact.at >= start).sort((a, b) => b.at - a.at);
}

function reviews(): ReviewCandidate[] {
  if (decisions.length) return [];
  const shown = blocks.find((block) => block.title === "Portfolio case study v4" && block.projectId === REVIEW.projectId);
  return shown ? [{ ...REVIEW, at: endOf(shown), evidence: [link(shown), { label: "Preview · Portfolio case study v4.pdf", at: endOf(shown) + 300 }] }] : [];
}

function stateOf(projectId: string, seconds: number): ProjectWorkState {
  const next = openItems(projectId)[0];
  if (next?.kind === "waiting") return { kind: "waiting", label: "Waiting", detail: next.text, source: next.source, sourceLabel: next.sourceLabel, at: next.at };
  if (next) return { kind: "open_items", label: "Pending work", detail: next.text, source: next.source, sourceLabel: next.sourceLabel, at: next.at };
  return seconds
    ? { kind: "recorded", label: "Recorded work", detail: null, source: "observed", sourceLabel: "Seen in your activity", at: now() - 3_600 }
    : { kind: "no_activity", label: "No recorded activity", detail: null, source: null, sourceLabel: null, at: null };
}

/** The newest named window, whatever the range. The app may be opened; none of these is a page. */
function lastArtifact(own: Block[]): LastArtifact | null {
  const block = [...own].sort((a, b) => a.days - b.days)[0];
  return block ? { label: block.title, app: block.app, at: endOf(block), verb: "viewed", url: null, canOpenApp: true } : null;
}

const versionsIn = (list: Block[]) => new Set(list.flatMap((block) => /\bv\d+\b/.exec(block.title)?.[0] ?? [])).size;

function progressRow(project: { id: string; name: string; status: ProjectProgressRow["lifecycle"] }, range: ProgressRange): ProjectProgressRow {
  const own = blocks.filter((block) => block.projectId === project.id);
  const seconds = total(own, (block) => inside(block, range));
  const open = openItems(project.id);
  const changes = outcomes(project.id, range);
  const recent = own.filter((block) => inside(block, range)).sort((a, b) => a.days - b.days)[0];
  const tasks = taskLists.filter((list) => list.projectId === project.id).flatMap((list) => list.tasks);
  const about = (text: string, name: string) => text.toLowerCase().includes(name.toLowerCase());
  return {
    projectId: project.id, name: project.name, lifecycle: project.status, seconds,
    previousSeconds: total(own, (block) => before(block, range)),
    workTypes: group(own, range, (block) => block.workType).map(([workType, time]) => ({ workType, seconds: time.seconds, previousSeconds: time.previousSeconds })),
    deliverables: group(own, range, (block) => block.deliverable)
      .sort(([a], [b]) => Number(a === null) - Number(b === null))
      .map(([name, time]) => ({
        id: name && deliverableId(project.id, name), name: name ? names.get(deliverableId(project.id, name)) ?? name : "Other project work",
        seconds: time.seconds, previousSeconds: time.previousSeconds, renamed: Boolean(name && names.has(deliverableId(project.id, name))),
        why: name ? [`Named in ${time.blocks.length} recorded ${time.blocks.length === 1 ? "window" : "windows"}: ${time.blocks[0].title}`] : [],
        apps: [...new Set(time.blocks.filter((block) => inside(block, range)).map((block) => block.app))],
        versions: versionsIn(time.blocks.filter((block) => inside(block, range))),
        lastAt: endOf(time.blocks[0]),
        change: (name && changes.find((fact) => about(fact.text, name))) || null,
        openIssue: (name && open.find((item) => about(item.text, name))) || null,
      })),
    lastAt: recent ? endOf(recent) : null,
    last: lastArtifact(own),
    change: changes[0] ?? (recent ? { text: `Viewed ${recent.title} (${recent.app})`, source: "observed", sourceLabel: `Seen in ${recent.app}`, at: endOf(recent), evidence: [link(recent)] } : null),
    state: stateOf(project.id, seconds),
    next: open[0] ?? null,
    openCount: open.length,
    milestones: tasks.length ? { done: tasks.filter((task) => task.state === "done").length, total: tasks.length, basis: "tasks done in Launch plan" } : null,
  };
}

function coverage(range: ProgressRange): ProjectsProgress["coverage"] {
  return {
    recordedSince: now() - 28 * DAY, collectionEnabled: true, pausedSeconds: range === "7d" ? 2_700 : 0, previousPausedSeconds: 0, emptyDays: [], titlesMissing: false, untitledBrowsers: [],
    comparison: range === "30d" ? "unavailable" : "full",
    comparisonNote: range === "30d" ? NOTHING_BEFORE_30_DAYS : null,
  };
}

export function previewProjectsProgress(range: ProgressRange): ProjectsProgress {
  const projects = previewListProjects(true);
  const rows = projects.map((project) => progressRow(project, range));
  const sum = (lifecycle: string, key: "seconds" | "previousSeconds" = "seconds") => rows.filter((item) => item.lifecycle === lifecycle).reduce((all, item) => all + item[key], 0);
  const known = new Set(projects.map((project) => project.id));
  const loose = blocks.filter((block) => !block.projectId || !known.has(block.projectId));
  return {
    period: period(range), coverage: coverage(range), projects: rows, reviews: reviews().filter((review) => known.has(review.projectId)), decisions: decisions.map(({ closed: _closed, ...decision }) => decision),
    totals: {
      assignedSeconds: sum("active"), previousAssignedSeconds: sum("active", "previousSeconds"), suggestedSeconds: sum("suggested"), archivedSeconds: sum("archived"),
      unassignedSeconds: total(loose, (block) => inside(block, range)), previousUnassignedSeconds: total(loose, (block) => before(block, range)),
    },
  };
}

const timeBlock = (block: Block): TimeBlock => {
  const id = block.projectId && block.deliverable ? deliverableId(block.projectId, block.deliverable) : null;
  return {
    id: `block-${block.id}`, eventIds: [block.id], start: endOf(block) - block.minutes * 60, end: endOf(block), seconds: block.minutes * 60, title: block.title, app: block.app,
    workType: block.workType, deliverableId: id, deliverableName: id && (names.get(id) ?? block.deliverable), corrected: Boolean(block.corrected),
  };
};

export function previewUnassignedTime(range: ProgressRange): TimeBlock[] {
  return blocks.filter((block) => !block.projectId && inside(block, range)).sort((a, b) => a.days - b.days).map(timeBlock);
}

export function previewProjectProgress(projectId: string, range: ProgressRange): ProjectProgressDetail {
  const project = previewListProjects(true).find((item) => item.id === projectId);
  if (!project) throw new Error("That project no longer exists.");
  const all = previewProjectsProgress(range);
  return {
    period: all.period, coverage: all.coverage, project: progressRow(project, range),
    blocks: blocks.filter((block) => block.projectId === projectId && inside(block, range)).sort((a, b) => a.days - b.days).map(timeBlock),
    outcomes: outcomes(projectId, range), confirmed: outcomes(projectId, "30d").filter((fact) => fact.source === "user_confirmed"), open: openItems(projectId), reviews: all.reviews.filter((review) => review.projectId === projectId),
    decisions: all.decisions.filter((decision) => decision.projectId === projectId), taskLists: taskLists.filter((list) => list.projectId === projectId),
  };
}

const deliverableNamed = (id: string | null | undefined) => blocks.find((block) => block.projectId && block.deliverable && deliverableId(block.projectId, block.deliverable) === id)?.deliverable ?? null;

export function previewCorrectTime(correction: TimeCorrection): string {
  const undo = keepUndo();
  const name = correction.deliverable && (correction.deliverable.name ?? deliverableNamed(correction.deliverable.id));
  blocks = blocks.map((block) => {
    if (!correction.eventIds.includes(block.id)) return block;
    const moved = correction.project !== undefined && correction.project.id !== block.projectId;
    return {
      ...block, corrected: true, projectId: correction.project ? correction.project.id : block.projectId, workType: correction.workType ?? block.workType,
      deliverable: correction.deliverable ? name ?? null : moved ? null : block.deliverable,
    };
  });
  return undo;
}

export function previewEditDeliverable(projectId: string, id: string, edit: DeliverableEdit): string {
  const undo = keepUndo();
  if (edit.action === "rename") names.set(id, edit.name.trim());
  else {
    const target = edit.action === "merge" ? deliverableNamed(edit.targetId) : null;
    blocks = blocks.map((block) => (block.projectId === projectId && block.deliverable && deliverableId(projectId, block.deliverable) === id ? { ...block, deliverable: target } : block));
  }
  return undo;
}

export function previewAnswerReview(candidateId: string, answer: ReviewAnswer): ReviewDecision {
  const candidate = reviews().find((item) => item.id === candidateId);
  if (!candidate) throw new Error("That suggestion is no longer current.");
  const confirmed = answer.decision === "confirmed";
  const decision = { id: `decision-${++sequence}`, projectId: candidate.projectId, decision: answer.decision, text: confirmed ? answer.text?.trim() || candidate.text : null, decidedAt: now(), closed: confirmed ? answer.close ?? [] : [] };
  decisions = [decision, ...decisions];
  const { closed: _closed, ...stored } = decision;
  return stored;
}

export function previewOfferReview(): ReviewOffer {
  return { reviewId: reviews().find((review) => !hidden.has(review.id))?.id ?? null };
}

export function previewHideReview(reviewId: string) {
  hidden.add(reviewId);
}

export function previewUndoReview(decisionId: string) {
  decisions = decisions.filter((decision) => decision.id !== decisionId);
}

const SECTIONS: { id: ReportSectionId; label: string }[] = [
  { id: "time", label: "Where time went" }, { id: "outcomes", label: "What moved forward" }, { id: "questions", label: "Needs an answer" },
  { id: "waiting", label: "Waiting and pending" }, { id: "quiet", label: "No recorded activity" },
];
const spoken = (seconds: number) => {
  const minutes = Math.round(seconds / 60);
  return minutes < 60 ? `${minutes}m` : `${Math.floor(minutes / 60)}h${minutes % 60 ? ` ${minutes % 60}m` : ""}`;
};

export function previewProgressReport({ range, projectIds, sections }: ProgressReportRequest): ProgressReport {
  const data = previewProjectsProgress(range);
  const rows = data.projects.filter((item) => item.lifecycle === "active");
  const chosen = rows.filter((item) => !projectIds || projectIds.includes(item.projectId));
  const all: ProgressReport["lines"] = chosen.flatMap((item) => {
    const at = { projectId: item.projectId, source: null, sourceLabel: null, evidence: [] };
    return [
      ...(item.seconds ? [{ ...at, section: "time" as const, text: `${item.name}: ${spoken(item.seconds)} recorded` }] : [{ ...at, section: "quiet" as const, text: `${item.name}: no recorded activity` }]),
      ...outcomes(item.projectId, range).map((fact) => ({ ...at, section: "outcomes" as const, text: `${item.name}: ${fact.text}`, source: fact.source, sourceLabel: fact.sourceLabel, evidence: fact.evidence })),
      ...reviews().filter((review) => review.projectId === item.projectId).map((review) => ({ ...at, section: "questions" as const, text: `${item.name}: ${review.question} Not confirmed.`, source: review.source, sourceLabel: "Seen in your activity", evidence: review.evidence })),
      ...openItems(item.projectId).map((open) => ({ ...at, section: open.kind === "question" || open.kind === "blocker" ? "questions" as const : "waiting" as const, text: `${item.name}: ${open.text}`, source: open.source, sourceLabel: open.sourceLabel })),
    ];
  });
  const lines = all.filter((line) => !sections || sections.includes(line.section));
  const title = range === "today" ? "Daily review" : range === "7d" ? "Weekly review" : "30-day review";
  const text = [`# ${title}`, ...SECTIONS.flatMap(({ id, label }) => {
    const own = lines.filter((line) => line.section === id);
    return own.length ? [`## ${label}`, own.map((line) => `- ${line.text}${line.sourceLabel ? ` (${line.sourceLabel})` : ""}`).join("\n")] : [];
  })].join("\n\n");
  return {
    period: data.period, title, lines, text,
    projects: rows.map((item) => ({ id: item.projectId, name: item.name, included: chosen.includes(item) })),
    sections: SECTIONS.map((section) => ({ ...section, available: all.some((line) => line.section === section.id), included: !sections || sections.includes(section.id) })),
  };
}

export function previewProgressHandoff({ projectId, range, includeTasks, includeTime }: ProgressHandoffRequest): ProgressHandoff {
  const { project, reviews: pending, open, taskLists: lists } = previewProjectProgress(projectId, range);
  const facts = outcomes(projectId, range);
  const approved = facts.filter((fact) => fact.source === "user_confirmed").map((fact) => ({ task: fact.text, change: "Mark as done", because: fact }));
  const unconfirmed: ProgressFact[] = [
    ...facts.filter((fact) => fact.source !== "user_confirmed"),
    ...pending.map((review) => ({ text: review.question, source: review.source, sourceLabel: "Not confirmed", at: review.at, evidence: review.evidence })),
  ];
  const shared = open.filter((item) => includeTasks || item.source !== "task_list");
  const part = (heading: string, items: string[]) => (items.length ? [`## ${heading}\n${items.map((item) => `- ${item}`).join("\n")}`] : []);
  return {
    projectId, projectName: project.name, approved, unconfirmed,
    leftOut: !includeTasks && lists.length ? lists.map((list) => `Your private task list “${list.source}” (${list.tasks.length} tasks)`) : [],
    text: [
      `# Update for ${project.name}`,
      "Compare this with the latest state in the tracker, then ask me before you change anything.",
      ...part("Approved updates", approved.map((change) => `${change.task}: ${change.change.toLowerCase()} (${change.because.sourceLabel})`)),
      ...part("Pending work", shared.map((item) => `${item.text} (${item.sourceLabel})`)),
      ...part("Not confirmed, do not apply", unconfirmed.map((fact) => `${fact.text} (${fact.sourceLabel})`)),
      ...(includeTime ? part("Recorded time", [`${spoken(project.seconds)} on this Mac`]) : []),
    ].join("\n\n"),
  };
}

function taskState(status = ""): TaskState {
  const value = status.toLowerCase();
  if (/\b(done|complete|completed|closed|shipped|x)\b/.test(value)) return "done";
  if (/cancel/.test(value)) return "cancelled";
  if (/wait|blocked|hold|approval/.test(value)) return "waiting";
  if (/test|qa|review/.test(value)) return "testing";
  if (/progress|doing|started/.test(value)) return "in_progress";
  return !value || /to.?do|open|backlog|not started/.test(value) ? "open" : "unknown";
}

const taskKey = (task: { title: string; sourceId?: string | null }) => task.sourceId || task.title.trim().toLowerCase();

export function previewTaskImport(projectId: string, source: string, rows: TaskRow[]): TaskImportPreview {
  const stored = taskLists.find((list) => list.projectId === projectId && list.source === source)?.tasks ?? [];
  const seen = new Set<string>();
  const result = rows.map((item): TaskImportPreview["rows"][number] => {
    const key = taskKey(item);
    const existing = stored.find((task) => taskKey(task) === key);
    const match = !item.title.trim() ? "skipped" : seen.has(key) ? "duplicate" : !existing ? "new" : existing.status === (item.status ?? null) && existing.title === item.title.trim() ? "unchanged" : "updated";
    seen.add(key);
    return {
      title: item.title.trim(), sourceId: item.sourceId ?? null, status: item.status ?? null, state: taskState(item.status), dueOn: /^\d{4}-\d\d-\d\d$/.test(item.due ?? "") ? item.due! : null,
      note: match === "skipped" ? "No task name" : null, match, previousTitle: match === "updated" && existing!.title !== item.title.trim() ? existing!.title : null, previousStatus: match === "updated" ? existing?.status ?? null : null, candidates: [],
    };
  });
  return { rows: result, missing: stored.filter((task) => !seen.has(taskKey(task))).map(({ id, title }) => ({ id, title })) };
}

export function previewImportTasks(projectId: string, source: string, rows: TaskRow[]): TaskList {
  const at = now();
  const old = taskLists.find((list) => list.projectId === projectId && list.source === source);
  const fresh = previewTaskImport(projectId, source, rows).rows.filter((item) => item.match !== "duplicate" && item.match !== "skipped").map((item) => {
    const existing = old?.tasks.find((task) => taskKey(task) === taskKey(item));
    return { id: existing?.id ?? `task-${++sequence}`, title: item.title, sourceId: item.sourceId, status: item.status, state: item.state, dueOn: item.dueOn, inLatest: true, stateSince: existing?.state === item.state ? existing.stateSince : at };
  });
  const missing = (old?.tasks ?? []).filter((task) => !fresh.some((item) => item.id === task.id)).map((task) => ({ ...task, inLatest: false }));
  const list = { projectId, source, importedAt: at, tasks: [...fresh, ...missing] };
  taskLists = [list, ...taskLists.filter((entry) => entry !== old)];
  return list;
}

export function previewRemoveTasks(projectId: string, source: string) {
  taskLists = taskLists.filter((list) => list.projectId !== projectId || list.source !== source);
}
