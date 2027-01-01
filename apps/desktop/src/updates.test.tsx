import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import App from "./App";
import { AccountAccess, licenseApi } from "./components/AccountAccess";
import { UpdateNotice, UpdateSettings } from "./components/Updates";
import { api } from "./lib/api";
import { mockSettings } from "./lib/mockData";
import type { SettingsData, UpdateStatus } from "./types";

const none: UpdateStatus = { currentVersion: "0.1.1", available: null };
const found = (version = "0.2.0", notes: string | null = "Faster search."): UpdateStatus => ({ currentVersion: "0.1.1", available: { version, notes } });
let checked: (status: UpdateStatus) => void;

beforeEach(() => {
  vi.spyOn(api, "updateStatus").mockResolvedValue(none);
  vi.spyOn(api, "onUpdateStatus").mockImplementation(async (handler) => { checked = handler; return () => undefined; });
});

async function notice(status: UpdateStatus) {
  render(<UpdateNotice />);
  await act(async () => undefined);
  act(() => checked(status));
}

function Settings({ initial = mockSettings }: { initial?: SettingsData }) {
  const [settings, setSettings] = useState<SettingsData>(structuredClone(initial));
  return <><UpdateSettings settings={settings} onSaved={setSettings} /><UpdateNotice /></>;
}

it("says nothing until a new version is found, then offers it without a dialog", async () => {
  const install = vi.spyOn(api, "installUpdate").mockResolvedValue(undefined);
  await notice(none);
  expect(screen.queryByText("Update ready")).not.toBeInTheDocument();
  act(() => checked(found()));
  expect(screen.getByText("Update ready")).toBeInTheDocument();
  expect(screen.getByText("Memoprism 0.2.0 is out. You have 0.1.1.")).toBeInTheDocument();
  expect(screen.getByText("Faster search.")).toBeInTheDocument();
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  expect(install).not.toHaveBeenCalled();
});

it("shows an update found before the window was ready", async () => {
  vi.mocked(api.updateStatus).mockResolvedValue(found());
  render(<UpdateNotice />);
  expect(await screen.findByText("Update ready")).toBeInTheDocument();
});

it("shows notes as plain text", async () => {
  await notice(found("0.2.0", "<b>Bold</b> [link](https://example.com)"));
  expect(screen.getByText("<b>Bold</b> [link](https://example.com)")).toBeInTheDocument();
  expect(screen.queryByRole("link")).not.toBeInTheDocument();
});

it("stays away after Later until there is a newer version", async () => {
  await notice(found());
  fireEvent.click(screen.getByRole("button", { name: "Later" }));
  expect(screen.queryByText("Update ready")).not.toBeInTheDocument();
  act(() => checked(found()));
  expect(screen.queryByText("Update ready")).not.toBeInTheDocument();
  act(() => checked(found("0.3.0")));
  expect(screen.getByText(/Memoprism 0\.3\.0 is out/)).toBeInTheDocument();
});

it("shows progress after one click and can't be started twice", async () => {
  let progress!: (percent: number) => void;
  const install = vi.spyOn(api, "installUpdate").mockImplementation((onProgress) => { progress = onProgress; return new Promise(() => undefined); });
  await notice(found());
  fireEvent.click(screen.getByRole("button", { name: "Update and restart" }));
  expect(install).toHaveBeenCalledOnce();
  expect(screen.queryByRole("button")).not.toBeInTheDocument();
  act(() => progress(40));
  expect(screen.getByRole("progressbar", { name: "Update download" })).toHaveAttribute("aria-valuenow", "40");
  expect(screen.getByText("Downloading. You can keep working.")).toBeInTheDocument();
  act(() => progress(100));
  expect(screen.getByText("Installing. Memoprism will restart.")).toBeInTheDocument();
});

