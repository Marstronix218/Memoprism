import { describe, expect, it } from "vitest";
import { screenContextStatus } from "./ScreenContext";
import type { ScreenContextData } from "../types";

const base: ScreenContextData = {
  enabled: true,
  accessibilityTrusted: true,
  modelReady: true,
  pendingSnapshots: 1,
  nextSummaryAt: null,
  segments: [],
};

describe("screenContextStatus", () => {
  it("uses the singular for one reading and says when the next summary is due", () => {
    const status = screenContextStatus({ ...base, nextSummaryAt: 2_000 }, 1_000);
    expect(status).toMatch(/^1 reading waiting · next summary around /);
  });

  it("pluralizes and says a due window is summarized within a minute", () => {
    expect(screenContextStatus({ ...base, pendingSnapshots: 3, nextSummaryAt: 900 }, 1_000)).toBe(
      "3 readings waiting · next summary within a minute",
    );
  });

  it("explains a missing model or permission instead of a time", () => {
    expect(screenContextStatus({ ...base, modelReady: false })).toBe(
      "1 reading waiting · summaries start once the local model is ready",
    );
    expect(screenContextStatus({ ...base, accessibilityTrusted: false })).toBe("Accessibility permission needed");
    expect(screenContextStatus({ ...base, pendingSnapshots: 0 })).toBe("Reading the focused window · nothing waiting yet");
    expect(screenContextStatus({ ...base, pendingSnapshots: 0, allDisplays: true })).toBe("Reading the focused window and other displays · nothing waiting yet");
  });
});
