import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import App from "./App";
import { api } from "./lib/api";
import { mockBrowsers, mockSettings } from "./lib/mockData";

beforeEach(() => {
  localStorage.clear();
  vi.spyOn(api, "settings").mockResolvedValue(structuredClone(mockSettings));
  vi.spyOn(api, "browserProfiles").mockResolvedValue(structuredClone(mockBrowsers));
  vi.spyOn(api, "modelStatus").mockResolvedValue({ state: "notInstalled" });
});

it("explains a permission failure and lets the user continue setup", async () => {
  vi.spyOn(api, "requestAccessibility").mockRejectedValue(new Error("System Settings unavailable"));
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Open macOS permission prompt" }));
  expect(await screen.findByRole("status")).toHaveTextContent("You can continue and try again in Settings.");
  fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
  expect(await screen.findByRole("heading", { name: "Choose what stays out." })).toBeInTheDocument();
});

it("honors collection consent and preserves the choice after a setup failure", async () => {
  const profiles = vi.spyOn(api, "setBrowserProfiles").mockResolvedValue(undefined);
  const collect = vi.spyOn(api, "setCollectionEnabled").mockResolvedValue(structuredClone(mockSettings));
  const bootstrap = vi.spyOn(api, "startBootstrap").mockRejectedValue(new Error("Import unavailable"));
  render(<App />);
  await screen.findAllByRole("checkbox");
  fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
  await screen.findByText("Excluded apps, sites and times are never recorded.");
  fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
  await screen.findByRole("heading", { name: /Downloading the local model/ });
  fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
  expect(screen.getByText(/No past browser history will be imported/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("checkbox", { name: /Start collecting app activity/ }));
  fireEvent.click(screen.getByRole("button", { name: /Finish setup/ }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Import unavailable");
  expect(profiles).toHaveBeenCalledWith([]);
  expect(collect).toHaveBeenCalledWith(false);
  expect(bootstrap).toHaveBeenCalledOnce();
  await waitFor(() => expect(screen.getByRole("button", { name: /Finish setup/ })).toBeEnabled());
  expect(screen.getByRole("checkbox", { name: /Start collecting app activity/ })).not.toBeChecked();
  expect(localStorage.getItem("memoprism.setup-complete")).toBeNull();
});
