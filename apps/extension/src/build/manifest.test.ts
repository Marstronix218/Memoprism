import { describe, expect, it } from "vitest";
import chromiumManifest from "../../public/manifest.json";
import { FIREFOX_EXTENSION_ID, firefoxManifest } from "./manifest";

const chromium: Record<string, unknown> = chromiumManifest;

describe("firefoxManifest", () => {
  const firefox = firefoxManifest(chromium);

  it("runs the background bundle as a module event page", () => {
    expect(firefox.background).toEqual({ scripts: ["background.js"], type: "module" });
  });

  it("pins the add-on ID the Mac app allows and drops Chrome-only keys", () => {
    expect(firefox.browser_specific_settings).toMatchObject({
      gecko: { id: FIREFOX_EXTENSION_ID, strict_min_version: "140.0" }
    });
    expect(firefox).not.toHaveProperty("minimum_chrome_version");
  });

  it("keeps permissions, incognito exclusion and pages from the Chromium manifest", () => {
    for (const key of ["manifest_version", "version", "permissions", "host_permissions", "action", "options_page", "icons"]) {
      expect(firefox[key]).toEqual(chromium[key]);
    }
    expect(firefox.incognito).toBe("not_allowed");
  });

  it("leaves the Chromium manifest untouched", () => {
    expect(chromium.background).toEqual({ service_worker: "background.js", type: "module" });
    expect(chromium).not.toHaveProperty("browser_specific_settings");
  });
});
