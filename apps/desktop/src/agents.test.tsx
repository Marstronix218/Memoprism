import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import App from "./App";
import { ApprovalModal, CLIENT_NAMES } from "./pages/AgentsPage";
import { api } from "./lib/api";
import { mockContextOverview, mockSettings } from "./lib/mockData";
import { chooseOption } from "./test/select";
import type { McpClient, McpClientKind, McpClientSetup, McpOverview, McpRequest } from "./types";

const client: McpClient = { id: "c1", label: "My editor", kind: "cursor", status: "approved", tokenHint: "1234", reportedName: "Cursor", lastSeenAt: 1_800_000_000, grants: [{ id: "g1", clientId: "c1", scope: "recent_activity", mode: "allow", maxRange: "7d", includeSearchQueries: false, createdAt: 1 }] };
const request: McpRequest = { id: "r1", clientId: "c1", kind: "scope", scope: "search", range: "7d", status: "pending", createdAt: 1, expiresAt: 2 };
const snippets: McpClientSetup["snippets"] = {
  claude_desktop: '{"mcpServers":{"memoprism":{"command":"/Applications/Memoprism.app/Contents/MacOS/memoprism-mcp","env":{"MEMOPRISM_CLIENT_TOKEN":"shown-once"}}}}',
  cursor: '{"mcpServers":{"memoprism":{"command":"/Applications/Memoprism.app/Contents/MacOS/memoprism-mcp","env":{"MEMOPRISM_CLIENT_TOKEN":"shown-once"}}}}',
  claude_code: "claude mcp add --transport stdio --scope user --env MEMOPRISM_CLIENT_TOKEN=shown-once memoprism -- '/Applications/My Memoprism.app/Contents/MacOS/memoprism-mcp'",
  codex: '[mcp_servers.memoprism]\ncommand = "/Applications/Memoprism.app/Contents/MacOS/memoprism-mcp"\nargs = []\n[mcp_servers.memoprism.env]\nMEMOPRISM_CLIENT_TOKEN = "shown-once"',
  other: "example",
};
let overview: McpOverview;
beforeEach(() => {
  overview = { clients: [structuredClone(client), { ...structuredClone(client), id: "c2", label: "New AI app", status: "pending" }, { ...structuredClone(client), id: "c3", label: "Old AI app", status: "revoked" }], pending: [], sharingPaused: false, serverRunning: true };
  vi.spyOn(api, "settings").mockResolvedValue(structuredClone(mockSettings));
  vi.spyOn(api, "contextOverview").mockResolvedValue(structuredClone(mockContextOverview));
  vi.spyOn(api, "mcpOverview").mockImplementation(async () => structuredClone(overview));
  vi.spyOn(api, "mcpAudit").mockResolvedValue([]);
  vi.spyOn(api, "onMcpRequest").mockResolvedValue(() => undefined);
  vi.spyOn(api, "exportMcpAudit").mockResolvedValue("/Downloads/memoprism-agent-audit.json");
});
async function agents() {
  window.location.hash = "#/agents";
  render(<App />);
  await screen.findByRole("article", { name: "My editor" });
}

it("shows AI app statuses and revokes with immediate row refresh", async () => {
  const revoke = vi.spyOn(api, "revokeMcpClient").mockImplementation(async (id) => { overview.clients = overview.clients.map((row) => row.id === id ? { ...row, status: "revoked" } : row); return undefined; });
  await agents();
  const row = screen.getByRole("article", { name: "My editor" });
  expect(within(row).getByText("connected")).toBeInTheDocument();
  expect(within(row).getByText("Recent activity · allowed · last 7 days")).toBeInTheDocument();
  expect(within(screen.getByRole("article", { name: "New AI app" })).getByText("waiting for you")).toBeInTheDocument();
  fireEvent.click(within(row).getByRole("button", { name: "Revoke" }));
  await waitFor(() => expect(revoke).toHaveBeenCalledWith("c1"));
  await waitFor(() => expect(within(row).getByText("revoked")).toBeInTheDocument());
});

it("shows raw approval with only the time-boxed allow choice and deny", async () => {
  const decide = vi.spyOn(api, "decideMcpRequest").mockResolvedValue(undefined);
  const done = vi.fn();
  render(<ApprovalModal request={{ ...request, kind: "raw", scope: "raw_activity", range: "1h" }} client={client} onDecided={done} />);
  expect(screen.getByText("My editor wants every page and window title from the last hour.")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Allow once" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Always allow" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Always deny" })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Allow for 1 hour" }));
  await waitFor(() => expect(decide).toHaveBeenCalledWith("r1", "allow_hour"));
  expect(done).toHaveBeenCalled();
});

