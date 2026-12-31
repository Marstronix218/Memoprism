import { act, fireEvent, render, screen } from "@testing-library/react";
import { createRef } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LongText } from "./LongText";

const height = (value: number) => vi.spyOn(Element.prototype, "scrollHeight", "get").mockReturnValue(value);
const text = <div><a href="https://example.com">Plan</a></div>;

describe("Long saved text", () => {
  afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

  it("starts folded, opens, and closing goes back to its card", () => {
    height(2000);
    const card = createRef<HTMLElement>();
    render(<section ref={card}><LongText text="long" card={card}>{text}</LongText></section>);
    const body = screen.getByRole("link").closest(".context-field-body")!;
    expect(body).toHaveClass("is-clipped");
    const scroll = vi.spyOn(Element.prototype, "scrollIntoView");
    fireEvent.click(screen.getByRole("button", { name: "Show all" }));
    expect(body).not.toHaveClass("is-clipped");
    expect(screen.getByRole("button", { name: "Show less" })).toHaveAttribute("aria-expanded", "true");
    expect(scroll).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Show less" }));
    expect(body).toHaveClass("is-clipped");
    expect(scroll.mock.contexts).toEqual([card.current]);
  });

  it("opens when the keyboard reaches a link below the fold, not one above it", () => {
    height(2000);
    render(<LongText text="long" card={createRef()}>{text}</LongText>);
    const link = screen.getByRole("link");
    fireEvent.focus(link);
    expect(screen.getByRole("button", { name: "Show all" })).toBeInTheDocument();
    vi.spyOn(link, "getBoundingClientRect").mockReturnValue({ bottom: 900 } as DOMRect);
    fireEvent.focus(link);
    expect(screen.getByRole("button", { name: "Show less" })).toBeInTheDocument();
  });

  it("offers nothing for text just past the fold", () => {
    height(390);
    render(<LongText text="short" card={createRef()}>{text}</LongText>);
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
    expect(screen.getByRole("link").closest(".context-field-body")).not.toHaveClass("is-clipped");
  });

  it("measures again when the text changes", () => {
    const measured = height(100);
    const { rerender } = render(<LongText text="short" card={createRef()}>{text}</LongText>);
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
    measured.mockReturnValue(2000);
    rerender(<LongText text="now long" card={createRef()}>{text}</LongText>);
    expect(screen.getByRole("button", { name: "Show all" })).toBeInTheDocument();
  });

  it("keeps what it knows while its tab is hidden, and measures when shown again", () => {
    let resized = () => {};
    vi.stubGlobal("ResizeObserver", class { constructor(callback: () => void) { resized = callback; } observe() {} disconnect() {} });
    const measured = height(2000);
    render(<LongText text="long" card={createRef()}>{text}</LongText>);
    measured.mockReturnValue(0);
    act(resized);
    expect(screen.getByRole("button", { name: "Show all" })).toBeInTheDocument();
    measured.mockReturnValue(100);
    act(resized);
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});
