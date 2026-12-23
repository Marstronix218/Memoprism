import { describe, expect, it } from "vitest";
import { detectBrowser, profileBrowser, profileMismatch } from "./browser";

const CHROME_UA =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const FIREFOX_UA =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:146.0) Gecko/20100101 Firefox/146.0";

describe("detectBrowser", () => {
  it("recognises Chrome, Brave and Edge", () => {
    expect(detectBrowser({ userAgent: CHROME_UA, userAgentData: { brands: [{ brand: "Google Chrome" }] } })).toBe("chrome");
    // Brave keeps Chrome's user agent but exposes navigator.brave.
    expect(detectBrowser({ userAgent: CHROME_UA, brave: {} })).toBe("brave");
    expect(detectBrowser({ userAgent: CHROME_UA, userAgentData: { brands: [{ brand: "Brave" }] } })).toBe("brave");
    expect(detectBrowser({ userAgent: `${CHROME_UA} Edg/131.0.0.0` })).toBe("edge");
    expect(detectBrowser({ userAgent: CHROME_UA, userAgentData: { brands: [{ brand: "Microsoft Edge" }] } })).toBe("edge");
  });

  it("recognises Firefox by its user agent or its extension API", () => {
    expect(detectBrowser({ userAgent: FIREFOX_UA })).toBe("firefox");
    // Firefox-only API, also present when the user agent is overridden.
    expect(detectBrowser({ userAgent: CHROME_UA }, { runtime: { getBrowserInfo: () => undefined } })).toBe("firefox");
    expect(detectBrowser(undefined as never, { runtime: { getBrowserInfo: () => undefined } })).toBe("firefox");
  });

  it("does not mistake Chromium browsers for Firefox", () => {
    // Chromium 148+ exposes a `browser` namespace without getBrowserInfo.
    const chromiumBrowser = { runtime: {} };
    expect(detectBrowser({ userAgent: CHROME_UA }, chromiumBrowser)).toBe("chrome");
    expect(detectBrowser({ userAgent: CHROME_UA, brave: {} }, chromiumBrowser)).toBe("brave");
    expect(detectBrowser({ userAgent: `${CHROME_UA} Edg/131.0.0.0` }, chromiumBrowser)).toBe("edge");
    expect(detectBrowser({ userAgent: CHROME_UA }, undefined)).toBe("chrome");
  });
});

describe("profile IDs", () => {
  it("maps Hushprism profile IDs to their browser", () => {
    expect(profileBrowser("Default")).toBe("chrome");
    expect(profileBrowser("Profile 2")).toBe("chrome");
    expect(profileBrowser("brave:Default")).toBe("brave");
    expect(profileBrowser("edge:Profile 1")).toBe("edge");
    expect(profileBrowser("arc:Default")).toBe("arc");
    expect(profileBrowser("toString:Default")).toBe("chrome");
    expect(profileBrowser("firefox:abcd1234.default-release")).toBe("firefox");
    expect(profileBrowser("safari:Default")).toBe("safari");
  });

  it("refuses a profile from another browser", () => {
    expect(profileMismatch("brave:Default", "brave")).toBeNull();
    expect(profileMismatch("Default", "chrome")).toBeNull();
    expect(profileMismatch("", "edge")).toBeNull();
    expect(profileMismatch("Default", "brave")).toMatch(/belongs to Google Chrome, but this extension is running in Brave Browser/);
    expect(profileMismatch("edge:Default", "chrome")).toMatch(/belongs to Microsoft Edge/);
    expect(profileMismatch("arc:Default", "edge")).toMatch(/"arc:Default" belongs to Arc/);
  });

  it("accepts Firefox IDs only in Firefox", () => {
    expect(profileMismatch("firefox:abcd1234.default-release", "firefox")).toBeNull();
    expect(profileMismatch("firefox:abcd1234.default-release", "chrome")).toMatch(/belongs to Firefox, but this extension is running in Google Chrome/);
    expect(profileMismatch("firefox:abcd1234.default-release", "brave")).toMatch(/belongs to Firefox/);
    expect(profileMismatch("firefox:abcd1234.default-release", "edge")).toMatch(/belongs to Firefox/);
    expect(profileMismatch("Default", "firefox")).toMatch(/belongs to Google Chrome, but this extension is running in Firefox. Copy the ID of a Firefox profile/);
    expect(profileMismatch("brave:Default", "firefox")).toMatch(/belongs to Brave Browser/);
    expect(profileMismatch("edge:Default", "firefox")).toMatch(/belongs to Microsoft Edge/);
    expect(profileMismatch("safari:Default", "firefox")).toMatch(/belongs to Safari/);
  });
});
