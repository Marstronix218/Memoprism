import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { api } from "./lib/api";
import { mockProjectUnderstanding } from "./lib/mockData";
import { parseProjectRoute, projectHref } from "./lib/routes";
import type { ProjectRecord } from "./types";

const DAY = 86_400;
const now = () => Math.floor(Date.now() / 1000);

function project(id: string, name: string, overrides: Partial<ProjectRecord> = {}): ProjectRecord {
  return {
    id, name, description: "", status: "active", origin: "user", pinned: false, aliases: [],
    createdAt: now() - 30 * DAY, updatedAt: now() - DAY, ...overrides,
  };
}

async function renderRoute(hash: string) {
  window.location.hash = hash;
  render(<App />);
  await screen.findByText("Memoprism");
}

beforeEach(() => {
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "notInstalled" });
  vi.spyOn(api, "projectBrief").mockResolvedValue(null);
});

describe("project routes", () => {
  it("refreshes activity when the window regains focus, but pauses while another project section is open", async () => {
    const initial = mockProjectUnderstanding("Memoprism implementation")!;
    const load = vi.spyOn(api, "projectUnderstanding").mockResolvedValue(initial);
    await renderRoute("#/projects/prj_memoprism");
    const count = await screen.findByRole("region", { name: "From your activity" });
    await waitFor(() => expect(count).toHaveTextContent("3 sessions"));
    load.mockResolvedValue({ ...initial, basedOn: { ...initial.basedOn, sessions: 4 } });
    fireEvent.focus(window);
    await waitFor(() => expect(count).toHaveTextContent("4 sessions"));
    window.location.hash = "#/projects/prj_memoprism/context";
    await screen.findByRole("region", { name: "About" });
    load.mockClear();
    fireEvent.focus(window);
    expect(load).not.toHaveBeenCalled();
    window.location.hash = "#/projects/prj_memoprism";
    await waitFor(() => expect(load).toHaveBeenCalledWith("prj_memoprism"));
  });

  it("parses a project's overview and its nested sections", () => {
    expect(parseProjectRoute("/projects/prj_a")).toEqual({ projectId: "prj_a", tab: "overview" });
    expect(parseProjectRoute("/projects/prj_a/context")).toEqual({ projectId: "prj_a", tab: "context" });
    expect(parseProjectRoute("/projects/prj_a/history")).toEqual({ projectId: "prj_a", tab: "history" });
    expect(parseProjectRoute("/projects/prj_a/unknown")).toBeUndefined();
    expect(parseProjectRoute("/projects")).toBeUndefined();
    expect(projectHref("prj a/b", "agents")).toBe("#/projects/prj%20a%2Fb/agents");
    expect(parseProjectRoute(projectHref("prj a/b", "agents").slice(1))).toEqual({ projectId: "prj a/b", tab: "agents" });
  });

  it("redirects #/threads to All projects", async () => {
    await renderRoute("#/threads");
    expect(await screen.findByRole("heading", { level: 1, name: "Projects" })).toBeInTheDocument();
    expect(window.location.hash).toBe("#/projects");
  });

  it("opens a project's nested section from its route and keeps unknown routes on Now", async () => {
    await renderRoute("#/projects/prj_memoprism/history");
    expect(await screen.findByRole("heading", { level: 1, name: "Memoprism" })).toBeInTheDocument();
    const tabs = screen.getByRole("navigation", { name: "Project sections" });
    expect(within(tabs).getByRole("link", { name: "History" })).toHaveAttribute("aria-current", "page");
    expect(await screen.findByText(/Memoprism started tracking this project/)).toBeInTheDocument();

    window.location.hash = "#/projects/prj_memoprism/nope";
    expect(await screen.findByRole("heading", { level: 1, name: "Now" })).toBeInTheDocument();
    expect(window.location.hash).toBe("#/dashboard");
  });

  it("shows the Workflows section only with Labs on, or when its own link was opened", async () => {
    await renderRoute("#/projects/prj_memoprism");
    const tabs = await screen.findByRole("navigation", { name: "Project sections" });
    expect(within(tabs).getAllByRole("link").map((link) => link.textContent)).toEqual(["Overview", "About", "History", "AI apps"]);
    window.location.hash = "#/projects/prj_memoprism/workflows";
    expect(await within(tabs).findByRole("link", { name: "Workflows" })).toHaveAttribute("aria-current", "page");
  });

  it("keeps a section's state when switching tabs and back", async () => {
    await renderRoute("#/projects/prj_memoprism/context");
    fireEvent.click(await screen.findByRole("button", { name: "Edit project instructions" }));
    window.location.hash = "#/projects/prj_memoprism";
    expect(await screen.findByRole("region", { name: "Overview" })).toBeVisible();
    window.location.hash = "#/projects/prj_memoprism/context";
    await waitFor(() => expect(screen.getByRole("region", { name: "About" })).toBeVisible());
    expect(within(screen.getByRole("region", { name: "About" })).getByRole("textbox", { name: "Project instructions" })).toBeInTheDocument();
  });

  it("shows a calm message for a project that no longer exists", async () => {
    await renderRoute("#/projects/prj_gone");
    expect(await screen.findByText("This project isn't here")).toBeInTheDocument();
  });
});

