import { useState } from "react";
import { api } from "../lib/api";
import { percent } from "../lib/agentFormat";
import { useAppStatus } from "../state/AppStatus";
import { errorMessage } from "./ui";

export function ContextSummary() {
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
  return <section className="panel context-summary" aria-label="Current goal">
    <h2>{goal.title}</h2>
    <p>{goal.status === "confirmed" ? "Confirmed by you" : `Inferred · ${percent(goal.confidence)}`}</p>
    <details><summary>Evidence</summary><ul>{goal.evidence.map((line) => <li key={line}>{line}</li>)}</ul></details>
    <div className="modal-actions">
      {goal.status !== "confirmed" && <button className="ghost-button" disabled={busy} onClick={() => void review("confirmed")}>Confirm goal</button>}
      <button className="ghost-button" disabled={busy} onClick={() => void review("dismissed")}>Not a goal</button>
    </div>
    {error && <p role="alert">{error}</p>}
  </section>;
}
