import { describe, expect, it } from "vitest";
import type { ActivityEvent, ScreenSegment } from "../types";
import { mergeScreenSegments, rangeStartSeconds, segmentMatches, takeActivityRows, type TimelineEntry } from "./timeline";

const entry = (id: number, startedAt: string, appName = "Code", firstStartedAt = startedAt): TimelineEntry => ({
  event: { id: String(id), startedAt, durationSeconds: 60, appName, source: "collector" } as unknown as ActivityEvent,
  count: 1,
  durationSeconds: 60,
  firstStartedAt,
});

const segment = (id: number, start: string, end: string, extra: Partial<ScreenSegment> = {}): ScreenSegment => ({
  id,
  startedAt: Date.parse(start) / 1000,
  endedAt: Date.parse(end) / 1000,
  apps: ["Notes"],
  title: `Segment ${id}`,
  summary: "Edited the parser",
  artifacts: [],
  actions: [],
  ...extra,
});

const shape = (items: ReturnType<typeof mergeScreenSegments>) =>
  items.map((item) =>
    item.kind === "screen"
      ? `s${item.segment.id}`
      : `a${item.entry.event.id}${item.spanId === undefined ? "" : `@s${item.spanId}`}`,
  );

describe("mergeScreenSegments", () => {
  const entries = [
    entry(4, "2026-12-22T10:25:00Z"),
    entry(3, "2026-12-22T10:15:00Z"),
    entry(2, "2026-12-22T10:05:00Z"),
    entry(1, "2026-12-22T09:30:00Z"),
  ];

  it("heads the rows that started inside each summary's window", () => {
    const segments = [
      segment(1, "2026-12-22T10:00:00Z", "2026-12-22T10:10:00Z"),
      segment(2, "2026-12-22T10:10:00Z", "2026-12-22T10:20:00Z"),
    ];
    expect(shape(mergeScreenSegments(entries, segments))).toEqual(["a4", "s2", "a3@s2", "s1", "a2@s1", "a1"]);
  });

  it("does not claim rows of any app or tab for a summary: every row in the window joins its span", () => {
    const rows = [
      entry(3, "2026-12-22T10:08:00Z", "Google Chrome"),
      entry(2, "2026-12-22T10:04:00Z", "Code"),
      entry(1, "2026-12-22T10:02:00Z", "Google Chrome"),
    ];
    const chrome = segment(1, "2026-12-22T10:00:00Z", "2026-12-22T10:10:00Z", { apps: ["Google Chrome"] });
    expect(shape(mergeScreenSegments(rows, [chrome]))).toEqual(["s1", "a3@s1", "a2@s1", "a1@s1"]);
  });

  it("keeps summaries newer than every row at the top and older ones at the end", () => {
    const segments = [
      segment(1, "2026-12-22T08:00:00Z", "2026-12-22T08:10:00Z"),
      segment(2, "2026-12-22T10:30:00Z", "2026-12-22T10:40:00Z"),
    ];
    expect(shape(mergeScreenSegments(entries, segments))).toEqual(["s2", "a4", "a3", "a2", "a1", "s1"]);
  });

  it("shows summaries when there are no rows", () => {
    expect(shape(mergeScreenSegments([], [segment(1, "2026-12-22T10:00:00Z", "2026-12-22T10:10:00Z")]))).toEqual(["s1"]);
  });
});

describe("takeActivityRows", () => {
  const items = mergeScreenSegments(
    [entry(2, "2026-12-22T10:05:00Z"), entry(1, "2026-12-22T09:30:00Z")],
    [segment(1, "2026-12-22T09:20:00Z", "2026-12-22T09:30:00Z"), segment(2, "2026-12-22T08:00:00Z", "2026-12-22T08:10:00Z")],
  );

  it("stops before the summary that heads the first hidden row", () => {
    expect(shape(takeActivityRows(items, 1))).toEqual(["a2"]);
  });

  it("includes trailing summaries once every row is shown", () => {
    expect(shape(takeActivityRows(items, 2))).toEqual(["a2", "s1", "a1@s1", "s2"]);
  });
});

describe("segmentMatches", () => {
  it("matches title, summary, apps, artifacts and actions", () => {
    const value = segment(1, "2026-12-22T10:00:00Z", "2026-12-22T10:10:00Z", { artifacts: ["parser.rs"], actions: ["Ran tests"] });
    expect(segmentMatches(value, "")).toBe(true);
    expect(segmentMatches(value, "PARSER.RS")).toBe(true);
    expect(segmentMatches(value, "ran tests")).toBe(true);
    expect(segmentMatches(value, "slack")).toBe(false);
  });
});

describe("rangeStartSeconds", () => {
  it("starts today at local midnight and other ranges a fixed span back", () => {
    const now = new Date(2026, 11, 22, 15, 30);
    expect(rangeStartSeconds("today", now)).toBe(new Date(2026, 11, 22).getTime() / 1000);
    expect(rangeStartSeconds("7d", now)).toBe(Math.floor(now.getTime() / 1000) - 7 * 86_400);
  });
});
