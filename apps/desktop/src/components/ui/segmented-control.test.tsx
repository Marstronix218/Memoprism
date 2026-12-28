import { render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { SegmentedControl } from "./segmented-control";

afterEach(() => vi.restoreAllMocks());

/** Widths only glide with `data-ready`; while they do, the track still has its old size. */
it("places the pill by the new widths when a label changes in a hidden window", async () => {
  const gliding = (el: HTMLElement) => Boolean(el.closest(".ui-seg")?.hasAttribute("data-ready"));
  let settled = 300;
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(100);
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(function (this: HTMLElement) {
    return gliding(this) ? 300 : settled;
  });
  const control = (last: string) => <SegmentedControl aria-label="Compare" value="a" options={[{ value: "a", label: "By work type" }, { value: "b", label: last }]} />;
  const { container, rerender } = render(control("Today vs yesterday"));
  const root = container.querySelector(".ui-seg")!;
  const pill = container.querySelector<HTMLElement>(".ui-seg__pill")!;
  await waitFor(() => expect(root).toHaveAttribute("data-ready"));
  expect(pill.style.right).toBe("200px");

  vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  settled = 280;
  rerender(control("Week over week"));
  expect(screen.getByRole("radiogroup", { name: "Compare" })).toBeInTheDocument();
  expect(pill.style.right).toBe("180px");
  // Seen again, it glides as before.
  expect(root).toHaveAttribute("data-ready");
});
