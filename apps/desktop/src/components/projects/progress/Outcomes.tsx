import { dayLabel } from "../../../lib/progressFormat";
import type { ProgressFact } from "../../../types";
import { EvidenceLinks } from "../../ProjectMemory";

export function Outcome({ fact }: { fact: ProgressFact }) {
  return (
    <li>
      {fact.text}
      <small>{fact.sourceLabel} · {dayLabel(fact.at)}</small>
      <EvidenceLinks sources={fact.evidence} />
    </li>
  );
}

export function Outcomes({ outcomes }: { outcomes: ProgressFact[] }) {
  return <ul className="fact-lines">{outcomes.map((fact) => <Outcome key={`${fact.at}-${fact.text}`} fact={fact} />)}</ul>;
}
