import { useEffect } from "react";
import { api } from "../lib/api";

const INTERVAL = 60_000;
const INPUT = ["pointerdown", "keydown", "wheel"] as const;

/**
 * Marks today as a day the user used the window. It waits for a click, key or
 * scroll because the window also takes focus by itself, at login or when the
 * Mac is unlocked. Only the fact is passed on; Rust keeps it once per local
 * day, and only while usage counts are on.
 */
export function useAppOpened() {
  useEffect(() => {
    let last = -Infinity;
    const onInput = () => {
      if (Date.now() - last < INTERVAL) return;
      last = Date.now();
      void api.recordProductEvent("app_opened").catch(() => undefined);
    };
    INPUT.forEach((name) => window.addEventListener(name, onInput, { capture: true, passive: true }));
    return () => INPUT.forEach((name) => window.removeEventListener(name, onInput, { capture: true }));
  }, []);
}
