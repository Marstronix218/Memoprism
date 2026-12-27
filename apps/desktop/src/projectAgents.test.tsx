import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { api } from "./lib/api";
import { previewProjectAgentAccess, resetPreviewAgentAccess } from "./lib/agentAccessPreview";

async function renderAgentsTab(projectId = "prj_memoprism") {
  window.location.hash = `#/projects/${projectId}/agents`;
  render(<App />);
  return screen.findByRole("list", { name: "AI apps" });
}

/** One app's card, and what it says under one of its labels. */
const card = (list: HTMLElement, name: string) => within(list).getByRole("listitem", { name });
const field = (item: HTMLElement, label: string) => within(item).getByText(label, { selector: "dt" }).nextElementSibling as HTMLElement;

beforeEach(() => {
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "notInstalled" });
  vi.spyOn(api, "projectBrief").mockResolvedValue(null);
});

describe("project AI apps tab", () => {
  it("lists each AI app's read, report and last request from get_project_agent_access", async () => {
    const access = vi.spyOn(api, "projectAgentAccess");
    const list = await renderAgentsTab();
    expect(access).toHaveBeenCalledWith("prj_memoprism");
    const claude = card(list, "Claude Code");
    expect([...claude.querySelectorAll("dt")].map((term) => term.textContent)).toEqual(["Read", "Report progress", "Last requested"]);
    expect(within(claude).getByText("Can read this project")).toBeInTheDocument();
    expect(within(claude).getByRole("switch", { name: "Let Claude Code read this project" })).toBeChecked();
    expect(within(field(claude, "Report progress")).getByRole("link", { name: "Set up under AI apps" })).toHaveAttribute("href", "#/agents");
    const cursor = card(list, "Cursor");
    expect(within(cursor).getByText("Can't read this project unless you allow it")).toBeInTheDocument();
    expect(within(field(cursor, "Read")).getByText("On, not active yet")).toBeInTheDocument();
    expect(within(cursor).getByRole("link", { name: "Needs permission under AI apps" })).toHaveAttribute("href", "#/agents");
    expect(field(cursor, "Last requested")).toHaveTextContent("Never");
  });

  it("turns reading off through the AI app's project list, narrowing an all-projects AI app", async () => {
    const setRead = vi.spyOn(api, "setProjectAgentRead");
    const list = await renderAgentsTab();
    expect(screen.getByText(/limits it to your other current projects/)).toBeInTheDocument();
    const toggle = within(list).getByRole("switch", { name: "Let Claude Code read this project" });
    fireEvent.click(toggle);

    await waitFor(() => expect(setRead).toHaveBeenCalledWith("prj_memoprism", "preview-claude-code", false));
    await waitFor(() => expect(within(screen.getByRole("list", { name: "AI apps" })).getByRole("switch", { name: "Let Claude Code read this project" })).not.toBeChecked());
    // Other current projects stay readable; nothing widened.
    const other = previewProjectAgentAccess("prj_portfolio").find((row) => row.clientId === "preview-claude-code");
    expect(other).toMatchObject({ allowlist: "listed", canRead: true });
  });

  it("approves a pending request with the existing decision command", async () => {
    const decide = vi.spyOn(api, "decideMcpRequest");
    await renderAgentsTab();
    const requests = screen.getByRole("region", { name: "Waiting for your approval" });
    expect(within(requests).getByText(/wants to see your list of projects/)).toBeInTheDocument();
    fireEvent.click(within(requests).getByRole("button", { name: "Approve" }));

    await waitFor(() => expect(decide).toHaveBeenCalledWith("preview-request-1", "allow"));
    await waitFor(() => expect(screen.queryByRole("region", { name: "Waiting for your approval" })).not.toBeInTheDocument());
    const cursor = card(screen.getByRole("list", { name: "AI apps" }), "Cursor");
    expect(within(cursor).queryByText("Needs permission under AI apps")).not.toBeInTheDocument();
  });

  it("previews the exact shared context and says nothing was sent", async () => {
    const preview = vi.spyOn(api, "previewAgentProjectContext");
    await renderAgentsTab();
    const panel = screen.getByRole("region", { name: "Preview what it would get" });
    fireEvent.change(within(panel).getByRole("textbox", { name: /Task/ }), { target: { value: "Fix the collector" } });
    fireEvent.click(within(panel).getByRole("button", { name: "Preview" }));

    await waitFor(() => expect(preview).toHaveBeenCalledWith("prj_memoprism", "preview-claude-code", "Fix the collector"));
    expect(await within(panel).findByText("Nothing was sent. This uses the same rules as a real request.")).toBeInTheDocument();
    expect(within(panel).getByText("Covers the last 7 days")).toBeInTheDocument();
    expect(panel).not.toHaveTextContent("tokens");
    expect(within(panel).getByText(/Your project instructions/)).toBeInTheDocument();
    expect(within(panel).getByText("Resources and notes you have not shared")).toBeInTheDocument();
    // The same payload in words first; the exact text stays folded.
    expect(within(panel).getByRole("region", { name: "Project" })).toHaveTextContent("Memoprism");
    expect(within(panel).getByText("Show the exact text").closest("details")).not.toHaveAttribute("open");
    const text = within(panel).getByLabelText("Exact text the AI app would receive");
    expect(text.tagName).toBe("PRE");
    expect(text.textContent).toContain("\"name\": \"Memoprism\"");
  });

  it("explains a preview the AI app would not receive", async () => {
    resetPreviewAgentAccess([{ clientId: "preview-cursor", label: "Cursor", kind: "cursor", status: "approved", reads: false, reports: false, allowlist: null, lastRequested: {}, pending: [] }]);
    await renderAgentsTab();
    const panel = screen.getByRole("region", { name: "Preview what it would get" });
    fireEvent.click(within(panel).getByRole("button", { name: "Preview" }));
    expect(await within(panel).findByText("Cursor would receive nothing: this AI app has no access to projects.")).toBeInTheDocument();
    expect(within(panel).getByText("Nothing was sent. This uses the same rules as a real request.")).toBeInTheDocument();
    expect(within(panel).queryByLabelText("Exact text the AI app would receive")).not.toBeInTheDocument();
  });

  it("reloads access and drops the preview when the project is archived or restored", async () => {
    const access = vi.spyOn(api, "projectAgentAccess");
    await renderAgentsTab();
    const panel = screen.getByRole("region", { name: "Preview what it would get" });
    fireEvent.click(within(panel).getByRole("button", { name: "Preview" }));
    await within(panel).findByLabelText("Exact text the AI app would receive");
    for (const [open, restore] of [[true, false], [false, true]]) {
      const calls = access.mock.calls.length;
      if (open) {
        fireEvent.click(screen.getByRole("button", { name: "More project actions" }));
        fireEvent.click(screen.getByRole("menuitem", { name: "Archive" }));
      }
      if (restore) fireEvent.click(within(await screen.findByRole("note")).getByRole("button", { name: "Restore" }));
      await waitFor(() => expect(access.mock.calls.length).toBeGreaterThan(calls));
      await waitFor(() => expect(screen.queryByLabelText("Exact text the AI app would receive")).not.toBeInTheDocument());
    }
  });

  it("shows one quiet line and a connect link when no AI apps are connected", async () => {
    resetPreviewAgentAccess([]);
    window.location.hash = "#/projects/prj_memoprism/agents";
    render(<App />);
    expect(await screen.findByText(/No AI apps are connected/)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Connect an AI app" })).toHaveAttribute("href", "#/agents");
    expect(screen.queryByRole("list", { name: "AI apps" })).not.toBeInTheDocument();
  });
});
