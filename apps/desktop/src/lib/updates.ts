/**
 * The update a check found, shared by the notice and Settings. The app itself
 * checks and keeps what it found; this only follows along. In memory only.
 */
import { useSyncExternalStore } from "react";
import type { UpdateStatus } from "../types";
import { api } from "./api";
import { errorMessage } from "./errors";

interface Updates {
  status?: UpdateStatus;
  /** The version put off with Later: not offered again until Memoprism reopens or the user checks. */
  later?: string;
  installing: boolean;
  /** How much is downloaded; unset until the size is known. */
  percent?: number;
  error: string;
}

const START: Updates = { installing: false, error: "" };
let updates = START;
const listeners = new Set<() => void>();

function change(next: Partial<Updates>) {
  updates = { ...updates, ...next };
  listeners.forEach((listener) => listener());
}

export function resetUpdates() {
  change({ status: undefined, later: undefined, percent: undefined, ...START });
}

/** Loads what was already found and follows the automatic checks. Returns what stops that. */
export function followUpdates(): () => void {
  let alive = true;
  let stop = () => undefined as void;
  const receive = (status: UpdateStatus) => { if (alive) change({ status }); };
  void api.updateStatus().then(receive, () => undefined);
  api.onUpdateStatus(receive).then((unlisten) => { if (alive) stop = unlisten; else unlisten(); }, () => undefined);
  return () => { alive = false; stop(); };
}

/**
 * Ref for a text that says Memoprism looks for updates by itself. On a new
 * installation the first automatic check waits until one has been in view.
 */
export function updateDisclosure(text: Element | null) {
  if (!text) return;
  const observer = new IntersectionObserver((entries) => {
    if (!entries.some((entry) => entry.intersectionRatio >= 0.99)) return;
    observer.disconnect();
    void api.updateChecksDisclosed().catch(() => undefined);
  }, { threshold: 0.99 });
  observer.observe(text);
  return () => observer.disconnect();
}

export async function checkForUpdates(): Promise<UpdateStatus> {
  const status = await api.checkForUpdates();
  change({ status, later: undefined, error: "" });
  return status;
}

export function updateLater() {
  change({ later: updates.status?.available?.version, error: "" });
}

/** On success the app restarts, so the notice stays busy until the window goes. */
export async function installUpdate() {
  change({ installing: true, percent: undefined, error: "" });
  try {
    await api.installUpdate((percent) => change({ percent }));
  } catch (cause) {
    change({ installing: false, error: errorMessage(cause) });
  }
}

export function useUpdates(): Updates {
  return useSyncExternalStore((listener) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  }, () => updates);
}
