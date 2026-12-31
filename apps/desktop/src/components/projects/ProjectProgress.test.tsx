import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "../../App";
import { resetProjectsView } from "../../hooks/useProjectProgress";
import { clearResourceCache } from "../../hooks/useResource";
import { api } from "../../lib/api";
import { previewOfferReview } from "../../lib/progressPreview";

async function openOverview(id = "prj_portfolio") {
  window.location.hash = `#/projects/${id}`;
  const view = render(<App />);
  const section = await screen.findByRole("region", { name: "What you worked on" });
  return { ...view, section: within(section) };
}

describe("time and progress on a project's Overview", () => {
  beforeEach(() => {
    resetProjectsView();
    clearResourceCache();
    vi.spyOn(api, "offerProgressReview").mockImplementation(async () => previewOfferReview());
    Object.assign(navigator, { clipboard: { writeText: vi.fn().mockResolvedValue(undefined) } });
  });

  it("shows the same figures as the project's row on Projects", async () => {
    const row = (await api.projectsProgress("7d")).projects.find((item) => item.projectId === "prj_portfolio")!;
    const { section } = await openOverview();
    expect(row.seconds).toBe(175 * 60);
    expect(await section.findByText("2h 55m")).toBeVisible();
    fireEvent.click(section.getByRole("radio", { name: "Today" }));
    expect(await section.findByText(/recorded · /)).toHaveTextContent("1h 30m");
  });

  it("answers a question here, keeps approval open and takes the answer back", async () => {
    await openOverview();
    expect(screen.queryByRole("heading", { name: "Confirmed progress" })).not.toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "Review: Is the case study draft finished?" }));
    expect(screen.getByRole("checkbox", { name: "Client approval of the case study" })).not.toBeChecked();
    fireEvent.click(screen.getByRole("button", { name: "Yes, it's finished" }));
    const outcomes = (await screen.findByRole("heading", { name: "Confirmed progress" })).closest("section")!;
    expect(within(outcomes).getByText("Case study draft finished")).toHaveTextContent("Confirmed by you · today");
    expect((await api.projectProgress("prj_portfolio", "7d")).open.map((item) => item.text)).toEqual(["Client approval of the case study"]);
    const open = screen.getByRole("heading", { name: "Pending work" }).closest("section")!;
    expect(open).toHaveTextContent("Client approval of the case study");
    expect(open).not.toHaveTextContent("Finish case study draft");
    fireEvent.click(screen.getByRole("button", { name: /^Undo: You confirmed/ }));
    await waitFor(() => expect(screen.queryByRole("heading", { name: "Confirmed progress" })).not.toBeInTheDocument());
    expect(open).toHaveTextContent("Finish case study draftTask list · Launch plan");
  });

  it("shows an imported list with its age and own words, and removes only the copy after asking", async () => {
    const remove = vi.spyOn(api, "removeProjectTasks");
    await openOverview();
    const tasks = within(await screen.findByRole("region", { name: "Imported tasks" }));
    expect(tasks.getByText(/2 tasks, 1 marked done in the list · as of/)).toBeInTheDocument();
    expect(tasks.getByText("1 of 2")).toBeVisible();
    fireEvent.click(tasks.getByText("Launch plan"));
    fireEvent.click(tasks.getByRole("button", { name: "Remove list" }));
    expect(remove).not.toHaveBeenCalled();
    fireEvent.click(tasks.getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(screen.queryByRole("region", { name: "Imported tasks" })).not.toBeInTheDocument());
    expect(remove).toHaveBeenCalledWith("prj_portfolio", "Launch plan");
    // Another one can still be brought in, from About.
    expect(screen.queryByRole("button", { name: "Import a copy" })).not.toBeInTheDocument();
    window.location.hash = "#/projects/prj_portfolio/context";
    expect(await screen.findByRole("button", { name: "Import a copy" })).toBeVisible();
  });

  it("asks before it drops an edited update, but not once it was copied", async () => {
    const { section } = await openOverview();
    fireEvent.click(await section.findByRole("button", { name: "Prepare an update" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Prepare an update for Portfolio Website" }));
    const text = dialog.getByRole("textbox", { name: "Update text" });
    await waitFor(() => expect(text).not.toHaveValue(""));
    fireEvent.change(text, { target: { value: "My words" } });
    fireEvent.click(dialog.getByRole("button", { name: "Close" }));
    fireEvent.click(await dialog.findByRole("button", { name: "Keep editing" }));
    expect(text).toHaveValue("My words");
    fireEvent.click(dialog.getByRole("button", { name: "Copy update" }));
    await dialog.findByRole("button", { name: "Copied" });
    fireEvent.click(dialog.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("goes back to the list when a long one is closed", async () => {
    const progress = await api.projectProgress("prj_portfolio", "7d");
    const blocks = Array.from({ length: 40 }, (_, index) => ({ ...progress.blocks[0], id: `block-${index}`, title: `Window ${index}` }));
    vi.spyOn(api, "projectProgress").mockResolvedValue({ ...progress, blocks });
    const { section } = await openOverview();
    const recorded = within(await section.findByRole("group", { name: "Recorded work" }));
    const scroll = vi.spyOn(Element.prototype, "scrollIntoView");
    fireEvent.click(recorded.getByRole("button", { name: "Show 35 more entries" }));
    expect(recorded.getAllByRole("listitem")).toHaveLength(40);
    expect(scroll).not.toHaveBeenCalled();
    fireEvent.click(recorded.getByRole("button", { name: "Show fewer" }));
    expect(recorded.getAllByRole("listitem")).toHaveLength(5);
    expect(scroll.mock.contexts).toEqual([section.getByRole("group", { name: "Recorded work" })]);
  });

  it("keeps the rest of the page when recorded work can't load", async () => {
    vi.spyOn(api, "projectProgress").mockRejectedValueOnce(new Error("Busy."));
    const { section } = await openOverview();
    expect(await section.findByRole("alert")).toHaveTextContent("Couldn't load recorded work: Busy.");
    expect(screen.getByRole("heading", { name: "Pending work" })).toBeVisible();
    fireEvent.click(section.getByRole("button", { name: "Try again" }));
    expect(await section.findByText("2h 55m")).toBeVisible();
  });

  it("dates the figures when a refresh fails, claims nothing about now, and recovers", async () => {
    const { section } = await openOverview();
    expect(await section.findByText("2h 55m")).toBeVisible();
    const open = screen.getByRole("heading", { name: "Pending work" }).closest("section")!;
    expect(open).toHaveTextContent("Finish case study draft");
    expect(screen.getByText("1 of 2")).toBeVisible();
    fireEvent.click(await screen.findByRole("button", { name: "Review: Is the case study draft finished?" }));
    const load = vi.spyOn(api, "projectProgress").mockRejectedValue(new Error("Memoprism couldn't match your latest activity to your projects, so these figures may be out of date. Try again."));
    fireEvent.focus(window);

    expect(await section.findByRole("alert")).toHaveTextContent(/Couldn't refresh these figures: Memoprism couldn't match your latest activity to your projects\. What you see is from today, /);
    expect(section.getByText("2h 55m")).toBeVisible();
    expect(screen.queryByText("1 of 2")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Yes, it's finished" })).toBeDisabled();
    expect(open).not.toHaveTextContent("Finish case study draft");
    expect(open).toHaveTextContent("Pending work from your lists can't be checked right now.");
    expect(open).not.toHaveTextContent("Nothing open");

    load.mockRestore();
    fireEvent.click(section.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(section.queryByRole("alert")).not.toBeInTheDocument());
    expect(section.getAllByText("2h 55m")).toHaveLength(1);
    expect(open).toHaveTextContent("Finish case study draft");
    expect(screen.getByRole("button", { name: "Yes, it's finished" })).toBeEnabled();
  });
});