it("says what went wrong with an update and lets the user try again", async () => {
  const install = vi.spyOn(api, "installUpdate").mockRejectedValue("The update didn't pass its security check, so it wasn't installed. Nothing has changed.");
  await notice(found());
  fireEvent.click(screen.getByRole("button", { name: "Update and restart" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("didn't pass its security check");
  fireEvent.click(screen.getByRole("button", { name: "Update and restart" }));
  await waitFor(() => expect(install).toHaveBeenCalledTimes(2));
});

it("checks from Settings, shows the version and brings back an update put off", async () => {
  vi.mocked(api.updateStatus).mockResolvedValue(found());
  const check = vi.spyOn(api, "checkForUpdates").mockResolvedValue(found());
  render(<Settings />);
  expect(await screen.findByText("Version 0.1.1")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Later" }));
  expect(check).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));
  expect(await screen.findByText("Memoprism 0.2.0 is ready to install.")).toBeInTheDocument();
  expect(screen.getByText("Update ready")).toBeInTheDocument();
});

it("says when a manual check finds nothing and when it fails", async () => {
  const check = vi.spyOn(api, "checkForUpdates").mockResolvedValue(none);
  render(<Settings />);
  const button = screen.getByRole("button", { name: "Check for updates" });
  fireEvent.click(button);
  expect(await screen.findByText("No newer version was found.")).toBeInTheDocument();
  check.mockRejectedValue("Couldn't check for updates. Check your connection and try again.");
  fireEvent.click(button);
  expect(await screen.findByRole("alert")).toHaveTextContent("Couldn't check for updates.");
  expect(screen.queryByText("No newer version was found.")).not.toBeInTheDocument();
});

it("turns automatic checks off, and says what a check reveals", async () => {
  const save = vi.spyOn(api, "setUpdateChecks").mockImplementation(async (enabled) => ({ ...mockSettings, updateChecksEnabled: enabled }));
  render(<Settings />);
  const toggle = screen.getByRole("switch", { name: /Check for updates automatically/ });
  expect(toggle).toBeChecked();
  expect(screen.getByText(/The site sees your IP address/)).toBeInTheDocument();
  fireEvent.click(toggle);
  await waitFor(() => expect(toggle).not.toBeChecked());
  expect(save).toHaveBeenCalledExactlyOnceWith(false);
});

it("still offers updates when beta access has ended", async () => {
  Object.assign(window, { __TAURI_INTERNALS__: {} });
  vi.spyOn(licenseApi, "status").mockResolvedValue({ active: false, expiresAt: 1, email: "tester@example.com" });
  vi.mocked(api.updateStatus).mockResolvedValue(found());
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  await screen.findByRole("heading", { name: "Your beta access has ended." });
  expect(await screen.findByRole("button", { name: "Update and restart" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Check for updates" })).toBeEnabled();
});

it("says at the end of setup that Memoprism looks for updates", async () => {
  localStorage.clear();
  render(<App />);
  for (let step = 1; step < 5; step++) {
    await screen.findByText(`${step} of 5`);
    const next = screen.getByRole("button", { name: step === 3 ? "Skip" : "Continue" });
    await waitFor(() => expect(next).toBeEnabled());
    fireEvent.click(next);
  }
  expect(await screen.findByText(/asks memoprism\.com for a new version\. The site sees your IP address\. You can turn this off in Settings/)).toBeInTheDocument();
});

it("offers the off switch on the sign-in screen, and starts over when the data is deleted", async () => {
  Object.assign(window, { __TAURI_INTERNALS__: {} });
  vi.spyOn(licenseApi, "status").mockResolvedValue({ active: false, expiresAt: null, email: null });
  let enabled = true;
  vi.spyOn(api, "settings").mockImplementation(async () => ({ ...mockSettings, updateChecksEnabled: enabled }));
  const save = vi.spyOn(api, "setUpdateChecks").mockImplementation(async (next) => ({ ...mockSettings, updateChecksEnabled: (enabled = next) }));
  vi.spyOn(api, "deleteAllData").mockImplementation(async () => { enabled = true; });
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  const toggle = () => screen.findByRole("switch", { name: /Check for updates automatically/ });
  expect(await toggle()).toBeChecked();
  expect(screen.getByText(/The site sees your IP address/)).toBeInTheDocument();
  fireEvent.click(await toggle());
  await waitFor(async () => expect(await toggle()).not.toBeChecked());
  expect(save).toHaveBeenCalledExactlyOnceWith(false);
  fireEvent.click(screen.getByRole("button", { name: "Delete local data" }));
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  await screen.findByText("Your local Memoprism data was deleted.");
  await waitFor(async () => expect(await toggle()).toBeChecked());
});

it("counts the text about update checks as read only once all of it is in view", () => {
  const disclosed = vi.spyOn(api, "updateChecksDisclosed").mockResolvedValue(undefined);
  let scroll!: (...ratios: number[]) => void;
  const disconnect = vi.fn();
  vi.stubGlobal("IntersectionObserver", class {
    constructor(report: (entries: { intersectionRatio: number }[]) => void) { scroll = (...ratios) => report(ratios.map((intersectionRatio) => ({ intersectionRatio }))); }
    observe() {}
    disconnect = disconnect;
  });
  render(<Settings />);
  scroll(0);
  scroll(0.5);
  expect(disclosed).not.toHaveBeenCalled();
  scroll(0, 1); // Both can arrive in one report.
  expect(disclosed).toHaveBeenCalledOnce();
  expect(disconnect).toHaveBeenCalled();
  vi.unstubAllGlobals();
});
