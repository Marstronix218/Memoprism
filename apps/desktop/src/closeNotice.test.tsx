import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { CloseNotice } from "./components/CloseNotice";
import { api } from "./lib/api";
import { mockContextOverview, mockSettings } from "./lib/mockData";
import { AppStatusProvider } from "./state/AppStatus";
import type { CaptureState } from "./types";

let closing: () => void;
let state: CaptureState;
beforeEach(() => {
  closing = () => undefined;
  state = { state: "capturing", inExcludedWindow: false, label: "Capturing" };
  vi.spyOn(api, "settings").mockResolvedValue(structuredClone(mockSettings));
  vi.spyOn(api, "contextOverview").mockResolvedValue(structuredClone(mockContextOverview));
  vi.spyOn(api, "captureState").mockImplementation(async () => state);
  vi.spyOn(api, "onCaptureState").mockResolvedValue(() => undefined);
  vi.spyOn(api, "onCloseNotice").mockImplementation(async (handler) => { closing = handler; return () => undefined; });
});

async function close() {
  render(<AppStatusProvider><CloseNotice /></AppStatusProvider>);
  await act(async () => undefined);
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  act(() => closing());
}

it("says recording goes on, where to find it, and closes the window on the main button", async () => {
  const confirm = vi.spyOn(api, "confirmWindowClose").mockResolvedValue(undefined);
  const quit = vi.spyOn(api, "quitApp").mockResolvedValue(undefined);
  await close();
  const dialog = await screen.findByRole("dialog", { name: "Memoprism keeps recording" });
  expect(dialog).toHaveTextContent("Closing the window doesn't stop recording. Memoprism stays in the menu bar");
  expect(confirm).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Close window" }));
  await waitFor(() => expect(confirm).toHaveBeenCalledOnce());
  expect(quit).not.toHaveBeenCalled();
});

it("offers Quit, and doesn't claim to record while paused", async () => {
  state = { state: "paused", inExcludedWindow: false, label: "Paused" };
  const quit = vi.spyOn(api, "quitApp").mockResolvedValue(undefined);
  await close();
  const dialog = await screen.findByRole("dialog", { name: "Memoprism keeps running" });
  expect(dialog).toHaveTextContent("Nothing is being recorded right now");
  fireEvent.click(screen.getByRole("button", { name: "Quit Memoprism" }));
  expect(quit).toHaveBeenCalledOnce();
});
