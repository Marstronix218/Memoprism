import { fireEvent, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { api } from "../lib/api";
import { useAppOpened } from "./useAppOpened";

afterEach(() => vi.useRealTimers());

it("marks use on input, not on start or focus, at most once a minute and without the key", () => {
  vi.useFakeTimers();
  const record = vi.spyOn(api, "recordProductEvent").mockResolvedValue(undefined);
  const { unmount } = renderHook(() => useAppOpened());
  fireEvent.focus(window);
  expect(record).not.toHaveBeenCalled();

  fireEvent.keyDown(window, { key: "s" });
  fireEvent.pointerDown(window);
  fireEvent.wheel(window);
  expect(record.mock.calls).toEqual([["app_opened"]]);

  vi.advanceTimersByTime(60_000);
  fireEvent.wheel(window);
  expect(record).toHaveBeenCalledTimes(2);

  unmount();
  vi.advanceTimersByTime(60_000);
  fireEvent.pointerDown(window);
  expect(record).toHaveBeenCalledTimes(2);
});
