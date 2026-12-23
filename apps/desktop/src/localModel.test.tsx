import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { LocalModelCard, ModelSetupStep } from "./components/LocalModel";
import { api } from "./lib/api";
import { mockBrowsers, mockDashboard, mockModelInfo, mockProfile, mockSettings } from "./lib/mockData";
import type { ModelInfo, ModelStatus } from "./types";

const total = mockModelInfo.sizeBytes;
const downloading = (bytes: number): ModelStatus => ({
  state: "downloading",
  detail: { progress: bytes / total, bytes, total },
});

/** Captures the live `model-status` subscription so tests can push events. */
function captureModelEvents() {
  const handlers: ((status: ModelStatus) => void)[] = [];
  const unlisten = vi.fn();
  vi.spyOn(api, "onModelStatus").mockImplementation(async (handler) => {
    handlers.push(handler);
    return unlisten;
  });
  return {
    unlisten,
    emit: (status: ModelStatus) => act(() => handlers.forEach((handler) => handler(status))),
  };
}

function info(overrides: Partial<ModelInfo> = {}): ModelInfo {
  return { ...structuredClone(mockModelInfo), ...overrides };
}

beforeEach(() => {
  vi.restoreAllMocks();
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "notInstalled" });
  vi.spyOn(api, "modelInfo").mockResolvedValue(info());
});

