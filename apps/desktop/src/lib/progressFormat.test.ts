import { describe, expect, it } from "vitest";
import type { DeliverableRow, ProgressCoverage, ProgressFact, ProgressPeriod, ReviewCandidate, TimeBlock } from "../types";
import {
  activities, comparedWith, comparisonShown, dayLabel, deliverableSegments, differenceLabel, dueLabel, gapNotes, modeOptions, outcomesOf, periodDates, previousDates, readableDuration,
  reviewConsequence, segmentsText, shownMode, wordKey, workFact, workTypeSegments,
} from "./progressFormat";

const at = (month: number, day: number, hour = 0) => Math.floor(new Date(2026, month - 1, day, hour).getTime() / 1000);
const period: ProgressPeriod = { range: "7d", start: at(12, 21), end: at(12, 27, 15), previousStart: at(12, 14), previousEnd: at(12, 20, 15) };
const coverage: ProgressCoverage = {
  recordedSince: at(11, 1), collectionEnabled: true, pausedSeconds: 0, previousPausedSeconds: 0, emptyDays: [], comparison: "full", comparisonNote: null, titlesMissing: false, untitledBrowsers: [],
};
const deliverable = (id: string | null, name: string, seconds: number): DeliverableRow => ({ id, name, seconds, previousSeconds: 0, renamed: false, why: [], apps: [], versions: 0, lastAt: null, change: null, openIssue: null });

describe("durations", () => {
  it("reads as hours and minutes, rounded only for display", () => {
    expect([0, 59, 60, 45 * 60, 3_600, 6_600, 7_200].map(readableDuration)).toEqual(["0m", "under 1m", "1m", "45m", "1h", "1h 50m", "2h"]);
    // Rounding up to a full hour must not read "60m" or "1h 60m".
    expect(readableDuration(3_599)).toBe("1h");
    expect(readableDuration(7_199)).toBe("2h");
  });

  it("states a difference as more or less, and ignores one under a minute", () => {
    expect(differenceLabel(7_200, 3_600)).toBe("1h more");
    expect(differenceLabel(0, 2_700)).toBe("45m less");
    expect(differenceLabel(3_630, 3_600)).toBe("about the same");
    expect(comparedWith(7_200, 3_600, "Dec 14")).toBe("1h more than Dec 14");
    expect(comparedWith(3_600, 3_600, "Dec 14")).toBe("about the same as Dec 14");
  });
});

describe("dates", () => {
  it("names both periods exactly", () => {
    expect(periodDates(period)).toMatch(/21.*27/);
    expect(previousDates(period)).toMatch(/14.*20/);
  });

  it("goes by calendar day, not by 24 hours", () => {
    const now = new Date(2026, 11, 27, 0, 30);
    expect(dayLabel(at(12, 27), now)).toBe("today");
    expect(dayLabel(at(12, 26, 23), now)).toBe("yesterday");
    expect(dayLabel(at(12, 25, 23), now)).toMatch(/25/);
  });

  it("keeps a task list's date as written, whatever the time zone", () => {
    expect(dueLabel("2026-12-31")).toMatch(/31/);
    expect(dueLabel("2026-01-01")).toMatch(/\b1\b/);
  });

  it("names the comparison after the range, and offers none where nothing earlier is kept", () => {
    expect((["today", "7d"] as const).map((range) => modeOptions(range)[2].label)).toEqual(["Today vs yesterday", "Week over week"]);
    expect(modeOptions("30d").map((item) => item.value)).toEqual(["workType", "deliverable"]);
    expect((["today", "7d", "30d"] as const).map((range) => shownMode("compare", range))).toEqual(["compare", "compare", "workType"]);
    expect(shownMode("deliverable", "30d")).toBe("deliverable");
  });
});

describe("coverage", () => {
  it("shows a difference only for a full comparison", () => {
    expect(comparisonShown(coverage)).toBe(true);
    expect(comparisonShown({ ...coverage, comparison: "partial" })).toBe(false);
    expect(comparisonShown({ ...coverage, comparison: "unavailable" })).toBe(false);
  });

  it("lists what is missing, and nothing when nothing is", () => {
    expect(gapNotes(coverage, period)).toEqual([]);
    const notes = gapNotes({ ...coverage, recordedSince: at(12, 23), pausedSeconds: 2_700, emptyDays: [at(12, 24), at(12, 25)] }, period);
    expect(notes).toHaveLength(3);
    expect(notes[0]).toMatch(/earliest activity Memoprism has is from .*23/);
    expect(notes[1]).toBe("Capture was paused for 45m.");
    expect(notes[2]).toMatch(/^Nothing was recorded on .*24 and .*25\.$/);
    expect(gapNotes({ ...coverage, emptyDays: [1, 2, 3, 4, 5].map((day) => at(12, day)) }, period)).toEqual(["Nothing was recorded on 5 earlier days."]);
    const comparisonNote = "Recording began on Dec 12, so there is no earlier range to compare with.";
    expect(gapNotes({ ...coverage, recordedSince: at(12, 23), comparison: "unavailable", comparisonNote }, period)).toEqual([]);
  });
});

describe("bars", () => {
  it("keeps work types in one order and leaves out those without time", () => {
    const segments = workTypeSegments({ workTypes: [
      { workType: "research", seconds: 1_800, previousSeconds: 0 }, { workType: "writing", seconds: 0, previousSeconds: 600 }, { workType: "design", seconds: 3_600, previousSeconds: 0 },
    ] });
    expect(segments.map((item) => item.tone)).toEqual(["design", "research"]);
    expect(segmentsText(segments)).toBe("Design 1h, Research 30m");
    expect(segmentsText([])).toBe("No recorded time");
  });

  it("colors deliverables by rank, and work outside them neutrally", () => {
    const segments = deliverableSegments({ deliverables: [deliverable("a", "Collector", 3_600), deliverable("b", "Site", 0), deliverable("c", "Docs", 60), deliverable(null, "Other project work", 600)] });
    expect(segments.map((item) => [item.label, item.tone])).toEqual([["Collector", "rank-1"], ["Docs", "rank-3"], ["Other project work", "unclassified"]]);
  });
});

