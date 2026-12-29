import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { ModelSetupStep, ModelStatusPanel } from "./components/LocalModel";
import { licenseApi } from "./components/AccountAccess";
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

describe("local model status in Settings", () => {
  it("follows live download progress and disappears once the model is ready", async () => {
    vi.mocked(api.modelStatus).mockResolvedValue(downloading(100_000_000));
    const events = captureModelEvents();
    render(<ModelStatusPanel />);

    expect(await screen.findByText("Status: Downloading (4%)")).toBeInTheDocument();
    expect(screen.getByText(/carries no personal data/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Retry/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Cancel|Delete/ })).not.toBeInTheDocument();

    events.emit(downloading(1_200_000_000));
    expect(screen.getByText("Status: Downloading (48%)")).toBeInTheDocument();
    expect(screen.getByRole("progressbar", { name: "Model download" })).toHaveAttribute("aria-valuenow", "48");
    expect(screen.getByText("1.2 GB of 2.5 GB")).toBeInTheDocument();

    events.emit({ state: "verifying" });
    expect(screen.getByText("Status: Verifying the download")).toBeInTheDocument();
    expect(screen.queryByRole("progressbar")).not.toBeInTheDocument();

    events.emit({ state: "ready" });
    expect(screen.queryByText(/Status:/)).not.toBeInTheDocument();
    expect(screen.queryByText("Local model")).not.toBeInTheDocument();
  });

  it("renders nothing when the model is ready", async () => {
    vi.mocked(api.modelStatus).mockResolvedValue({ state: "ready" });
    captureModelEvents();
    const { container } = render(<ModelStatusPanel />);

    await waitFor(() => expect(api.modelStatus).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });

  it("offers a retry after an error", async () => {
    vi.mocked(api.modelStatus).mockResolvedValue({ state: "error", detail: "Not enough free disk space." });
    captureModelEvents();
    const retry = vi.spyOn(api, "downloadModel").mockResolvedValue(info());
    render(<ModelStatusPanel />);

    expect(await screen.findByText("Status: Error: Not enough free disk space.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry download" }));
    await waitFor(() => expect(retry).toHaveBeenCalledOnce());
  });

  it("does not offer a download in a build without the model runtime", async () => {
    vi.mocked(api.modelInfo).mockResolvedValue(info({ runtimeAvailable: false }));
    captureModelEvents();
    render(<ModelStatusPanel />);

    expect(await screen.findByText(/doesn’t include the model runtime/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Retry/ })).not.toBeInTheDocument();
  });

  it("falls back to polling when no event arrives and unsubscribes on unmount", async () => {
    vi.useFakeTimers();
    try {
      const events = captureModelEvents();
      const { unmount } = render(<ModelStatusPanel />);
      await act(async () => { await vi.advanceTimersByTimeAsync(0); });
      expect(screen.getByText("Status: Waiting to download")).toBeInTheDocument();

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
  it("shows the download that is already running, without a download button", async () => {
    vi.mocked(api.modelStatus).mockResolvedValue(downloading(250_000_000));
    const events = captureModelEvents();
    const download = vi.spyOn(api, "downloadModel");
    render(<ModelSetupStep />);

    expect(await screen.findByRole("heading", { name: "Downloading the local model (≈2.5 GB)." })).toBeInTheDocument();
    expect(screen.getByText(/none of your data is sent/)).toBeInTheDocument();
    expect(screen.getByText(/continue setup while it downloads/)).toBeInTheDocument();
    expect(screen.getByRole("progressbar", { name: "Model download" })).toHaveAttribute("aria-valuenow", "10");
    expect(screen.queryByRole("button")).not.toBeInTheDocument();

    events.emit({ state: "ready" });
    expect(screen.getByRole("heading", { name: "The local model is ready." })).toBeInTheDocument();
    expect(download).not.toHaveBeenCalled();
  });

  it("offers to try again when the download failed", async () => {
    vi.mocked(api.modelStatus).mockResolvedValue({ state: "error", detail: "The network connection was lost." });
    captureModelEvents();
    const retry = vi.spyOn(api, "downloadModel").mockResolvedValue(info());
    render(<ModelSetupStep />);

    expect(await screen.findByRole("alert")).toHaveTextContent("The network connection was lost.");
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(retry).toHaveBeenCalledOnce());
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

    expect(await screen.findByText(/The local model downloads from Hugging Face \(about 2\.5 GB\).*Search works during download/)).toBeInTheDocument();
    fireEvent.click((await screen.findAllByRole("checkbox"))[0]);
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    expect(await screen.findByText("Excluded apps, sites and times are never recorded.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Skip" }));
    expect(await screen.findByRole("heading", { name: /Downloading the local model/ })).toBeInTheDocument();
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
    vi.spyOn(licenseApi, "status").mockResolvedValue({ active: true, expiresAt: null, email: null });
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
    expect(api.searchWork).toHaveBeenCalledWith("What did I do today?");
    expect(chat).not.toHaveBeenCalled();
  });

  it("says the model is not ready yet before its download starts", async () => {
    await renderNowWithModel({ state: "notInstalled" });

    expect(await screen.findByText(/On-device answers aren't ready yet\./)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Model status" })).toHaveAttribute("href", "#/settings");
  });

  it("calls chat once the model is ready", async () => {
    const chat = await renderNowWithModel({ state: "ready" });
    chat.mockResolvedValue({ message: { id: "a", role: "assistant", content: "You worked on Tauri.", createdAt: new Date().toISOString() }, retrievedMemories: [] });

    fireEvent.click(await screen.findByRole("button", { name: "Ask" }));

    expect(await screen.findByText("You worked on Tauri.")).toBeInTheDocument();
    expect(screen.queryByText(/On-device answers/)).not.toBeInTheDocument();
  });
});
