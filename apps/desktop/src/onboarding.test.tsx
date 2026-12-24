import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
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
  fireEvent.click(await screen.findByRole("button", { name: "Skip" }));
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

describe("first project step", () => {
  async function reachProjectStep() {
    render(<App />);
    await screen.findAllByRole("checkbox");
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    await screen.findByText("Excluded apps, sites and times are never recorded.");
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    return screen.findByRole("heading", { name: "Create your first project." });
  }

  it("is optional: Skip moves on without creating anything", async () => {
    const create = vi.spyOn(api, "createProject");
    await reachProjectStep();

    expect(screen.getByText("3 of 5")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Skip" }));

    expect(await screen.findByRole("heading", { name: /Downloading the local model/ })).toBeInTheDocument();
    expect(create).not.toHaveBeenCalled();
  });

  it("creates the project with what the user is working on, then moves on", async () => {
    const create = vi.spyOn(api, "createProject");
    await reachProjectStep();

    fireEvent.click(screen.getByRole("button", { name: "Create project" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Give the project a name, or skip this step.");
    expect(create).not.toHaveBeenCalled();

    fireEvent.change(screen.getByRole("textbox", { name: "Project name" }), { target: { value: "Thesis" } });
    fireEvent.change(screen.getByRole("textbox", { name: /What are you working on/ }), { target: { value: "Chapter 3 on retrieval" } });
    fireEvent.click(screen.getByRole("button", { name: "Create project" }));

    await waitFor(() => expect(create).toHaveBeenCalledWith("Thesis", "Chapter 3 on retrieval"));
    expect(await screen.findByRole("heading", { name: /Downloading the local model/ })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(await screen.findByText(/Created Thesis\./)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Skip" })).not.toBeInTheDocument();
  });

  it("shows a failure and stays on the step", async () => {
    vi.spyOn(api, "createProject").mockRejectedValue(new Error("“Thesis” already uses that name."));
    await reachProjectStep();

    fireEvent.change(screen.getByRole("textbox", { name: "Project name" }), { target: { value: "Thesis" } });
    fireEvent.click(screen.getByRole("button", { name: "Create project" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("already uses that name");
    expect(screen.getByRole("heading", { name: "Create your first project." })).toBeInTheDocument();
  });
});
