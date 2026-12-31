import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../../lib/api";
import { mockProjectMemory } from "../../lib/mockData";
import { AddDecision } from "./AddDecision";

const saved = mockProjectMemory[0].items[0];
const decision = () => screen.getByRole("textbox", { name: "What did you decide?" });
const why = () => screen.getByRole("textbox", { name: "Why? (optional)" });
const save = () => screen.getByRole("button", { name: "Save decision" });
const type = (field: HTMLElement, value: string) => fireEvent.change(field, { target: { value } });

function open(onSaved = vi.fn<() => Promise<void>>().mockResolvedValue(undefined)) {
  const onClose = vi.fn();
  render(<AddDecision projectId="prj_1" onSaved={onSaved} onClose={onClose} />);
  return { onSaved, onClose };
}

describe("adding a decision", () => {
  beforeEach(() => {
    vi.spyOn(api, "addProjectMemory").mockReset().mockResolvedValue(saved);
  });

  it("saves the decision with why, refreshes, then closes", async () => {
    let refreshed = () => {};
    const { onSaved, onClose } = open(vi.fn(() => new Promise<void>((resolve) => { refreshed = resolve; })));

    expect(screen.getByRole("form", { name: "Add a decision" })).toHaveTextContent("AI apps with access to this project may read what you save.");
    expect(decision()).toHaveFocus();
    type(decision(), "  Host on Render ");
    type(why(), " Fixed price  ");
    fireEvent.click(save());

    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
    // Leaving `ruledOut` out keeps what an existing decision already has.
    expect(vi.mocked(api.addProjectMemory).mock.calls).toEqual([["prj_1", "decision", "Host on Render", { reason: "Fixed price" }]]);
    expect(onClose).not.toHaveBeenCalled();
    refreshed();
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
  });

  it("sends no details when why is blank", async () => {
    const { onClose } = open();
    type(decision(), "Host on Render");
    type(why(), "   ");
    fireEvent.click(save());

    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(vi.mocked(api.addProjectMemory).mock.calls).toEqual([["prj_1", "decision", "Host on Render"]]);
  });

  it("does not save a blank decision", () => {
    open();
    type(decision(), "   ");
    type(why(), "Fixed price");
    expect(save()).toBeDisabled();
    fireEvent.submit(screen.getByRole("form", { name: "Add a decision" }));
    expect(api.addProjectMemory).not.toHaveBeenCalled();
  });

  it("keeps what was typed when saving fails, and can try again", async () => {
    vi.mocked(api.addProjectMemory).mockRejectedValueOnce(new Error("That text is empty or names an excluded site."));
    const { onSaved, onClose } = open();
    type(decision(), "Host on Render");
    type(why(), "Fixed price");
    fireEvent.click(save());

    expect(await screen.findByRole("alert")).toHaveTextContent("That text is empty or names an excluded site.");
    expect(decision()).toHaveValue("Host on Render");
    expect(why()).toHaveValue("Fixed price");
    expect(onSaved).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(save());
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
  });

  it("saves once and stays open while saving", async () => {
    let finish = () => {};
    vi.mocked(api.addProjectMemory).mockImplementation(() => new Promise((resolve) => { finish = () => resolve(saved); }));
    const { onClose } = open();
    type(decision(), "Host on Render");
    const form = screen.getByRole("form", { name: "Add a decision" });
    fireEvent.submit(form);
    fireEvent.submit(form);
    fireEvent.keyDown(decision(), { key: "Escape" });

    expect(api.addProjectMemory).toHaveBeenCalledOnce();
    expect(onClose).not.toHaveBeenCalled();
    finish();
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
  });

  it("closes without an error when only the refresh fails", async () => {
    const { onClose } = open(vi.fn().mockRejectedValue(new Error("Refresh failed")));
    type(decision(), "Host on Render");
    fireEvent.click(save());

    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(api.addProjectMemory).toHaveBeenCalledOnce();
  });

  it("closes on Cancel and on Escape without saving", () => {
    const { onClose } = open();
    type(decision(), "Host on Render");
    fireEvent.keyDown(decision(), { key: "Escape", isComposing: true });
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(decision(), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onClose).toHaveBeenCalledTimes(2);
    expect(api.addProjectMemory).not.toHaveBeenCalled();
  });
});