it("names project context in its approval and says what recent activity covers", () => {
  render(<ApprovalModal request={{ ...request, scope: "recent_activity", tool: "get_project_context" }} client={client} onDecided={vi.fn()} />);
  expect(screen.getByText("My editor wants to read about your work on a project from the last 7 days.")).toBeInTheDocument();
  expect(screen.getByText("Recent activity covers summaries of what you did and your work on projects. Work on projects also needs Your projects.")).toBeInTheDocument();
});

it("surfaces new approval events throughout the app", async () => {
  let notify: () => void = () => undefined;
  vi.mocked(api.onMcpRequest).mockImplementation(async (callback) => { notify = callback; return () => undefined; });
  await agents();
  overview.pending = [request];
  await act(async () => notify());
  expect(await screen.findByRole("dialog", { name: "Share with My editor?" })).toHaveTextContent("My editor wants to search your activity from the last 7 days.");
});

it.each(["claude_desktop", "claude_code", "cursor", "codex"] as McpClientKind[])("connects %s and displays its exact returned snippet", async (kind) => {
  const create = vi.spyOn(api, "createMcpClient").mockImplementation(async (value, label) => ({ client: { ...client, kind: value, label, status: "pending" }, token: "shown-once", snippets }));
  await agents();
  fireEvent.click(screen.getByRole("button", { name: "Connect an AI app" }));
  const dialog = screen.getByRole("dialog", { name: "Connect an AI app" });
  await chooseOption(within(dialog).getByRole("combobox", { name: "AI app" }), CLIENT_NAMES[kind]);
  fireEvent.click(within(dialog).getByRole("button", { name: "Continue" }));
  expect(within(dialog).getByRole("combobox", { name: "How far back" })).toHaveTextContent("7 days");
  expect(within(dialog).queryByLabelText("Every page and window title")).not.toBeInTheDocument();
  fireEvent.click(within(dialog).getByRole("button", { name: "Create connection" }));
  await waitFor(() => expect(create).toHaveBeenCalledWith(kind, expect.any(String), expect.arrayContaining([expect.objectContaining({ scope: "profile", mode: "allow" })]), undefined));
  await waitFor(() => expect(document.querySelector(".mcp-snippet")?.textContent).toBe(snippets[kind]));
});

it("filters the audit log and exports only on request", async () => {
  await agents();
  const audit = screen.getByRole("region", { name: "What AI apps asked for" });
  await chooseOption(within(audit).getByRole("combobox", { name: "AI app" }), "My editor");
  await chooseOption(within(audit).getByRole("combobox", { name: "Decision" }), "Denied");
  await chooseOption(within(audit).getByRole("combobox", { name: "Asked for" }), "Every page and window title");
  await chooseOption(within(audit).getByRole("combobox", { name: "Date" }), "90 days");
  await waitFor(() => expect(api.mcpAudit).toHaveBeenLastCalledWith({ clientId: "c1", decision: "denied", tool: "get_raw_activity", range: "90d", limit: 200 }));
  expect(api.exportMcpAudit).not.toHaveBeenCalled();
  fireEvent.click(within(audit).getByRole("button", { name: "Export JSON" }));
  await waitFor(() => expect(api.exportMcpAudit).toHaveBeenCalledWith("json"));
});

it("hides experimental pages until Labs is enabled", async () => {
  await agents();
  expect(screen.queryByRole("link", { name: "Workflow Discovery" })).not.toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "Workflows" })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("link", { name: "Settings" }));
  const save = vi.spyOn(api, "saveSettings").mockResolvedValue({ ...mockSettings, labsEnabled: true });
  fireEvent.click(await screen.findByRole("switch", { name: /Labs/ }));
  await waitFor(() => expect(save).toHaveBeenCalledWith({ labsEnabled: true }));
  expect(await screen.findByRole("link", { name: "Workflow Discovery" })).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Workflows" })).toBeInTheDocument();
});

it("keeps anonymous setup requests from blocking other approvals", async () => {
  overview.clients.unshift({ ...client, id: "anonymous", label: "Unconfigured", tokenHint: undefined });
  overview.pending = [{ ...request, id: "anon-request", clientId: "anonymous", kind: "connect" }, request];
  await agents();
  expect(await screen.findByRole("dialog", { name: "Share with My editor?" })).toHaveTextContent("My editor wants to search your activity");
});

