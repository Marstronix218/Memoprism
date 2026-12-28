import { dayLabel } from "../../../lib/progressFormat";
import type { ProgressFact } from "../../../types";
import { EvidenceLinks } from "../../ProjectMemory";

export function Outcomes({ outcomes }: { outcomes: ProgressFact[] }) {
  if (!outcomes.length) return <p className="progress-quiet">No outcome was recorded in this range. Time alone doesn't show what was finished.</p>;
  return (
    <ul className="fact-lines">
      {outcomes.map((fact) => (
        <li key={`${fact.at}-${fact.text}`}>
          {fact.text}
          <small>{fact.sourceLabel} · {dayLabel(fact.at)}</small>
          <EvidenceLinks sources={fact.evidence} />
        </li>
      ))}
    </ul>
  );
}
