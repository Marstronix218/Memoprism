import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AccountAccess, AccountSettings, licenseActive, licenseApi } from "./components/AccountAccess";
import { api } from "./lib/api";

const active = { active: true, email: "tester@example.com", expiresAt: Math.floor(Date.now() / 1000) + 86_400 };
beforeEach(() => {
  Object.assign(window, { __TAURI_INTERNALS__: {} });
});
afterEach(() => vi.useRealTimers());

it("does not mount setup or the workspace until native access is verified", async () => {
  let resolve!: (value: typeof active) => void;
  vi.spyOn(licenseApi, "status").mockReturnValue(new Promise((done) => { resolve = done; }));
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  expect(screen.getByRole("status")).toHaveTextContent("Checking beta access");
  expect(screen.queryByText("Workspace")).not.toBeInTheDocument();
  await act(async () => resolve(active));
  expect(screen.getByText("Workspace")).toBeInTheDocument();
});

it("blocks an expired license even if its active field is stale", async () => {
  vi.spyOn(licenseApi, "status").mockResolvedValue({ ...active, expiresAt: 1 });
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  await screen.findByRole("heading", { name: "Your beta access has ended." });
  expect(screen.queryByText("Workspace")).not.toBeInTheDocument();
  expect(licenseActive({ ...active, expiresAt: 10 }, 10)).toBe(false);
});

it("uses the invitation email and 8-digit code to activate, then restarts native services", async () => {
  vi.spyOn(licenseApi, "status").mockResolvedValue({ active: false, expiresAt: null, email: null });
  const request = vi.spyOn(licenseApi, "request").mockResolvedValue(undefined);
  const activate = vi.spyOn(licenseApi, "activate").mockResolvedValue(undefined);
  const restart = vi.spyOn(licenseApi, "restart").mockResolvedValue(undefined);
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  fireEvent.change(await screen.findByLabelText("Email address"), { target: { value: "Tester@Example.com" } });
  fireEvent.click(screen.getByRole("button", { name: "Email me a code" }));
  fireEvent.change(await screen.findByLabelText("8-digit code"), { target: { value: "12345678" } });
  expect(request).toHaveBeenCalledWith("tester@example.com");
  fireEvent.click(screen.getByRole("button", { name: "Activate this Mac" }));
  await waitFor(() => expect(restart).toHaveBeenCalledOnce());
  expect(activate).toHaveBeenCalledWith("tester@example.com", "12345678");
  expect(screen.queryByText("Workspace")).not.toBeInTheDocument();
});

it("keeps sign-in failures recoverable without showing the workspace", async () => {
  vi.spyOn(licenseApi, "status").mockResolvedValue({ active: false, expiresAt: null, email: null });
  vi.spyOn(licenseApi, "request").mockRejectedValue("Please wait before requesting another code.");
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  fireEvent.change(await screen.findByLabelText("Email address"), { target: { value: "tester@example.com" } });
  fireEvent.click(screen.getByRole("button", { name: "Email me a code" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Please wait before requesting another code.");
  expect(screen.getByRole("button", { name: "Email me a code" })).toBeEnabled();
  expect(screen.queryByText("Workspace")).not.toBeInTheDocument();
});

it("hides the running workspace as soon as its local expiry is reached", async () => {
  vi.useFakeTimers();
  vi.spyOn(licenseApi, "status").mockResolvedValue({ ...active, expiresAt: Date.now() / 1000 + 2 });
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  await act(async () => {});
  expect(screen.getByText("Workspace")).toBeInTheDocument();
  await act(async () => { vi.advanceTimersByTime(2_000); });
  expect(screen.queryByText("Workspace")).not.toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "Your beta access has ended." })).toBeInTheDocument();
});

it("leaves export and confirmed deletion available after expiry", async () => {
  vi.spyOn(licenseApi, "status").mockResolvedValue({ ...active, active: false, expiresAt: 1 });
  const exportData = vi.spyOn(licenseApi, "exportData").mockResolvedValue("/private/export.sqlite3");
  const remove = vi.spyOn(api, "deleteAllData").mockResolvedValue(undefined);
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  fireEvent.click(await screen.findByRole("button", { name: "Export local database" }));
  await screen.findByText(/saved in Downloads and revealed in Finder/);
  expect(exportData).toHaveBeenCalledOnce();
  fireEvent.click(screen.getByRole("button", { name: "Delete local data" }));
  expect(remove).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  await screen.findByText("Your local Memoprism data was deleted.");
  expect(remove).toHaveBeenCalledOnce();
  expect(localStorage.getItem("memoprism.setup-complete")).toBeNull();
});

