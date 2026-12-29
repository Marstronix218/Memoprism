import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import { api } from "../lib/api";
import type { ReviewOffer } from "../types";
import { clearResourceCache } from "./useResource";
import { useReviewOffer } from "./useReviewOffer";

const flush = () => act(async () => {});

describe("the one question that may be shown unasked", () => {
  let offer: MockInstance<typeof api.offerProgressReview>;
  beforeEach(() => { offer = vi.spyOn(api, "offerProgressReview").mockResolvedValue({ reviewId: "a" }); });

  it("is asked for once by all views, and not again by one that opens later", async () => {
    const views = [renderHook(() => useReviewOffer()), renderHook(() => useReviewOffer())];
    await flush();
    const later = renderHook(() => useReviewOffer());
    await flush();
    expect(offer).toHaveBeenCalledTimes(1);
    expect([...views, later].map((view) => view.result.current.reviewId)).toEqual(["a", "a", "a"]);
  });

  it("goes everywhere at once on Not now, without asking about the stored data again", async () => {
    const hide = vi.spyOn(api, "hideProgressReview").mockResolvedValue(undefined);
    const views = [renderHook(() => useReviewOffer()), renderHook(() => useReviewOffer())];
    await flush();
    offer.mockResolvedValue({ reviewId: null });
    let done!: Promise<void>;
    act(() => { done = views[0].result.current.hide("a"); });
    expect(views.map((view) => view.result.current.reviewId)).toEqual([null, null]);
    await act(() => done);
    expect(hide).toHaveBeenCalledWith("a");
    expect(offer).toHaveBeenCalledTimes(2);
  });

  it("comes back, and says why, when Not now couldn't be saved", async () => {
    vi.spyOn(api, "hideProgressReview").mockRejectedValue(new Error("Busy"));
    const view = renderHook(() => useReviewOffer());
    await flush();
    await act(() => expect(view.result.current.hide("a")).rejects.toThrow("Busy"));
    expect(view.result.current.reviewId).toBe("a");
  });

  it("ignores an answer from before a change, and asks again once the change landed", async () => {
    let old!: (value: ReviewOffer) => void;
    offer.mockReturnValueOnce(new Promise((resolve) => { old = resolve; })).mockResolvedValue({ reviewId: "b" });
    const view = renderHook(() => useReviewOffer());
    act(() => clearResourceCache("remove_project_tasks", false));
    await act(async () => old({ reviewId: "a" }));
    expect(view.result.current.reviewId).toBeNull();
    await act(async () => clearResourceCache("remove_project_tasks"));
    expect(view.result.current.reviewId).toBe("b");
    expect(offer).toHaveBeenCalledTimes(2);
  });

  it("asks again when the day changes, also without a click", async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date(2026, 11, 28, 23, 58));
      const view = renderHook(() => useReviewOffer());
      await flush();
      const before = offer.mock.calls.length;
      await act(() => vi.advanceTimersByTimeAsync(60_000));
      expect(offer).toHaveBeenCalledTimes(before);
      offer.mockResolvedValue({ reviewId: "tomorrow" });
      await act(() => vi.advanceTimersByTimeAsync(120_000));
      expect(offer).toHaveBeenCalledTimes(before + 1);
      expect(view.result.current.reviewId).toBe("tomorrow");
      view.unmount();
    } finally {
      vi.useRealTimers();
    }
  });

  it("asks nothing when the app can't tell", async () => {
    offer.mockRejectedValue(new Error("Busy"));
    const view = renderHook(() => useReviewOffer());
    await flush();
    expect(view.result.current.reviewId).toBeNull();
  });
});
