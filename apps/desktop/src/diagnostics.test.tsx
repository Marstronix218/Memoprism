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
  expect(screen.getByRole("checkbox", { name: /Keep crash reports/ })).not.toBeChecked();
  expect(screen.getByRole("checkbox", { name: /Keep usage counts/ })).not.toBeChecked();
  expect(screen.getByRole("button", { name: "Review diagnostic report" })).toBeDisabled();
  fireEvent.click(screen.getByRole("checkbox", { name: /Keep crash reports/ }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Review diagnostic report" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "Review diagnostic report" }));
  expect(await screen.findByRole("dialog", { name: "Review diagnostic report" })).toBeInTheDocument();
  expect(screen.getByLabelText("Diagnostic report contents")).toHaveTextContent('"crashes": 1');
  expect(mail).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Open email draft" }));
  await waitFor(() => expect(mail).toHaveBeenCalledWith(report));
});

it("opens feedback without attaching diagnostics", async () => {
  const mail = vi.spyOn(api, "openFeedback").mockResolvedValue(undefined);
  render(<FeedbackButton />);
  fireEvent.click(screen.getByRole("button", { name: "Feedback" }));
  await waitFor(() => expect(mail).toHaveBeenCalledWith());
});
