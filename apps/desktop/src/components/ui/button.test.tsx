import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { Button } from "./button";

it("keeps its full label in a crowded row instead of shrinking to an icon or a letter", () => {
  render(<div style={{ display: "flex", width: 120 }}><p>A long message next to it</p><Button>Try again</Button></div>);
  expect(getComputedStyle(screen.getByRole("button", { name: "Try again" })).flexShrink).toBe("0");
});
