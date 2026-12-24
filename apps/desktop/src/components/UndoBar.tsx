import { X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { dismissUndo, undo, UNDO_OFFER_MS, useUndoOffers, type UndoOffer } from "../lib/undo";
import { errorMessage } from "./ui";

/** What was just removed, each with an Undo for a few seconds. */
export function UndoBar() {
  const offers = useUndoOffers();
  return (
    <div className="undo-bar" role="status" aria-label="Undo">
      {offers.map((offer) => <Offer key={offer.undoId} offer={offer} />)}
    </div>
  );
}

function Offer({ offer }: { offer: UndoOffer }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  // Nobody loses the button while reaching for it.
  const [held, setHeld] = useState(false);
  const row = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (held || busy) return;
    const timer = window.setTimeout(() => dismissUndo(offer.undoId), UNDO_OFFER_MS);
    return () => window.clearTimeout(timer);
  }, [held, busy, error, offer.undoId]);

  const run = async () => {
    setBusy(true);
    setError("");
    try {
      await undo(offer);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      ref={row}
      className="undo-offer"
      onMouseEnter={() => setHeld(true)}
      onMouseLeave={() => setHeld(row.current?.contains(document.activeElement) ?? false)}
      onFocus={() => setHeld(true)}
      onBlur={() => setHeld(false)}
    >
      <span>{error || offer.message}</span>
      {!error && <Button size="sm" variant="secondary" aria-label={`Undo: ${offer.message}`} disabled={busy} onClick={() => void run()}>Undo</Button>}
      <IconButton size="sm" variant="ghost" label="Dismiss" icon={<X size={14} />} onClick={() => dismissUndo(offer.undoId)} />
    </div>
  );
}
