import { describe, expect, it } from "vitest";
import { isLookup, withAddresses, withoutLabels } from "./askModel";

describe("isLookup", () => {
  it.each(["When did I read about zebras?", "Where did I see the invoice?", "find the zebra page", "Have I looked at Zed?"])("counts %s", (question) => {
    expect(isLookup(question)).toBe(true);
  });

  it.each([
    "What is a zebra?",
    "What was I working on yesterday?",
    "What did I decide about pricing?",
    "How many times did I open Slack?",
    "Which files did I open today?",
    "What are my interests?",
    "zebra crossing",
  ])("doesn't count %s", (question) => {
    expect(isLookup(question)).toBe(false);
  });

  it("counts a few plain words only where asked to", () => {
    expect(isLookup("zebra crossing", true)).toBe(true);
    for (const question of ["my interests", "explain recursion", "zebra?", "one two three four five"]) {
      expect(isLookup(question, true)).toBe(false);
    }
  });
});

describe("withoutLabels", () => {
  it.each([
    ["- [confirmed] Use Postgres", "- Use Postgres"],
    ["1. **[Confirmed]** Use Postgres", "1. Use Postgres"],
    ["* [inferred] Ship Friday", "* Memoprism's guess: Ship Friday"],
    ["[reported by Claude Code] Tests pass", "Reported by Claude Code: Tests pass"],
    ["Ship Friday [inferred].", "Ship Friday (Memoprism's guess)."],
    ["Use Postgres [confirmed].", "Use Postgres."],
    ["Email [redacted], see [confirmed](https://example.com)", "Email [redacted], see [confirmed](https://example.com)"],
  ])("%s", (text, shown) => expect(withoutLabels(text)).toBe(shown));

  it("holds back a label that is still being written", () => {
    for (const piece of ["- [", "- [conf", "- [reported by Clau"]) expect(withoutLabels(piece, true)).toBe("-");
    expect(withoutLabels("See [1", true)).toBe("See [1");
  });
});

describe("withAddresses", () => {
  const addresses = { "email-address-3": "me@example.com" };
  it.each([
    ["Send it to email-address-3.", "Send it to me@example.com."],
    ["**Email-address-3**", "**me@example.com**"],
    ["email-address-31", "(email address)"],
    ["[here](https://example.net/email-address-3)", "[here](https://example.net/email-address-3)"],
    ["https://example.net/?q=email-address-3", "https://example.net/?q=email-address-3"],
  ])("%s", (text, shown) => expect(withAddresses(text, addresses)).toBe(shown));
});
