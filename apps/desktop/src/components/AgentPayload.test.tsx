import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { AgentPayload } from "./AgentPayload";

it("shows every filled field of the payload in words, with the exact text folded", () => {
  const text = JSON.stringify({
    data: {
      project: { name: "Atlas", selection: "requested" },
      decisions: [{ text: "Use SQLite", provenance: "user_confirmed", ruledOut: "Postgres" }],
      openItems: [],
      changesSince: { sessions: [{ headline: "Fixed the parser" }], created: [] },
      somethingNew: "A field added later",
    },
    capture: { paused: true, pausedUntil: null },
    truncated: false,
  });
  render(<AgentPayload text={text} rawLabel="Exact text" />);
  expect(screen.getByRole("region", { name: "Project" })).toHaveTextContent("AtlasWhy this project: the AI app asked for it");
  expect(screen.getByRole("region", { name: "Decisions and constraints" })).toHaveTextContent("Use SQLiteSource: you confirmed it · Ruled out: Postgres");
  expect(screen.getByRole("region", { name: "Changes in this period" })).toHaveTextContent("Fixed the parser");
  expect(screen.getByRole("region", { name: "Something New" })).toHaveTextContent("A field added later");
  expect(screen.queryByRole("region", { name: /Pending work|Open items/ })).not.toBeInTheDocument();
  expect(screen.getByRole("region", { name: "Sent along with it" })).toHaveTextContent("Paused: yes");
  expect(screen.getByLabelText("Exact text").textContent).toBe(text);
  expect(screen.getByLabelText("Exact text").closest("details")).not.toHaveAttribute("open");
});

it("falls back to the exact text when it can't be read as fields", () => {
  render(<AgentPayload text="not json" rawLabel="Exact text" />);
  expect(screen.getByLabelText("Exact text")).toHaveTextContent("not json");
  expect(screen.queryByText("Show the exact text")).not.toBeInTheDocument();
});
