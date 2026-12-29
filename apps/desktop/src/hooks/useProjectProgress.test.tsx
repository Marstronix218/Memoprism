import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import { api } from "../lib/api";
import { previewProjectProgress, previewProjectsProgress } from "../lib/progressPreview";
import type { ProjectsProgress } from "../types";
import { usePreparedText, useProjectProgress, useProjectsProgress } from "./useProjectProgress";
import { clearResourceCache } from "./useResource";

const focus = () => window.dispatchEvent(new Event("focus"));
const visibility = () => document.dispatchEvent(new Event("visibilitychange"));
/** Long enough for events that come together to become one request, and for it to finish. */
const settle = () => act(() => vi.advanceTimersByTimeAsync(100));

function hide() {
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  visibility();
  return () => { hidden.mockRestore(); visibility(); focus(); };
}

describe("keeping recorded time current", () => {
  let list: MockInstance<typeof api.projectsProgress>;
  let one: MockInstance<typeof api.projectProgress>;
  beforeEach(() => {
    vi.useFakeTimers();
    list = vi.spyOn(api, "projectsProgress").mockImplementation(async (range) => previewProjectsProgress(range));
    one = vi.spyOn(api, "projectProgress").mockImplementation(async (id, range) => previewProjectProgress(id, range));
  });
  afterEach(() => { vi.useRealTimers(); });

  it("makes one request for focus, visibility and changes that come together", async () => {
    renderHook(() => useProjectsProgress("7d"));
    await settle();
    list.mockClear();
    act(() => { visibility(); focus(); clearResourceCache("correct_project_time"); clearResourceCache("correct_project_time"); });
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
  });

  it("waits for a change to land before it reloads", async () => {
    renderHook(() => useProjectsProgress("7d"));
    await settle();
    list.mockClear();
    act(() => clearResourceCache("correct_project_time", false));
    await settle();
    expect(list).not.toHaveBeenCalled();
    act(() => clearResourceCache("correct_project_time"));
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
  });

  it("refreshes the list and every open project once, together", async () => {
    renderHook(() => [useProjectsProgress("7d"), useProjectProgress("prj_memoprism", "7d"), useProjectProgress("prj_portfolio", "7d")]);
    await settle();
    list.mockClear();
    one.mockClear();
    act(() => { visibility(); focus(); clearResourceCache("correct_project_time"); });
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
    expect(one.mock.calls.map(([id]) => id)).toEqual(["prj_memoprism", "prj_portfolio"]);
    await act(() => vi.advanceTimersByTimeAsync(60_100));
    expect(list).toHaveBeenCalledTimes(2);
    expect(one).toHaveBeenCalledTimes(4);
  });

  it("asks for nothing by itself while the window is hidden, and once when it shows again", async () => {
    renderHook(() => useProjectsProgress("7d"));
    await settle();
    list.mockClear();
    let show = () => {};
    act(() => { show = hide(); focus(); });
    await act(() => vi.advanceTimersByTimeAsync(180_000));
    expect(list).not.toHaveBeenCalled();
    act(() => show());
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
  });

  // A window that another one covers counts as hidden, and a change can land just then.
  it("follows a change also in a hidden window", async () => {
    renderHook(() => useProjectsProgress("7d"));
    await settle();
    list.mockClear();
    act(() => { hide(); clearResourceCache("correct_project_time", false); clearResourceCache("correct_project_time"); });
    await act(() => vi.advanceTimersByTimeAsync(180_000));
    expect(list).toHaveBeenCalledTimes(1);
  });

  it("does not open on what was excluded while the window was hidden", async () => {
    const view = renderHook(() => useProjectsProgress("7d"));
    await settle();
    expect(view.result.current.data).toBeDefined();
    act(() => { hide(); clearResourceCache("purge_excluded_data"); });
    expect(view.result.current.data).toBeUndefined();
  });

  it.each([false, true])("drops what may have been taken out before the command lands, and loads once after (hidden: %s)", async (hidden) => {
    const view = renderHook(() => useProjectsProgress("7d"));
    await settle();
    list.mockClear();
    if (hidden) act(() => void hide());
    act(() => clearResourceCache("remove_project_tasks", false));
    expect(view.result.current).toMatchObject({ data: undefined, loading: true });
    await settle();
    expect(list).not.toHaveBeenCalled();
    act(() => clearResourceCache("remove_project_tasks"));
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
    expect(view.result.current.data).toBeDefined();
  });

  it("never lets a slower, older response replace a newer one", async () => {
    const answers: ((value: ProjectsProgress) => void)[] = [];
    list.mockImplementation(() => new Promise((resolve) => { answers.push(resolve); }));
    const view = renderHook(() => useProjectsProgress("7d"));
    act(() => clearResourceCache("correct_project_time"));
    await settle();
    expect(answers).toHaveLength(2);
    const newer = { ...previewProjectsProgress("7d"), reviews: [] };
    await act(async () => answers[1](newer));
    await act(async () => answers[0](previewProjectsProgress("7d")));
    expect(view.result.current.data).toBe(newer);
  });
});

describe("a prepared text", () => {
  it("is prepared again after a change, but not by focus", async () => {
    const load = vi.fn(async () => "Text");
    const view = renderHook(() => usePreparedText(load, []));
    await act(async () => {});
    await act(async () => { focus(); });
    expect(load).toHaveBeenCalledTimes(1);
    act(() => clearResourceCache("correct_project_time"));
    expect(view.result.current).toMatchObject({ data: "Text", loading: true });
    await act(async () => {});
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("goes at once when something is taken out, and is prepared again", async () => {
    const load = vi.fn(async () => "Text");
    const view = renderHook(() => usePreparedText(load, []));
    await act(async () => {});
    act(() => clearResourceCache("save_settings"));
    expect(view.result.current.data).toBeUndefined();
    await act(async () => {});
    expect(view.result.current.data).toBe("Text");
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("is not prepared from what a running change is about to take out", async () => {
    const load = vi.fn(async () => "Text");
    const view = renderHook(() => usePreparedText(load, []));
    await act(async () => {});
    await act(async () => clearResourceCache("purge_excluded_data", false));
    expect(load).toHaveBeenCalledTimes(1);
    expect(view.result.current).toMatchObject({ data: undefined, loading: true });
    await act(async () => clearResourceCache("purge_excluded_data"));
    expect(load).toHaveBeenCalledTimes(2);
  });
});
