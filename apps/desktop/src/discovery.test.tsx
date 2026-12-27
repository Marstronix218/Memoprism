import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { DiscoveryPage } from "./pages/DiscoveryPage";
import { KnowledgePage } from "./pages/KnowledgePage";
import { WorkflowEditor } from "./pages/WorkflowEditor";
import { clearResourceCache } from "./hooks/useResource";
import { api } from "./lib/api";
import { mockDashboard } from "./lib/mockData";
import { chooseOption } from "./test/select";
import type { InterviewGraph, InterviewSession, ThreadContext, WorkflowDocument } from "./types";

const workflow: WorkflowDocument = {
  id: "workflow-1", sessionId: "session-1", name: "Invoice reconciliation", description: "Match Friday invoices", businessGoal: "Accurate records", trigger: "Friday", actors: ["Me"], steps: [
    { id: "receive", name: "Receive invoices", description: "Collect incoming invoices", actor: "Me", application: "Mail", inputs: [], outputs: ["Invoices"], dependsOn: [], decision: null, requiresApproval: false, evidence: ["I receive invoices every Friday."], confidence: 0.8 },
    { id: "compare", name: "Compare records", description: "Check accounting totals", actor: "Me", application: "Accounting", inputs: ["Invoices"], outputs: ["Reconciliation"], dependsOn: ["receive"], decision: "Do totals match?", requiresApproval: true, evidence: [], confidence: 0.7 },
  ], applications: ["Mail", "Accounting"], resources: [], inputs: ["Invoices"], outputs: ["Report"], decisions: [], dependencies: [], approvals: [], exceptions: [], bottlenecks: ["Manual comparison"], frequency: "Weekly", estimatedMinutes: 30, desiredOutcome: "Matched balances", automationOpportunities: ["Prepare a comparison draft"], evidence: [{ source: "user_reported", detail: "I reconcile invoices on Friday" }], confidence: 0.8, confirmed: false, updatedAt: 100,
};
const context: ThreadContext = { version: 1, subject: "Finance", signalCount: 2, apps: ["Mail", "Accounting"], modifiedFiles: [], events: [] };
const session: InterviewSession = { id: "session-1", status: "active", threadContext: context, messages: [{ role: "assistant", content: "Which records do you compare?", createdAt: 100 }], workflow, missingInformation: ["Exceptions"], createdAt: 100, updatedAt: 100, revision: 1 };
const graph: InterviewGraph = { sessionId: "session-1", revision: 1, nodes: [{ id: "node-1", kind: "Workflow", label: workflow.name, description: "Invoice process", evidence: [{ sourceType: "interview", sourceRef: "session-1", timestamp: "100", confidence: 0.8, status: "user_reported", userConfirmed: false, detail: "User described invoices" }] }], edges: [] };

beforeEach(() => {
  vi.restoreAllMocks();
  (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {};
  vi.spyOn(api, "dashboard").mockResolvedValue(mockDashboard);
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "ready" });
  vi.spyOn(api, "discoverySessions").mockResolvedValue([]);
  vi.spyOn(api, "discoveredWorkflows").mockResolvedValue([structuredClone(workflow)]);
  vi.spyOn(api, "interviewGraph").mockResolvedValue(graph);
  vi.spyOn(api, "interviewGraphHistory").mockResolvedValue([{ revision: 1, timestamp: "100", nodes: 1, edges: 0 }]);
});

function renderDiscovery() { return render(<DiscoveryPage threadContexts={() => [context]} />); }

