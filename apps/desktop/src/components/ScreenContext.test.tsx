import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it } from "vitest";
import { SegmentCard, screenContextStatus } from "./ScreenContext";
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

describe("SegmentCard", () => {
  const segment = {
    id: 1,
    startedAt: 1_766_400_000,
    endedAt: 1_766_400_600,
    apps: ["Google Chrome"],
    title: "Reviewed handover docs",
    summary: "Reviewed the handover folder.",
    artifacts: ["Handover sheet"],
    actions: ["Checked the folder structure"],
  };

  function Harness() {
    const [open, setOpen] = useState(false);
    return <SegmentCard segment={segment} open={open} onToggle={() => setOpen((value) => !value)} />;
  }

  it("shows only the title and time until the details are opened", () => {
    render(<Harness />);
    const toggle = screen.getByRole("button", { name: /Reviewed handover docs/ });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText("Reviewed the handover folder.")).not.toBeInTheDocument();

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("Reviewed the handover folder.")).toBeInTheDocument();
    expect(screen.getByText("Checked the folder structure")).toBeInTheDocument();
    expect(screen.getByText("Handover sheet")).toBeInTheDocument();

    fireEvent.click(toggle);
    expect(screen.queryByText("Reviewed the handover folder.")).not.toBeInTheDocument();
  });
});
