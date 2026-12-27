import { fireEvent, screen, waitFor } from "@testing-library/react";
import { expect } from "vitest";

/** Opens an affectUI Select and picks the option whose label (not its second line) matches. jsdom has no popover API, so the open list still counts as hidden. */
export async function chooseOption(combobox: HTMLElement, label: string) {
  await waitFor(() => expect(combobox).toBeEnabled());
  fireEvent.click(combobox);
  const option = await waitFor(() => {
    const match = screen.getAllByRole("option", { hidden: true }).find((item) => item.querySelector(".ui-selc__option-label")?.textContent === label);
    if (!match) throw new Error(`No option labelled "${label}"`);
    return match;
  });
  fireEvent.click(option);
}
