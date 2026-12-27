import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { MarkdownMessage } from "./MarkdownMessage";

const html = (text: string) => render(<MarkdownMessage>{text}</MarkdownMessage>).container.querySelector("p")!.innerHTML;

describe("MarkdownMessage", () => {
  it("leaves underscores inside names alone", () => {
    expect(html("(like noriaki_kishida_portfolio)")).toBe("(like noriaki_kishida_portfolio)");
    expect(html("my__init__file and 日本_語_名")).toBe("my__init__file and 日本_語_名");
  });

  it("still renders emphasis, also right after a name with underscores", () => {
    expect(html("an _important_ and __bold__ word")).toBe("an <em>important</em> and <strong>bold</strong> word");
    expect(html("a_b _real_ *too*")).toBe("a_b <em>real</em> <em>too</em>");
  });
});
