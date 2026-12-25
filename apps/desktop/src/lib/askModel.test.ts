import { describe, expect, it } from "vitest";
import { isLookup } from "./askModel";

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
