import type { ActivityEvent } from "../types";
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
  // Each file save is a discrete signal that the Saved files summary counts.
  if (event.source === "editor") return undefined;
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
