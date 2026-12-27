import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { errorMessage } from "../lib/errors";
import type { ModelStatus } from "../types";

/**
 * Live status of the local model: `model-status` events from the app, with a
 * slower poll as a fallback in case an event is missed.
 */
export function useModelStatus(pollMs = 5_000) {
  const [status, setStatus] = useState<ModelStatus>();
  const [error, setError] = useState<string>();

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    const refresh = async () => {
      try {
        const next = await api.modelStatus();
        if (active) {
          setStatus(next);
          setError(undefined);
        }
      } catch (cause) {
        if (active) setError(errorMessage(cause));
      }
    };
    void refresh();
    api.onModelStatus((next) => {
      if (active) setStatus(next);
    }).then((stop) => {
      if (active) unlisten = stop;
      else stop();
    }).catch(() => undefined);
    const timer = window.setInterval(() => void refresh(), pollMs);
    return () => {
      active = false;
      unlisten?.();
      window.clearInterval(timer);
    };
  }, [pollMs]);

  return { status, error, loading: status === undefined && error === undefined };
}