it("retains workflow review and renaming while showing mined context", async () => {
  const { mockWorkflows } = await import("./lib/mockData");
  vi.spyOn(api, "workflows").mockResolvedValue(structuredClone(mockWorkflows));
  const review = vi.spyOn(api, "reviewWorkflow").mockImplementation(async (id, status, title) => ({ ...mockWorkflows.find((row) => row.id === id)!, status, title: title ?? mockWorkflows.find((row) => row.id === id)!.title }));
  vi.spyOn(api, "settings").mockResolvedValue({ ...mockSettings, labsEnabled: true });
  window.location.hash = "#/workflows";
  render(<App />);
  const named = await screen.findByRole("article", { name: "Fix and test desktop issues" });
  expect(named).toHaveTextContent("Named on this Mac");
  expect(named).toHaveTextContent("Picks up a GitHub issue, edits the desktop code, then runs the tests.");
  const card = await screen.findByRole("article", { name: "Research loop · Tauri security" });
  expect(card).not.toHaveTextContent("Named on this Mac");
  expect(within(card).getByRole("list", { name: "Workflow steps" })).toBeInTheDocument();
  fireEvent.click(within(card).getByRole("button", { name: "Confirm workflow" }));
  await waitFor(() => expect(review).toHaveBeenCalledWith("wf-research", "confirmed", undefined));
  fireEvent.click(within(card).getByRole("button", { name: "Rename" }));
  fireEvent.change(within(card).getByRole("textbox", { name: "Workflow name" }), { target: { value: "Security research" } });
  fireEvent.click(within(card).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(review).toHaveBeenCalledWith("wf-research", "confirmed", "Security research"));
});

it("approves a first connection before considering its requested raw scope", async () => {
  vi.spyOn(api, "decideMcpRequest").mockResolvedValue(undefined);
  render(<ApprovalModal request={{ ...request, kind: "connect", scope: "raw_activity", range: "1h" }} client={client} onDecided={() => undefined} />);
  expect(screen.getByText("My editor wants to connect to Memoprism.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Allow connection" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Allow for 1 hour" })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Allow connection" }));
  await waitFor(() => expect(api.decideMcpRequest).toHaveBeenCalledWith("r1", "allow"));
});

it("labels each connection by the AI app that actually connects, not a stale raw client id", async () => {
  // A token created while Codex was the anonymous caller, later given to Claude Code.
  overview.clients.push(
    { ...structuredClone(client), id: "c4", label: "codex-mcp-client", kind: "claude_desktop", reportedName: "claude-code" },
    { ...structuredClone(client), id: "c5", label: "OpenAI Codex", kind: "codex", reportedName: "codex-mcp-client" },
  );
  await agents();
  const claude = screen.getByRole("article", { name: "Claude Code" });
  expect(within(claude).getByText(/Connected as Claude Code/)).toBeInTheDocument();
  expect(within(claude).getByText("It calls itself claude-code")).toBeInTheDocument();
  expect(within(screen.getByRole("article", { name: "OpenAI Codex" })).getByText(/Connected as Codex/)).toBeInTheDocument();
  expect(screen.queryByRole("heading", { name: "codex-mcp-client" })).not.toBeInTheDocument();
});

it("presets setup of an anonymous caller from its reported client", async () => {
  overview.clients.unshift({ ...client, id: "anonymous", label: "claude-code", kind: "other", status: "pending", tokenHint: undefined, reportedName: "claude-code" });
  await agents();
  fireEvent.click(within(screen.getByRole("article", { name: "Claude Code" })).getByRole("button", { name: "Set up this AI app" }));
  const dialog = await screen.findByRole("dialog", { name: "Connect an AI app" });
  expect(within(dialog).getByRole("combobox", { name: "AI app" })).toHaveTextContent("Claude Code");
  fireEvent.click(within(dialog).getByRole("button", { name: "Continue" }));
  expect(within(dialog).getByRole("textbox", { name: "Name" })).toHaveValue("Claude Code");
});