describe("the work behind a work type", () => {
  const block = (id: number, title: string | null, start: number, minutes: number, more: Partial<TimeBlock> = {}): TimeBlock => ({
    id: `b${id}`, eventIds: [id], start, end: start + minutes * 60, seconds: minutes * 60, title, app: "Code", workType: "development", deliverableId: null, deliverableName: null, corrected: false, ...more,
  });

  it("lists each window once with all its time, longest first", () => {
    const blocks = [
      block(1, "● collector.rs", at(12, 26, 9), 20), block(2, "(3) Inbox", at(12, 26, 8), 25, { app: "Mail" }), block(3, "collector.rs", at(12, 22, 9), 40, { corrected: true }),
      block(4, "collector.rs", at(12, 24, 9), 5, { deliverableId: "d", deliverableName: "Collector" }), block(5, "collector.rs", at(12, 23, 9), 4, { app: "Cursor" }), block(6, null, at(12, 23, 7), 3),
    ];
    const found = activities(blocks);
    expect(found.map(({ block: { title, app, seconds }, sessions }) => [title, app, seconds / 60, sessions])).toEqual([
      ["collector.rs", "Code", 60, 2], ["Inbox", "Mail", 25, 1], ["collector.rs", "Code", 5, 1], ["collector.rs", "Cursor", 4, 1], [null, "Code", 3, 1],
    ]);
    // The latest sitting is the one opened; a correction names all of them.
    expect(found[0]).toMatchObject({ from: at(12, 22, 9), block: { start: at(12, 26, 9), eventIds: [1, 3], corrected: true } });
    expect(found.reduce((sum, item) => sum + item.block.seconds, 0)).toBe(blocks.reduce((sum, item) => sum + item.seconds, 0));
    expect(blocks[0].eventIds).toEqual([1]);
  });

  it("keeps titles that differ only in a number apart", () => {
    expect(activities([block(1, "Fix login (#84)", at(12, 26, 9), 5), block(2, "Fix login (#85)", at(12, 26, 10), 5)])).toHaveLength(2);
  });

  it("puts an outcome with the work it is based on, commits with development, and guesses nothing", () => {
    const fact = (text: string, moments: number[], source: ProgressFact["source"] = "user_confirmed"): ProgressFact => ({ text, source, sourceLabel: "", at: 0, evidence: moments.map((moment) => ({ label: "", at: moment })) });
    // A glance at the mail inside a longer sitting in Figma.
    const blocks = [block(1, "Pricing", at(12, 26, 9), 60, { workType: "design" }), block(2, "Inbox", at(12, 26, 9) + 600, 1, { workType: "communication" })];
    const outcomes = [fact("Pricing finished", [at(12, 26, 9)]), fact("Reply sent", [at(12, 26, 9) + 610]), fact("Committed", [], "external"), fact("No evidence", []), fact("Earlier", [at(12, 1)])];
    const of = (type: Parameters<typeof outcomesOf>[0]) => outcomesOf(type, outcomes, blocks).map((item) => item.text);
    expect(of("design")).toEqual(["Pricing finished"]);
    expect(of("communication")).toEqual(["Reply sent"]);
    expect(of("development")).toEqual(["Committed"]);
    expect(of("unclassified")).toEqual([]);
  });
});

describe("what the work was", () => {
  const facts = (apps: string[], versions: number, name = "Pricing") => workFact({ deliverables: [{ ...deliverable("d", name, 5_400), apps, versions }] });

  it("names the largest deliverable with its versions and apps, and leaves out what isn't known", () => {
    expect(facts(["Figma"], 2)).toBe("Pricing · 1h 30m across two Figma versions");
    expect(facts(["Figma", "Keynote"], 12)).toBe("Pricing · 1h 30m across 12 versions");
    expect(facts([], 3)).toBe("Pricing · 1h 30m across three versions");
    expect(facts(["Figma", "Keynote", "Preview"], 1)).toBe("Pricing · 1h 30m in Figma and Keynote");
    expect(facts([], 0, "料金ページ")).toBe("料金ページ · 1h 30m");
  });

  it("says nothing when only unnamed work was recorded", () => {
    expect(workFact({ deliverables: [deliverable(null, "Other project work", 600), deliverable("d", "Pricing", 0)] })).toBeUndefined();
  });

  it("matches the same words whatever their case, width and closing mark", () => {
    expect(wordKey("Ask for the  logo.")).toBe(wordKey("ask for the logo"));
    expect(wordKey("ＡＢＣ社に送る。")).toBe(wordKey("abc社に送る"));
    expect(wordKey("Send invoice 1")).not.toBe(wordKey("Send invoice 2"));
  });

  it("tells what a Yes changes", () => {
    const review: ReviewCandidate = { id: "r", projectId: "p", kind: "finished", question: "?", text: "Draft finished", why: "", source: "observed", at: 1, evidence: [], closes: [{ id: "a", text: "Write draft", sameTask: true }, { id: "b", text: "Approval", sameTask: false }] };
    expect(reviewConsequence(review)).toBe("Yes adds “Draft finished” to confirmed progress and marks “Write draft” as done.");
    expect(reviewConsequence({ ...review, kind: "recheck" })).toBe("Yes keeps “Draft finished” in confirmed progress.");
  });
});
