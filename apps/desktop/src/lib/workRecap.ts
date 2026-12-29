/**
 * Turns a work thread's observed evidence into the two things Now offers:
 * a recap of where the user left off, and a readable brief to hand to an AI.
 *
 * Everything here is derived from recorded metadata. Nothing is invented: when
 * evidence is missing the recap is shorter, never padded with generic advice.
 */
import type { ActivityEvent, Goal, ProfileData, ScreenSegment, UnresolvedItem, WorkState, WorkThread } from "../types";
import { domainFromUrl } from "./format";
import { editorFilePath, reopenableWebUrl } from "./activityDetails";

export interface RecapFile {
  /** As recorded, shortened for display. */
  path: string;
  name: string;
  lastAt: string;
  saves: number;
  /** "saved" from editor history, "changed" from a workspace scan. */
  kind: "saved" | "changed";
}

export interface RecapPage {
  title: string;
  url: string;
  domain: string;
  appName: string;
  lastAt: string;
}

export interface RecapSearch {
  query: string;
  lastAt: string;
}

export interface WorkRecap {
  thread: WorkThread;
  lastActiveAt?: string;
  apps: string[];
  files: RecapFile[];
  pages: RecapPage[];
  /** Individual messages opened in a web mail client; inbox and search views are left out. */
  emails: RecapPage[];
  searches: RecapSearch[];
  /** On-device screen summaries that overlap this thread's evidence, newest first. */
  screen: ScreenSegment[];
}

const SEARCH_HOSTS = /(^|\.)(google|bing|duckduckgo|kagi|search\.brave)\.[a-z.]+$/i;

/** Absolute local paths lose the home folder and all but their last segments; relative paths are kept. */
export function shortPath(path: string, keep = 4): string {
  const trimmed = path.trim().replace(/^(\/Users\/|\/home\/|[A-Za-z]:[\\/]Users[\\/])[^\\/]+/, "~");
  if (!/^(\/|~|[A-Za-z]:[\\/])/.test(trimmed)) return trimmed;
  const parts = trimmed.split(/[\\/]/).filter(Boolean);
  if (parts.length > keep) return `…/${parts.slice(-keep).join("/")}`;
  return trimmed.startsWith("~") ? parts.join("/") : `/${parts.join("/")}`;
}

function fileName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() || path;
}

function eventTitle(event: ActivityEvent): string {
  return (event.pageTitle || event.windowTitle || event.appName).trim();
}

/* Titles ------------------------------------------------------------------- */

const EMAIL = /[^\s@]+@[^\s@]+\.[a-z]{2,}/i;
const BROWSER_SUFFIX = /^(google chrome|brave|microsoft edge|arc|safari|firefox|chromium|vivaldi)$/i;
const MAIL_HOST = /(^|\.)(mail\.google\.com|gmail\.com|outlook\.(live|office|office365)\.com|mail\.yahoo\.com|mail\.proton\.me|fastmail\.com|superhuman\.com|hey\.com)$/i;
/** Lists and navigation views say where the user was, not what they worked on. */
const NAVIGATION_TITLE = /^(inbox|starred|snoozed|sent( mail)?|drafts|spam|trash|bin|all mail|important|scheduled|search results|archive|calendar|week of|today)\b(\s*\(\d[\d,]*\))?/i;
const CALENDAR_HOST = /(^|\.)(calendar\.google\.com|outlook\.(live|office)\.com\/calendar|calendar\.proton\.me|cal\.com)$/i;

/**
 * The part of a page title that describes the page: account addresses, the
 * mail client's own name after them, and the browser's name are removed, as
 * are trailing segments shared by every page of the same site (its chrome).
 */
