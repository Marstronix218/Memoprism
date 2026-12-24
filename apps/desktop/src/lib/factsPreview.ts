/**
 * Sample "Facts about you" for the browser preview and tests. Stateful, so
 * Yes, Edit, No and delete behave as they do in the app. All made up.
 */
import type { PersonalFact, PersonalFactAction, PersonalFactCategory, PersonalFactEvidence, PersonalFacts, ProfileData } from "../types";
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
    ],
    counts: { approvedUnchanged: 1, approvedEdited: 1, rejected: 2 },
    dropped: { evidence: 6, relevance: 3, sensitive: 1, duplicate: 4, limit: 0, wording: 2 },
  };
}

let facts = seedFacts();
let confirmedItems = new Set<string>();

/** Restores the sample facts; tests call it between cases. */
export function resetPreviewFacts() {
  facts = seedFacts();
  confirmedItems = new Set();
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

export function previewFactAction(id: string, action: PersonalFactAction, text?: string): PersonalFacts {
  const current = [...facts.suggested, ...facts.needsReview, ...facts.confirmed].find((item) => item.id === id);
  if (!current) throw new Error("This fact no longer exists.");
  const without = (list: PersonalFact[]) => list.filter((item) => item.id !== id);
  const rest: PersonalFacts = { ...facts, suggested: without(facts.suggested), needsReview: without(facts.needsReview), confirmed: without(facts.confirmed) };
  const wording = text?.trim();
  const changed = Boolean(wording && wording !== current.text);
  if (action === "approve") {
    rest.confirmed = [{ ...current, text: wording || current.text, status: "confirmed", shared: true, confirmedAt: nowSeconds(), userEdited: changed }, ...rest.confirmed];
    rest.counts = { ...facts.counts, [changed ? "approvedEdited" : "approvedUnchanged"]: facts.counts[changed ? "approvedEdited" : "approvedUnchanged"] + 1 };
  } else if (action === "still_true") {
    rest.confirmed = [{ ...current, status: "confirmed", shared: true, confirmedAt: nowSeconds() }, ...rest.confirmed];
  } else if (action === "edit") {
    rest.confirmed = facts.confirmed.map((item) => (item.id === id ? { ...item, text: wording || item.text, userEdited: item.userEdited || changed } : item));
  } else if (action === "reject") {
    rest.counts = { ...facts.counts, rejected: facts.counts.rejected + 1 };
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
