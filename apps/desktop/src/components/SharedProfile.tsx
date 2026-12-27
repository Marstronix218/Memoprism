import { useResource } from "../hooks/useResource";
import { api } from "../lib/api";
import type { SharedProfileFact } from "../types";
import { errorMessage } from "./ui";

/** Entries shown before the rest is folded. */
const SHOWN = 5;

function FactLine({ fact }: { fact: SharedProfileFact }) {
  const details = [fact.reason && `Why: ${fact.reason}`, fact.ruledOut && `Ruled out: ${fact.ruledOut}`].filter(Boolean);
  return <>{fact.text}{details.length > 0 && <small> {details.join(" · ")}</small>}</>;
}

/**
 * Everything an AI app could read from the profile: the facts, decisions and
 * notes themselves, from the same code that answers it. Nothing is sent.
 */
export function SharedProfileList({ clientId }: { clientId?: string }) {
  const { data, error } = useResource(() => api.sharedProfile(clientId), [clientId]);
  if (error) return <p className="error-message" role="alert">Couldn't list what it could read: {errorMessage(error)}</p>;
  if (!data) return <p className="field-hint" role="status">Listing what it could read…</p>;
  const lines = [
    ...data.facts.map((fact) => <FactLine fact={fact} />),
    ...data.notes.map((note) => <>{note}<small> Your note</small></>),
  ];
  if (!lines.length) {
    return <p className="field-hint">You haven't approved any facts or written any notes yet, so there's nothing to read now. It could read the ones you add later.</p>;
  }
  const rest = lines.length - SHOWN;
  return (
    <div className="shared-profile">
      <p id="shared-profile-title">What it could read now ({lines.length}). It gets the ones that fit its question.</p>
      <ul aria-labelledby="shared-profile-title">{lines.slice(0, SHOWN).map((line, index) => <li key={index}>{line}</li>)}</ul>
      {rest > 0 && (
        <details className="fact-why">
          <summary>Show {rest} more</summary>
          <ul>{lines.slice(SHOWN).map((line, index) => <li key={index}>{line}</li>)}</ul>
        </details>
      )}
    </div>
  );
}
