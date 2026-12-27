import { ChevronDown, Pause, Play } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { useAppStatus } from "../state/AppStatus";
import type { PauseRequest } from "../types";
import { errorMessage } from "./ui";

export type CaptureMode = "capturing" | "excluded" | "paused" | "off";

/** One view of capture for the sidebar, Settings and the palette. */
export function useCaptureSummary(): { mode: CaptureMode; label: string; detail: string } {
  const { settings, capture } = useAppStatus();
  const collecting = settings.data?.collectionStatus.enabled ?? false;
  if (!collecting) {
    return { mode: "off", label: "Capture off", detail: "No new activity is being stored." };
  }
  if (capture?.state === "paused") {
    return { mode: "paused", label: capture.label, detail: "Nothing is recorded until capture resumes." };
  }
  if (capture?.inExcludedWindow) {
    return { mode: "excluded", label: capture.label, detail: "This is an excluded time. Nothing is recorded." };
  }
  return { mode: "capturing", label: capture?.label ?? "Capturing", detail: "Activity stays on this Mac." };
}

const PAUSE_OPTIONS: { request: PauseRequest; label: string; name: string }[] = [
  { request: "1h", label: "1 hour", name: "Pause for 1 hour" },
  { request: "tomorrow", label: "Until tomorrow", name: "Pause until tomorrow" },
  { request: "indefinite", label: "Until I resume", name: "Pause until I resume" },
];

/**
 * Pause and resume controls, the same choices as the menu bar. "Until
 * tomorrow" ends at 06:00.
 */
export function CapturePauseControls({ compact = false }: { compact?: boolean }) {
  const { setCapturePause, setCollectionEnabled } = useAppStatus();
  const { mode } = useCaptureSummary();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError("");
    try {
      await work();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={`capture-controls${compact ? " compact" : ""}`}>
      {mode === "off" ? (
        <Button variant="secondary" className="full" disabled={busy} icon={<Play size={15} />} onClick={() => void run(() => setCollectionEnabled(true))}>
          Turn capture on
        </Button>
      ) : mode === "paused" ? (
        <Button variant="secondary" className="full" disabled={busy} icon={<Play size={15} />} onClick={() => void run(() => setCapturePause("resume"))}>
          Resume capture
        </Button>
      ) : (
        <div className="pause-options" role="group" aria-label="Pause capture">
          <span><Pause size={13} aria-hidden="true" /> Pause</span>
          {PAUSE_OPTIONS.map((option) => (
            <button
              key={option.request}
              type="button"
              disabled={busy}
              aria-label={option.name}
              onClick={() => void run(() => setCapturePause(option.request))}
            >
              {option.label}
            </button>
          ))}
        </div>
      )}
      {error && <small className="sidebar-error" role="alert">{error}</small>}
    </div>
  );
}

const CAPTURE_EXPANDED_KEY = "memoprism.sidebar.capture-expanded";

/** Sidebar capture status: one line by default, pause choices on demand. */
export function SidebarCaptureCard() {
  const capture = useCaptureSummary();
  const [expanded, setExpanded] = useState(() => localStorage.getItem(CAPTURE_EXPANDED_KEY) === "true");
  // Paused or off: the one thing to do is resume, so its button is already there.
  const stopped = capture.mode === "paused" || capture.mode === "off";
  const open = expanded || stopped;
  const toggle = () => {
    if (stopped) return;
    const next = !expanded;
    setExpanded(next);
    localStorage.setItem(CAPTURE_EXPANDED_KEY, String(next));
  };
  return (
    <div className={`capture-card ${capture.mode === "capturing" ? "live" : "paused"}${open ? " expanded" : ""}`}>
      {/* The whole row toggles; the Pause button carries keyboard and screen reader access. */}
      <div className="capture-summary" title={capture.detail} onClick={toggle}>
        <span className="capture-status" role="status" aria-label="Capture status">
          <span className="pulse-dot" />
          <span>{capture.label}</span>
        </span>
        {!stopped && <button
          type="button"
          className="capture-toggle"
          aria-expanded={expanded}
          aria-controls="sidebar-capture-options"
          aria-label={expanded ? "Hide pause choices" : "Show pause choices"}
          onClick={(event) => { event.stopPropagation(); toggle(); }}
        >
          <span aria-hidden="true">Pause</span><ChevronDown size={14} aria-hidden="true" />
        </button>}
      </div>
      {open && (
        <div id="sidebar-capture-options" className="capture-options">
          <p>{capture.detail}</p>
          <CapturePauseControls compact />
        </div>
      )}
    </div>
  );
}