export function cleanTitle(title: string, siteSuffixes: string[] = []): string {
  // Alternating [segment, separator, segment, …], so the original separators survive.
  let parts = title.trim().split(/(\s+[-–—|·]\s+)/);
  const segmentAt = (index: number) => parts[index * 2];
  const count = () => Math.ceil(parts.length / 2);
  const keep = (from: number, to: number) => { parts = parts.slice(from * 2, to * 2 - 1); };
  const account = Array.from({ length: count() }, (_, index) => segmentAt(index)).findIndex((segment) => EMAIL.test(segment));
  if (account > 0) keep(0, account);
  else if (account === 0 && count() > 1) keep(1, count());
  while (count() > 1 && BROWSER_SUFFIX.test(segmentAt(count() - 1).trim())) keep(0, count() - 1);
  const joined = parts.join("").trim();
  for (const suffix of siteSuffixes) {
    const lowered = joined.toLocaleLowerCase();
    const at = lowered.lastIndexOf(suffix.toLocaleLowerCase());
    if (at > 0 && at + suffix.length === joined.length) {
      const head = joined.slice(0, at).replace(/\s+[-–—|·]\s*$/, "").trim();
      if (head && head !== joined.slice(0, at).trim()) return head;
    }
  }
  return joined || title.trim();
}

/** Trailing title segments that repeat across different pages of one site: its name, workspace or org. */
function siteChrome(titlesByHost: Map<string, Set<string>>): Map<string, string[]> {
  const chrome = new Map<string, string[]>();
  for (const [host, titles] of titlesByHost) {
    if (titles.size < 3) continue;
    const counts = new Map<string, number>();
    for (const title of titles) {
      const parts = cleanTitle(title).split(/(\s+[-–—|·]\s+)/);
      const segments = Math.ceil(parts.length / 2);
      for (let take = 1; take < segments && take <= 3; take += 1) {
        const suffix = parts.slice(parts.length - (take * 2 - 1)).join("");
        counts.set(suffix, (counts.get(suffix) ?? 0) + 1);
      }
    }
    const repeated = [...counts].filter(([, count]) => count >= 3).map(([suffix]) => suffix).sort((a, b) => b.length - a.length);
    if (repeated.length) chrome.set(host, repeated);
  }
  return chrome;
}

function normalizedTitle(title: string): string {
  return title.toLocaleLowerCase().replace(/\s+/g, " ").trim();
}

/* Relevance ---------------------------------------------------------------- */

const STOPWORDS = new Set(["the", "and", "for", "with", "from", "into", "about", "your", "this", "that", "work", "project", "projects", "page", "site", "app", "new"]);

/** Distinctive words of a name: four letters or more, or any CJK run of two or more characters. */
export function keywords(text: string): string[] {
  return [...new Set(text.toLocaleLowerCase().split(/[^\p{L}\p{N}]+/u)
    .filter((word) => (/[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]/.test(word) ? word.length >= 2 : word.length >= 4) && !STOPWORDS.has(word)))];
}