describe("Workflow Discovery", () => {
  it("starts from an existing thread, answers adaptively, and persists pause and resume", async () => {
    const start = vi.spyOn(api, "startDiscovery").mockResolvedValue(structuredClone(session));
    const advance = vi.spyOn(api, "advanceDiscovery").mockResolvedValue({ ...session, messages: [...session.messages, { role: "user", content: "Our ledger", createdAt: 101 }, { role: "assistant", content: "What happens when amounts differ?", createdAt: 101 }] });
    const status = vi.spyOn(api, "setDiscoveryStatus").mockImplementation(async (_, value) => ({ ...session, status: value }));
    renderDiscovery();
    await chooseOption(screen.getByRole("combobox", { name: /Work thread/ }), "Finance");
    fireEvent.click(screen.getByRole("button", { name: "Start interview" }));
    await screen.findByText("Which records do you compare?");
    expect(start).toHaveBeenCalledWith("", context);
    fireEvent.change(screen.getByLabelText("Your answer"), { target: { value: "Our ledger" } });
    fireEvent.click(screen.getByRole("button", { name: "Send answer" }));
    await screen.findByText("What happens when amounts differ?");
    expect(advance).toHaveBeenCalledWith("session-1", "answer", "Our ledger");
    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    await screen.findByRole("button", { name: "Resume interview" });
    expect(status).toHaveBeenCalledWith("session-1", "paused");
    fireEvent.click(screen.getByRole("button", { name: "Resume interview" }));
    await screen.findByLabelText("Your answer");
    expect(status).toHaveBeenCalledWith("session-1", "active");
  });

  it("loads saved sessions and permits local finishing while the model is unavailable", async () => {
    vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "notInstalled" });
    vi.spyOn(api, "discoverySessions").mockResolvedValue([session]);
    const advance = vi.spyOn(api, "advanceDiscovery").mockResolvedValue({ ...session, status: "completed" });
    renderDiscovery();
    fireEvent.click(await screen.findByRole("button", { name: /Invoice reconciliation.*active/ }));
    expect(screen.getByRole("button", { name: "Send answer" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Finish & review" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Finish & review" }));
    await screen.findByRole("button", { name: "Review workflow" });
    expect(advance).toHaveBeenCalledWith("session-1", "end", undefined);
  });

  it("keeps an unsent answer after a model failure and allows retry", async () => {
    vi.spyOn(api, "discoverySessions").mockResolvedValue([session]);
    vi.spyOn(api, "advanceDiscovery").mockRejectedValue(new Error("The local model isn't ready yet."));
    renderDiscovery();
    fireEvent.click(await screen.findByRole("button", { name: /Invoice reconciliation.*active/ }));
    fireEvent.change(screen.getByLabelText("Your answer"), { target: { value: "Our ledger" } });
    fireEvent.click(screen.getByRole("button", { name: "Send answer" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("The local model isn't ready yet.");
    expect(screen.getByLabelText("Your answer")).toHaveValue("Our ledger");
    expect(screen.getByRole("button", { name: "Send answer" })).toBeEnabled();
  });

  const answered: InterviewSession = { ...session, revision: 2, messages: [...session.messages, { role: "user", content: "Our ledger", createdAt: 101 }, { role: "assistant", content: "What happens when amounts differ?", createdAt: 101 }] };
  async function sendAnswer() {
    let resolve!: (value: InterviewSession) => void;
    vi.spyOn(api, "advanceDiscovery").mockReturnValue(new Promise((done) => { resolve = done; }));
    fireEvent.click(await screen.findByRole("button", { name: /Invoice reconciliation.*active/ }));
    fireEvent.change(screen.getByLabelText("Your answer"), { target: { value: "Our ledger" } });
    fireEvent.click(screen.getByRole("button", { name: "Send answer" }));
    await screen.findByText(/preparing your next question/);
    return (value: InterviewSession) => act(async () => resolve(value));
  }

  it("lets the user stop waiting, keeps the answer and ignores the late question", async () => {
    vi.spyOn(api, "discoverySessions").mockResolvedValue([session]);
    const status = vi.spyOn(api, "setDiscoveryStatus").mockResolvedValue({ ...session, revision: 2 });
    renderDiscovery();
    const finish = await sendAnswer();
    fireEvent.click(screen.getByRole("button", { name: "Stop waiting" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Send answer" })).toBeEnabled());
    // Re-asserting the status moves the revision on, so the native side refuses the late answer.
    expect(status).toHaveBeenCalledWith("session-1", "active");
    expect(screen.getByLabelText("Your answer")).toHaveValue("Our ledger");
    await finish(answered);
    expect(screen.queryByText("What happens when amounts differ?")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Your answer")).toHaveValue("Our ledger");
  });

  it("lets the user open another interview while waiting and files the late question under its own", async () => {
    const other: InterviewSession = { ...session, id: "session-2", messages: [{ role: "assistant", content: "Who sends the report?", createdAt: 100 }], workflow: { ...workflow, id: "workflow-2", sessionId: "session-2", name: "Weekly report" } };
    vi.spyOn(api, "discoverySessions").mockResolvedValue([session, other]);
    renderDiscovery();
    const finish = await sendAnswer();
    fireEvent.click(screen.getByRole("button", { name: /Weekly report/ }));
    fireEvent.change(screen.getByLabelText("Your answer"), { target: { value: "My manager" } });
    await finish(answered);
    expect(screen.getByText("Who sends the report?")).toBeInTheDocument();
    expect(screen.getByLabelText("Your answer")).toHaveValue("My manager");
    expect(screen.queryByText("What happens when amounts differ?")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Invoice reconciliation/ }));
    expect(screen.getByText("What happens when amounts differ?")).toBeInTheDocument();
    expect(screen.getByLabelText("Your answer")).toHaveValue("");
  });

  it("keeps waiting for an answer after leaving the page and coming back", async () => {
    const load = vi.spyOn(api, "discoverySessions").mockResolvedValue([session]);
    const first = renderDiscovery();
    const finish = await sendAnswer();
    first.unmount();
    renderDiscovery();
    fireEvent.click(await screen.findByRole("button", { name: /Invoice reconciliation/ }));
    expect(screen.getByRole("button", { name: "Send answer" })).toBeDisabled();
    load.mockResolvedValue([answered]);
    await finish(answered);
    expect(await screen.findByText("What happens when amounts differ?")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByLabelText("Your answer")).toBeEnabled());
  });

  async function failWhileAway() {
    vi.spyOn(api, "discoverySessions").mockResolvedValue([session]);
    let reject!: (cause: Error) => void;
    vi.spyOn(api, "advanceDiscovery").mockReturnValue(new Promise((_, fail) => { reject = fail; }));
    const page = renderDiscovery();
    fireEvent.click(await screen.findByRole("button", { name: /Invoice reconciliation/ }));
    fireEvent.change(screen.getByLabelText("Your answer"), { target: { value: "Our ledger" } });
    fireEvent.click(screen.getByRole("button", { name: "Send answer" }));
    page.unmount();
    await act(async () => reject(new Error("The model took too long.")));
  }

  it("restores an answer that failed while the user was away, until it has been shown", async () => {
    await failWhileAway();
    // Coming back without opening the interview does not use the failure up.
    const visit = renderDiscovery();
    await screen.findByRole("button", { name: /Invoice reconciliation/ });
    visit.unmount();
    const back = renderDiscovery();
    fireEvent.click(await screen.findByRole("button", { name: /Invoice reconciliation/ }));
    expect(screen.getByRole("alert")).toHaveTextContent("The model took too long.");
    expect(screen.getByLabelText("Your answer")).toHaveValue("Our ledger");
    expect(screen.getByRole("button", { name: "Send answer" })).toBeEnabled();
    back.unmount();
    renderDiscovery();
    fireEvent.click(await screen.findByRole("button", { name: /Invoice reconciliation/ }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("drops an answer that failed while away when all data is deleted", async () => {
    await failWhileAway();
    clearResourceCache("delete_all_data");
    renderDiscovery();
    fireEvent.click(await screen.findByRole("button", { name: /Invoice reconciliation/ }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Your answer")).toHaveValue("");
  });

  it("scrolls a new question into view and returns focus to the answer box", async () => {
    vi.spyOn(api, "discoverySessions").mockResolvedValue([session]);
    renderDiscovery();
    const finish = await sendAnswer();
    const scroll = vi.spyOn(Element.prototype, "scrollIntoView");
    await finish(answered);
    const question = screen.getByText("What happens when amounts differ?").closest("article");
    expect(scroll.mock.contexts).toContain(question);
    expect(screen.getByLabelText("Your answer")).toHaveFocus();
  });

  it("counts one area properly and tells interviews with the same name apart", async () => {
    const twin: InterviewSession = { ...session, id: "session-2", workflow: { ...workflow, id: "workflow-2", sessionId: "session-2", applications: ["Sheets"], steps: [] } };
    vi.spyOn(api, "discoverySessions").mockResolvedValue([session, twin]);
    renderDiscovery();
    fireEvent.click(await screen.findByRole("button", { name: /Invoice reconciliation.*Mail, Accounting/ }));
    expect(screen.getByRole("button", { name: /Invoice reconciliation.*Sheets/ })).toBeInTheDocument();
    expect(screen.getByText("1 area still needs clarification")).toBeInTheDocument();
  });

  it("offers one retry when the saved interviews fail to load", async () => {
    vi.spyOn(api, "discoverySessions").mockRejectedValueOnce(new Error("Saved interviews are unavailable.")).mockResolvedValue([session]);
    renderDiscovery();
    fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("button", { name: /Invoice reconciliation.*active/ })).toBeInTheDocument();
  });

  it("deletes a saved interview only after the explicit delete control", async () => {
    vi.spyOn(api, "discoverySessions").mockResolvedValue([session]);
    const remove = vi.spyOn(api, "deleteDiscovery").mockResolvedValue(undefined);
    renderDiscovery();
    fireEvent.click(await screen.findByRole("button", { name: /Invoice reconciliation.*active/ }));
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(remove).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Delete interview" }));
    await waitFor(() => expect(remove).toHaveBeenCalledWith("session-1"));
    expect(await screen.findByRole("button", { name: "Start interview" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Invoice reconciliation.*active/ })).not.toBeInTheDocument();
  });

  it("discloses browser unavailability without offering fake persistence", async () => {
    delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    renderDiscovery();
    expect(screen.getByText("Open Workflow Discovery in the desktop app")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Start interview" })).not.toBeInTheDocument();
    await expect(api.startDiscovery("invoice work")).rejects.toThrow("requires the desktop app");
  });
});

describe("Workflow knowledge and corrections", () => {
  it("inspects graph sources and requests a historical revision", async () => {
    render(<KnowledgePage />);
    await screen.findByRole("button", { name: /Workflow.*Invoice reconciliation/ });
    fireEvent.click(screen.getByRole("button", { name: /Workflow.*Invoice reconciliation/ }));
    expect(screen.getByText("User described invoices")).toBeInTheDocument();
    await chooseOption(screen.getByRole("combobox", { name: /Graph revision/ }), "Revision 1");
    await waitFor(() => expect(api.interviewGraph).toHaveBeenLastCalledWith("session-1", 1));
    expect(screen.getByText(/Inspecting historical evidence/)).toBeInTheDocument();
  });

  it("saves explicit corrections and confirmation without authorizing automation", async () => {
    const save = vi.spyOn(api, "saveDiscoveredWorkflow").mockImplementation(async (value) => value);
    const onSaved = vi.fn();
    render(<WorkflowEditor workflow={workflow} onClose={vi.fn()} onSaved={onSaved} />);
    fireEvent.change(screen.getByLabelText("Business goal"), { target: { value: "Prevent duplicate payment" } });
    fireEvent.click(screen.getByLabelText("I confirm this workflow describes my work"));
    fireEvent.click(screen.getByRole("button", { name: "Save workflow" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(save.mock.calls[0][0]).toMatchObject({ businessGoal: "Prevent duplicate payment", confirmed: true, updatedAt: 100 });
  });

  it("limits dependencies to earlier steps and removes invalid dependencies after reordering", async () => {
    const save = vi.spyOn(api, "saveDiscoveredWorkflow").mockImplementation(async (value) => value);
    render(<WorkflowEditor workflow={workflow} onClose={vi.fn()} onSaved={vi.fn()} />);
    const firstStep = screen.getByRole("heading", { name: "Step 1" }).closest("section")!;
    expect(within(firstStep).queryByLabelText("Compare records")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Move step 2 up" }));
    fireEvent.click(screen.getByRole("button", { name: "Save workflow" }));
    await waitFor(() => expect(save).toHaveBeenCalled());
    expect(save.mock.calls[0][0].steps[0]).toMatchObject({ id: "compare", dependsOn: [] });
  });
});
