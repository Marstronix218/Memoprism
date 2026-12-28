import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../../lib/api";
import { ProjectUpdateDialog } from "./ProjectUpdateDialog";

const open = () => render(<ProjectUpdateDialog projectId="prj_portfolio" name="Portfolio Website" range="7d" onClose={vi.fn()} />);
const text = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Update text" });
const confirmDraft = async () => {
  const [review] = (await api.projectsProgress("7d")).reviews;
  return api.answerProgressReview(review.id, { decision: "confirmed", close: ["task:draft"] });
};

describe("project update", () => {
  beforeEach(() => { Object.assign(navigator, { clipboard: { writeText: vi.fn().mockResolvedValue(undefined) } }); });

  it("keeps an unconfirmed suggestion apart from the changes it proposes", async () => {
    open();
    const pending = await screen.findByRole("region", { name: "Not confirmed" });
    expect(within(pending).getByText("Is the case study draft finished?")).toBeVisible();
    expect(within(screen.getByRole("region", { name: "Changes to propose" })).getByText(/Nothing yet/)).toBeVisible();
    expect(text().value).toContain("Not confirmed, do not apply");
    expect(text().value).not.toContain("Approved updates");
  });

  it("proposes what the user confirmed, and stops after an undo", async () => {
    const decision = await confirmDraft();
    const first = open();
    expect(within(await screen.findByRole("region", { name: "Changes to propose" })).getByText("Case study draft finished")).toBeVisible();
    expect(text().value).toContain("Client approval of the case study");
    first.unmount();
    await api.undoProgressReview(decision.id);
    open();
    expect(within(await screen.findByRole("region", { name: "Changes to propose" })).getByText(/Nothing yet/)).toBeVisible();
  });

  it("names no other project and leaves private tasks and time out until asked", async () => {
    open();
    await waitFor(() => expect(text().value).not.toBe(""));
    expect(text().value).not.toMatch(/Memoprism|Research Copilot|Recorded time|Finish case study draft/);
    expect(within(screen.getByRole("region", { name: "Left out" })).getByText(/Launch plan/)).toBeVisible();
    fireEvent.click(screen.getByRole("checkbox", { name: "Recorded time" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "My imported task list" }));
    await waitFor(() => expect(text().value).toContain("Recorded time"));
    expect(text().value).toContain("Finish case study draft");
    expect(screen.queryByRole("region", { name: "Left out" })).not.toBeInTheDocument();
  });

  it("never replaces the user's edits with newer text unless they ask", async () => {
    open();
    await waitFor(() => expect(text().value).not.toBe(""));
    fireEvent.change(text(), { target: { value: "My own words" } });
    fireEvent.click(screen.getByRole("checkbox", { name: "Recorded time" }));
    const replace = await screen.findByRole("button", { name: "Replace my edits" });
    expect(text()).toHaveValue("My own words");
    fireEvent.click(screen.getByRole("button", { name: "Copy update" }));
    await waitFor(() => expect(navigator.clipboard.writeText).toHaveBeenCalledWith("My own words"));
    fireEvent.click(replace);
    expect(text().value).toContain("Recorded time");
  });

  it("doesn't call newer text copied while the clipboard holds private tasks", async () => {
    open();
    const tasks = await screen.findByRole("checkbox", { name: "My imported task list" });
    fireEvent.click(tasks);
    await waitFor(() => expect(text().value).toContain("Finish case study draft"));
    fireEvent.click(screen.getByRole("button", { name: "Copy update" }));
    expect(await screen.findByRole("button", { name: "Copied" })).toBeVisible();
    fireEvent.click(tasks);
    await waitFor(() => expect(text().value).not.toContain("Finish case study draft"));
    expect(screen.getByRole("button", { name: "Copy update" })).toBeEnabled();
    expect(screen.queryByText(/On your clipboard/)).not.toBeInTheDocument();
  });

  it("keeps the user's edits when new choices fail, and offers no text for other choices", async () => {
    open();
    await waitFor(() => expect(text().value).not.toBe(""));
    const failing = vi.spyOn(api, "progressHandoff").mockRejectedValue(new Error("The project changed."));
    fireEvent.click(screen.getByRole("checkbox", { name: "Recorded time" }));
    await screen.findByRole("alert");
    expect(text()).toHaveValue("");
    fireEvent.change(text(), { target: { value: "My own words" } });
    fireEvent.click(screen.getByRole("checkbox", { name: "Recorded time" }));
    await screen.findByRole("alert");
    expect(text()).toHaveValue("My own words");
    failing.mockRestore();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("button", { name: "Replace my edits" })).toBeVisible();
    expect(text()).toHaveValue("My own words");
  });

  it("says when it couldn't be prepared and tries again", async () => {
    vi.spyOn(api, "progressHandoff").mockRejectedValueOnce(new Error("The project changed."));
    open();
    expect(await screen.findByRole("alert")).toHaveTextContent("The project changed.");
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(text().value).toContain("Update for Portfolio Website"));
  });

  it("prepares the text again when the project changes while it is open", async () => {
    open();
    await waitFor(() => expect(text().value).not.toBe(""));
    expect(text().value).not.toContain("Approved updates");
    await act(async () => { await confirmDraft(); });
    await waitFor(() => expect(text().value).toContain("Approved updates"));
    expect(text().value.match(/Case study draft finished/g)).toHaveLength(1);
  });

  it("drops the prepared text when a task list is removed, and keeps nothing to copy if it can't prepare another", async () => {
    open();
    fireEvent.click(await screen.findByRole("checkbox", { name: "My imported task list" }));
    await waitFor(() => expect(text().value).toContain("Finish case study draft"));
    const load = vi.spyOn(api, "progressHandoff").mockRejectedValue(new Error("Memoprism couldn't match your latest activity to your projects, so these figures may be out of date. Try again."));
    await act(async () => { await api.removeProjectTasks("prj_portfolio", "Launch plan"); });
    expect(await screen.findByRole("alert")).toHaveTextContent("Couldn't prepare the update: Memoprism couldn't match your latest activity to your projects.");
    expect(document.body).not.toHaveTextContent("Finish case study draft");
    expect(text()).toHaveValue("");
    expect(screen.getByRole("button", { name: "Copy update" })).toBeDisabled();
    load.mockRestore();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(text().value).toContain("Update for Portfolio Website"));
    expect(text().value).not.toContain("Finish case study draft");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("warns that edited text may hold what was removed since", async () => {
    open();
    await waitFor(() => expect(text().value).not.toBe(""));
    fireEvent.change(text(), { target: { value: "My own words" } });
    await act(async () => { await api.removeProjectTasks("prj_portfolio", "Launch plan"); });
    expect(await screen.findByText(/holds nothing you have since removed or excluded/)).toBeVisible();
    expect(text()).toHaveValue("My own words");
    fireEvent.click(await screen.findByRole("button", { name: "Replace my edits" }));
    expect(screen.queryByText(/holds nothing you have since/)).not.toBeInTheDocument();
    expect(text().value).toContain("Update for Portfolio Website");
  });
});
