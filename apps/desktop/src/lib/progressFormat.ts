/** Words and figures for project progress. Seconds stay exact; rounding happens only here. */
import type { DeliverableRow, ProgressCoverage, ProgressFact, ProgressPeriod, ProgressRange, ProjectProgressRow, ReviewCandidate, TimeBlock, WorkType } from "../types";

export type ProgressMode = "workType" | "deliverable" | "compare";
export type ProgressSort = "time" | "recent";

export const RANGE_OPTIONS: { value: ProgressRange; label: string }[] = [
  { value: "today", label: "Today" },
  { value: "7d", label: "Last 7 days" },
  { value: "30d", label: "Last 30 days" },
];

/** Activity is kept for 30 days, so nothing is left of the 30 before them. */
const COMPARE_LABELS: Partial<Record<ProgressRange, string>> = { today: "Today vs yesterday", "7d": "Week over week" };
export const NOTHING_BEFORE_30_DAYS = "Memoprism keeps activity for 30 days, so there is nothing to compare this range with.";

export function modeOptions(range: ProgressRange): { value: ProgressMode; label: string }[] {
  const compare = COMPARE_LABELS[range];
  return [
    { value: "workType", label: "By work type" },
    { value: "deliverable", label: "By deliverable" },
    ...(compare ? [{ value: "compare" as const, label: compare }] : []),
  ];
}

/** The chosen mode, or work types where the range has no such mode. The choice itself is kept, so it is back with the next range that has it. */
export function shownMode(mode: ProgressMode, range: ProgressRange): ProgressMode {
  return modeOptions(range).some((item) => item.value === mode) ? mode : "workType";
}

/** `row` when it could not be refreshed: what was recorded stays, but nothing it says about the present, which may have changed. */
export function pastOnly(row: ProjectProgressRow): ProjectProgressRow {
  return { ...row, state: null, next: null, openCount: 0, milestones: null, deliverables: row.deliverables.map((item) => ({ ...item, openIssue: null })) };
}

export const REVIEW_TITLES: Record<ProgressRange, string> = { today: "Daily review", "7d": "Weekly review", "30d": "30-day review" };

/** Bars, legends and lists all use this order, so a colour always sits beside the same neighbours. */
export const WORK_TYPES: { value: WorkType; label: string }[] = [
  { value: "design", label: "Design" },
  { value: "development", label: "Development" },
  { value: "research", label: "Research" },
  { value: "planning", label: "Planning" },
  { value: "writing", label: "Writing" },
  { value: "communication", label: "Communication" },
  { value: "unclassified", label: "Unclassified" },
];

export function workTypeLabel(type: WorkType): string {
  return WORK_TYPES.find((item) => item.value === type)?.label ?? "Unclassified";
}

/** "2h", "1h 50m", "45m", "under 1m". */
export function readableDuration(seconds: number): string {
  if (seconds <= 0) return "0m";
  if (seconds < 60) return "under 1m";
  const minutes = Math.round(seconds / 60);
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  if (!hours) return `${rest}m`;
  return rest ? `${hours}h ${rest}m` : `${hours}h`;
}

/** Plain more or less, never better or worse. */
export function differenceLabel(seconds: number, previousSeconds: number): string {
  const difference = seconds - previousSeconds;
  if (Math.abs(difference) < 60) return "about the same";
  return `${readableDuration(Math.abs(difference))} ${difference > 0 ? "more" : "less"}`;
}

/** "45m more than Dec 14 – 20", or "about the same as Dec 14 – 20". */
export function comparedWith(seconds: number, previousSeconds: number, previous: string): string {
  const difference = differenceLabel(seconds, previousSeconds);
  return `${difference} ${difference.startsWith("about") ? "as" : "than"} ${previous}`;
}

/** An entry's time in the period before; the breakdown says which period that is. */
export function previousTime(seconds: number): string {
  return `before: ${seconds > 0 ? readableDuration(seconds) : "none"}`;
}

const date = (seconds: number) => new Date(seconds * 1000);
// The sentences around them are English, also those the app's backend writes, so
// a Mac in another region doesn't get two date styles in one line. The clock
// stays the user's own.
const dates = new Intl.DateTimeFormat("en-US", { month: "short", day: "numeric" });
const { hour12 } = new Intl.DateTimeFormat(undefined, { hour: "numeric" }).resolvedOptions();
const times = new Intl.DateTimeFormat("en-US", { hour: "numeric", minute: "2-digit", hour12 });
const exactTimes = new Intl.DateTimeFormat("en-US", { hour: "numeric", minute: "2-digit", second: "2-digit", hour12 });