describe("sidebar projects", () => {
  it("opens All projects, and lists no projects until asked to", async () => {
    await renderRoute("#/dashboard");
    const nav = screen.getByRole("navigation", { name: "Primary navigation" });
    // Now names the project once the list has loaded, so its absence from the sidebar means something.
    await waitFor(() => expect(document.querySelector('main a[href^="#/projects/"]')).not.toBeNull());
    expect(nav.querySelector('a[href^="#/projects/"]')).toBeNull();
    expect(within(nav).getByRole("button", { name: "Show projects" })).toHaveAttribute("aria-expanded", "false");

    fireEvent.click(within(nav).getByRole("link", { name: "Projects" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Projects" })).toBeInTheDocument();
    expect(within(nav).getByRole("link", { name: "Projects" })).toHaveAttribute("aria-current", "page");
  });

  it("stays highlighted, and leads back to All projects, while a project is open", async () => {
    await renderRoute("#/projects/prj_memoprism");
    const link = within(screen.getByRole("navigation", { name: "Primary navigation" })).getByRole("link", { name: "Projects" });
    expect(link).toHaveAttribute("aria-current", "true");
    fireEvent.click(link);
    expect(await screen.findByRole("heading", { level: 1, name: "Projects" })).toBeInTheDocument();
  });

  const sidebar = () => within(screen.getByRole("navigation", { name: "Primary navigation" }));
  const listed = () => sidebar().getAllByRole("listitem").map((item) => item.textContent);

  it("lists active projects once opened, pinned first and then recent, and says how many it leaves out", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([
      project("p1", "Oldest", { lastActiveAt: now() - 9 * DAY }),
      project("p2", "Newest", { lastActiveAt: now() - 60 }),
      project("p3", "Pinned but quiet", { pinned: true, lastActiveAt: now() - 20 * DAY }),
      ...["Second", "Third", "Fourth", "Fifth"].map((name, index) => project(`n${index}`, name, { lastActiveAt: now() - (index + 1) * DAY })),
      project("p8", "Suggested", { status: "suggested", lastActiveAt: now() }),
      project("p9", "Archived", { status: "archived", lastActiveAt: now() }),
    ]);
    await renderRoute("#/dashboard");
    fireEvent.click(await sidebar().findByRole("button", { name: "Show projects" }));

    expect(listed()).toEqual(["Pinned but quiet", "Newest", "Second", "Third", "Fourth", "Fifth", "1 more"]);
    expect(sidebar().getByRole("link", { name: "1 more in All projects" })).toHaveAttribute("href", "#/projects");
  });

  it("opens a project's page, marks it, and keeps it listed when it is older than the newest few", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue([
      ...["A", "B", "C", "D", "E", "F"].map((name, index) => project(`p${name}`, name, { lastActiveAt: now() - index * 60 })),
      project("pOld", "Old one", { lastActiveAt: now() - 40 * DAY }),
    ]);
    localStorage.setItem("memoprism.sidebar.projects-expanded", "true");
    await renderRoute("#/projects/pOld");
    expect(await sidebar().findByRole("link", { name: "Old one" })).toHaveAttribute("aria-current", "page");
    expect(listed()).toEqual(["A", "B", "C", "D", "E", "Old one", "1 more"]);

    fireEvent.click(sidebar().getByRole("link", { name: "B" }));
    expect(await screen.findByRole("heading", { level: 1, name: "B" })).toBeInTheDocument();
    expect(sidebar().getByRole("link", { name: "B" })).toHaveAttribute("aria-current", "page");
    expect(listed()).toEqual(["A", "B", "C", "D", "E", "F", "1 more"]);
  });

  it("remembers whether the list is open", async () => {
    await renderRoute("#/dashboard");
    fireEvent.click(await sidebar().findByRole("button", { name: "Show projects" }));
    expect(localStorage.getItem("memoprism.sidebar.projects-expanded")).toBe("true");
    fireEvent.click(sidebar().getByRole("button", { name: "Hide projects" }));
    expect(sidebar().queryByRole("listitem")).not.toBeInTheDocument();
    expect(localStorage.getItem("memoprism.sidebar.projects-expanded")).toBe("false");
  });

  it("offers no toggle without an active project", async () => {
    const list = vi.spyOn(api, "listProjects").mockResolvedValue([project("p8", "Suggested", { status: "suggested" })]);
    localStorage.setItem("memoprism.sidebar.projects-expanded", "true");
    await renderRoute("#/dashboard");
    await waitFor(() => expect(list).toHaveBeenCalled());
    await act(async () => {});
    expect(sidebar().queryByRole("button", { name: /projects$/ })).not.toBeInTheDocument();
    expect(sidebar().getByRole("button", { name: "Create project" })).toBeInTheDocument();
  });
});

describe("create project", () => {
  it("requires a name, then creates the project and opens its Overview", async () => {
    const create = vi.spyOn(api, "createProject");
    await renderRoute("#/dashboard");

    fireEvent.click(screen.getByRole("button", { name: "Create project" }));
    const dialog = await screen.findByRole("dialog");
    await waitFor(() => expect(within(dialog).getByRole("textbox", { name: /Project name/ })).toHaveFocus());
    fireEvent.click(within(dialog).getByRole("button", { name: "Create project" }));
    expect(await within(dialog).findByText("Give the project a name.")).toBeInTheDocument();
    expect(within(dialog).getByRole("textbox", { name: /Project name/ })).toHaveFocus();
    expect(create).not.toHaveBeenCalled();

    fireEvent.change(within(dialog).getByRole("textbox", { name: /Project name/ }), { target: { value: "Garden Planner" } });
    fireEvent.change(within(dialog).getByRole("textbox", { name: /What are you working on/ }), { target: { value: "Planting calendar" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Create project" }));

    await waitFor(() => expect(create).toHaveBeenCalledWith("Garden Planner", "Planting calendar"));
    expect(await screen.findByRole("heading", { level: 1, name: "Garden Planner" })).toBeInTheDocument();
    expect(window.location.hash).toMatch(/^#\/projects\/prj_garden_planner/);
  });

  it("shows a backend error inline and keeps the dialog open", async () => {
    await renderRoute("#/dashboard");
    fireEvent.click(screen.getByRole("button", { name: "Create project" }));
    const dialog = await screen.findByRole("dialog");
    fireEvent.change(within(dialog).getByRole("textbox", { name: /Project name/ }), { target: { value: "research copilot" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Create project" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent("already uses that name");
    expect(within(dialog).getByRole("textbox", { name: /Project name/ })).toHaveFocus();
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("is offered in the command menu with each active project", async () => {
    await renderRoute("#/dashboard");
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const palette = await screen.findByRole("dialog", { name: "Command menu" });
    expect(within(palette).getByText("Create project")).toBeInTheDocument();
    expect(await within(palette).findByText("Go to project: Research Copilot")).toBeInTheDocument();
    expect(within(palette).getByText("All projects")).toBeInTheDocument();
    expect(within(palette).queryByText("Go to project: University Research")).not.toBeInTheDocument();
    expect(within(palette).queryByText("Go to project: Thesis Draft 2025")).not.toBeInTheDocument();
  });
});

describe("All projects", () => {
  it("groups pinned, active and suggested projects, and folds archived ones", async () => {
    await renderRoute("#/projects");

    const pinned = (await screen.findByRole("heading", { name: "Pinned" })).closest("section")!;
    expect(within(pinned).getByRole("link", { name: "Memoprism" })).toHaveAttribute("href", "#/projects/prj_memoprism");
    const active = screen.getByRole("heading", { name: "Active" }).closest("section")!;
    expect(within(active).getByRole("link", { name: "Research Copilot" })).toBeInTheDocument();
    expect(await within(active).findByText("Committed “Group papers by topic (#12)”")).toBeInTheDocument();
    const suggested = screen.getByRole("heading", { name: "Suggested" }).closest("section")!;
    expect(within(suggested).getByText(/Seen in 4 work sessions this week/)).toBeInTheDocument();

    expect(screen.queryByText("Thesis Draft 2025")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Archived/ }));
    expect(screen.getByText("Thesis Draft 2025")).toBeInTheDocument();
    // Time outside any project is assigned from the total.
    expect(await screen.findByRole("button", { name: "See and assign" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Unassigned work" })).not.toBeInTheDocument();
  });

  it("adds a suggested project", async () => {
    const accept = vi.spyOn(api, "acceptProjectSuggestion");
    await renderRoute("#/projects");
    const suggested = (await screen.findByRole("heading", { name: "Suggested" })).closest("section")!;
    fireEvent.click(within(suggested).getByRole("button", { name: "Add project" }));

    await waitFor(() => expect(accept).toHaveBeenCalledWith("prj_university"));
    const active = screen.getByRole("heading", { name: "Active" }).closest("section")!;
    expect(await within(active).findByRole("link", { name: "University Research" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Suggested" })).not.toBeInTheDocument();
  });

  it("ignores a suggested project", async () => {
    const ignore = vi.spyOn(api, "ignoreProjectSuggestion");
    await renderRoute("#/projects");
    const suggested = (await screen.findByRole("heading", { name: "Suggested" })).closest("section")!;
    fireEvent.click(within(suggested).getByRole("button", { name: "Ignore" }));

    await waitFor(() => expect(ignore).toHaveBeenCalledWith("prj_university"));
    expect(await screen.findByText(/won't suggest it again/)).toBeInTheDocument();
    expect(screen.queryByText("University Research")).not.toBeInTheDocument();
  });

  it("filters projects by search text", async () => {
    await renderRoute("#/projects");
    await screen.findByRole("heading", { name: "Pinned" });
    fireEvent.change(screen.getByRole("textbox", { name: "Find a project" }), { target: { value: "portfolio" } });
    const main = screen.getByRole("main");
    expect(within(main).getByRole("link", { name: "Portfolio Website" })).toBeInTheDocument();
    expect(within(main).queryByRole("link", { name: "Research Copilot" })).not.toBeInTheDocument();
  });
});

describe("All projects freshness", () => {
  const quiet = () => project("p1", "Atlas");
  const busy = () => project("p1", "Atlas", { lastActiveAt: now() - 60, latestHeadline: "Drafted the launch plan" });
  const card = () => within(screen.getByRole("region", { name: "Active" })).getByRole("listitem");

  it("picks up activity attributed later, and keeps it when a refresh fails", async () => {
    const list = vi.spyOn(api, "listProjects").mockResolvedValue([quiet()]);
    await renderRoute("#/projects");
    await waitFor(() => expect(card()).toHaveTextContent("No activity yet"));
    expect(list).toHaveBeenCalledTimes(1);
    fireEvent.change(screen.getByRole("textbox", { name: "Find a project" }), { target: { value: "atl" } });

    list.mockResolvedValue([busy()]);
    fireEvent.focus(window);
    await waitFor(() => expect(card()).toHaveTextContent("Drafted the launch plan"));
    expect(card()).not.toHaveTextContent("No activity yet");

    list.mockRejectedValue(new Error("database is locked"));
    await act(async () => { fireEvent.focus(window); });
    expect(card()).toHaveTextContent("Drafted the launch plan");
    expect(screen.queryByText("Couldn’t load this")).not.toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Find a project" })).toHaveValue("atl");
  });

  it("reloads when All projects is opened again", async () => {
    const list = vi.spyOn(api, "listProjects").mockResolvedValue([quiet()]);
    await renderRoute("#/projects");
    await waitFor(() => expect(card()).toHaveTextContent("No activity yet"));

    window.location.hash = "#/projects/p1";
    expect(await screen.findByRole("heading", { level: 1, name: "Atlas" })).toBeInTheDocument();
    list.mockResolvedValue([busy()]);
    window.location.hash = "#/projects";

    await waitFor(() => expect(card()).toHaveTextContent("Drafted the launch plan"));
  });

  it("keeps saying a project is gone while the list refreshes", async () => {
    const list = vi.spyOn(api, "listProjects").mockResolvedValue([quiet()]);
    await renderRoute("#/projects/prj_gone");
    expect(await screen.findByText("This project isn't here")).toBeInTheDocument();

    list.mockReturnValue(new Promise(() => {}));
    fireEvent.focus(window);
    expect(list).toHaveBeenCalledTimes(2);
    expect(screen.getByText("This project isn't here")).toBeInTheDocument();
  });
});

describe("suggestion that looks like an active project", () => {
  const list = () => [
    project("p-atlas", "Atlas", { lastActiveAt: now() - 60 }),
    project("p-piece", "Piece.ai", { lastActiveAt: now() - DAY }),
    project("s-piece", "piece", { status: "suggested", suggestionReason: "Seen in 3 sessions", variantOf: { id: "p-piece", name: "Piece.ai" } }),
    project("s-garden", "Garden", { status: "suggested", suggestionReason: "Seen in 2 sessions" }),
  ];
  const draft = async (name: string) =>
    (await within(await screen.findByRole("region", { name: "Suggested" })).findByText(name, { selector: "strong" })).closest("li")!;
  const buttons = (card: HTMLElement) => within(card).getAllByRole("button").map((button) => button.textContent);

  it("offers that merge, and leaves other suggestions as they were", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue(list());
    await renderRoute("#/projects");

    const variant = await draft("piece");
    expect(variant).toHaveTextContent("Looks like the same project as Piece.ai.");
    expect(variant).not.toHaveTextContent("Seen in 3 sessions");
    expect(buttons(variant)).toEqual(["Merge with Piece.ai", "Add project", "Ignore"]);

    const other = await draft("Garden");
    expect(other).toHaveTextContent("Seen in 2 sessions");
    expect(buttons(other)).toEqual(["Add project", "Merge with…", "Ignore"]);
  });

  it("opens the merge dialog on that project and merges only after confirming", async () => {
    vi.spyOn(api, "listProjects").mockResolvedValue(list());
    const preview = vi.spyOn(api, "previewProjectMerge").mockImplementation(async (sourceId, targetId) => ({
      source: list().find((item) => item.id === sourceId)!, target: list().find((item) => item.id === targetId)!,
      sessions: 3, memoryItems: 0, resources: 0, agentReports: 0, names: ["piece"], conflicts: [], agentsGainingAccess: [], agentsLosingAccess: [],
    }));
    const merge = vi.spyOn(api, "mergeProjects").mockResolvedValue(list()[1]);
    await renderRoute("#/projects");

    fireEvent.click(within(await draft("piece")).getByRole("button", { name: "Merge with Piece.ai" }));
    const dialog = await screen.findByRole("dialog", { name: "Merge “piece” into…" });
    const confirm = within(dialog).getByRole("button", { name: "Merge projects" });
    await waitFor(() => expect(confirm).toBeEnabled());
    expect(preview).toHaveBeenCalledWith("s-piece", "p-piece");
    expect(merge).not.toHaveBeenCalled();

    fireEvent.click(confirm);
    await waitFor(() => expect(merge).toHaveBeenCalledWith("s-piece", "p-piece"));
    expect(await screen.findByText("Merged piece into Piece.ai.")).toBeInTheDocument();
  });
});

describe("All projects search", () => {
  it("tells no matching archived project from an empty archive", async () => {
    await renderRoute("#/projects");
    await screen.findByRole("heading", { name: "Pinned" });
    fireEvent.change(screen.getByRole("textbox", { name: "Find a project" }), { target: { value: "portfolio" } });
    fireEvent.click(screen.getByRole("radio", { name: /Archived/ }));
    expect(await screen.findByText("No archived project matches.")).toBeInTheDocument();
    expect(screen.queryByText("Nothing archived.")).not.toBeInTheDocument();
  });
});

describe("project history", () => {
  it("does not repeat what a title already says", async () => {
    const entry = { at: now() - 60, projectId: "prj_memoprism" };
    vi.spyOn(api, "projectHistory").mockResolvedValue([
        { ...entry, id: "h1", kind: "renamed", title: "Renamed to Memoprism" },
        { ...entry, id: "h2", kind: "merged", title: "Merged Recall into this project" },
        { ...entry, id: "h3", kind: "decision", title: "Use Tauri capabilities" },
    ] as unknown as Awaited<ReturnType<typeof api.projectHistory>>);
    await renderRoute("#/projects/prj_memoprism/history");
    const text = async (title: string) => (await screen.findByText((_, node) => node?.tagName === "P" && Boolean(node.textContent?.endsWith(title)))).textContent;
    expect(await text("Renamed to Memoprism")).toBe("Renamed to Memoprism");
    expect(await text("Merged Recall into this project")).toBe("Merged Recall into this project");
    expect(await text("Use Tauri capabilities")).toBe("Decision Use Tauri capabilities");
  });
});

describe("project overview", () => {
  const hrefAt = (seconds: number) => `#/activity?at=${encodeURIComponent(new Date(seconds * 1000).toISOString())}`;

  it("keeps the actions above what loads", async () => {
    vi.spyOn(api, "projectUnderstanding").mockReturnValue(new Promise(() => undefined));
    await renderRoute("#/projects/prj_memoprism");
    const button = await screen.findByRole("button", { name: "Prepare an AI brief" });
    const heading = screen.getByRole("heading", { level: 2, name: "Where you left off" });
    expect(heading.compareDocumentPosition(button) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(button.compareDocumentPosition(screen.getByText(/Reading this project/)) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("links a guessed decision to its evidence, and says where same-named pages lead without their query", async () => {
    const at = now() - 90 * 60;
    const understanding = structuredClone(mockProjectUnderstanding("Memoprism implementation")!);
    understanding.decisions[0].provenance = "inferred";
    understanding.decisions[0].sources = [{ label: "Xcode: Permissions.swift", at }];
    understanding.resources = ["one", "two"].map((page) => ({ kind: "site" as const, label: "Sign in", detail: "example.com", url: `https://example.com/${page}?token=secret`, count: 1, lastAt: at }));
    vi.spyOn(api, "projectUnderstanding").mockResolvedValue(understanding);
    await renderRoute("#/projects/prj_memoprism");
    expect(await screen.findByRole("link", { name: "Xcode: Permissions.swift" })).toHaveAttribute("href", hrefAt(at));
    expect(screen.getByText(/example\.com\/one/)).toBeInTheDocument();
    expect(screen.getByText(/example\.com\/two/)).toBeInTheDocument();
    expect(screen.queryByText(/secret/)).not.toBeInTheDocument();
  });
});

describe("project workspace", () => {
  it("renames a project inline and pins it", async () => {
    const update = vi.spyOn(api, "updateProject");
    await renderRoute("#/projects/prj_research_copilot");
    fireEvent.click(await screen.findByRole("button", { name: /Research Copilot/ }));
    const input = screen.getByRole("textbox", { name: "Project name" });
    fireEvent.change(input, { target: { value: "Research Assistant" } });
    fireEvent.submit(input.closest("form")!);

    await waitFor(() => expect(update).toHaveBeenCalledWith("prj_research_copilot", { name: "Research Assistant" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Research Assistant" })).toBeInTheDocument();
    expect(screen.getByText("Also called Research Copilot")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Pin project" }));
    await waitFor(() => expect(update).toHaveBeenCalledWith("prj_research_copilot", { pinned: true }));
    expect(await screen.findByRole("button", { name: "Unpin project" })).toHaveAttribute("aria-pressed", "true");
  });

  it("deletes only after the name is typed, explaining what is kept", async () => {
    const remove = vi.spyOn(api, "deleteProject");
    await renderRoute("#/projects/prj_portfolio");
    fireEvent.click(await screen.findByRole("button", { name: "More project actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Delete…" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText(/your raw activity/)).toBeInTheDocument();
    const confirm = within(dialog).getByRole("button", { name: "Delete project" });
    expect(confirm).toBeDisabled();
    fireEvent.change(within(dialog).getByRole("textbox"), { target: { value: "Portfolio Website" } });
    expect(confirm).toBeEnabled();
    fireEvent.click(confirm);

    await waitFor(() => expect(remove).toHaveBeenCalledWith("prj_portfolio", false));
    await waitFor(() => expect(window.location.hash).toBe("#/projects"));
  });

  it("archives from the menu and restores from the banner", async () => {
    await renderRoute("#/projects/prj_research_copilot");
    fireEvent.click(await screen.findByRole("button", { name: "More project actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Archive" }));
    expect(await screen.findByText("Archived project")).toBeInTheDocument();
    fireEvent.click(within(screen.getByRole("note")).getByRole("button", { name: "Restore" }));
    expect(await screen.findByText(/Restored Research Copilot/)).toBeInTheDocument();
  });
});

describe("project context editor", () => {
  function section(name: string) {
    return screen.getByRole("heading", { level: 2, name }).closest("section")!;
  }

  it("saves an edit and shows Saved", async () => {
    const save = vi.spyOn(api, "saveProjectUserContext");
    await renderRoute("#/projects/prj_research_copilot/context");
    fireEvent.click(await screen.findByRole("button", { name: "Edit about this project" }));
    fireEvent.change(within(section("About this project")).getByRole("textbox"), { target: { value: "Triage **papers** faster." } });
    fireEvent.click(within(section("About this project")).getByRole("button", { name: "Save" }));

    await waitFor(() => expect(save).toHaveBeenCalledWith("prj_research_copilot", { about: "Triage **papers** faster." }, 0));
    expect(await within(section("About this project")).findByText("Saved")).toBeInTheDocument();
    expect(within(section("About this project")).getByText("papers").tagName).toBe("STRONG");
  });

  it("cancels an edit without saving", async () => {
    const save = vi.spyOn(api, "saveProjectUserContext");
    await renderRoute("#/projects/prj_memoprism/context");
    fireEvent.click(await screen.findByRole("button", { name: "Edit project instructions" }));
    fireEvent.change(within(section("Project instructions")).getByRole("textbox"), { target: { value: "Changed" } });
    fireEvent.click(within(section("Project instructions")).getByRole("button", { name: "Cancel" }));

    expect(within(section("Project instructions")).queryByRole("textbox")).not.toBeInTheDocument();
    expect(within(section("Project instructions")).getByText("Keep capture metadata-only.")).toBeInTheDocument();
    expect(save).not.toHaveBeenCalled();
  });

  it("links a work session to its moment in Activity", async () => {
    const at = 1_766_200_000;
    vi.spyOn(api, "projectHistory").mockResolvedValue([{ id: "session:1", at, kind: "session", title: "Worked on Atlas.", sessionId: "1" }]);
    await renderRoute("#/projects/prj_memoprism/history");
    expect(await screen.findByRole("link", { name: "See in Activity" })).toHaveAttribute("href", `#/activity?at=${encodeURIComponent(new Date(at * 1000).toISOString())}`);
  });

  it("asks before leaving with unsaved changes, and stays on Keep editing", async () => {
    await renderRoute("#/projects/prj_memoprism/context");
    fireEvent.click(await screen.findByRole("button", { name: "Edit about this project" }));
    fireEvent.change(within(section("About this project")).getByRole("textbox"), { target: { value: "Draft" } });

    window.location.hash = "#/projects/prj_memoprism/history";
    const confirm = await screen.findByRole("alertdialog", { name: "Discard unsaved changes?" }).catch(() => screen.findByRole("dialog", { name: "Discard unsaved changes?" }));
    expect(window.location.hash).toBe("#/projects/prj_memoprism/context");
    fireEvent.click(within(confirm).getByRole("button", { name: "Keep editing" }));
    expect(within(section("About this project")).getByRole("textbox")).toHaveValue("Draft");

    window.location.hash = "#/activity";
    const again = await screen.findByRole("alertdialog", { name: "Discard unsaved changes?" }).catch(() => screen.findByRole("dialog", { name: "Discard unsaved changes?" }));
    fireEvent.click(within(again).getByRole("button", { name: "Discard changes" }));
    expect(await screen.findByRole("heading", { name: "Your local timeline" })).toBeInTheDocument();
  });

  it("settles a conflict by keeping the user's text", async () => {
    const save = vi.spyOn(api, "saveProjectUserContext");
    await renderRoute("#/projects/prj_memoprism/context");
    fireEvent.click(await screen.findByRole("button", { name: "Edit about this project" }));
    // Someone else saves first.
    const stored = await api.projectUserContext("prj_memoprism");
    await api.saveProjectUserContext("prj_memoprism", { about: "Their text" }, stored.updatedAt);
    save.mockClear();

    fireEvent.change(within(section("About this project")).getByRole("textbox"), { target: { value: "My text" } });
    fireEvent.click(within(section("About this project")).getByRole("button", { name: "Save" }));
    expect(await within(section("About this project")).findByText(/changed somewhere else/)).toBeInTheDocument();

    fireEvent.click(within(section("About this project")).getByRole("button", { name: "Keep mine" }));
    await waitFor(() => expect(within(section("About this project")).getByText("My text")).toBeInTheDocument());
    expect(save).toHaveBeenCalledTimes(2);
    expect((await api.projectUserContext("prj_memoprism")).about).toBe("My text");
  });

  it("settles a conflict by reloading the latest text", async () => {
    await renderRoute("#/projects/prj_memoprism/context");
    fireEvent.click(await screen.findByRole("button", { name: "Edit about this project" }));
    const stored = await api.projectUserContext("prj_memoprism");
    await api.saveProjectUserContext("prj_memoprism", { about: "Their text" }, stored.updatedAt);

    fireEvent.change(within(section("About this project")).getByRole("textbox"), { target: { value: "My text" } });
    fireEvent.click(within(section("About this project")).getByRole("button", { name: "Save" }));
    fireEvent.click(await within(section("About this project")).findByRole("button", { name: "Reload latest" }));
    expect(await within(section("About this project")).findByText("Their text")).toBeInTheDocument();
  });

  it("treats only errors starting with conflict: as conflicts", async () => {
    const { isConflictError } = await import("./lib/api");
    expect(isConflictError(new Error("conflict: stale"))).toBe(true);
    expect(isConflictError("conflict: stale")).toBe(true);
    expect(isConflictError(new Error("Disk full"))).toBe(false);
  });
});

describe("project ask", () => {
  it("stops an answer, keeps a question typed too early, and stops the model on leaving the project", async () => {
    vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "ready" });
    vi.spyOn(api, "chat").mockReturnValue(new Promise(() => undefined));
    const cancel = vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    await renderRoute("#/projects/prj_memoprism");
    const input = await screen.findByRole("textbox", { name: "Ask about Memoprism" });
    fireEvent.change(input, { target: { value: "What did I decide?" } });
    fireEvent.submit(input.closest("form")!);
    await screen.findByRole("button", { name: "Stop answering" });
    fireEvent.submit(input.closest("form")!);
    expect(await screen.findByText(/^Not sent yet/)).toBeInTheDocument();
    expect(input).toHaveValue("What did I decide?");

    fireEvent.click(screen.getByRole("button", { name: "Stop answering" }));
    expect(screen.getByText("You stopped this answer.")).toBeInTheDocument();
    expect(cancel).toHaveBeenLastCalledWith(vi.mocked(api.chat).mock.calls[0][4]);

    fireEvent.submit(input.closest("form")!);
    await waitFor(() => expect(api.chat).toHaveBeenCalledTimes(2));
    window.location.hash = "#/projects/prj_research_copilot";
    await screen.findByRole("textbox", { name: "Ask about Research Copilot" });
    expect(cancel).toHaveBeenLastCalledWith(vi.mocked(api.chat).mock.calls[1][4]);
  });

  it("shows a project's answer while it is written, and still stops it", async () => {
    const cancel = vi.spyOn(api, "cancelChat").mockResolvedValue(undefined);
    vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "ready" });
    vi.spyOn(api, "chat").mockReturnValueOnce(new Promise(() => undefined));
    await renderRoute("#/projects/prj_memoprism");
    const input = await screen.findByRole("textbox", { name: "Ask about Memoprism" });
    fireEvent.change(input, { target: { value: "What did I decide?" } });
    fireEvent.submit(input.closest("form")!);
    await waitFor(() => expect(api.chat).toHaveBeenCalledOnce());
    const [, , , , requestId, write] = vi.mocked(api.chat).mock.calls[0];
    act(() => write!("You chose "));
    act(() => write!("Postgres"));

    expect(screen.getByText("You chose Postgres")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Stop answering" }));
    expect(cancel).toHaveBeenCalledExactlyOnceWith(requestId);
    expect(screen.getByText("You chose Postgres")).toBeInTheDocument();
  });

  it("answers about decisions without internal labels, and opens the form to add one", async () => {
    vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "ready" });
    vi.spyOn(api, "chat").mockResolvedValue({ message: { id: "a", role: "assistant", content: "- [confirmed] Use Postgres, tell email-address-3", addresses: { "email-address-3": "me@example.com" }, createdAt: new Date().toISOString() }, retrievedMemories: [] });
    await renderRoute("#/projects/prj_memoprism");
    const input = await screen.findByRole("textbox", { name: "Ask about Memoprism" });
    fireEvent.change(input, { target: { value: "what are the decisions that i made" } });
    fireEvent.submit(input.closest("form")!);

    expect(await screen.findByText("Use Postgres, tell me@example.com")).toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "Add a decision" }));
    expect(screen.getByRole("textbox", { name: /What did you decide/ })).toHaveFocus();

    fireEvent.change(input, { target: { value: "what did I read?" } });
    fireEvent.submit(input.closest("form")!);
    await waitFor(() => expect(screen.queryByRole("button", { name: "Add a decision" })).not.toBeInTheDocument());
  });

  it("starts fresh in another project and drops an answer meant for the previous one", async () => {
    let resolve!: (value: Awaited<ReturnType<typeof api.chat>>) => void;
    vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "ready" });
    vi.spyOn(api, "chat").mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    await renderRoute("#/projects/prj_memoprism");
    const input = await screen.findByRole("textbox", { name: "Ask about Memoprism" });
    fireEvent.change(input, { target: { value: "What did I decide?" } });
    fireEvent.submit(input.closest("form")!);
    expect(await screen.findByText("What did I decide?", { selector: ".project-ask-question" })).toBeInTheDocument();
    expect(vi.mocked(api.chat).mock.calls[0][3]).toBe("prj_memoprism");

    window.location.hash = "#/projects/prj_research_copilot";
    expect(await screen.findByRole("textbox", { name: "Ask about Research Copilot" })).toHaveValue("");
    await act(async () => {
      resolve({ message: { id: "late", role: "assistant", content: "Memoprism-only answer.", createdAt: new Date().toISOString() }, retrievedMemories: [] });
    });

    expect(screen.queryByText("What did I decide?", { selector: ".project-ask-question" })).not.toBeInTheDocument();
    expect(screen.queryByText("Memoprism-only answer.")).not.toBeInTheDocument();
  });
});

describe("AI context brief", () => {
  const briefText = () => (screen.getByRole("textbox", { name: "Brief for your AI" }) as HTMLTextAreaElement).value;

  it("prepares an editable brief with section, length and resource choices, and says nothing was sent", async () => {
    vi.mocked(api.projectBrief).mockRestore();
    const brief = vi.spyOn(api, "projectBrief");
    await renderRoute("#/projects/prj_memoprism");
    fireEvent.click(await screen.findByRole("button", { name: "Prepare an AI brief" }));
    await screen.findByRole("textbox", { name: "Brief for your AI" });
    await waitFor(() => expect(briefText()).toContain("Keep capture metadata-only."));
    // Pinned resources are listed by default.
    expect(briefText()).toContain("Tauri capabilities guide");
    expect(briefText()).not.toContain("Release checklist");
    expect(screen.getByText(/Prepared locally\. Nothing has been sent anywhere\./)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "See what an AI app can access" })).toHaveAttribute("href", "#/projects/prj_memoprism/agents");

    fireEvent.click(screen.getByRole("checkbox", { name: "Project instructions" }));
    await waitFor(() => expect(briefText()).not.toContain("Keep capture metadata-only."));

    fireEvent.click(screen.getByRole("checkbox", { name: "Release checklist" }));
    await waitFor(() => expect(briefText()).toContain("Release checklist"));
    expect(brief).toHaveBeenLastCalledWith("prj_memoprism", expect.not.arrayContaining(["instructions"]), 3000, ["res-preview-1", "res-preview-2"]);

    fireEvent.click(screen.getByRole("radio", { name: "Compact" }));
    await waitFor(() => expect(brief).toHaveBeenLastCalledWith("prj_memoprism", expect.any(Array), 600, ["res-preview-1", "res-preview-2"]));

    fireEvent.change(screen.getByRole("textbox", { name: "Brief for your AI" }), { target: { value: "Only this" } });
    expect(briefText()).toBe("Only this");
  });
});

describe("AI context brief: what is left out", () => {
  const text = () => (screen.getByRole("textbox", { name: "Brief for your AI" }) as HTMLTextAreaElement).value;

  it("does not bring an unticked section's facts back, or copy the old text meanwhile", async () => {
    vi.mocked(api.projectBrief).mockRestore();
    await renderRoute("#/projects/prj_memoprism");
    fireEvent.click(await screen.findByRole("button", { name: "Prepare an AI brief" }));
    await waitFor(() => expect(text()).toContain("Test permissions on a clean Mac"));
    const copy = screen.getByRole("button", { name: "Copy brief" });
    await waitFor(() => expect(copy).toBeEnabled());
    fireEvent.click(screen.getByRole("checkbox", { name: "Pending work" }));
    expect(copy).toBeDisabled();
    await waitFor(() => expect(text()).not.toContain("Test permissions on a clean Mac"));
    await waitFor(() => expect(copy).toBeEnabled());
  });

  it("does not say AI apps can read an archived project's brief", async () => {
    vi.mocked(api.projectBrief).mockRestore();
    await renderRoute("#/projects/prj_thesis");
    fireEvent.click(await screen.findByRole("button", { name: "Prepare an AI brief" }));
    expect(await screen.findByText(/This project is archived, so AI apps can't read this brief until you restore it\./)).toBeInTheDocument();
  });
});

describe("project workflows", () => {
  it("lists workflows seen in the project first, then the others, without reviewing any", async () => {
    const review = vi.spyOn(api, "reviewWorkflow");
    await renderRoute("#/projects/prj_memoprism/workflows");
    const seen = (await screen.findByRole("heading", { name: "Seen in this project" })).closest("section")!;
    expect(await within(seen).findByText("Fix and test desktop issues")).toBeInTheDocument();
    expect(within(seen).queryByText("Research loop · Tauri security")).not.toBeInTheDocument();
    const other = screen.getByRole("heading", { name: "Other workflows" }).closest("section")!;
    expect(await within(other).findByText("Research loop · Tauri security")).toBeInTheDocument();
    expect(within(other).queryByText("Fix and test desktop issues")).not.toBeInTheDocument();
    expect(review).not.toHaveBeenCalled();
  });
});