/** URL without query string or fragment, which can carry tokens or private state. */
export function displayUrl(url: string): string {
  try {
    const parsed = new URL(url);
    return `${parsed.hostname.replace(/^www\./, "")}${parsed.pathname === "/" ? "" : parsed.pathname}`;
  } catch {
    return url.split(/[?#]/, 1)[0];
  }
}

/**
 * A screen summary belongs to a thread only when it overlaps the thread's evidence
 * in time and app, and its text names the thread or one of its files. A browser
 * open at the same time is not enough: one browser holds many unrelated tasks.
 */
function relatedSegment(segment: ScreenSegment, events: ActivityEvent[], names: string[]): boolean {
  const text = [segment.title, segment.summary, ...segment.artifacts, ...segment.actions].join(" ").toLocaleLowerCase();
  return names.some((name) => text.includes(name)) && overlaps(segment, events);
}

/** Time-and-app overlap with the thread's evidence. */
function overlaps(segment: ScreenSegment, events: ActivityEvent[]): boolean {
  const from = (segment.startedAt - 120) * 1000;
  const to = (segment.endedAt + 120) * 1000;
  const apps = new Set(segment.apps.map((app) => app.trim().toLocaleLowerCase()));
  return events.some((event) => {
    if (apps.size && !apps.has(event.appName.trim().toLocaleLowerCase())) return false;
    const at = Date.parse(event.startedAt);
    const end = at + Math.max(0, event.durationSeconds) * 1000;
    return end >= from && at <= to;
  });
}

/** What the recap must leave out, mirroring the native modified-file policy used for chat. */
export interface RecapPolicy {
  excludedApps?: string[];
  excludedDomains?: string[];
  /** Workspace-scan changes are dropped while capture is paused or off. */
  includeWorkspaceChanges?: boolean;
}

function excludedBy(policy: RecapPolicy, text: string): boolean {
  const lowered = text.toLocaleLowerCase();
  return [...(policy.excludedApps ?? []), ...(policy.excludedDomains ?? [])]
    .map((name) => name.trim().toLocaleLowerCase())
    .some((name) => name.length >= 2 && lowered.includes(name));
}

/** How many of each the recap keeps for Now, which shows a few and expands in place. */
const RECAP_LIMITS = { files: 20, pages: 15, emails: 8, searches: 8 };
/** How many of each a brief lists, so it stays short enough to paste. */
const BRIEF_LIMITS = { files: 6, pages: 5, emails: 4, searches: 4 };

export function buildRecap(thread: WorkThread, segments: ScreenSegment[] = [], policy: RecapPolicy = {}): WorkRecap {
  const events = thread.events.filter((event) => !(policy.excludedApps ?? []).some((app) => app.trim().toLocaleLowerCase() === event.appName.trim().toLocaleLowerCase()));
  const files = new Map<string, RecapFile>();
  const includeChanges = policy.includeWorkspaceChanges ?? true;
  for (const event of events) {
    const saved = editorFilePath(event);
    if (saved && excludedBy(policy, saved)) continue;
    if (saved) {
      const key = saved.toLocaleLowerCase();
      const existing = files.get(key);
      if (existing) {
        existing.saves += 1;
        if (existing.kind === "changed") existing.kind = "saved";
      } else {
        files.set(key, { path: shortPath(saved), name: fileName(saved), lastAt: event.startedAt, saves: 1, kind: "saved" });
      }
    }
    for (const changed of includeChanges ? event.modifiedFiles ?? [] : []) {
      if (excludedBy(policy, changed)) continue;
      const key = changed.toLocaleLowerCase();
      if (!files.has(key)) files.set(key, { path: shortPath(changed), name: fileName(changed), lastAt: event.startedAt, saves: 0, kind: "changed" });
    }
  }

  const titlesByHost = new Map<string, Set<string>>();
  for (const event of events) {
    const url = reopenableWebUrl(event.url);
    if (!url) continue;
    const domain = domainFromUrl(url) ?? displayUrl(url);
    titlesByHost.set(domain, (titlesByHost.get(domain) ?? new Set()).add(eventTitle(event)));
  }
  const chrome = siteChrome(titlesByHost);

  const pages = new Map<string, RecapPage>();
  const emails = new Map<string, RecapPage>();
  const searches = new Map<string, RecapSearch>();
  for (const event of events) {
    const query = event.searchQuery?.trim();
    if (query && !searches.has(query.toLocaleLowerCase())) searches.set(query.toLocaleLowerCase(), { query, lastAt: event.startedAt });
    const url = reopenableWebUrl(event.url);
    if (!url) continue;
    const domain = domainFromUrl(url) ?? displayUrl(url);
    if (SEARCH_HOSTS.test(domain) && query) continue;
    if ((policy.excludedDomains ?? []).some((excluded) => domain === excluded || domain.endsWith(`.${excluded}`))) continue;
    const title = cleanTitle(eventTitle(event), chrome.get(domain));
    if (NAVIGATION_TITLE.test(title) || CALENDAR_HOST.test(domain)) continue;
    const isEmail = MAIL_HOST.test(domain);
    const target = isEmail ? emails : pages;
    const key = isEmail ? normalizedTitle(title) : displayUrl(url).toLocaleLowerCase();
    // The same document reached through two links is one page.
    if (target.has(key) || [...target.values()].some((page) => normalizedTitle(page.title) === normalizedTitle(title))) continue;
    target.set(key, { title, url, domain, appName: event.appName, lastAt: event.startedAt });
  }

  const apps = [...new Set(events.map((event) => event.appName.trim()).filter((name) => name && !/^(unknown|memoprism)$/i.test(name)))];
  const names = [
    ...keywords(thread.title),
    ...[...files.values()].map((file) => file.name.toLocaleLowerCase()).filter((name) => name.length >= 4),
  ];
  const screen = segments
    .filter((segment) => relatedSegment(segment, events, names))
    .sort((a, b) => b.endedAt - a.endedAt)
    .slice(0, 2);

  return {
    thread,
    lastActiveAt: thread.lastActiveAt,
    apps,
    files: [...files.values()].slice(0, RECAP_LIMITS.files),
    pages: [...pages.values()].slice(0, RECAP_LIMITS.pages),
    emails: [...emails.values()].slice(0, RECAP_LIMITS.emails),
    searches: [...searches.values()].slice(0, RECAP_LIMITS.searches),
    screen,
  };
}

/** True when there is nothing specific to show beyond the thread's name. */
export function recapIsThin(recap: WorkRecap): boolean {
  return !recap.files.length && !recap.pages.length && !recap.emails.length && !recap.searches.length && !recap.screen.length;
}

/** Calendar days since the last activity; undefined for a same-day return. */
export function awayGap(lastActiveAt: string | undefined, now: Date): { days: number; label: string } | undefined {
  if (!lastActiveAt) return undefined;
  const last = new Date(lastActiveAt);
  const startOf = (date: Date) => new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  const days = Math.round((startOf(now) - startOf(last)) / 86_400_000);
  if (days < 1) return undefined;
  return { days, label: days === 1 ? "yesterday" : `${days} days ago` };
}

/* What relates to a thread ------------------------------------------------ */

function mentions(text: string | undefined, thread: WorkThread): boolean {
  if (!text) return false;
  const haystack = text.toLocaleLowerCase();
  const title = thread.title.trim().toLocaleLowerCase();
  const needle = haystack.trim();
  return title.length >= 3 && (haystack.includes(title) || (needle.length >= 4 && title.includes(needle)));
}

function isActiveThread(state: WorkState | undefined, thread: WorkThread): boolean {
  const active = state?.activeThread?.trim().toLocaleLowerCase();
  return Boolean(active) && (active === thread.id.toLocaleLowerCase() || active === thread.title.trim().toLocaleLowerCase());
}

/** The goal the user confirmed for this thread, never a guess or a goal from other work. */
export function goalForThread(state: WorkState | undefined, thread: WorkThread): Goal | undefined {
  if (!state) return undefined;
  const matching = state.goals.find((goal) => goal.status === "confirmed" && (mentions(goal.topic, thread) || mentions(goal.title, thread)));
  if (matching) return matching;
  return state.goal?.status === "confirmed" && (isActiveThread(state, thread) || mentions(state.goal.topic, thread) || mentions(state.goal.title, thread))
    ? state.goal
    : undefined;
}

/** Pending items that belong to this thread. That a usual routine wasn't seen to the end is a guess, not pending work. */
export function unresolvedForThread(state: WorkState | undefined, thread: WorkThread): UnresolvedItem[] {
  if (!state) return [];
  const known = state.unresolved.filter((item) => item.kind !== "workflow_in_progress");
  if (isActiveThread(state, thread)) return known;
  return known.filter((item) => mentions(item.title, thread) || mentions(item.detail, thread));
}

/* Context brief ------------------------------------------------------------ */

export interface BriefSections {
  objective: boolean;
  notes: boolean;
  files: boolean;
  pages: boolean;
  emails: boolean;
  searches: boolean;
  screen: boolean;
  open: boolean;
}

export const ALL_BRIEF_SECTIONS: BriefSections = {
  objective: true, notes: true, files: true, pages: true, emails: true, searches: true, screen: true, open: true,
};

/** What a new brief starts with: email subjects are personal, so the user opts in. */
export const DEFAULT_BRIEF_SECTIONS: BriefSections = { ...ALL_BRIEF_SECTIONS, emails: false };

export interface BriefInput {
  recap: WorkRecap;
  goal?: Goal;
  profile?: ProfileData;
  unresolved?: UnresolvedItem[];
  sections?: BriefSections;
  generatedAt?: Date;
}

const dateTime = (value: string | number | Date) => new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" }).format(new Date(value));

/**
 * Memory the user wrote or confirmed about this thread: the matching project's
 * description, and their own notes that name the project. Unrelated notes stay
 * out, since a brief is meant to be pasted into a cloud assistant.
 */
export function confirmedNotes(profile: ProfileData | undefined, threadTitle: string): string[] {
  if (!profile) return [];
  const title = threadTitle.trim().toLocaleLowerCase();
  const names = new Set([title]);
  for (const item of profile.sections.find((section) => section.id === "projects")?.items ?? []) {
    if (item.label.trim().toLocaleLowerCase() === title) item.aliases?.forEach((alias) => names.add(alias.trim().toLocaleLowerCase()));
  }
  const named = (text?: string) => Boolean(text) && [...names].some((name) => name.length >= 3 && text!.toLocaleLowerCase().includes(name));
  const notes: string[] = [];
  for (const section of profile.sections) {
    for (const item of section.items) {
      const label = item.label.trim();
      const describe = item.description?.trim();
      if (section.id === "projects") {
        const isProject = names.has(label.toLocaleLowerCase()) || item.aliases?.some((alias) => names.has(alias.toLocaleLowerCase()));
        if (isProject && describe && !/^renamed from/i.test(describe)) notes.push(describe);
      } else if (item.provenance === "user" && (named(label) || named(describe))) {
        notes.push(describe ? `${label}: ${describe}` : label);
      }
    }
  }
  return [...new Set(notes)].slice(0, 8);
}

/**
 * A plain-language brief for pasting into a new AI session. Like the brief Memoprism
 * builds from project memory, a line the user stated starts with a fixed tag
 * ("[confirmed] "), so text cannot change whose statement a line is. Guesses at
 * a goal or at what is pending stay out.
 */
export function buildBrief({ recap, goal, profile, unresolved = [], sections = DEFAULT_BRIEF_SECTIONS, generatedAt = new Date() }: BriefInput): string {
  const lines: string[] = [];
  const push = (heading: string, items: string[]) => {
    if (!items.length) return;
    lines.push("", `## ${heading}`, ...items.map((item) => `- ${item}`));
  };

  lines.push(`# Context: ${recap.thread.title}`);
  lines.push("", `Prepared by Memoprism from activity on my Mac, ${dateTime(generatedAt)}. Unmarked lines were observed; lines starting [confirmed] came from me.`);

  if (sections.objective && goal?.status === "confirmed") push("Objective", [`[confirmed] ${goal.title}`]);
  if (sections.notes) push("What I've told Memoprism", confirmedNotes(profile, recap.thread.title).map((note) => `[confirmed] ${note}`));

  const work: string[] = [];
  if (sections.files) {
    for (const file of recap.files.slice(0, BRIEF_LIMITS.files)) {
      work.push(file.kind === "saved"
        ? `Edited ${file.path}${file.saves > 1 ? ` (saved ${file.saves}×)` : ""}, last ${dateTime(file.lastAt)}`
        : `Uncommitted change in ${file.path}`);
    }
  }
  if (sections.pages) {
    for (const page of recap.pages.slice(0, BRIEF_LIMITS.pages)) work.push(`Read "${page.title}" (${displayUrl(page.url)})`);
  }
  if (sections.emails) {
    for (const email of recap.emails.slice(0, BRIEF_LIMITS.emails)) work.push(`Read the email "${email.title}"`);
  }
  if (sections.searches) {
    for (const search of recap.searches.slice(0, BRIEF_LIMITS.searches)) work.push(`Searched for "${search.query}"`);
  }
  if (work.length) {
    const when = recap.lastActiveAt ? ` (last active ${dateTime(recap.lastActiveAt)})` : "";
    push(`Recent work${when}`, work);
  }

  if (sections.screen && recap.screen.length) {
    push("What was on screen (summarized on-device, may be imprecise)", recap.screen.map((segment) => `${segment.title}: ${segment.summary}`));
  }
  if (sections.open && unresolved.length) {
    push("Pending work", unresolved.map((item) => `${item.title}${item.detail ? `: ${item.detail}` : ""}`));
  }
  if (!work.length && !(sections.screen && recap.screen.length)) {
    lines.push("", "Memoprism has little detailed activity for this project yet, so I'll fill in the specifics.");
  }

  lines.push("", "Ask me before assuming goals, decisions or plans that aren't listed here.");
  return lines.join("\n");
}
