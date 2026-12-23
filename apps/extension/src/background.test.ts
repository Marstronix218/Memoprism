import { afterEach, expect, it, vi } from "vitest";
import { DEFAULT_CONFIG } from "./shared/config";
import type { ActiveSession, ExtensionConfig, NativeResponse } from "./shared/types";

const state = vi.hoisted(() => ({
  config: {} as ExtensionConfig,
  session: undefined as ActiveSession | undefined,
  response: {} as NativeResponse,
  message: undefined as ((message: unknown, sender: unknown, respond: (value: unknown) => void) => void) | undefined,
}));
vi.mock("./background/storage", () => ({
  loadConfig: async () => state.config,
  saveConfig: async (config: ExtensionConfig) => { state.config = config; },
  loadSession: async () => state.session,
  saveSession: vi.fn(async (session?: ActiveSession) => { state.session = session; }),
  loadConnection: async () => ({ state: "connected", message: "Connected" }),
  saveConnection: vi.fn(),
}));
vi.mock("./background/transport", async (original) => ({
  ...await original<typeof import("./background/transport")>(),
  testConnection: vi.fn(async () => state.response),
  sendEvents: vi.fn(),
}));

import { saveSession } from "./background/storage";
import { sendEvents } from "./background/transport";

afterEach(() => { vi.unstubAllGlobals(); });

it("drops the open session and queued activity on desktop pause and polls for automatic resume", async () => {
  state.config = { ...DEFAULT_CONFIG, collectionEnabled: true, browserProfileId: "Default", pairingToken: "paired" };
  state.response = { protocolVersion: 1, requestId: "test", ok: true, collectionEnabled: false, excludedDomains: [] };
  state.session = { tabId: 1, windowId: 1, url: "https://previous.example/", title: "Previous", incognito: false, startedAt: new Date(Date.now() - 60_000).toISOString(), lastObservedAt: new Date().toISOString() };
  const listener = { addListener: vi.fn() };
  const onAlarm = { addListener: vi.fn() };
  vi.stubGlobal("chrome", {
    runtime: { onMessage: { addListener: (handler: typeof state.message) => { state.message = handler; } }, onInstalled: listener, onStartup: listener },
    tabs: { query: async () => [{ id: 1, windowId: 1, url: "https://example.com/", title: "Example", incognito: false }], onActivated: listener, onUpdated: listener, onRemoved: listener },
    windows: { getLastFocused: async () => ({ focused: true, id: 1 }), WINDOW_ID_NONE: -1, onFocusChanged: listener },
    alarms: { create: vi.fn(), onAlarm },
    action: { setBadgeText: vi.fn(), setBadgeBackgroundColor: vi.fn(), setTitle: vi.fn() },
  });
  await import("./background");
  await vi.waitFor(() => expect(state.config.desktopCollectionAllowed).toBe(false));
  await vi.waitFor(() => expect(state.session).toBeUndefined());
  expect(saveSession).toHaveBeenCalledWith(undefined);
  expect(sendEvents).not.toHaveBeenCalled();
  state.response = { ...state.response, collectionEnabled: true };
  const heartbeat = onAlarm.addListener.mock.calls[0]![0] as (alarm: { name: string }) => void;
  heartbeat({ name: "hushprism-heartbeat" });
  await vi.waitFor(() => expect(state.config.desktopCollectionAllowed).toBe(true));
  await vi.waitFor(() => expect(state.session).toBeDefined());
  expect(state.config.collectionEnabled).toBe(true);
  expect(sendEvents).toHaveBeenLastCalledWith(expect.anything(), []);
});
