import { renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAutoRefresh } from "./useAutoRefresh";

describe("useAutoRefresh", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("refreshes on the interval and on focus", () => {
    const refresh = vi.fn();
    renderHook(() => useAutoRefresh(refresh, 1_000));
    vi.advanceTimersByTime(2_500);
    expect(refresh).toHaveBeenCalledTimes(2);
    window.dispatchEvent(new Event("focus"));
    expect(refresh).toHaveBeenCalledTimes(3);
  });

  it("does nothing while disabled and stops on unmount", () => {
    const refresh = vi.fn();
    const { rerender, unmount } = renderHook(({ enabled }) => useAutoRefresh(refresh, 1_000, enabled), {
      initialProps: { enabled: false },
    });
    vi.advanceTimersByTime(3_000);
    expect(refresh).not.toHaveBeenCalled();
    rerender({ enabled: true });
    vi.advanceTimersByTime(1_000);
    expect(refresh).toHaveBeenCalledTimes(1);
    unmount();
    vi.advanceTimersByTime(3_000);
    expect(refresh).toHaveBeenCalledTimes(1);
  });

  it("skips refreshes while the document is hidden", () => {
    const refresh = vi.fn();
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    renderHook(() => useAutoRefresh(refresh, 1_000));
    vi.advanceTimersByTime(3_000);
    expect(refresh).not.toHaveBeenCalled();
    hidden.mockRestore();
  });
});
