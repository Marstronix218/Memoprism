import { render, screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { api } from "../lib/api";
import type { BrowserProfile } from "../types";
import { BrowserProfileGroups } from "./BrowserProfileGroups";

const profile = (id: string, browser: string, browserName: string): BrowserProfile => ({
  id,
  browser,
  browserName,
  name: "Default",
  path: `/tmp/${id}`,
  selected: false,
  support: "required",
});

it("shows each browser's app icon next to its name, or its first letter when the app isn't found", async () => {
  const icon = vi.spyOn(api, "activityIcon").mockImplementation(async (appName) =>
    appName === "Firefox" ? "data:image/png;base64,AAAA" : null);

  const { container } = render(
    <BrowserProfileGroups
      profiles={[profile("firefox:a", "firefox", "Firefox"), profile("vivaldi:Default", "vivaldi", "Vivaldi")]}
      selected={[]}
      onChange={() => {}}
    />,
  );

  await waitFor(() => expect(container.querySelector(".browser-logo img")).toHaveAttribute("src", "data:image/png;base64,AAAA"));
  const logos = container.querySelectorAll(".browser-logo");
  expect(logos[0].querySelector("img")).not.toBeNull();
  expect(logos[1]).toHaveTextContent("V");
  expect(logos[1].querySelector("img")).toBeNull();
  expect(icon).toHaveBeenCalledWith("Firefox", undefined);
  // The logo is decoration: the toggle is still named by the browser alone.
  expect(screen.getByRole("button", { name: /^Vivaldi\s*0 of 1 selected$/ })).toBeInTheDocument();
});
