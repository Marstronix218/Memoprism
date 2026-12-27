import { describe, expect, it } from "vitest";
import { domainFromUrl, formatDuration, formatPercentage, formatRelativeTime, formatTime } from "./format";

describe("formatDuration", () => {
  it("formats durations under one hour as whole minutes", () => {
    expect(formatDuration(3_599)).toBe("59m");
  });

  it("never shows a few recorded seconds as no time", () => {
    expect(formatDuration(5)).toBe("<1m");
    expect(formatDuration(59)).toBe("<1m");
    expect(formatDuration(60)).toBe("1m");
    expect(formatDuration(0)).toBe("0m");
  });

  it("formats durations over one hour with zero-padded minutes", () => {
    expect(formatDuration(3_900)).toBe("1h 05m");
  });
});

describe("formatPercentage", () => {
  it("rounds percentages to exactly one decimal place", () => {
    expect(formatPercentage(58.333333333333336)).toBe("58.3%");
    expect(formatPercentage(41.666666666666664)).toBe("41.7%");
    expect(formatPercentage(0)).toBe("0.0%");
  });
});

describe("formatTime", () => {
  it("formats a timestamp with the runtime locale time formatter", () => {
    const timestamp = "2026-07-27T17:04:00.000Z";
    const expected = new Intl.DateTimeFormat(undefined, {
      hour: "numeric",
      minute: "2-digit",
    }).format(new Date(timestamp));

    expect(formatTime(timestamp)).toBe(expected);
  });
});

describe("domainFromUrl", () => {
  it("removes the www prefix from a valid URL hostname", () => {
    expect(domainFromUrl("https://www.example.com/path?q=1")).toBe("example.com");
  });

  it("returns undefined for malformed URLs", () => {
    expect(domainFromUrl("not a URL")).toBeUndefined();
  });

  it("returns undefined when no URL is supplied", () => {
    expect(domainFromUrl()).toBeUndefined();
  });
});

describe("formatRelativeTime", () => {
  it("describes how long ago a time was", () => {
    const now = new Date("2026-12-20T12:00:00.000Z");
    expect(formatRelativeTime("2026-12-20T11:48:00.000Z", now)).toBe("12 minutes ago");
    expect(formatRelativeTime("2026-12-20T10:00:00.000Z", now)).toBe("2 hours ago");
    expect(formatRelativeTime("2026-12-18T12:00:00.000Z", now)).toBe("2 days ago");
  });

  it("never describes a time as in the future", () => {
    const now = new Date("2026-12-20T12:00:00.000Z");
    expect(formatRelativeTime("2026-12-20T12:05:00.000Z", now)).toBe("just now");
    expect(formatRelativeTime("2026-12-20T11:59:50.000Z", now)).toBe("just now");
  });
});
