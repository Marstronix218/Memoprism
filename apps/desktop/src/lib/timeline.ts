import type { ActivityEvent, ActivityRange, ScreenSegment } from "../types";
import { domainFromUrl } from "./format";

/** Back-to-back repeats further apart than this stay separate rows. */
const MAX_REPEAT_GAP_MS = 30 * 60_000;

export interface TimelineEntry {
  /** The newest event of the run; it supplies the row's title, time and links. */
  event: ActivityEvent;
  /** How many recorded events the row stands for. */
  count: number;
  /** Sum of the run's recorded durations. */
  durationSeconds: number;
  /** Start of the oldest event in the run. */
  firstStartedAt: string;
}

function repeatKey(event: ActivityEvent): string | undefined {
  // Each file save is a discrete signal that the Saved files summary counts;
  // each commit is its own change.
  if (event.source === "editor" || event.source === "commit") return undefined;
  return [
    event.source,
    event.appName,
    event.browserProfile ?? "",
    event.pageTitle || event.windowTitle || "",
    domainFromUrl(event.url) ?? "",
  ].join("\u0000");
}

/**
 * Folds consecutive events that would render as the same row. Browser history
 * records one visit per redirect, reload or query change, so a single page
 * often arrives as several identical-looking visits in a row. Expects events
 * newest first, as the timeline lists them.
 */
export function collapseRepeatedEvents(events: ActivityEvent[]): TimelineEntry[] {
  const entries: TimelineEntry[] = [];
  let lastKey: string | undefined;
  for (const event of events) {
    const key = repeatKey(event);
    const previous = entries[entries.length - 1];
    const gap = previous ? Date.parse(previous.firstStartedAt) - Date.parse(event.startedAt) : Infinity;
    if (previous && key !== undefined && key === lastKey && gap >= 0 && gap <= MAX_REPEAT_GAP_MS) {
      previous.count += 1;
      previous.durationSeconds += event.durationSeconds;
      previous.firstStartedAt = event.startedAt;
    } else {
      entries.push({ event, count: 1, durationSeconds: event.durationSeconds, firstStartedAt: event.startedAt });
    }
    lastKey = key;
  }
  return entries;
}

export type TimelineItem =
  /** `spanId` names the screen summary whose window the row started in. */
  | { kind: "activity"; entry: TimelineEntry; spanId?: number }
  | { kind: "screen"; segment: ScreenSegment };

/** Unix seconds where a range starts, matching the backend's range bounds. */
export function rangeStartSeconds(range: ActivityRange, now = new Date()): number {
  const day = range.startsWith("day:") ? parseDayKey(range.slice(4)) : undefined;
  if (day) return Math.floor(day.getTime() / 1000);
  if (range === "today") {
    const midnight = new Date(now);
    midnight.setHours(0, 0, 0, 0);
    return Math.floor(midnight.getTime() / 1000);
  }
  return Math.floor(now.getTime() / 1000) - (range === "7d" ? 7 : 30) * 86_400;
}

/** Whether a screen summary matches the timeline's text filter. */
export function segmentMatches(segment: ScreenSegment, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  return [segment.title, segment.summary, ...segment.apps, ...segment.artifacts, ...segment.actions]
    .join(" ")
    .toLowerCase()
    .includes(needle);
}

/**
 * Places each screen summary as a header over its time span. A summary covers
 * everything read in its window, often several tabs or apps, so it heads the
 * rows that started inside the window instead of claiming any one of them.
 * Summaries sort by the end of their window and rows by their newest event;
 * both lists are expected newest first, and a summary wins a tie.
 */
export function mergeScreenSegments(entries: TimelineEntry[], segments: ScreenSegment[]): TimelineItem[] {
  const ordered = [...segments].sort((a, b) => b.endedAt - a.endedAt || b.startedAt - a.startedAt);
  const items: TimelineItem[] = [];
  let next = 0;
  let header: ScreenSegment | undefined;
  for (const entry of entries) {
    const startedAt = Date.parse(entry.event.startedAt) / 1000;
    while (next < ordered.length && ordered[next].endedAt >= startedAt) {
      header = ordered[next++];
      items.push({ kind: "screen", segment: header });
    }
    const inSpan = header && startedAt >= header.startedAt && startedAt <= header.endedAt;
    items.push(inSpan ? { kind: "activity", entry, spanId: header!.id } : { kind: "activity", entry });
  }
  while (next < ordered.length) items.push({ kind: "screen", segment: ordered[next++] });
  return items;
}

/**
 * The first items up to `activityCount` activity rows. Summaries after the
 * last shown row are included only once every row is shown, so a summary is
 * never cut off from the rows it covers by "Show more".
 */
export function takeActivityRows(items: TimelineItem[], activityCount: number): TimelineItem[] {
  let seen = 0;
  let end = 0;
  for (let index = 0; index < items.length; index += 1) {
    if (items[index].kind !== "activity") continue;
    if (seen === activityCount) return items.slice(0, end);
    seen += 1;
    end = index + 1;
  }
  return items;
}

/**
 * Milliseconds of an ISO timestamp from a link, or undefined when it isn't one
 * or its local day hasn't come yet. A date alone is rejected: it names no moment.
 */
export function linkedMoment(at: string | undefined, now = new Date()): number | undefined {
  // An unencoded "+09:00" arrives as " 09:00".
  const value = at?.trim().replace(" ", "+");
  if (!value || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}/.test(value)) return undefined;
  const moment = Date.parse(value);
  if (Number.isNaN(moment) || dayKey(new Date(moment)) > dayKey(now)) return undefined;
  return moment;
}

/**
 * Index of the row nearest a moment, or -1 without rows. A row covers its first
 * event's start to its newest event's end; of several covering the moment, the
 * one that started last wins.
 */
export function nearestEntryIndex(entries: TimelineEntry[], moment: number): number {
  let best = -1;
  let bestDistance = Infinity;
  entries.forEach(({ event, firstStartedAt }, index) => {
    const end = Date.parse(event.startedAt) + event.durationSeconds * 1000;
    const distance = Math.max(Date.parse(firstStartedAt) - moment, moment - end, 0);
    if (distance < bestDistance) {
      best = index;
      bestDistance = distance;
    }
  });
  return best;
}

/** `YYYY-MM-DD` for a local date. */
export function dayKey(date: Date): string {
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/** Local midnight of a `YYYY-MM-DD` key, or undefined when it isn't a real date. */
export function parseDayKey(key: string): Date | undefined {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(key);
  if (!match) return undefined;
  const date = new Date(Number(match[1]), Number(match[2]) - 1, Number(match[3]));
  return dayKey(date) === key ? date : undefined;
}
