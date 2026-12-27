/**
 * Sample "Facts about you" for the browser preview and tests. Stateful, so
 * Yes, Edit, No and delete behave as they do in the app. All made up.
 */
import type { AgentProfilePreview, DecisionDetails, PersonalFact, PersonalFactAction, PersonalFactCategory, PersonalFactEvidence, PersonalFacts, ProfileData, SharedProfile } from "../types";
import { mockProfile } from "./mockData";

const DAY = 86_400;
const nowSeconds = () => Math.floor(Date.now() / 1000);

function visit(eventId: number, daysAgo: number, title: string, site: string): PersonalFactEvidence {
  return { eventId, at: nowSeconds() - daysAgo * DAY - eventId * 60, source: "page", app: "Google Chrome", title, site };
}

function fact(id: string, text: string, category: PersonalFactCategory, overrides: Partial<PersonalFact> = {}): PersonalFact {
  const evidence = overrides.evidence ?? [];
  const times = evidence.map((item) => item.at);
  return {
    id, text, category,
    status: "suggested",
    confidence: "medium",
    firstSupportedAt: times.length ? Math.min(...times) : nowSeconds() - 5 * DAY,
    lastSupportedAt: times.length ? Math.max(...times) : nowSeconds() - DAY,
    confirmedAt: null,
    userEdited: false,
    evidence,
    evidenceExpired: false,
    evidenceHidden: false,
    shared: overrides.status === "confirmed",
    reason: null,
    ruledOut: null,
    replacedAt: null,
    endsOn: null,
    ended: false,
    ...overrides,
  };
}

function seedFacts(): PersonalFacts {
  return {
    suggested: [
      fact("fact-tokyo", "Planning a trip to Tokyo", "plan", {
        confidence: "high",
        evidence: [
          visit(1, 1, "Tokyo hotels near Shinjuku", "booking.example"),
          visit(2, 3, "Flights to Tokyo in April", "flights.example"),
          visit(3, 6, "Tokyo neighborhood guide", "travel.example"),
        ],
      }),
      fact("fact-guitar", "Learning to play fingerstyle guitar", "skill", {
        evidence: [
          visit(4, 2, "Fingerstyle guitar for beginners, lesson 3", "lessons.example"),
          visit(5, 4, "Easy fingerstyle guitar songs", "tabs.example"),
        ],
      }),
    ],
    needsReview: [
      fact("fact-marathon", "Planning to run a half marathon in the spring", "plan", {
        status: "expired",
        firstSupportedAt: nowSeconds() - 58 * DAY,
        lastSupportedAt: nowSeconds() - 34 * DAY,
        confirmedAt: nowSeconds() - 50 * DAY,
        evidenceExpired: true,
      }),
    ],
    confirmed: [
      fact("fact-typography", "Interested in editorial typography", "interest", {
        status: "confirmed",
        confirmedAt: nowSeconds() - 4 * DAY,
        evidence: [
          visit(6, 5, "Choosing a typeface for long reading", "type.example"),
          visit(7, 9, "Editorial typography examples", "design.example"),
        ],
      }),
      fact("fact-hosting", "Host client sites on one small server", "decision", {
        status: "confirmed",
        confirmedAt: nowSeconds() - 6 * DAY,
        reason: "One predictable bill when traffic jumps",
        ruledOut: "Serverless hosting",
      }),
    ],
    earlier: [
      fact("fact-shared-hosting", "Host client sites on shared hosting", "decision", {
        status: "replaced",
        confirmedAt: nowSeconds() - 90 * DAY,
        replacedAt: nowSeconds() - 6 * DAY,
        reason: "Cheapest to start with",
      }),
    ],
    counts: { approvedUnchanged: 1, approvedEdited: 1, rejected: 2 },
    dropped: { evidence: 6, relevance: 3, sensitive: 1, duplicate: 4, limit: 0, wording: 2 },
  };
}

let facts = seedFacts();
let confirmedItems = new Set<string>();
/** The sample facts before the last No, for its Undo. */
let beforeReject: { undoId: string; facts: PersonalFacts } | undefined;

/** Restores the sample facts; tests call it between cases. */
export function resetPreviewFacts() {
  facts = seedFacts();
  confirmedItems = new Set();
  beforeReject = undefined;
}

export function previewUndo(undoId: string) {
  if (beforeReject?.undoId !== undoId) throw new Error("It's too late to undo that.");
  facts = beforeReject.facts;
  beforeReject = undefined;
}

/** Approved facts and notes, as an AI app could read them. */
export function previewSharedProfile(): SharedProfile {
  return {
    facts: facts.confirmed.map(({ text, category, reason, ruledOut }) => ({ text, category: reason || ruledOut ? "decision" : category, reason, ruledOut })),
    notes: mockProfile.sections.filter((section) => section.id !== "projects").flatMap((section) => section.items)
      .filter((item) => item.provenance === "user")
      .map((item) => (item.description ? `${item.label} — ${item.description}` : item.label)),
  };
}

