import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { api } from "../lib/api";
import { useCaptureSummary } from "./CaptureControls";
import { errorMessage } from "./ui";

/**
 * Shown the first time the user closes the window: Memoprism goes on in the
 * menu bar. Dismissing it keeps the window open.
 */
export function CloseNotice() {
  const [open, setOpen] = useState(false);
  const [error, setError] = useState("");
  const { mode } = useCaptureSummary();

  useEffect(() => {
    let active = true;
    let stop: (() => void) | undefined;
    api.onCloseNotice(() => setOpen(true)).then((unlisten) => {
      if (active) stop = unlisten; else unlisten();
    }).catch(() => undefined);
    return () => {
      active = false;
      stop?.();
    };
  }, []);

  const closeWindow = async () => {
    setError("");
    try {
      await api.confirmWindowClose();
      setOpen(false);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const recording = mode === "capturing" || mode === "excluded";
  return (
    <Dialog
      open={open}
      onOpenChange={setOpen}
      title={recording ? "Memoprism keeps recording" : "Memoprism keeps running"}
      size="sm"
      closeLabel="Keep the window open"
      footer={(
        <>
          <Button variant="ghost" onClick={() => void api.quitApp()}>Quit Memoprism</Button>
          <Button variant="primary" onClick={() => void closeWindow()}>Close window</Button>
        </>
      )}
    >
      <p className="modal-copy">
        {recording
          ? "Closing the window doesn't stop recording. Memoprism stays in the menu bar at the top of your screen. Click its icon to pause, open this window again or quit."
          : "Nothing is being recorded right now, but Memoprism stays in the menu bar at the top of your screen. Click its icon to open this window again or quit."}
      </p>
      <p className="field-hint">You'll see this only once.</p>
      {error && <p className="error-message" role="alert">{error}</p>}
    </Dialog>
  );
}
