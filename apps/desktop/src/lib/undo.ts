/**
 * Undo for one-click removals. The change has already happened when it is
 * offered here: AI apps stopped reading and the text left the database. The
 * app holds what it takes to restore it for a short time (`undoId`); this
 * module only keeps the offer on screen. In memory only.
 */
import { useSyncExternalStore } from "react";
import { onResourceCacheClear } from "../hooks/useResource";
import { api } from "./api";
import { withdraws } from "./privacyEvents";

/** How long the offer stays up. The app itself allows a little longer. */
export const UNDO_OFFER_MS = 10_000;
/** Offers shown at once; the oldest leaves first. */
const LIMIT = 3;

export interface UndoOffer {
  undoId: string;
  message: string;
  /** The same without names from recorded work, for when those may no longer be shown. */
  plainMessage?: string;
  /** Reloads what the change showed, once it is undone. */
  onUndone: () => unknown;
}

let offers: UndoOffer[] = [];
const listeners = new Set<() => void>();

function update(next: UndoOffer[]) {
  offers = next;
  listeners.forEach((listener) => listener());
}

/** Shows an Undo for a change that returned an `undoId`; without one there is nothing to offer. */
export function offerUndo(undoId: string | undefined, message: string, onUndone: () => unknown, plainMessage?: string) {
  if (undoId) update([...offers, { undoId, message, plainMessage, onUndone }].slice(-LIMIT));
}

// The offer itself stays: only its wording may have lost its permission. Undoing one change says nothing about the others.
onResourceCacheClear((command) => {
  if (command === "undo_change" || !withdraws(command) || !offers.some((offer) => offer.plainMessage)) return;
  update(offers.map(({ plainMessage, ...offer }) => ({ ...offer, message: plainMessage ?? offer.message })));
});

export function dismissUndo(undoId: string) {
  update(offers.filter((offer) => offer.undoId !== undoId));
}

export function resetUndo() {
  update([]);
}

export async function undo(offer: Pick<UndoOffer, "undoId" | "onUndone">) {
  await api.undoChange(offer.undoId);
  dismissUndo(offer.undoId);
  await offer.onUndone();
}

export function useUndoOffers(): UndoOffer[] {
  return useSyncExternalStore((listener) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  }, () => offers);
}