export function dayRange(start: number, end: number): string {
  return dates.formatRange(date(start), date(end));
}

export function periodDates(period: ProgressPeriod): string {
  return dayRange(period.start, period.end);
}

export function previousDates(period: ProgressPeriod): string {
  return dayRange(period.previousStart, period.previousEnd);
}

export function timeRange(start: number, end: number): string {
  return times.formatRange(date(start), date(end));
}

function daysBefore(seconds: number, now: Date): number {
  const midnight = (value: Date) => new Date(value.getFullYear(), value.getMonth(), value.getDate()).getTime();
  // Rounded, because a day with a clock change is not 24 hours long.
  return Math.round((midnight(now) - midnight(date(seconds))) / 86_400_000);
}

/** "today", "yesterday" or the date. */
export function dayLabel(seconds: number, now = new Date()): string {
  const days = daysBefore(seconds, now);
  return days === 0 ? "today" : days === 1 ? "yesterday" : dates.format(date(seconds));
}

/** "today, 2:05 PM". */
export function momentLabel(seconds: number, now = new Date()): string {
  return `${dayLabel(seconds, now)}, ${times.format(date(seconds))}`;
}

/** The same to the second, to tell apart what was done in one minute. */
export function exactMomentLabel(seconds: number, now = new Date()): string {
  return `${dayLabel(seconds, now)}, ${exactTimes.format(date(seconds))}`;
}

/** A task list's own date, which has no time zone. */
export function dueLabel(dueOn: string): string {
  const [year, month, day] = dueOn.split("-").map(Number);
  return dates.format(new Date(year, month - 1, day));
}

export function comparisonShown(coverage: ProgressCoverage): boolean {
  return coverage.comparison === "full";
}

export function count(value: number, one: string, many = `${one}s`): string {
  return `${value} ${value === 1 ? one : many}`;
}

export function listed(items: string[]): string {
  return items.length < 2 ? items.join("") : `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`;
}

/** What is missing from the period. It says nothing about why, or about the work itself. */
export function gapNotes(coverage: ProgressCoverage, period: ProgressPeriod): string[] {
  const notes: string[] = [];
  // Said beside the total already, as the reason nothing is compared.
  const said = coverage.comparisonNote?.startsWith("Recording began");
  if (!said && coverage.recordedSince !== null && coverage.recordedSince > period.start) notes.push(`The earliest activity Memoprism has is from ${dayLabel(coverage.recordedSince, date(period.end))}.`);
  if (coverage.pausedSeconds >= 60) notes.push(`Capture was paused for ${readableDuration(coverage.pausedSeconds)}.`);
  if (comparisonShown(coverage) && coverage.previousPausedSeconds >= 60) notes.push(`It was paused for ${readableDuration(coverage.previousPausedSeconds)} in the earlier range.`);
  const empty = coverage.emptyDays;
  if (empty.length > 4) notes.push(`Nothing was recorded on ${empty.length} earlier days.`);
  else if (empty.length) notes.push(`Nothing was recorded on ${listed(empty.map((day) => dates.format(date(day))))}.`);
  return notes;
}

/* What is known about the work --------------------------------------------- */

const NUMBERS = ["two", "three", "four", "five", "six", "seven", "eight", "nine"];

/** "Pricing · 1h 30m across two Figma versions". Apps and versions nobody recorded are left out. */
export function workFact({ deliverables }: Pick<ProjectProgressRow, "deliverables">): string | undefined {
  const top = deliverables.find((item) => item.id !== null && item.seconds > 0);
  if (!top) return undefined;
  const { apps, versions } = top;
  const how = versions > 1
    // Several apps don't say which of them the versions were in.
    ? ` across ${NUMBERS[versions - 2] ?? versions}${apps.length === 1 ? ` ${apps[0]}` : ""} versions`
    : apps.length ? ` in ${listed(apps.slice(0, 2))}` : "";
  return `${top.name} · ${readableDuration(top.seconds)}${how}`;
}

/** The same thing in other words, for telling whether two sources mean one item. */
export function wordKey(text: string): string {
  return text.normalize("NFKC").toLocaleLowerCase().replace(/[\s.。!?！？]+/g, " ").trim();
}

/** What the user confirmed, apart from what was only reported or recorded. A guess is neither. */
export function splitOutcomes(outcomes: ProgressFact[]): { confirmed: ProgressFact[]; reported: ProgressFact[] } {
  return {
    confirmed: outcomes.filter((fact) => fact.source === "user_confirmed"),
    reported: outcomes.filter((fact) => fact.source !== "user_confirmed" && fact.source !== "inferred"),
  };
}

