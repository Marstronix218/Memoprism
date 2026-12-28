import { act, render, renderHook, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { api } from "../lib/api";
import { clearResourceCache, RESOURCE_FRESH_MS, useResource } from "./useResource";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (cause: Error) => void;
  const promise = new Promise<T>((onResolve, onReject) => { resolve = onResolve; reject = onReject; });
  return { promise, resolve, reject };
}

function Resource({ revision, load }: { revision: number; load: (revision: number) => Promise<string> }) {
  const resource = useResource(() => load(revision), [revision]);
  return <div><p>{resource.data ?? "Empty"}</p><p>{resource.error ?? "No error"}</p><span>{resource.loading ? "Loading" : "Ready"}</span></div>;
}

describe("useResource request ordering", () => {
  it("keeps the latest selected revision when an older request resolves last", async () => {
    const first = deferred<string>();
    const second = deferred<string>();
    const load = (revision: number) => revision === 1 ? first.promise : second.promise;
    const view = render(<Resource revision={1} load={load} />);
    view.rerender(<Resource revision={2} load={load} />);
    await act(async () => second.resolve("Revision 2"));
    expect(screen.getByText("Revision 2")).toBeInTheDocument();
    await act(async () => first.resolve("Revision 1"));
    expect(screen.getByText("Revision 2")).toBeInTheDocument();
    expect(screen.queryByText("Revision 1")).not.toBeInTheDocument();
    expect(screen.getByText("Ready")).toBeInTheDocument();
  });

  it("ignores an obsolete failure while the latest request remains pending", async () => {
    const first = deferred<string>();
    const second = deferred<string>();
    const load = (revision: number) => revision === 1 ? first.promise : second.promise;
    const view = render(<Resource revision={1} load={load} />);
    view.rerender(<Resource revision={2} load={load} />);
    await act(async () => first.reject(new Error("Old revision unavailable")));
    expect(screen.getByText("No error")).toBeInTheDocument();
    expect(screen.getByText("Loading")).toBeInTheDocument();
    await act(async () => second.resolve("Revision 2"));
    expect(screen.getByText("Revision 2")).toBeInTheDocument();
    expect(screen.getByText("Ready")).toBeInTheDocument();
  });
});

function Cached({ cacheKey, load }: { cacheKey: string; load: () => Promise<string> }) {
  const resource = useResource(load, [cacheKey], cacheKey);
  return <div><p>{resource.data ?? "Empty"}</p><span>{resource.loading ? "Loading" : "Ready"}</span></div>;
}

