import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "./api";
import { onResourceCacheClear } from "../hooks/useResource";
import { withdraws } from "./privacyEvents";

describe("browser preview API", () => {
  beforeEach(() => {
    delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  });
  it("returns dashboard preview data for the requested range", async () => {
    const dashboard = await api.dashboard("30d");

    expect(dashboard.range).toBe("30d");
  });

  it("returns independent preview objects across dashboard requests", async () => {
    const first = await api.dashboard("today");
    first.appUsage[0].name = "Changed by test";

    const second = await api.dashboard("today");

    expect(second.appUsage[0].name).toBe("Chrome");
  });

  it("reflects the requested collection state in its preview response", async () => {
    const settings = await api.setCollectionEnabled(false);

    expect(settings.collectionStatus.enabled).toBe(false);
  });

  it("does not synthesize remote favicon requests in browser preview", async () => {
    await expect(api.activityIcon("Chrome", "https://private.example/account")).resolves.toBeNull();
  });

  it("opens resources in a protected browser-preview tab", async () => {
    const openedWindow = { opener: window };
    const open = vi.spyOn(window, "open").mockReturnValue(openedWindow as unknown as Window);

    await api.openResource("https://example.com/work");

    expect(open).toHaveBeenCalledWith("https://example.com/work", "_blank");
    expect(openedWindow.opener).toBeNull();
  });

  it("rejects when the browser blocks a resource tab", async () => {
    vi.spyOn(window, "open").mockReturnValue(null);

    await expect(api.openResource("https://example.com/work")).rejects.toThrow(
      "The browser blocked the new tab.",
    );
  });

  it("returns a clearly disclosed preview response for chat", async () => {
    const response = await api.chat([
      {
        id: "message-1",
        role: "user",
        content: "What am I working on?",
        createdAt: "2026-07-27T17:04:00.000Z",
      },
    ]);

    expect(response.message).toMatchObject({
      role: "assistant",
      content: expect.stringContaining("browser preview mode"),
    });
    expect(response.retrievedMemories).not.toHaveLength(0);
  });

  it("scopes preview work search to a known project", async () => {
    const scoped = await api.searchWork("collector", "memoprism-implementation");
    expect(scoped.project).toBe("Memoprism implementation");
    const unknown = await api.searchWork("collector", "Nope");
    expect(unknown.hits).toHaveLength(0);
    expect((await api.searchWork("collector")).project).toBeUndefined();
  });

  it("returns a labelled project understanding and brief in preview", async () => {
    const understanding = await api.projectUnderstanding("Memoprism implementation");
    expect(understanding?.project.id).toBe("memoprism-implementation");
    expect(understanding?.decisions[0].provenance).toBe("agent_reported");
    expect(await api.projectUnderstanding("Unknown project")).toBeNull();

    const brief = await api.projectBrief("memoprism-implementation", ["project", "outstanding"]);
    expect(brief?.markdown).toContain("## Pending work");
    expect(brief?.markdown).not.toContain("## Decisions");
    expect(brief?.sections.find((section) => section.id === "decisions")).toMatchObject({ available: true, included: false });
    expect(brief?.markdown).not.toMatch(/\/Users\/|\?\w+=/);
  });

  it("clears cached answers after forgetting or disputing memory, not after confirming", async () => {
    const reasons: (string | undefined)[] = [];
    const stop = onResourceCacheClear((command) => reasons.push(command));
    await api.projectMemoryAction("mem-blocker", "confirm");
    expect(reasons).not.toContain("forget_project_memory");
    await api.projectMemoryAction("mem-blocker", "forget");
    expect(reasons).toContain("forget_project_memory");
    reasons.length = 0;
    await api.projectMemoryAction("mem-decision", "dispute");
    expect(reasons).toContain("forget_project_memory");
    stop();
  });

  it("announces what takes something out before the app has done it, and again after, also when it fails", async () => {
    Object.assign(window, { __TAURI_INTERNALS__: { invoke: vi.fn().mockRejectedValue("Busy") } });
    const seen: [string | undefined, boolean][] = [];
    const stop = onResourceCacheClear((command, landed) => seen.push([command, landed]));
    await expect(api.projectMemoryAction("mem-blocker", "forget")).rejects.toBe("Busy");
    expect(seen.filter(([command]) => withdraws(command))).toEqual([["forget_project_memory", false], ["forget_project_memory", true]]);
    seen.length = 0;
    await expect(api.projectMemoryAction("mem-blocker", "resolve")).rejects.toBe("Busy");
    expect(seen.some(([command]) => withdraws(command))).toBe(false);
    stop();
  });

  it("asks for a review question, and hides one, without clearing anything", async () => {
    const seen: unknown[] = [];
    const stop = onResourceCacheClear((command) => seen.push(command));
    const { reviewId } = await api.offerProgressReview();
    expect(reviewId).toBeTruthy();
    await api.hideProgressReview(reviewId!);
    expect((await api.offerProgressReview()).reviewId).not.toBe(reviewId);
    expect(seen).toEqual([]);
    stop();
  });

  it.each(["save_settings", "purge_excluded_data", "remove_project_tasks", "import_project_tasks", "remove_project_association", "reassign_work_session", "merge_projects", "set_project_status", "review_goal", undefined, "a_command_added_later"])("takes %s for a change that may take something out", (command) => {
    expect(withdraws(command)).toBe(true);
  });

  it("previews memory actions, memory lists and agent reports", async () => {
    const confirmed = await api.projectMemoryAction("mem-blocker", "confirm");
    expect(confirmed).toMatchObject({ provenance: "user_confirmed", status: "open" });
    expect(await api.projectMemoryAction("mem-blocker", "forget")).toBeNull();
    const added = await api.addProjectMemory("Memoprism implementation", "decision", "Keep collection local");
    expect(added).toMatchObject({ kind: "decision", status: "current", provenance: "user_confirmed" });
    const memory = await api.projectMemory("memoprism-implementation");
    expect(memory).toHaveLength(1);
    expect(memory[0].items.some((item) => item.status === "superseded")).toBe(true);
    expect((await api.agentReports())[0].clientName).toBe("Claude Code");
    await expect(api.deleteAgentReport("report-preview-1")).resolves.toBe(true);
  });

  it("keeps facts in the preview and clears cached answers after one is removed", async () => {
    const reasons: (string | undefined)[] = [];
    const stop = onResourceCacheClear((command) => reasons.push(command));
    const approved = await api.personalFactAction("fact-tokyo", "approve");
    expect(approved.confirmed.map((fact) => fact.id)).toContain("fact-tokyo");
    expect(reasons).toContain("personal_fact_action");
    expect(reasons).not.toContain("forget_personal_fact");
    for (const [id, action] of [["fact-guitar", "reject"], ["fact-tokyo", "delete"], ["fact-marathon", "no_longer_true"]] as const) {
      reasons.length = 0;
      await api.personalFactAction(id, action);
      expect(reasons).toContain("forget_personal_fact");
    }
    const facts = await api.personalFacts();
    expect(facts.counts).toEqual({ approvedUnchanged: 2, approvedEdited: 1, rejected: 3 });
    expect([...facts.suggested, ...facts.needsReview]).toHaveLength(0);
    stop();
  });

  it("clears cached answers when a decision is added or changed", async () => {
    const reasons: (string | undefined)[] = [];
    const stop = onResourceCacheClear((command) => reasons.push(command));
    const added = await api.addPersonalDecision("Bill by the project", { reason: " ", ruledOut: "Hourly billing" });
    expect(added.confirmed[0]).toMatchObject({ text: "Bill by the project", category: "decision", reason: null, ruledOut: "Hourly billing" });
    expect(reasons).toContain("add_personal_decision");
    expect(reasons).not.toContain("forget_personal_fact");
    const changed = await api.personalFactAction(added.confirmed[0].id, "change", "Bill by the week", { reason: "", ruledOut: "" });
    expect(changed.confirmed[0]).toMatchObject({ text: "Bill by the week", ruledOut: null, shared: true });
    expect(changed.earlier[0]).toMatchObject({ text: "Bill by the project", status: "replaced", shared: false });
    // An answer already shown may rest on the old decision.
    expect(reasons).toContain("forget_personal_fact");
    stop();
  });

  it("moves a confirmed inference out of the preview profile and into facts", async () => {
    const profile = await api.confirmProfileItem("skill-ts");
    expect(profile.sections.flatMap((section) => section.items).some((item) => item.id === "skill-ts")).toBe(false);
    expect((await api.personalFacts()).confirmed[0]).toMatchObject({ text: "TypeScript & React", category: "skill" });
    await expect(api.confirmProfileItem("skill-ts")).rejects.toThrow();
  });
});
