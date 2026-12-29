import type { ReactNode } from "react";

/** Section and field names of what the app sends, in the order they are shown. Others are named after their key. */
const LABELS: Record<string, string> = {
  project: "Project", about: "What the project is", instructions: "How you want work done", objective: "Current objective",
  lastSession: "Where you left off", currentWork: "What you were doing", narrative: "Summary", decisions: "Decisions and constraints",
  openItems: "Pending work", recentProgress: "Recent progress", matches: "Matches for the task", facts: "Facts about you", notes: "Your notes",
  attachedResources: "Resources you share", resources: "Files and pages seen", uncertainties: "What Memoprism isn't sure of",
  changesSince: "Changes in this period", otherRecentProjects: "Other recent projects", selection: "What was left out", omitted: "Not allowed, so left out",
  projectId: "Project ID", id: "ID", aliases: "Earlier names", at: "When", ruledOut: "Ruled out", reasoning: "Why", reason: "Why",
  confirmedOn: "You confirmed it on", provenance: "Source", provenanceKey: "What the sources mean", generatedAt: "Prepared", capture: "Recording",
  range: "Period covered", truncated: "Shortened to fit", url: "Address", notShown: "Entries not shown", confirmedByKind: "Entries you confirmed, by kind",
};
const SOURCES: Record<string, string> = {
  observed: "seen in your activity", inferred: "Memoprism's guess", user_confirmed: "you confirmed it", agent_reported: "reported by an AI app", user: "you wrote it",
};
/** The field that says what an entry is; the rest is detail. */
const MAIN = ["text", "choice", "headline", "title", "label", "name"];
const DATES = new Set(["at", "start", "end", "pausedUntil"]);

type Json = string | number | boolean | null | Json[] | { [key: string]: Json };

const labelOf = (key: string) => LABELS[key] ?? key.replace(/([A-Z])/g, " $1").replace(/^./, (first) => first.toUpperCase());
const isEmpty = (value: Json): boolean =>
  value === null || value === "" || (typeof value === "object" && Object.values(value).every((item) => isEmpty(item as Json)));

function words(key: string, value: string | number | boolean): string {
  if (typeof value === "boolean") return value ? "yes" : "no";
  if (typeof value === "number") return DATES.has(key) ? new Date(value * 1000).toLocaleString() : String(value);
  if (key === "provenance") return SOURCES[value] ?? value;
  if (key === "selection") return value === "requested" ? "the AI app asked for it" : value === "most_recently_active" ? "your most recently active project" : value;
  return /^\d{4}-\d\d-\d\dT/.test(value) && !Number.isNaN(Date.parse(value)) ? new Date(value).toLocaleString() : value;
}

function Entry({ name, value }: { name: string; value: Json }): ReactNode {
  if (value === null) return null;
  if (typeof value !== "object") return words(name, value);
  if (Array.isArray(value)) return <ul>{value.filter((item) => !isEmpty(item)).map((item, index) => <li key={index}><Entry name={name} value={item} /></li>)}</ul>;
  const main = MAIN.find((key) => typeof value[key] === "string" && value[key]);
  const rest = Object.entries(value).filter(([key, item]) => key !== main && !isEmpty(item));
  const small = rest.flatMap(([key, item]) => (typeof item === "object" ? [] : `${key === "selection" ? "Why this project" : labelOf(key)}: ${words(key, item!)}`));
  return <>
    {main && <span>{value[main] as string}</span>}
    {small.length > 0 && <small>{small.join(" · ")}</small>}
    {rest.map(([key, item]) => typeof item === "object" && <div key={key}><small>{labelOf(key)}</small><Entry name={key} value={item} /></div>)}
  </>;
}

function parse(text: string): { [key: string]: Json } | undefined {
  try {
    const value = JSON.parse(text) as Json;
    return value && typeof value === "object" && !Array.isArray(value) ? value : undefined;
  } catch {
    return undefined;
  }
}

/**
 * What an AI app would get, in words: every filled field of the payload itself,
 * so nothing in it goes unmentioned. The exact text is one press away.
 */
export function AgentPayload({ text, rawLabel }: { text: string; rawLabel: string }) {
  const payload = parse(text);
  const raw = <pre className="project-agent-preview-text" tabIndex={0} aria-label={rawLabel}>{text}</pre>;
  if (!payload) return raw;
  const { data, ...envelope } = payload;
  const content = data && typeof data === "object" && !Array.isArray(data) ? data : undefined;
  const order = Object.keys(LABELS);
  const rank = (key: string) => (order.includes(key) ? order.indexOf(key) : order.length);
  const sections = Object.entries(content ?? payload).filter(([, value]) => !isEmpty(value)).sort(([left], [right]) => rank(left) - rank(right));
  return (
    <div className="agent-payload">
      {sections.length
        ? sections.map(([key, value]) => <section key={key} aria-label={labelOf(key)}><h4>{labelOf(key)}</h4><Entry name={key} value={value} /></section>)
        : <p>Nothing fits, so it would get no entries.</p>}
      {content && !isEmpty(envelope) && <section aria-label="Sent along with it"><h4>Sent along with it</h4><Entry name="envelope" value={envelope} /></section>}
      <details className="fact-why"><summary>Show the exact text</summary>{raw}</details>
    </div>
  );
}
