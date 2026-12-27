import { describe, expect, it, vi } from "vitest";
import { describeWindow, isOvernight, minutesToTime, normalizeSiteInput, sameWindow, timeToMinutes } from "./exclusions";

describe("site normalization feedback", () => {
  it("reduces URLs and domains to the stored host", () => {
    expect(normalizeSiteInput(" https://WWW.Example.com/login?x=1 ")).toBe("example.com");
    expect(normalizeSiteInput("example.com.")).toBe("example.com");
    expect(normalizeSiteInput("*.corp.example")).toBe("corp.example");
    expect(normalizeSiteInput("mail.example.com:8443")).toBe("mail.example.com");
    expect(normalizeSiteInput("http://example.com@evil.com/")).toBe("evil.com");
    expect(normalizeSiteInput("bücher.de")).toBe("xn--bcher-kva.de");
    expect(normalizeSiteInput("http://[::1]:8080/")).toBe("::1");
    expect(normalizeSiteInput("::1")).toBe("::1");
    expect(normalizeSiteInput("2001:db8::1")).toBe("2001:db8::1");
  });

  it("rejects empty and non-web input", () => {
    expect(normalizeSiteInput("   ")).toBeNull();
    expect(normalizeSiteInput("ftp://example.com")).toBeNull();
    expect(normalizeSiteInput("exa mple.com")).toBeNull();
    expect(normalizeSiteInput("not a site")).toBeNull();
  });

  it("rejects a host the browser escaped instead of refusing", () => {
    try {
      vi.stubGlobal("URL", function () { return { protocol: "https:", hostname: "not%20a%20site" }; });
      expect(normalizeSiteInput("not a site")).toBeNull();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("time windows", () => {
  it("converts between minutes and clock times", () => {
    expect(minutesToTime(0)).toBe("00:00");
    expect(minutesToTime(22 * 60 + 5)).toBe("22:05");
    expect(timeToMinutes("07:30")).toBe(450);
    expect(timeToMinutes("")).toBeNull();
    expect(timeToMinutes("24:00")).toBeNull();
  });

  it("describes days, ranges and overnight windows", () => {
    expect(describeWindow({ days: [1, 2, 3, 4, 5], startMinute: 22 * 60, endMinute: 7 * 60 })).toBe("Weekdays 22:00–07:00 (overnight)");
    expect(describeWindow({ days: [0, 6], startMinute: 9 * 60, endMinute: 12 * 60 })).toBe("Weekends 09:00–12:00");
    expect(describeWindow({ days: [0, 1, 2, 3, 4, 5, 6], startMinute: 0, endMinute: 60 })).toBe("Every day 00:00–01:00");
    expect(describeWindow({ days: [1, 2, 3, 5], startMinute: 60, endMinute: 120 })).toBe("Mon–Wed, Fri 01:00–02:00");
    expect(isOvernight({ startMinute: 600, endMinute: 600 })).toBe(true);
    expect(sameWindow({ days: [5, 1], startMinute: 1, endMinute: 2 }, { days: [1, 5], startMinute: 1, endMinute: 2 })).toBe(true);
  });
});
