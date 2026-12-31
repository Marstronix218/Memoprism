import { FormEvent, useState } from "react";
import { Button } from "@/components/ui/button";
import { TextField } from "@/components/ui/text-field";
import { errorMessage } from "../ui";
import { api } from "../../lib/api";

/** Saves a decision in the user's own words, with why when they say so. Whoever shows it returns focus on close. */
export function AddDecision({ projectId, onSaved, onClose }: { projectId: string; onSaved: () => Promise<void>; onClose: () => void }) {
  const [text, setText] = useState("");
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || !text.trim()) return;
    setBusy(true);
    setError("");
    try {
      // Without `ruledOut`: an empty one would clear what is saved when this decision already exists.
      await (reason.trim()
        ? api.addProjectMemory(projectId, "decision", text.trim(), { reason: reason.trim() })
        : api.addProjectMemory(projectId, "decision", text.trim()));
    } catch (cause) {
      setError(errorMessage(cause));
      setBusy(false);
      return;
    }
    // The decision is saved: a failed refresh is the overview's to report, not a reason to save again.
    await onSaved().catch(() => undefined);
    onClose();
  };

  return (
    <form
      className="overview-add"
      aria-label="Add a decision"
      onSubmit={(event) => void submit(event)}
      onKeyDown={(event) => {
        // Escape while composing (Japanese, Chinese) only ends the composition.
        if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
        event.preventDefault();
        if (!busy) onClose();
      }}
    >
      <div className="fact-edit has-details">
        <TextField size="sm" label="What did you decide?" hint="AI apps with access to this project may read what you save." autoFocus required maxLength={300} readOnly={busy} value={text} onChange={(event) => setText(event.target.value)} />
        <TextField size="sm" label="Why? (optional)" maxLength={300} readOnly={busy} value={reason} onChange={(event) => setReason(event.target.value)} />
        <div className="fact-form-actions">
          <Button type="submit" size="sm" variant="primary" disabled={busy || !text.trim()} loading={busy}>Save decision</Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={onClose}>Cancel</Button>
        </div>
        {error && <p className="now-error" role="alert">{error}</p>}
      </div>
    </form>
  );
}