it("renders wizard checkboxes as inline rows whose label toggles the box", async () => {
  await agents();
  fireEvent.click(screen.getByRole("button", { name: "Connect an AI app" }));
  const dialog = await screen.findByRole("dialog", { name: "Connect an AI app" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Continue" }));
  const search = within(dialog).getByRole("checkbox", { name: "Search your activity" });
  const row = search.closest("label")!;
  expect(row).toContainElement(search);
  expect(row).toHaveTextContent("Search your activity");
  fireEvent.click(within(row).getByText("Search your activity"));
  expect(search).toBeChecked();
  const queries = within(dialog).getByRole("checkbox", { name: "Include what you searched for" });
  fireEvent.click(within(queries.closest("label")!).getByText("Include what you searched for"));
  expect(queries).toBeChecked();
});

it("asks before an AI app may report project progress, with reported by the app copy", async () => {
  const decide = vi.spyOn(api, "decideMcpRequest").mockResolvedValue(undefined);
  render(<ApprovalModal request={{ ...request, scope: "project_updates", range: undefined }} client={client} onDecided={() => undefined} />);
  expect(screen.getByText("My editor wants to report progress on your projects.")).toBeInTheDocument();
  expect(screen.getByText(/never treats it as confirmed/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Allow once" }));
  await waitFor(() => expect(decide).toHaveBeenCalledWith("r1", "allow_once"));
});

it("keeps project updates off at setup and allows them per AI app, revocably", async () => {
  overview.clients[0].grants.push({ id: "g2", clientId: "c1", scope: "project_updates", mode: "allow", includeSearchQueries: false, createdAt: 2 });
  const set = vi.spyOn(api, "setMcpGrant").mockResolvedValue(undefined);
  const revoke = vi.spyOn(api, "revokeMcpGrant").mockResolvedValue(undefined);
  await agents();
  expect(within(screen.getByRole("article", { name: "My editor" })).getByText("Report progress on projects · allowed")).toBeInTheDocument();

  fireEvent.click(screen.getByRole("button", { name: "Connect an AI app" }));
  const wizard = await screen.findByRole("dialog", { name: "Connect an AI app" });
  fireEvent.click(within(wizard).getByRole("button", { name: "Continue" }));
  expect(within(wizard).queryByRole("checkbox", { name: "Report progress on projects" })).not.toBeInTheDocument();
  fireEvent.click(within(wizard).getByRole("button", { name: "Close dialog" }));

  fireEvent.click(within(screen.getByRole("article", { name: "My editor" })).getByRole("button", { name: "Edit sharing" }));
  let editor = await screen.findByRole("dialog", { name: "Sharing with My editor" });
  await chooseOption(within(editor).getByRole("combobox", { name: "What it can read" }), "Report progress on projects");
  expect(within(editor).getByText(/never treats it as confirmed/)).toBeInTheDocument();
  expect(within(editor).queryByRole("checkbox", { name: "Include what you searched for" })).not.toBeInTheDocument();
  await chooseOption(within(editor).getByRole("combobox", { name: "Permission" }), "Allow");
  fireEvent.click(within(editor).getByRole("button", { name: "Save rule" }));
  await waitFor(() => expect(set).toHaveBeenCalledWith("c1", { scope: "project_updates", mode: "allow", maxRange: undefined, includeSearchQueries: false, expiresAt: undefined }));

  fireEvent.click(within(screen.getByRole("article", { name: "My editor" })).getByRole("button", { name: "Edit sharing" }));
  editor = await screen.findByRole("dialog", { name: "Sharing with My editor" });
  const rule = within(editor).getByText(/Report progress on projects · allowed/);
  fireEvent.click(within(rule).getByRole("button", { name: "Remove rule" }));
  await waitFor(() => expect(revoke).toHaveBeenCalledWith("g2"));
});

it("lets rules for all AI apps only deny project updates", async () => {
  const set = vi.spyOn(api, "setMcpGrant").mockResolvedValue(undefined);
  await agents();
  fireEvent.click(screen.getByRole("button", { name: "Rules for all AI apps" }));
  const editor = await screen.findByRole("dialog", { name: "Rules for all AI apps" });
  await chooseOption(within(editor).getByRole("combobox", { name: "What it can read" }), "Report progress on projects");
  expect(within(editor).getByRole("combobox", { name: "Permission" })).toHaveTextContent("Always deny");
  fireEvent.click(within(editor).getByRole("button", { name: "Save rule" }));
  await waitFor(() => expect(set).toHaveBeenCalledWith(undefined, expect.objectContaining({ scope: "project_updates", mode: "deny", maxRange: undefined })));
});

it("lets each AI app see all projects by default or only selected ones", async () => {
  overview.projects = [{ name: "Memoprism", key: "memoprism", keys: ["memoprism"] }, { name: "Payroll", key: "payroll", keys: ["payroll"] }];
  const set = vi.spyOn(api, "setMcpProjectAllowlist").mockResolvedValue(undefined);
  await agents();
  const card = screen.getByRole("article", { name: "My editor" });
  expect(within(card).queryByText(/^Projects · /)).not.toBeInTheDocument();
  fireEvent.click(within(card).getByRole("button", { name: "Edit sharing" }));
  const editor = await screen.findByRole("dialog", { name: "Sharing with My editor" });
  const access = within(editor).getByRole("region", { name: "Project access" });
  expect(within(access).getByRole("combobox", { name: "Projects this AI app can see" })).toHaveTextContent("All projects");
  expect(within(access).getByText(/only what Memoprism matched to the projects you select, never the rest/)).toBeInTheDocument();
  expect(within(access).getByText(/including facts about you and your notes/)).toBeInTheDocument();
  expect(within(access).queryByRole("checkbox", { name: "Memoprism" })).not.toBeInTheDocument();
  await chooseOption(within(access).getByRole("combobox", { name: "Projects this AI app can see" }), "Only selected projects…");
  fireEvent.click(within(access).getByRole("checkbox", { name: "Memoprism" }));
  fireEvent.click(within(access).getByRole("button", { name: "Save project access" }));
  await waitFor(() => expect(set).toHaveBeenCalledWith("c1", ["memoprism"]));
});

it("shows a restricted AI app's projects, matched by earlier names, and can restore all", async () => {
  overview.projects = [{ name: "Memoprism", key: "memoprism", keys: ["memoprism", "memoprism alpha"] }, { name: "Payroll", key: "payroll", keys: ["payroll"] }];
  overview.clients[0].projectAllowlist = ["memoprism alpha", "retired project"];
  const set = vi.spyOn(api, "setMcpProjectAllowlist").mockResolvedValue(undefined);
  await agents();
  const card = screen.getByRole("article", { name: "My editor" });
  // A key no current project has is shown, not silently counted or hidden.
  expect(within(card).getByText("Projects · 1 selected · 1 no longer a project")).toBeInTheDocument();
  fireEvent.click(within(card).getByRole("button", { name: "Edit sharing" }));
  const editor = await screen.findByRole("dialog", { name: "Sharing with My editor" });
  const access = within(editor).getByRole("region", { name: "Project access" });
  expect(within(access).getByRole("combobox", { name: "Projects this AI app can see" })).toHaveTextContent("Only selected projects…");
  expect(within(access).getByRole("checkbox", { name: "Memoprism" })).toBeChecked();
  expect(within(access).getByRole("checkbox", { name: "Payroll" })).not.toBeChecked();
  expect(within(access).getByText("No longer a project, so not shared: retired project. Saving removes it.")).toBeInTheDocument();
  await chooseOption(within(access).getByRole("combobox", { name: "Projects this AI app can see" }), "All projects");
  fireEvent.click(within(access).getByRole("button", { name: "Save project access" }));
  await waitFor(() => expect(set).toHaveBeenCalledWith("c1", null));
});

it("saves an empty selection as no projects", async () => {
  overview.projects = [{ name: "Memoprism", key: "memoprism", keys: ["memoprism"] }];
  overview.clients[0].projectAllowlist = ["memoprism"];
  const set = vi.spyOn(api, "setMcpProjectAllowlist").mockResolvedValue(undefined);
  await agents();
  fireEvent.click(within(screen.getByRole("article", { name: "My editor" })).getByRole("button", { name: "Edit sharing" }));
  const access = within(await screen.findByRole("dialog", { name: "Sharing with My editor" })).getByRole("region", { name: "Project access" });
  fireEvent.click(within(access).getByRole("checkbox", { name: "Memoprism" }));
  fireEvent.click(within(access).getByRole("button", { name: "Save project access" }));
  await waitFor(() => expect(set).toHaveBeenCalledWith("c1", []));
});

it("says exactly what an app could read before the user lets it read the profile", async () => {
  vi.spyOn(api, "sharedProfile").mockResolvedValue({
    facts: [{ text: "Building a coffee tracking app", category: "interest", reason: null, ruledOut: null }, { text: "Client sites run on one server", category: "decision", reason: "One bill", ruledOut: "Serverless" }],
    notes: ["Prefers short answers"],
  });
  render(<ApprovalModal request={{ ...request, scope: "profile", range: undefined }} client={client} onDecided={vi.fn()} />);
  const dialog = screen.getByRole("dialog", { name: "Share with My editor?" });
  expect(dialog).toHaveTextContent("My editor wants to read the facts you approved.");
  expect(dialog).toHaveTextContent("The app says it is Cursor.");
  const list = await within(dialog).findByRole("list", { name: /What it could read now \(3\)/ });
  expect(list).toHaveTextContent("Building a coffee tracking app");
  expect(list).toHaveTextContent("Why: One bill · Ruled out: Serverless");
  expect(list).toHaveTextContent("Prefers short answers Your note");
  expect(api.sharedProfile).toHaveBeenCalledWith("c1");
  // One suggested answer, the narrowest one.
  const buttons = within(dialog).getAllByRole("button", { name: /allow|deny/i });
  expect(buttons.map((button) => button.textContent)).toEqual(["Allow once", "Always allow", "Deny", "Always deny"]);
  expect(buttons.filter((button) => button.getAttribute("data-variant") === "primary" || button.className.includes("primary"))).toEqual([buttons[0]]);
});

it("doesn't list the profile for a request that can't read it", () => {
  const read = vi.spyOn(api, "sharedProfile");
  render(<ApprovalModal request={request} client={client} onDecided={vi.fn()} />);
  render(<ApprovalModal request={{ ...request, kind: "connect" }} client={client} onDecided={vi.fn()} />);
  expect(read).not.toHaveBeenCalled();
});

it("offers Undo for a revoke, which takes effect at once", async () => {
  vi.spyOn(api, "revokeMcpClient").mockImplementation(async () => { overview.clients[0].status = "revoked"; return { undoId: "u1" }; });
  const undone = vi.spyOn(api, "undoChange").mockImplementation(async () => { overview.clients[0].status = "approved"; });
  await agents();
  const row = screen.getByRole("article", { name: "My editor" });
  fireEvent.click(within(row).getByRole("button", { name: "Revoke" }));
  expect(await within(row).findByText("revoked")).toBeInTheDocument();
  expect(undone).not.toHaveBeenCalled();
  fireEvent.click(await screen.findByRole("button", { name: "Undo: Revoked My editor. It can no longer read anything." }));
  await waitFor(() => expect(undone).toHaveBeenCalledWith("u1"));
  expect(await within(row).findByText("connected")).toBeInTheDocument();
});

it("lets a rotated token go back to the earlier one", async () => {
  vi.spyOn(api, "rotateMcpClientToken").mockResolvedValue({ client, token: "shown-once", snippets, undoId: "t1" });
  const undone = vi.spyOn(api, "undoChange").mockResolvedValue(undefined);
  await agents();
  fireEvent.click(within(screen.getByRole("article", { name: "My editor" })).getByRole("button", { name: /Make a new key/ }));
  fireEvent.click(await screen.findByRole("button", { name: "Undo and keep the earlier one" }));
  await waitFor(() => expect(undone).toHaveBeenCalledWith("t1"));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Undo and keep the earlier one" })).not.toBeInTheDocument());
});

it("adds itself to Claude Desktop on one press, with the hand-made way folded", async () => {
  vi.spyOn(api, "rotateMcpClientToken").mockResolvedValue({ client: { ...client, kind: "claude_desktop", label: "Claude Desktop", status: "pending" }, token: "shown-once", snippets });
  const connect = vi.spyOn(api, "connectClaudeDesktop").mockRejectedValueOnce(new Error("Claude Desktop's settings file isn't in the form Memoprism expects, so nothing was changed.")).mockResolvedValue(undefined);
  await agents();
  fireEvent.click(within(screen.getByRole("article", { name: "My editor" })).getByRole("button", { name: /Make a new key/ }));
  const dialog = await screen.findByRole("dialog", { name: "Connect Claude Desktop" });
  expect(within(dialog).getByText("Set it up by hand instead").closest("details")).not.toHaveAttribute("open");
  expect(connect).not.toHaveBeenCalled();
  fireEvent.click(within(dialog).getByRole("button", { name: "Add to Claude Desktop" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent("nothing was changed");
  fireEvent.click(within(dialog).getByRole("button", { name: "Add to Claude Desktop" }));
  expect(await within(dialog).findByText(/Quit Claude Desktop and open it again/)).toHaveTextContent("Memoprism asks you before it can read anything");
  expect(connect).toHaveBeenCalledWith("c1", "shown-once");
  expect(within(dialog).queryByRole("alert")).not.toBeInTheDocument();
});
