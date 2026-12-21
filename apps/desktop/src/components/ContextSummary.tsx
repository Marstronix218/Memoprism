import { useState } from "react";
import { Button } from "@/components/ui/button";
import { api } from "../lib/api";
import { percent } from "../lib/agentFormat";
import { useAppStatus } from "../state/AppStatus";
import { errorMessage } from "./ui";

/** The inferred goal. `inline` sits inside the Resume card; `panel` stands alone when there is no thread. */
export function ContextSummary({ variant = "panel" }: { variant?: "panel" | "inline" }) {
  const { context, refreshContext } = useAppStatus();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const goal = context.data?.state.goal;
  if (!goal) return null;
  const review = async (status: "confirmed" | "dismissed") => {
    setBusy(true);
    setError("");
    try { await api.reviewGoal(goal.id, status); await refreshContext(); }
    catch (cause) { setError(errorMessage(cause)); }
    finally { setBusy(false); }
  };
  const statusLabel = goal.status === "confirmed" ? "Confirmed by you" : `Inferred · ${percent(goal.confidence)}`;
  if (variant === "inline") {
    return <div className="resume-goal" role="group" aria-label="Current goal">
      <span className="resume-goal-label">Goal</span>
      <strong>{goal.title}</strong>
      <small>{statusLabel}</small>
      <details><summary>Evidence</summary><ul>{goal.evidence.map((line) => <li key={line}>{line}</li>)}</ul></details>
      {goal.status !== "confirmed" && <Button variant="secondary" size="sm" disabled={busy} onClick={() => void review("confirmed")}>Confirm goal</Button>}
      <Button variant="secondary" size="sm" disabled={busy} onClick={() => void review("dismissed")}>Not a goal</Button>
      {error && <p role="alert">{error}</p>}
    </div>;
  }
  return <section className="panel context-summary" aria-label="Current goal">
    <h2>{goal.title}</h2>
    <p>{statusLabel}</p>
    <details><summary>Evidence</summary><ul>{goal.evidence.map((line) => <li key={line}>{line}</li>)}</ul></details>
    <div className="modal-actions">
      {goal.status !== "confirmed" && <Button variant="secondary" disabled={busy} onClick={() => void review("confirmed")}>Confirm goal</Button>}
      <Button variant="secondary" disabled={busy} onClick={() => void review("dismissed")}>Not a goal</Button>
    </div>
    {error && <p role="alert">{error}</p>}
  </section>;
}
