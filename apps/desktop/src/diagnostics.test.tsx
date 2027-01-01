import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { expect, it, vi } from "vitest";
import { DiagnosticsSettings, FeedbackButton } from "./components/DiagnosticsSettings";
import { api } from "./lib/api";
import { mockSettings } from "./lib/mockData";
import type { DiagnosticReport, SettingsData } from "./types";

function Settings() {
  const [settings, setSettings] = useState<SettingsData>(structuredClone(mockSettings));
  return <DiagnosticsSettings settings={settings} onSaved={setSettings} />;
}

it("keeps diagnostics off by default and requires review before opening mail", async () => {
  const report: DiagnosticReport = { version: "0.1.0", platform: "macos", architecture: "aarch64", periodDays: 30, crashes: 1, usage: null };
  vi.spyOn(api, "saveSettings").mockImplementation(async (patch) => ({ ...mockSettings, ...patch }));
  vi.spyOn(api, "diagnosticReport").mockResolvedValue(report);
  const mail = vi.spyOn(api, "openFeedback").mockResolvedValue(undefined);
  render(<Settings />);
  expect(screen.getByRole("switch", { name: /Keep crash reports/ })).not.toBeChecked();
  expect(screen.getByRole("switch", { name: /Keep usage counts/ })).not.toBeChecked();
  expect(screen.getByRole("button", { name: "Review report" })).toBeDisabled();
  fireEvent.click(screen.getByRole("switch", { name: /Keep crash reports/ }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Review report" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "Review report" }));
  expect(await screen.findByRole("dialog", { name: "Review diagnostic report" })).toBeInTheDocument();
  expect(screen.getByLabelText("Diagnostic report contents")).toHaveTextContent('"crashes": 1');
  expect(mail).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Open email draft" }));
  await waitFor(() => expect(mail).toHaveBeenCalledWith(report));
});

it("counts the day usage counts are turned on, and nothing when they are turned off", async () => {
  vi.spyOn(api, "saveSettings").mockImplementation(async (patch) => ({ ...mockSettings, ...patch }));
  const record = vi.spyOn(api, "recordProductEvent").mockResolvedValue(undefined);
  render(<Settings />);
  const usage = screen.getByRole("switch", { name: /Keep usage counts/ });
  expect(record).not.toHaveBeenCalled();
  fireEvent.click(usage);
  await waitFor(() => expect(record).toHaveBeenCalledExactlyOnceWith("app_opened"));
  await waitFor(() => expect(usage).toBeEnabled());
  fireEvent.click(usage);
  await waitFor(() => expect(usage).not.toBeChecked());
  expect(record).toHaveBeenCalledOnce();
});

it("opens the feedback page in the browser without attaching anything", async () => {
  const open = vi.spyOn(api, "openResource").mockResolvedValue(undefined);
  const mail = vi.spyOn(api, "openFeedback").mockResolvedValue(undefined);
  render(<FeedbackButton />);
  fireEvent.click(screen.getByRole("button", { name: "Feedback" }));
  await waitFor(() => expect(open).toHaveBeenCalledExactlyOnceWith("https://memoprism.com/feedback"));
  expect(mail).not.toHaveBeenCalled();
});

it("says so when the feedback page can't be opened", async () => {
  vi.spyOn(api, "openResource").mockRejectedValue(new Error("No browser"));
  render(<FeedbackButton />);
  fireEvent.click(screen.getByRole("button", { name: "Feedback" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("No browser");
});
