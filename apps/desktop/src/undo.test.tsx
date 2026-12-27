import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { UndoBar } from "./components/UndoBar";
import { api } from "./lib/api";
import { offerUndo, UNDO_OFFER_MS } from "./lib/undo";

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { vi.useRealTimers(); });

const offer = (id: string | undefined, message: string, onUndone = vi.fn()) => { act(() => offerUndo(id, message, onUndone)); return onUndone; };

it("offers nothing for a change that can't be undone", () => {
  render(<UndoBar />);
  offer(undefined, "Changed.");
  expect(screen.getByRole("status", { name: "Undo" })).toBeEmptyDOMElement();
});

it("leaves after a few seconds, but not while the pointer or focus is on it", () => {
  render(<UndoBar />);
  offer("one", "Removed a note.");
  const row = screen.getByText("Removed a note.").parentElement!;
  fireEvent.mouseEnter(row);
  act(() => vi.advanceTimersByTime(UNDO_OFFER_MS * 3));
  expect(screen.getByText("Removed a note.")).toBeInTheDocument();
  fireEvent.mouseLeave(row);
  act(() => vi.advanceTimersByTime(UNDO_OFFER_MS - 1));
  expect(screen.getByText("Removed a note.")).toBeInTheDocument();
  act(() => vi.advanceTimersByTime(1));
  expect(screen.queryByText("Removed a note.")).not.toBeInTheDocument();
});

it("undoes the one that was pressed and reloads what it changed", async () => {
  const undone = vi.spyOn(api, "undoChange").mockResolvedValue(undefined);
  render(<UndoBar />);
  const first = offer("one", "Removed a note.");
  const second = offer("two", "Cleared your summary.");
  await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Undo: Cleared your summary." })); });
  expect(undone).toHaveBeenCalledExactlyOnceWith("two");
  expect(second).toHaveBeenCalledOnce();
  expect(first).not.toHaveBeenCalled();
  expect(screen.getByText("Removed a note.")).toBeInTheDocument();
});

it("says so when it was too late", async () => {
  vi.spyOn(api, "undoChange").mockRejectedValue(new Error("It's too late to undo that."));
  render(<UndoBar />);
  const reload = offer("one", "Removed a note.");
  await act(async () => { fireEvent.click(screen.getByRole("button", { name: /^Undo:/ })); });
  const bar = within(screen.getByRole("status", { name: "Undo" }));
  expect(bar.getByText("It's too late to undo that.")).toBeInTheDocument();
  expect(bar.queryByRole("button", { name: /^Undo:/ })).not.toBeInTheDocument();
  expect(reload).not.toHaveBeenCalled();
});