describe("useResource cache", () => {
  it("shows the last result instantly on remount and skips a refetch while fresh", async () => {
    const load = vi.fn().mockResolvedValue("Context A");
    const first = render(<Cached cacheKey="context" load={load} />);
    expect(screen.getByText("Loading")).toBeInTheDocument();
    expect(await screen.findByText("Context A")).toBeInTheDocument();
    first.unmount();
    render(<Cached cacheKey="context" load={load} />);
    expect(screen.getByText("Context A")).toBeInTheDocument();
    expect(screen.getByText("Ready")).toBeInTheDocument();
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("revalidates a stale result in the background while still showing it", async () => {
    const now = vi.spyOn(Date, "now").mockReturnValue(1_000_000);
    const next = deferred<string>();
    const load = vi.fn<() => Promise<string>>().mockResolvedValueOnce("Old context").mockReturnValueOnce(next.promise);
    const first = render(<Cached cacheKey="context" load={load} />);
    expect(await screen.findByText("Old context")).toBeInTheDocument();
    first.unmount();
    now.mockReturnValue(1_000_000 + RESOURCE_FRESH_MS + 1);
    render(<Cached cacheKey="context" load={load} />);
    expect(screen.getByText("Old context")).toBeInTheDocument();
    expect(screen.getByText("Loading")).toBeInTheDocument();
    await act(async () => next.resolve("New context"));
    expect(screen.getByText("New context")).toBeInTheDocument();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("keeps results apart per key", async () => {
    const load = vi.fn((key: string) => Promise.resolve(`Data ${key}`));
    const view = render(<Cached cacheKey="dashboard:today" load={() => load("today")} />);
    expect(await screen.findByText("Data today")).toBeInTheDocument();
    view.rerender(<Cached cacheKey="dashboard:7d" load={() => load("7d")} />);
    expect(await screen.findByText("Data 7d")).toBeInTheDocument();
    view.rerender(<Cached cacheKey="dashboard:today" load={() => load("today")} />);
    expect(screen.getByText("Data today")).toBeInTheDocument();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("drops cached views when settings or exclusions change", async () => {
    const load = vi.fn().mockResolvedValueOnce("Before purge").mockResolvedValueOnce("After purge");
    const first = render(<Cached cacheKey="context" load={load} />);
    expect(await screen.findByText("Before purge")).toBeInTheDocument();
    first.unmount();
    await api.purgeExcludedData();
    render(<Cached cacheKey="context" load={load} />);
    expect(screen.getByText("Empty")).toBeInTheDocument();
    expect(await screen.findByText("After purge")).toBeInTheDocument();
    clearResourceCache();
  });

  it("does not cache a response that was in flight when a purge landed", async () => {
    const stale = deferred<string>();
    const load = vi.fn<() => Promise<string>>()
      .mockReturnValueOnce(stale.promise)
      .mockResolvedValueOnce("Without excluded app");
    const view = render(<Cached cacheKey="dashboard:today" load={load} />);
    await api.purgeExcludedData();
    await act(async () => stale.resolve("With excluded app"));
    expect(screen.queryByText("With excluded app")).not.toBeInTheDocument();
    expect(await screen.findByText("Without excluded app")).toBeInTheDocument();
    view.unmount();
    // Returning within the fresh window shows the post-purge data, not the stale response.
    render(<Cached cacheKey="dashboard:today" load={load} />);
    expect(screen.getByText("Without excluded app")).toBeInTheDocument();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("does not cache data set from a read that raced a purge", async () => {
    function Setter({ value }: { value: string }) {
      const resource = useResource(() => Promise.resolve("Loaded"), [], "context");
      return <div><p>{resource.data ?? "Empty"}</p><button onClick={() => resource.setData(value)}>Set</button></div>;
    }
    const view = render(<Setter value="Pre-purge read" />);
    expect(await screen.findByText("Loaded")).toBeInTheDocument();
    clearResourceCache();
    await act(async () => screen.getByText("Set").click());
    view.unmount();
    render(<Setter value="unused" />);
    expect(screen.queryByText("Pre-purge read")).not.toBeInTheDocument();
    expect(await screen.findByText("Loaded")).toBeInTheDocument();
  });
});

describe("useResource after a change", () => {
  it("asks again without a cache key too, when a change landed during the request", async () => {
    const stale = deferred<string>();
    const load = vi.fn<() => Promise<string>>().mockReturnValueOnce(stale.promise).mockResolvedValueOnce("Without excluded app");
    render(<Resource revision={1} load={load} />);
    act(() => clearResourceCache("save_settings"));
    await act(async () => stale.resolve("With excluded app"));
    expect(await screen.findByText("Without excluded app")).toBeInTheDocument();
    expect(screen.queryByText("With excluded app")).not.toBeInTheDocument();
    expect(load).toHaveBeenCalledTimes(2);
  });

  const failing = (dropWithdrawn = false) => {
    const load = vi.fn<() => Promise<string>>().mockResolvedValueOnce("Loaded").mockRejectedValueOnce(new Error("Busy"));
    return { load, view: renderHook(() => useResource(load, [], undefined, { dropWithdrawn })) };
  };

  it("keeps a failure through the next request, and forgets it once one succeeds", async () => {
    const { load, view } = failing();
    await waitFor(() => expect(view.result.current.data).toBe("Loaded"));
    await act(() => view.result.current.reload());
    expect(view.result.current).toMatchObject({ failure: "Busy", error: "Busy", data: "Loaded" });
    const retry = deferred<string>();
    load.mockReturnValueOnce(retry.promise);
    act(() => void view.result.current.reload());
    expect(view.result.current).toMatchObject({ failure: "Busy", error: undefined, loading: true });
    await act(async () => retry.resolve("Again"));
    expect(view.result.current).toMatchObject({ failure: undefined, data: "Again" });
  });

  it.each([
    ["save_settings", undefined],
    ["remove_project_tasks", undefined],
    ["undo_change", undefined],
    ["a_command_added_later", undefined],
    ["correct_project_time", "Loaded"],
  ])("after %s and a failed reload shows %s", async (command, shown) => {
    const { view } = failing(true);
    await waitFor(() => expect(view.result.current.data).toBe("Loaded"));
    act(() => clearResourceCache(command));
    expect(view.result.current.data).toBe("Loaded");
    await act(() => view.result.current.reload());
    expect(view.result.current).toMatchObject({ failure: "Busy", data: shown });
  });

  it("joins a request on its way, but not one from before a change", async () => {
    const requests = [deferred<string>(), deferred<string>()];
    const load = vi.fn<() => Promise<string>>().mockReturnValueOnce(requests[0].promise).mockReturnValueOnce(requests[1].promise);
    const view = renderHook(() => useResource(load, []));
    act(() => void view.result.current.refresh());
    expect(load).toHaveBeenCalledTimes(1);
    act(() => { clearResourceCache("correct_project_time"); void view.result.current.refresh(); });
    expect(load).toHaveBeenCalledTimes(2);
    await act(async () => requests[1].resolve("New"));
    await act(async () => requests[0].resolve("Old"));
    expect(view.result.current.data).toBe("New");
  });
});