it("shows the activated account and expiry in settings", async () => {
  vi.spyOn(licenseApi, "status").mockResolvedValue(active);
  render(<AccountAccess><AccountSettings /></AccountAccess>);
  expect(await screen.findByText("tester@example.com")).toBeInTheDocument();
  expect(screen.getByText(/Access ends on/)).toHaveTextContent("works offline until then");
});

it("shows a failed deletion inside its confirmation dialog so it can be retried", async () => {
  vi.spyOn(licenseApi, "status").mockResolvedValue({ ...active, active: false, expiresAt: 1 });
  vi.spyOn(api, "deleteAllData").mockRejectedValue(new Error("The database is busy. Try again."));
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  fireEvent.click(await screen.findByRole("button", { name: "Delete local data" }));
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  const dialog = within(screen.getByRole("dialog"));
  expect(await dialog.findByRole("alert")).toHaveTextContent("Memoprism is busy saving something. Try again in a moment.");
  expect(dialog.getByRole("button", { name: "Delete permanently" })).toBeEnabled();
});

it("opens Google sign-in in the browser and redeems its Mac code before restarting", async () => {
  vi.spyOn(licenseApi, "status").mockResolvedValue({ active: false, expiresAt: null, email: null });
  const open = vi.spyOn(api, "openResource").mockResolvedValue(undefined);
  const redeem = vi.spyOn(licenseApi, "redeem").mockResolvedValue(undefined);
  const restart = vi.spyOn(licenseApi, "restart").mockResolvedValue(undefined);
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  fireEvent.click(await screen.findByRole("button", { name: "Continue with Google" }));
  const field = await screen.findByLabelText("Mac activation code");
  expect(open).toHaveBeenCalledWith("https://memoprism.com/account?mac=1");
  expect(screen.getByLabelText("Email address")).toBeInTheDocument();
  fireEvent.change(field, { target: { value: "abcdefghijklmnopqrstuvwxyz0123_-" } });
  fireEvent.click(screen.getByRole("button", { name: "Activate with browser code" }));
  await waitFor(() => expect(restart).toHaveBeenCalledOnce());
  expect(redeem).toHaveBeenCalledWith("abcdefghijklmnopqrstuvwxyz0123_-");
  expect(screen.queryByText("Workspace")).not.toBeInTheDocument();
});

it("keeps browser sign-in errors recoverable and preserves email fallback", async () => {
  vi.spyOn(licenseApi, "status").mockResolvedValue({ active: false, expiresAt: null, email: null });
  vi.spyOn(api, "openResource").mockRejectedValue(new Error("Couldn’t open your browser."));
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  fireEvent.click(await screen.findByRole("button", { name: "Continue with Google" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Couldn’t open your browser.");
  expect(screen.queryByLabelText("Mac activation code")).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Email me a code" })).toBeEnabled();
});

it("keeps a failed Mac code available for correction without restarting", async () => {
  vi.spyOn(licenseApi, "status").mockResolvedValue({ active: false, expiresAt: null, email: null });
  vi.spyOn(api, "openResource").mockResolvedValue(undefined);
  vi.spyOn(licenseApi, "redeem").mockRejectedValue(new Error("That activation code has expired."));
  const restart = vi.spyOn(licenseApi, "restart").mockResolvedValue(undefined);
  render(<AccountAccess><p>Workspace</p></AccountAccess>);
  fireEvent.click(await screen.findByRole("button", { name: "Continue with Google" }));
  const field = await screen.findByLabelText("Mac activation code");
  fireEvent.change(field, { target: { value: "abcdefghijklmnopqrstuvwxyz0123_-" } });
  fireEvent.click(screen.getByRole("button", { name: "Activate with browser code" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("That activation code has expired.");
  expect(field).toHaveValue("abcdefghijklmnopqrstuvwxyz0123_-");
  expect(restart).not.toHaveBeenCalled();
});
