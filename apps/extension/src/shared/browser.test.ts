import { describe, expect, it } from "vitest";
import { detectBrowser, profileBrowser, profileMismatch } from "./browser";

const CHROME_UA =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

describe("detectBrowser", () => {
  it("recognises Chrome, Brave and Edge", () => {
    expect(detectBrowser({ userAgent: CHROME_UA, userAgentData: { brands: [{ brand: "Google Chrome" }] } })).toBe("chrome");
    // Brave keeps Chrome's user agent but exposes navigator.brave.
    expect(detectBrowser({ userAgent: CHROME_UA, brave: {} })).toBe("brave");
    expect(detectBrowser({ userAgent: CHROME_UA, userAgentData: { brands: [{ brand: "Brave" }] } })).toBe("brave");
    expect(detectBrowser({ userAgent: `${CHROME_UA} Edg/131.0.0.0` })).toBe("edge");
    expect(detectBrowser({ userAgent: CHROME_UA, userAgentData: { brands: [{ brand: "Microsoft Edge" }] } })).toBe("edge");
  });
});

describe("profile IDs", () => {
  it("maps Knov profile IDs to their browser", () => {
    expect(profileBrowser("Default")).toBe("chrome");
    expect(profileBrowser("Profile 2")).toBe("chrome");
    expect(profileBrowser("brave:Default")).toBe("brave");
    expect(profileBrowser("edge:Profile 1")).toBe("edge");
    expect(profileBrowser("arc:Default")).toBe("arc");
    expect(profileBrowser("toString:Default")).toBe("chrome");
  });

  it("refuses a profile from another browser", () => {
    expect(profileMismatch("brave:Default", "brave")).toBeNull();
    expect(profileMismatch("Default", "chrome")).toBeNull();
    expect(profileMismatch("", "edge")).toBeNull();
    expect(profileMismatch("Default", "brave")).toMatch(/belongs to Google Chrome, but this extension is running in Brave Browser/);
    expect(profileMismatch("edge:Default", "chrome")).toMatch(/belongs to Microsoft Edge/);
    expect(profileMismatch("arc:Default", "edge")).toMatch(/"arc:Default" belongs to Arc/);
  });
});
