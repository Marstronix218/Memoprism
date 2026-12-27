import { describe, expect, it } from "vitest";
import {
  DEFAULT_CONFIG,
  effectiveCollectionEnabled,
  effectiveExcludedDomains,
  isExcludedUrl
} from "../shared/config";
import type { NativeResponse } from "../shared/types";
import { configWithDesktopPolicy } from "./transport";

function status(response: Partial<NativeResponse>): NativeResponse {
  return {
    protocolVersion: 1,
    requestId: "request",
    ok: true,
    ...response
  };
}

describe("desktop privacy policy sync", () => {
  it("keeps the desktop site list beside the local one and merges them", () => {
    const config = {
      ...DEFAULT_CONFIG,
      collectionEnabled: true,
      browserProfileId: "Default",
      excludedDomains: ["local.example"]
    };

    const next = configWithDesktopPolicy(
      config,
      status({ excludedDomains: [" Private.Example ", "private.example"] })
    );

    expect(next.excludedDomains).toEqual(["local.example"]);
    expect(next.desktopExcludedDomains).toEqual(["private.example"]);
    expect(effectiveExcludedDomains(next)).toEqual([
      "local.example",
      "private.example"
    ]);
    expect(isExcludedUrl("https://www.private.example/x", effectiveExcludedDomains(next))).toBe(true);
    expect(isExcludedUrl("https://local.example/", effectiveExcludedDomains(next))).toBe(true);
    expect(isExcludedUrl("https://other.example/", effectiveExcludedDomains(next))).toBe(false);
  });

  it("replaces the desktop list when the Mac app removes a site", () => {
    const config = {
      ...DEFAULT_CONFIG,
      desktopExcludedDomains: ["old.example", "kept.example"]
    };
    expect(
      configWithDesktopPolicy(config, status({ excludedDomains: ["kept.example"] }))
        .desktopExcludedDomains
    ).toEqual(["kept.example"]);
  });

  it("preserves the last known policy for older desktop responses", () => {
    const config = {
      ...DEFAULT_CONFIG,
      collectionEnabled: true,
      excludedDomains: ["local.example"],
      desktopExcludedDomains: ["desk.example"],
      desktopCollectionAllowed: false
    };

    const next = configWithDesktopPolicy(config, status({}));
    expect(next.excludedDomains).toEqual(["local.example"]);
    expect(next.desktopExcludedDomains).toEqual(["desk.example"]);
    expect(next.desktopCollectionAllowed).toBe(false);
  });

  it("stops tracking during a desktop pause and resumes with the Mac app", () => {
    const enabled = {
      ...DEFAULT_CONFIG,
      collectionEnabled: true,
      browserProfileId: "Default"
    };

    const paused = configWithDesktopPolicy(
      enabled,
      status({ collectionEnabled: false, captureState: "paused", pausedUntil: 1_900_000_000 })
    );
    expect(effectiveCollectionEnabled(paused)).toBe(false);
    // The user's own switch is untouched, so capture resumes with the app.
    expect(paused.collectionEnabled).toBe(true);

    const resumed = configWithDesktopPolicy(
      paused,
      status({ collectionEnabled: true, captureState: "capturing" })
    );
    expect(effectiveCollectionEnabled(resumed)).toBe(true);
  });

  it("treats an excluded time window like a pause", () => {
    const enabled = {
      ...DEFAULT_CONFIG,
      collectionEnabled: true,
      browserProfileId: "Default"
    };
    const inWindow = configWithDesktopPolicy(
      enabled,
      status({ collectionEnabled: false, captureState: "capturing", inExcludedWindow: true })
    );
    expect(effectiveCollectionEnabled(inWindow)).toBe(false);
  });

  it("never remotely enables a local pause", () => {
    const locallyPaused = {
      ...DEFAULT_CONFIG,
      collectionEnabled: false,
      browserProfileId: "Default"
    };
    const next = configWithDesktopPolicy(
      locallyPaused,
      status({ collectionEnabled: true })
    );
    expect(next.collectionEnabled).toBe(false);
    expect(effectiveCollectionEnabled(next)).toBe(false);
  });
});