/** Sample answer to one app's question: what shares a word with the topic, or preferences and notes without one. */
export function previewAgentProfile(clientId: string, topic?: string): AgentProfilePreview {
  const words = (topic ?? "").toLowerCase().split(/\W+/).filter((word) => word.length > 3);
  const fits = (text: string) => words.some((word) => text.toLowerCase().includes(word));
  const { facts: all, notes } = previewSharedProfile();
  const kept = all.filter((fact) => (topic ? fits([fact.text, fact.reason, fact.ruledOut].join(" ")) : fact.category === "preference"));
  const data = {
    facts: kept.filter((fact) => fact.category !== "decision").map(({ text, category }) => ({ text, category })),
    decisions: kept.filter((fact) => fact.category === "decision").map(({ text, reason, ruledOut }) => ({ choice: text, ...(reason && { reason }), ...(ruledOut && { ruledOut }) })),
    notes: topic ? notes.filter(fits) : notes,
  };
  return { clientId, allowed: true, text: JSON.stringify({ data }, null, 2) };
}

export function previewFacts(): PersonalFacts {
  return facts;
}

/** The sample profile without the inferences already turned into facts. */
export function previewProfile(): ProfileData {
  return {
    ...mockProfile,
    sections: mockProfile.sections.map((section) => ({ ...section, items: section.items.filter((item) => !confirmedItems.has(item.id)) })),
  };
}

/** The details as stored: blank is none. */
const stored = (details?: DecisionDetails) =>
  details ? { reason: details.reason.trim() || null, ruledOut: details.ruledOut.trim() || null, ...(details.endsOn !== undefined && { endsOn: details.endsOn || null }) } : {};

export function previewAddDecision(choice: string, details: DecisionDetails): PersonalFacts {
  const added = fact(`decision-${facts.confirmed.length + facts.earlier.length}`, choice.trim(), "decision", { status: "confirmed", confirmedAt: nowSeconds(), ...stored(details) });
  facts = { ...facts, confirmed: [added, ...facts.confirmed] };
  return facts;
}

export function previewFactAction(id: string, action: PersonalFactAction, text?: string, details?: DecisionDetails): PersonalFacts {
  const current = [...facts.suggested, ...facts.needsReview, ...facts.confirmed, ...facts.earlier].find((item) => item.id === id);
  if (!current) throw new Error("This fact no longer exists.");
  const without = (list: PersonalFact[]) => list.filter((item) => item.id !== id);
  const rest: PersonalFacts = { ...facts, suggested: without(facts.suggested), needsReview: without(facts.needsReview), confirmed: without(facts.confirmed), earlier: without(facts.earlier) };
  const wording = text?.trim();
  const changed = Boolean(wording && wording !== current.text);
  if (action === "approve") {
    rest.confirmed = [{ ...current, text: wording || current.text, status: "confirmed", shared: true, confirmedAt: nowSeconds(), userEdited: changed }, ...rest.confirmed];
    rest.counts = { ...facts.counts, [changed ? "approvedEdited" : "approvedUnchanged"]: facts.counts[changed ? "approvedEdited" : "approvedUnchanged"] + 1 };
  } else if (action === "still_true") {
    rest.confirmed = [{ ...current, status: "confirmed", shared: true, confirmedAt: nowSeconds(), endsOn: current.ended ? null : current.endsOn, ended: false }, ...rest.confirmed];
  } else if (action === "edit") {
    rest.confirmed = facts.confirmed.map((item) => (item.id === id ? { ...item, text: wording || item.text, userEdited: item.userEdited || changed, ...stored(details) } : item));
  } else if (action === "change") {
    rest.earlier = [{ ...current, status: "replaced", shared: false, replacedAt: nowSeconds() }, ...rest.earlier];
    rest.confirmed = [fact(`${id}-next`, wording ?? "", current.category, { status: "confirmed", confirmedAt: nowSeconds(), ...stored(details) }), ...rest.confirmed];
  } else if (action === "reject") {
    rest.counts = { ...facts.counts, rejected: facts.counts.rejected + 1 };
    beforeReject = { undoId: `preview-${id}`, facts };
    facts = rest;
    return { ...rest, undoId: beforeReject.undoId };
  }
  facts = rest;
  return facts;
}

const SECTION_CATEGORIES: Record<string, PersonalFactCategory> = { interests: "interest", skills: "skill", patterns: "routine" };

export function previewConfirmProfileItem(id: string): ProfileData {
  const section = previewProfile().sections.find((entry) => SECTION_CATEGORIES[entry.id] && entry.items.some((item) => item.id === id));
  const item = section?.items.find((entry) => entry.id === id);
  if (!section || !item) throw new Error("This is no longer in what Memoprism has learned.");
  confirmedItems.add(id);
  facts = {
    ...facts,
    confirmed: [fact(`fact-${id}`, item.label, SECTION_CATEGORIES[section.id], { status: "confirmed", confirmedAt: nowSeconds() }), ...facts.confirmed],
  };
  return previewProfile();
}
