import { ArrowUpRight, Sparkles } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import type { useResource } from "../hooks/useResource";
import { reopenableWebUrl } from "../lib/activityDetails";
import { api } from "../lib/api";
import { formatTime } from "../lib/format";
import type { PredictionDashboard, PredictionFeedback, WorkPrediction, WorkThread } from "../types";

const PREDICTION_DISPLAY_THRESHOLD = 0.65;

function predictionExpiresAt(prediction: WorkPrediction): number {
  if (Number.isFinite(prediction.expiresAt)) return prediction.expiresAt * 1000;
  return Number.isFinite(prediction.createdAt)
    ? (prediction.createdAt + Math.max(0, prediction.horizonMinutes) * 60) * 1000
    : 0;
}

export function formatPredictionTime(value: number): string {
  return formatTime(new Date(value * 1000).toISOString());
}

function visiblePrediction(prediction: WorkPrediction, now = Date.now()): boolean {
  return prediction.evaluationStatus === "pending"
    && prediction.confidence >= PREDICTION_DISPLAY_THRESHOLD
    && predictionExpiresAt(prediction) > now;
}

export function PredictionSection({
  resource,
  threads,
  onSelectThread,
}: {
  resource: ReturnType<typeof useResource<PredictionDashboard>>;
  threads: WorkThread[];
  onSelectThread: (id: string) => void;
}) {
  const [hiddenIds, setHiddenIds] = useState<Set<string>>(new Set());
  const [pendingId, setPendingId] = useState<string>();
  const [message, setMessage] = useState("");

  if (resource.loading && !resource.data) {
    return (
      <section className="prediction-state" aria-label="Likely next">
        <Spinner size={17} />
        <span>Checking for a likely next step…</span>
      </section>
    );
  }
  if (resource.error && !resource.data) {
    return (
      <section className="prediction-state prediction-error" aria-label="Likely next">
        <Sparkles size={17} />
        <span>Likely next is unavailable. Your current work context is still ready below.</span>
      </section>
    );
  }
  if (!resource.data?.enabled) return null;

  const prediction = resource.data.predictions
    .filter((candidate) => !hiddenIds.has(candidate.id) && visiblePrediction(candidate))
    .sort((a, b) => b.confidence - a.confidence)[0];
  if (!prediction) return null;

  const sendFeedback = async (feedback: PredictionFeedback) => {
    setPendingId(prediction.id);
    setMessage("Saving feedback locally…");
    try {
      await api.recordPredictionFeedback(prediction.id, feedback);
      if (feedback === "dismissed") {
        setHiddenIds((current) => new Set(current).add(prediction.id));
      } else {
        setMessage(feedback === "correct" ? "Marked correct and stored locally." : "Thanks—stored locally for evaluation.");
      }
    } catch {
      setMessage("Could not store that feedback. The prediction is still visible.");
    } finally {
      setPendingId(undefined);
    }
  };

  const resume = async () => {
    setMessage("Preparing the predicted work…");
    const safeUrl = reopenableWebUrl(prediction.nextResource?.safeLocator);
    const thread = prediction.threadId
      ? threads.find((candidate) => candidate.id === prediction.threadId)
      : undefined;
    const threadUrl = thread?.events.map((event) => reopenableWebUrl(event.url)).find(Boolean);

    try {
      if (safeUrl) {
        await api.openResource(safeUrl);
      } else if (threadUrl) {
        await api.openResource(threadUrl);
      } else if (prediction.nextResource?.type === "application") {
        await api.openApplication(prediction.nextResource.safeLocator || prediction.nextResource.label);
      } else if (thread) {
        const appName = thread.events.map((event) => event.appName.trim()).find(Boolean);
        if (!appName) throw new Error("No safe resource is available.");
        await api.openApplication(appName);
      } else {
        throw new Error("No safe resource is available.");
      }
      if (thread) onSelectThread(thread.id);
      setMessage("Opened the predicted work resource.");
    } catch (cause) {
      setMessage(cause instanceof Error ? cause.message : "Could not open the predicted work resource.");
    }
  };

  return (
    <section className="prediction-section" aria-label="Likely next">
      <div className="prediction-heading">
        <span><Sparkles size={15} /> Likely next</span>
        <small>{prediction.source === "workflow" ? "From a workflow you repeat · " : ""}{Math.round(prediction.confidence * 100)}% confidence</small>
      </div>
      <div className="prediction-layout">
        <div className="prediction-copy">
          <h2>{prediction.intent}</h2>
          <p>{prediction.reasoningSummary}</p>
          {prediction.goal && <p className="prediction-goal">Toward your goal: <strong>{prediction.goal}</strong></p>}
          <div className="prediction-action"><small>Likely next</small><strong>{prediction.nextAction}</strong></div>
          <div className="prediction-controls">
            {(prediction.nextResource || prediction.threadId) && (
              <Button variant="primary" size="sm" iconRight={<ArrowUpRight size={15} />} onClick={() => void resume()}>Resume predicted work</Button>
            )}
            <button disabled={pendingId === prediction.id} className="feedback-button" onClick={() => void sendFeedback("correct")}>Correct</button>
            <button disabled={pendingId === prediction.id} className="feedback-button" onClick={() => void sendFeedback("incorrect")}>Not what I’m doing</button>
            <button disabled={pendingId === prediction.id} className="feedback-button" onClick={() => void sendFeedback("dismissed")}>Dismiss</button>
          </div>
          {message && <p className="prediction-message" role="status">{message}</p>}
        </div>
        <div className="prediction-evidence">
          <strong>Based on recent work</strong>
          <ul>
            {prediction.evidence.slice(0, 4).map((evidence, index) => (
              <li key={`${evidence}-${index}`}><span>{evidence}</span></li>
            ))}
          </ul>
          <small>Experimental prediction · no work is executed automatically</small>
        </div>
      </div>
    </section>
  );
}
