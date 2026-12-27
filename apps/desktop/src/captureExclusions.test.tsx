import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import { CapturePauseControls } from "./components/CaptureControls";
import { ExclusionsSettings } from "./components/ExclusionsSettings";
import { api } from "./lib/api";
import { EXCLUSION_PRESETS } from "./lib/exclusions";
import { mockContextOverview, mockSettings } from "./lib/mockData";
import { AppStatusProvider } from "./state/AppStatus";
import type { CaptureState, SettingsData } from "./types";

beforeEach(() => {
  vi.spyOn(api, "recentApps").mockResolvedValue(["Mail"]);
  vi.spyOn(api, "previewExclusionPurge").mockResolvedValue({ activityEvents: 2, derivedItems: 1, total: 3 });
  vi.spyOn(api, "purgeExcludedData").mockResolvedValue({ activityEvents: 2, derivedItems: 1, total: 3 });
  vi.spyOn(api, "saveSettings").mockImplementation(async (patch) => ({ ...structuredClone(mockSettings), ...patch }));
});

function Exclusions() {
  const [settings, setSettings] = useState<SettingsData>({ ...structuredClone(mockSettings), excludedApps: [], excludedDomains: [], excludedTimeWindows: [] });
  return <ExclusionsSettings settings={settings} onSaved={setSettings} />;
}

it("saves normalized sites and offers a scoped purge after preview", async () => {
  render(<Exclusions />);
  expect(screen.getByText("Excluded apps, sites and times are never recorded.")).toBeInTheDocument();
  fireEvent.change(screen.getByRole("textbox", { name: "Site" }), { target: { value: "https://www.Example.com:8443/path" } });
  fireEvent.click(screen.getByRole("button", { name: "Add site" }));
  await screen.findByRole("dialog", { name: "Delete matching stored data?" });
  expect(api.saveSettings).toHaveBeenCalledWith(expect.objectContaining({ excludedDomains: ["example.com"] }));
  expect(api.previewExclusionPurge).toHaveBeenCalledWith({ domains: ["example.com"] });
  expect(api.purgeExcludedData).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Also delete 3 items already stored" }));
  await waitFor(() => expect(api.purgeExcludedData).toHaveBeenCalledWith({ domains: ["example.com"] }));
});

it("keeps stored data when requested and saves overnight weekday windows", async () => {
  render(<Exclusions />);
  fireEvent.click(screen.getByRole("button", { name: "Add time" }));
  await screen.findByRole("dialog");
  expect(api.previewExclusionPurge).toHaveBeenCalledWith({ timeWindows: [{ days: [1, 2, 3, 4, 5], startMinute: 1320, endMinute: 420 }] });
  fireEvent.click(screen.getByRole("button", { name: "Keep stored items" }));
  expect(api.purgeExcludedData).not.toHaveBeenCalled();
  expect(screen.getByText(/Stored items were kept/)).toBeInTheDocument();
});

it("excludes a suggested group with one press, folds it into one row, and removes only that group", async () => {
  render(<Exclusions />);
  fireEvent.change(screen.getByRole("textbox", { name: "Site" }), { target: { value: "mybank.example" } });
  fireEvent.click(screen.getByRole("button", { name: "Add site" }));
  fireEvent.click(await screen.findByRole("button", { name: "Keep stored items" }));

  fireEvent.click(screen.getByRole("button", { name: "Exclude Banking" }));
  fireEvent.click(await screen.findByRole("button", { name: "Keep stored items" }));
  const banking = EXCLUSION_PRESETS.find((preset) => preset.id === "banking")!;
  expect(api.saveSettings).toHaveBeenLastCalledWith(expect.objectContaining({ excludedDomains: ["mybank.example", ...banking.sites], excludedApps: [] }));
  // Only the user's own site is listed on its own.
  expect(within(screen.getByRole("list", { name: "Excluded sites" })).getAllByRole("listitem")).toHaveLength(1);

  fireEvent.click(screen.getByRole("button", { name: /^Banking excluded/ }));
  await waitFor(() => expect(api.saveSettings).toHaveBeenLastCalledWith(expect.objectContaining({ excludedDomains: ["mybank.example"] })));
  expect(await screen.findByRole("button", { name: "Exclude Banking" })).toBeInTheDocument();
});

it("changes nothing for someone who never pressed a suggestion", () => {
  render(<Exclusions />);
  for (const preset of EXCLUSION_PRESETS) expect(screen.getByRole("button", { name: `Exclude ${preset.label}` })).toBeInTheDocument();
  expect(api.saveSettings).not.toHaveBeenCalled();
});

it("rejects duplicate apps without another save", async () => {
  render(<Exclusions />);
  fireEvent.change(screen.getByRole("textbox", { name: "App name" }), { target: { value: "Mail.app" } });
  fireEvent.click(screen.getByRole("button", { name: "Add app" }));
  await screen.findByRole("dialog");
  fireEvent.click(screen.getByRole("button", { name: "Keep stored items" }));
  fireEvent.change(screen.getByRole("textbox", { name: "App name" }), { target: { value: "mail" } });
  fireEvent.click(screen.getByRole("button", { name: "Add app" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("already excluded");
  expect(api.saveSettings).toHaveBeenCalledTimes(1);
});

it.each(["1h", "tomorrow", "indefinite"] as const)("pauses with %s and resumes through shared state", async (request) => {
  vi.spyOn(api, "settings").mockResolvedValue(structuredClone(mockSettings));
  vi.spyOn(api, "contextOverview").mockResolvedValue(structuredClone(mockContextOverview));
  vi.spyOn(api, "captureState").mockResolvedValue({ state: "capturing", inExcludedWindow: false, label: "Capturing" });
  vi.spyOn(api, "onCaptureState").mockResolvedValue(() => undefined);
  const pause = vi.spyOn(api, "setCapturePause").mockImplementation(async (duration): Promise<CaptureState> => ({ state: duration === "resume" ? "capturing" : "paused", inExcludedWindow: false, label: "Paused" }));
  render(<AppStatusProvider><CapturePauseControls /></AppStatusProvider>);
  const names = { "1h": "Pause for 1 hour", tomorrow: "Pause until tomorrow", indefinite: "Pause until I resume" };
  fireEvent.click(await screen.findByRole("button", { name: names[request] }));
  fireEvent.click(await screen.findByRole("button", { name: "Resume capture" }));
  await waitFor(() => expect(pause).toHaveBeenLastCalledWith("resume"));
  expect(pause).toHaveBeenNthCalledWith(1, request);
});

it("names each weekday in full and says which days are chosen", () => {
  render(<Exclusions />);
  const days = within(screen.getByRole("group", { name: "Days to exclude" }));
  expect(days.getAllByRole("button").map((day) => [day.textContent, day.getAttribute("aria-label"), day.getAttribute("aria-pressed")])).toEqual([
    ["Mon", "Monday", "true"], ["Tue", "Tuesday", "true"], ["Wed", "Wednesday", "true"], ["Thu", "Thursday", "true"], ["Fri", "Friday", "true"],
    ["Sat", "Saturday", "false"], ["Sun", "Sunday", "false"],
  ]);
  expect(screen.getByText("Days to exclude: Weekdays")).toBeInTheDocument();
  fireEvent.click(days.getByRole("button", { name: "Tuesday" }));
  expect(screen.getByText("Days to exclude: Mon, Wed–Fri")).toBeInTheDocument();
});
