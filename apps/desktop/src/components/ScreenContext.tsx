import { useEffect, useId, useState } from "react";
import { ChevronDown, ScanText } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import { formatTime } from "../lib/format";
import type { ScreenContextData, ScreenSegment } from "../types";
import { EmptyState, ResourceState, errorMessage } from "./ui";

const at = (seconds: number) => formatTime(new Date(seconds * 1000).toISOString());

/** One line saying whether capture is working and when the next card comes. */
export function screenContextStatus(data: ScreenContextData, nowSeconds = Date.now() / 1000): string {
  if (!data.accessibilityTrusted) return "Accessibility permission needed";
  const readings = `${data.pendingSnapshots} ${data.pendingSnapshots === 1 ? "reading" : "readings"} waiting`;
  if (!data.modelReady) return `${readings} · summaries start once the local model is ready`;
  if (data.nextSummaryAt === null) return `${data.allDisplays ? "Reading the focused window and other displays" : "Reading the focused window"} · nothing waiting yet`;
  const next = data.nextSummaryAt <= nowSeconds ? "next summary within a minute" : `next summary around ${at(data.nextSummaryAt)}`;
  return `${readings} · ${next}`;
}

export function SegmentCard({ segment, open, onToggle }: { segment: ScreenSegment; open: boolean; onToggle: () => void }) {
  const panelId = `${useId()}-details`;
  return (
    <article className="screen-segment" data-open={open || undefined}>
      <button type="button" className="screen-segment-toggle" aria-expanded={open} aria-controls={panelId} onClick={onToggle}>
        <ChevronDown size={16} aria-hidden="true" className="screen-segment-chevron" />
        <span className="screen-segment-copy">
          <small className="screen-segment-author"><ScanText size={14} aria-hidden="true" />Summary written by the model on this Mac</small>
          <strong>{segment.title}</strong>
          <small>{at(segment.startedAt)}–{at(segment.endedAt)} · {segment.apps.join(", ")}</small>
        </span>
      </button>
      {open && (
        <div className="screen-segment-details" id={panelId}>
          <p>{segment.summary}</p>
          {segment.actions.length > 0 && <ul>{segment.actions.map((action) => <li key={action}>{action}</li>)}</ul>}
          {segment.artifacts.length > 0 && (
            <div className="screen-segment-artifacts">
              {segment.artifacts.map((artifact) => <span key={artifact}>{artifact}</span>)}
            </div>
          )}
        </div>
      )}
    </article>
  );
}

/** Prototype: what the local model made of the focused windows' text. */
export function ScreenContextView() {
  const resource = useResource(() => api.screenContext(), [], undefined, { dropWithdrawn: true });
  const { reload } = resource;
  // New readings and summaries arrive in the background; keep the view current.
  useEffect(() => {
    const timer = window.setInterval(() => void reload(), 30_000);
    return () => window.clearInterval(timer);
  }, [reload]);
  const [busy, setBusy] = useState(false);
  const [open, setOpen] = useState<Set<number>>(() => new Set());
  const toggle = (id: number) =>
    setOpen((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  const [error, setError] = useState("");
  const summarizeNow = async () => {
    setBusy(true);
    setError("");
    try {
      await api.summarizeScreenContextNow();
      await resource.reload();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="screen-view" aria-label="Screen context">
      <ResourceState {...resource}>
        {(data) => {
          if (!data.enabled) {
            return <EmptyState title="Screen context is off" detail="Turn on Screen context in Settings to summarize what you work on from the text of the focused window. Nothing is recorded as video or images." />;
          }
          return (
            <>
              <div className="screen-tools">
                <span className="screen-state" title="Raw text is kept at most 2 hours and deleted once summarized.">
                  {screenContextStatus(data)}
                </span>
                <div className="screen-toolbar-actions">
                  {data.segments.length > 0 && (() => {
                    const allOpen = data.segments.every((segment) => open.has(segment.id));
                    return (
                      <Button variant="ghost" size="sm" onClick={() => setOpen(allOpen ? new Set() : new Set(data.segments.map((segment) => segment.id)))}>
                        {allOpen ? "Hide all details" : "Show all details"}
                      </Button>
                    );
                  })()}
                  <Button variant="secondary" size="sm" disabled={busy || !data.modelReady || data.pendingSnapshots === 0} onClick={() => void summarizeNow()}>
                    {busy ? "Summarizing…" : "Summarize now"}
                  </Button>
                </div>
              </div>
              {error && <p className="error-message" role="alert">{error}</p>}
              {data.segments.length
                ? <div className="screen-segments">{data.segments.map((segment) => <SegmentCard key={segment.id} segment={segment} open={open.has(segment.id)} onToggle={() => toggle(segment.id)} />)}</div>
                : <EmptyState title="No summaries yet" detail="The local model summarizes each 10-minute window once it closes." />}
            </>
          );
        }}
      </ResourceState>
    </section>
  );
}
