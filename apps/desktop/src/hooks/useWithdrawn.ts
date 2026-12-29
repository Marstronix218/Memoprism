import { useEffect, useRef } from "react";
import { withdraws } from "../lib/privacyEvents";
import { onResourceCacheClear } from "./useResource";

/**
 * Runs `clear` at once when a change may take something out of view (a list
 * removed, a site excluded, activity purged), and `reload` once that change has
 * landed or failed. For state that holds loaded text outside `useResource`.
 * Never clear what the user is typing: warn instead.
 */
export function useWithdrawn(clear: () => void, reload?: () => void) {
  const latest = useRef({ clear, reload });
  latest.current = { clear, reload };
  useEffect(() => onResourceCacheClear((command, landed) => {
    if (!withdraws(command)) return;
    latest.current.clear();
    if (landed) latest.current.reload?.();
  }), []);
}
