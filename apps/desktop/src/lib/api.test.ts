import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "./api";
import { onResourceCacheClear } from "../hooks/useResource";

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
    const scoped = await api.searchWork("collector", "hushprism-implementation");
    expect(scoped.project).toBe("Hushprism implementation");
    const unknown = await api.searchWork("collector", "Nope");
    expect(unknown.hits).toHaveLength(0);
    expect((await api.searchWork("collector")).project).toBeUndefined();
  });

  it("returns a labelled project understanding and brief in preview", async () => {
    const understanding = await api.projectUnderstanding("Hushprism implementation");
    expect(understanding?.project.id).toBe("hushprism-implementation");
    expect(understanding?.decisions[0].provenance).toBe("agent_reported");
    expect(await api.projectUnderstanding("Unknown project")).toBeNull();

    const brief = await api.projectBrief("hushprism-implementation", ["project", "outstanding"]);
    expect(brief?.markdown).toContain("## Open items");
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

  it("previews memory actions, memory lists and agent reports", async () => {
    const confirmed = await api.projectMemoryAction("mem-blocker", "confirm");
    expect(confirmed).toMatchObject({ provenance: "user_confirmed", status: "open" });
    expect(await api.projectMemoryAction("mem-blocker", "forget")).toBeNull();
    const added = await api.addProjectMemory("Hushprism implementation", "decision", "Keep collection local");
    expect(added).toMatchObject({ kind: "decision", status: "current", provenance: "user_confirmed" });
    const memory = await api.projectMemory("hushprism-implementation");
    expect(memory).toHaveLength(1);
    expect(memory[0].items.some((item) => item.status === "superseded")).toBe(true);
    expect((await api.agentReports())[0].clientName).toBe("Claude Code");
    await expect(api.deleteAgentReport("report-preview-1")).resolves.toBe(true);
  });
});
