import { describe, expect, it } from "vitest";
import type { ActivityEvent } from "../types";
import { collapseRepeatedEvents } from "./timeline";
import { commitDetails, contextResource } from "./activityDetails";

const commit = (id: string, subject: string, windowTitle: string): ActivityEvent => ({
  id,
  appName: "Visual Studio Code",
  windowTitle,
  pageTitle: subject,
  startedAt: "2026-12-22T10:00:00Z",
  durationSeconds: 0,
  source: "commit",
});

describe("commitDetails", () => {
  it("reads subject, branch and files from a stored commit", () => {
    const event = commit("1", "Fix login · retry", "hushprism — Fix login · retry · feature/passkeys · src/auth.rs, docs/auth.md");
    expect(commitDetails(event)).toEqual({
      subject: "Fix login · retry",
      branch: "feature/passkeys",
      files: ["src/auth.rs", "docs/auth.md"],
    });
    expect(commitDetails(commit("2", "Init", "hushprism — Init · main"))).toEqual({ subject: "Init", branch: "main", files: [] });
    expect(commitDetails({ ...event, source: "editor" })).toBeUndefined();
    expect(contextResource(event)).toBeUndefined();
  });

  it("keeps each commit as its own timeline row", () => {
    const rows = collapseRepeatedEvents([commit("2", "Same", "hushprism — Same · main"), commit("1", "Same", "hushprism — Same · main")]);
    expect(rows).toHaveLength(2);
  });
});