describe("local model settings card", () => {
  it("starts the download and follows live progress events", async () => {
    const events = captureModelEvents();
    const download = vi.spyOn(api, "downloadModel").mockResolvedValue(info());
    render(<LocalModelCard />);

    expect(await screen.findByText("Status: Not installed")).toBeInTheDocument();
    expect(screen.getByText("Qwen3 4B Instruct 2507 (Q4_K_M)")).toBeInTheDocument();
    expect(screen.getByText("Apache-2.0")).toBeInTheDocument();
    expect(screen.getByText("2.5 GB")).toBeInTheDocument();
    expect(screen.getByText(mockModelInfo.directory)).toBeInTheDocument();
    expect(screen.getByText(/carries no personal data/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /Download model \(≈2\.5 GB\)/ }));
    await waitFor(() => expect(download).toHaveBeenCalledOnce());

    events.emit(downloading(1_200_000_000));
    expect(screen.getByText("Status: Downloading (48%)")).toBeInTheDocument();
    expect(screen.getByRole("progressbar", { name: "Model download" })).toHaveAttribute("aria-valuenow", "48");
    expect(screen.getByText("1.2 GB of 2.5 GB")).toBeInTheDocument();

    events.emit({ state: "verifying" });
    expect(screen.getByText("Status: Verifying the download")).toBeInTheDocument();
    expect(screen.queryByRole("progressbar")).not.toBeInTheDocument();

    events.emit({ state: "ready" });
    expect(screen.getByText("Status: Ready")).toBeInTheDocument();
  });

  it("cancels an active download", async () => {
    vi.mocked(api.modelStatus).mockResolvedValue(downloading(500_000_000));
    captureModelEvents();
    const cancel = vi.spyOn(api, "cancelModelDownload").mockResolvedValue(info({ partialBytes: 500_000_000 }));
    render(<LocalModelCard />);

    fireEvent.click(await screen.findByRole("button", { name: "Cancel download" }));
    await waitFor(() => expect(cancel).toHaveBeenCalledOnce());
    expect(screen.queryByRole("button", { name: /Delete model/ })).not.toBeInTheDocument();
  });

  it("offers to resume a partial download and to delete it", async () => {
    vi.mocked(api.modelInfo).mockResolvedValue(info({ partialBytes: 1_000_000_000 }));
    captureModelEvents();
    const download = vi.spyOn(api, "downloadModel").mockResolvedValue(info({ partialBytes: 1_000_000_000 }));
    render(<LocalModelCard />);

    fireEvent.click(await screen.findByRole("button", { name: "Resume download (1.0 GB of 2.5 GB)" }));
    await waitFor(() => expect(download).toHaveBeenCalledOnce());
    expect(screen.getByRole("button", { name: /Delete model/ })).toBeInTheDocument();
  });

  it("deletes an installed model after confirmation", async () => {
    vi.mocked(api.modelStatus).mockResolvedValue({ state: "ready" });
    vi.mocked(api.modelInfo).mockResolvedValue(info({ installed: true, status: { state: "ready" } }));
    const events = captureModelEvents();
    const remove = vi.spyOn(api, "deleteModel").mockResolvedValue(info());
    render(<LocalModelCard />);

    fireEvent.click(await screen.findByRole("button", { name: /Delete model/ }));
    const dialog = screen.getByRole("dialog", { name: "Delete the local model?" });
    expect(dialog).toHaveTextContent("Your profile and activity stay.");
    fireEvent.click(within(dialog).getByRole("button", { name: /Delete model/ }));
    await waitFor(() => expect(remove).toHaveBeenCalledOnce());
    events.emit({ state: "notInstalled" });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(await screen.findByRole("button", { name: /Download model/ })).toBeInTheDocument();
  });

  it("offers a retry after an error", async () => {
    vi.mocked(api.modelStatus).mockResolvedValue({ state: "error", detail: "Not enough free disk space." });
    captureModelEvents();
    const retry = vi.spyOn(api, "downloadModel").mockResolvedValue(info());
    render(<LocalModelCard />);

    expect(await screen.findByText("Status: Error: Not enough free disk space.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(retry).toHaveBeenCalledOnce());
  });

  it("falls back to polling when no event arrives and unsubscribes on unmount", async () => {
    vi.useFakeTimers();
    try {
      const events = captureModelEvents();
      const { unmount } = render(<LocalModelCard />);
      await act(async () => { await vi.advanceTimersByTimeAsync(0); });
      expect(screen.getByText("Status: Not installed")).toBeInTheDocument();

      vi.mocked(api.modelStatus).mockResolvedValue({ state: "starting" });
      await act(async () => { await vi.advanceTimersByTimeAsync(5_000); });
      expect(screen.getByText("Status: Starting")).toBeInTheDocument();

      unmount();
      expect(events.unlisten).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("model onboarding step", () => {
  it("explains the download and shows progress while setup continues", async () => {
    const events = captureModelEvents();
    const download = vi.spyOn(api, "downloadModel").mockResolvedValue(info());
    render(<ModelSetupStep />);

    expect(await screen.findByRole("heading", { name: "Download the local model (≈2.5 GB)." })).toBeInTheDocument();
    expect(screen.getByText(/none of your data is sent/)).toBeInTheDocument();
    expect(screen.getByText(/continue setup while it downloads/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /Download the model/ }));
    await waitFor(() => expect(download).toHaveBeenCalledOnce());
    events.emit(downloading(250_000_000));
    expect(screen.getByRole("progressbar", { name: "Model download" })).toHaveAttribute("aria-valuenow", "10");
    expect(screen.queryByRole("button", { name: /Download the model/ })).not.toBeInTheDocument();

    events.emit({ state: "ready" });
    expect(screen.getByText("The local model is ready.")).toBeInTheDocument();
  });

  it("is part of the setup wizard and does not block finishing", async () => {
    localStorage.clear();
    window.location.hash = "";
    captureModelEvents();
    vi.spyOn(api, "browserProfiles").mockResolvedValue(structuredClone(mockBrowsers));
    vi.spyOn(api, "setBrowserProfiles").mockResolvedValue(undefined);
    vi.spyOn(api, "startBootstrap").mockResolvedValue({ phase: "complete", importedEvents: 0, progress: 100, message: "ready" });
    vi.spyOn(api, "setCollectionEnabled").mockResolvedValue(structuredClone(mockSettings));
    vi.spyOn(api, "recordProductEvent").mockResolvedValue(undefined);
    vi.spyOn(api, "settings").mockResolvedValue(structuredClone(mockSettings));
    vi.spyOn(api, "dashboard").mockResolvedValue(structuredClone(mockDashboard));
    vi.spyOn(api, "profile").mockResolvedValue(structuredClone(mockProfile));
    const download = vi.spyOn(api, "downloadModel");
    render(<App />);

    fireEvent.click((await screen.findAllByRole("checkbox"))[0]);
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    expect(await screen.findByText("Excluded apps, sites and times are never recorded.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    expect(await screen.findByRole("heading", { name: /Download the local model/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    fireEvent.click(screen.getByRole("button", { name: "Finish setup" }));

    expect(await screen.findByRole("heading", { level: 1, name: "Now" })).toBeInTheDocument();
    expect(download).not.toHaveBeenCalled();
  });
});

describe("features that need the model", () => {
  const searchResult = {
    query: "What did I do today?",
    rangeLabel: "today",
    terms: ["today"],
    hits: [{ kind: "activity" as const, title: "Tauri permissions guide", url: "https://example.com/tauri", appName: "Google Chrome", lastSeenAt: new Date().toISOString(), occurrences: 1 }],
  };

  async function renderNowWithModel(status: ModelStatus) {
    (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {};
    vi.mocked(api.modelStatus).mockResolvedValue(status);
    captureModelEvents();
    vi.spyOn(api, "settings").mockResolvedValue(structuredClone(mockSettings));
    vi.spyOn(api, "dashboard").mockResolvedValue(structuredClone(mockDashboard));
    vi.spyOn(api, "searchWork").mockResolvedValue(structuredClone(searchResult));
    const chat = vi.spyOn(api, "chat");
    window.location.hash = "#/dashboard";
    render(<App />);
    const input = await screen.findByRole("textbox", { name: "Ask about your work" });
    fireEvent.change(input, { target: { value: "What did I do today?" } });
    return chat;
  }

  it("explains that on-device answers are downloading and offers search meanwhile", async () => {
    await renderNowWithModel(downloading(1_000_000_000));

    expect(await screen.findByText(/On-device answers are downloading \(40%\)\./)).toBeInTheDocument();
    expect(screen.getByText(/Search still works\./)).toBeInTheDocument();
  });

  it("does not call chat while the model is not ready, and still shows search hits", async () => {
    const chat = await renderNowWithModel(downloading(1_000_000_000));
    await screen.findByText(/On-device answers are downloading/);

    fireEvent.click(screen.getByRole("button", { name: "Ask" }));

    expect(await screen.findByText("Tauri permissions guide")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Found in today" })).toBeInTheDocument();
    expect(screen.getByText(/The on-device model is downloading \(40%\)\. Until it's ready, here is what Memoprism found\./)).toBeInTheDocument();
    expect(api.searchWork).toHaveBeenCalledWith("What did I do today?", undefined);
    expect(chat).not.toHaveBeenCalled();
  });

  it("says the model is not set up when it was never installed", async () => {
    await renderNowWithModel({ state: "notInstalled" });

    expect(await screen.findByText(/On-device answers aren't set up\./)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Model settings" })).toHaveAttribute("href", "#/settings");
  });

  it("calls chat once the model is ready", async () => {
    const chat = await renderNowWithModel({ state: "ready" });
    chat.mockResolvedValue({ message: { id: "a", role: "assistant", content: "You worked on Tauri.", createdAt: new Date().toISOString() }, retrievedMemories: [] });

    fireEvent.click(await screen.findByRole("button", { name: "Ask" }));

    expect(await screen.findByText("You worked on Tauri.")).toBeInTheDocument();
    expect(screen.queryByText(/On-device answers/)).not.toBeInTheDocument();
  });
});