/** "Worked in Figma and Chrome", for time that no deliverable explains. */
export function appsUsed({ deliverables }: Pick<ProjectProgressRow, "deliverables">): string | undefined {
  const top = [...deliverables].sort((a, b) => b.seconds - a.seconds).find((item) => item.seconds > 0 && item.apps.length > 0);
  return top && `Worked in ${listed(top.apps.slice(0, 2))}`;
}

/** What a Yes changes, so it can be weighed before opening the question. */
export function reviewConsequence(review: ReviewCandidate): string {
  const settled = review.closes.filter((item) => item.sameTask).map((item) => `“${item.text}”`);
  return review.kind === "recheck"
    ? `Yes keeps “${review.text}” in confirmed progress.`
    : `Yes adds “${review.text}” to confirmed progress${settled.length ? ` and marks ${listed(settled)} as done` : ""}.`;
}

/* Bars ---------------------------------------------------------------------- */

export interface Segment {
  key: string;
  label: string;
  seconds: number;
  /** Colour and texture: a work type, a rank within the project, or neither. */
  tone: WorkType | `rank-${number}` | "current" | "previous";
}

const RANKS = 6;

/** The tone of the deliverable at `index`: the same rank looks the same in every project. */
export function deliverableTone(deliverable: DeliverableRow, index: number): Segment["tone"] {
  return deliverable.id === null || index >= RANKS ? "unclassified" : `rank-${index + 1}`;
}

export function workTypeSegments(row: Pick<ProjectProgressRow, "workTypes">): Segment[] {
  return WORK_TYPES.flatMap(({ value, label }) => {
    const seconds = row.workTypes.filter((item) => item.workType === value).reduce((sum, item) => sum + item.seconds, 0);
    return seconds > 0 ? [{ key: value, label, seconds, tone: value }] : [];
  });
}

export function deliverableSegments(row: Pick<ProjectProgressRow, "deliverables">): Segment[] {
  return row.deliverables
    .map((item, index): Segment => ({ key: item.id ?? "other", label: item.name, seconds: item.seconds, tone: deliverableTone(item, index) }))
    .filter((item) => item.seconds > 0);
}

export function segmentsText(segments: Segment[]): string {
  return segments.length ? segments.map((item) => `${item.label} ${readableDuration(item.seconds)}`).join(", ") : "No recorded time";
}

/* The work behind a work type ------------------------------------------------ */

/** Every sitting in one window or page: its latest one, with the time and events of all. */
export interface WorkActivity {
  block: TimeBlock;
  sessions: number;
  /** When the earliest one started. */
  from: number;
}

/** Editors mark unsaved files and sites count unread items in front of the same title. */
const TITLE_MARKS = /^(?:[●•○*\s]|\(\d+\+?\))+/;

/** `blocks` by window and deliverable, longest first. The seconds add up to those of `blocks`. */
export function activities(blocks: TimeBlock[]): WorkActivity[] {
  const found = new Map<string, WorkActivity>();
  for (const block of blocks) {
    const title = block.title?.replace(TITLE_MARKS, "") || block.title;
    const key = JSON.stringify([block.app, title, block.deliverableId]);
    const known = found.get(key);
    if (!known) {
      found.set(key, { block: { ...block, title }, sessions: 1, from: block.start });
      continue;
    }
    const latest = block.start > known.block.start ? block : known.block;
    known.block = {
      ...latest,
      title,
      seconds: known.block.seconds + block.seconds,
      eventIds: [...new Set([...known.block.eventIds, ...block.eventIds])],
      corrected: known.block.corrected || block.corrected,
    };
    known.sessions += 1;
    known.from = Math.min(known.from, block.start);
  }
  return [...found.values()].sort((left, right) => right.block.seconds - left.block.seconds || right.block.start - left.block.start);
}

/** Outcomes based on something seen during this kind of work. Commits are development; an outcome without evidence belongs to none. */
export function outcomesOf(type: WorkType, outcomes: ProgressFact[], blocks: TimeBlock[]): ProgressFact[] {
  // A glance elsewhere lies inside a longer sitting; the moment belongs to the later one.
  const typeAt = (at: number) => blocks
    .filter((block) => block.start <= at && at < block.end)
    .reduce<TimeBlock | undefined>((latest, block) => (latest && latest.start >= block.start ? latest : block), undefined)?.workType;
  return outcomes.filter((fact) => fact.source === "external"
    ? type === "development"
    : fact.evidence.some(({ at }) => typeAt(at) === type));
}
