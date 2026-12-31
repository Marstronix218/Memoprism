import { render, screen, within } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { api } from "../../lib/api";
import { previewGetProject } from "../../lib/mockData";
import { ProjectHistoryTab } from "./ProjectHistoryTab";

it("names the AI app that reported a decision, once per entry", async () => {
  const at = 1_700_000_000;
  vi.spyOn(api, "projectHistory").mockResolvedValue([
    { id: "a", at, kind: "decision", title: "Ship weekly", provenance: "agent_reported", agentName: "OpenAI Codex" },
    { id: "b", at, kind: "decision", title: "Use Rust", provenance: "agent_reported" },
    { id: "c", at, kind: "agentReport", title: "Update from Claude Code", provenance: "agent_reported", agentName: "Claude Code" },
    { id: "d", at, kind: "decision", title: "Keep it local", provenance: "user_confirmed" },
  ]);
  render(<ProjectHistoryTab project={previewGetProject("prj_memoprism")} />);
  await screen.findByText("Ship weekly");
  const [codex, unnamed, update, yours] = screen.getAllByRole("listitem");
  expect(within(codex).getByText("Reported by OpenAI Codex")).toBeInTheDocument();
  expect(within(unnamed).getByText("Reported by an AI app")).toBeInTheDocument();
  expect(within(update).queryByText(/Reported by/)).not.toBeInTheDocument();
  expect(within(yours).getByText("You confirmed")).toBeInTheDocument();
});
