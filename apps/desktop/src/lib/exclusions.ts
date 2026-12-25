import type { SettingsData, TimeWindow } from "../types";
import presets from "./exclusionPresets.json";

/**
 * A group of apps and sites to exclude in one step. The app reads the same
 * file for what a new installation starts with.
 */
export interface ExclusionPreset {
  id: string;
  label: string;
  detail: string;
  apps: string[];
  sites: string[];
}

export const EXCLUSION_PRESETS: ExclusionPreset[] = presets;

const lower = (value: string) => value.toLowerCase();

/** Whether everything in the group is excluded. */
export function presetIsOn(preset: ExclusionPreset, settings: Pick<SettingsData, "excludedApps" | "excludedDomains">): boolean {
  const apps = new Set(settings.excludedApps.map(lower));
  const sites = new Set(settings.excludedDomains.map(lower));
  return preset.apps.every((app) => apps.has(lower(app))) && preset.sites.every((site) => sites.has(lower(site)));
}

/** Apps excluded by bundle id are shown by name. */
export function appLabel(app: string): string {
  return app === "com.apple.Passwords" ? "Passwords" : app;
}

/** Display order Monday first; values follow `Date.getDay()` (0 = Sunday). */
export const WEEKDAYS: { value: number; short: string; long: string }[] = [
  { value: 1, short: "Mon", long: "Monday" },
  { value: 2, short: "Tue", long: "Tuesday" },
  { value: 3, short: "Wed", long: "Wednesday" },
  { value: 4, short: "Thu", long: "Thursday" },
  { value: 5, short: "Fri", long: "Friday" },
  { value: 6, short: "Sat", long: "Saturday" },
  { value: 0, short: "Sun", long: "Sunday" },
];

/**
 * The site Memoprism will store for this input, mirroring the app's own rule:
 * the host of a URL or domain, lowercased, punycoded, without a trailing dot
 * or a leading `www.`/`*.`. Null when the input is not an http(s) site.
 */
export function normalizeSiteInput(value: string): string | null {
  let candidate = value.trim().toLowerCase();
  if (!candidate) return null;
  if (candidate.startsWith("*.")) candidate = candidate.slice(2);
  if (!candidate.includes("://") && !candidate.startsWith("[") && candidate.split(":").length > 2) {
    candidate = `[${candidate}]`;
  }
  try {
    const url = new URL(candidate.includes("://") ? candidate : `https://${candidate}`);
    if (url.protocol !== "http:" && url.protocol !== "https:") return null;
    let host = url.hostname.replace(/\.+$/, "");
    if (host.startsWith("[") && host.endsWith("]")) host = host.slice(1, -1);
    host = host.replace(/^www\./, "");
    // Some engines escape a space or symbol in the host instead of refusing it; the app refuses it.
    return host && !host.includes("%") ? host : null;
  } catch {
    return null;
  }
}

export function minutesToTime(minutes: number): string {
  const hours = Math.floor(minutes / 60);
  return `${String(hours).padStart(2, "0")}:${String(minutes % 60).padStart(2, "0")}`;
}

/** "HH:MM" from an `<input type="time">`; null when empty or invalid. */
export function timeToMinutes(value: string): number | null {
  const match = /^(\d{2}):(\d{2})$/.exec(value);
  if (!match) return null;
  const hours = Number(match[1]);
  const minutes = Number(match[2]);
  if (hours > 23 || minutes > 59) return null;
  return hours * 60 + minutes;
}

export function isOvernight(window: Pick<TimeWindow, "startMinute" | "endMinute">): boolean {
  return window.endMinute <= window.startMinute;
}

export function describeDays(days: number[]): string {
  const ordered = WEEKDAYS.filter((day) => days.includes(day.value));
  if (ordered.length === 7) return "Every day";
  const key = ordered.map((day) => day.value).join(",");
  if (key === "1,2,3,4,5") return "Weekdays";
  if (key === "6,0") return "Weekends";
  // Collapse consecutive runs (Monday-first order): Mon–Wed, Fri.
  const runs: string[] = [];
  let start = 0;
  for (let index = 1; index <= ordered.length; index += 1) {
    const previous = WEEKDAYS.indexOf(ordered[index - 1]);
    const current = index < ordered.length ? WEEKDAYS.indexOf(ordered[index]) : -1;
    if (current !== previous + 1) {
      runs.push(index - start >= 3
        ? `${ordered[start].short}–${ordered[index - 1].short}`
        : ordered.slice(start, index).map((day) => day.short).join(", "));
      start = index;
    }
  }
  return runs.join(", ");
}

/** "Weekdays 22:00–07:00 (overnight)". */
export function describeWindow(window: TimeWindow): string {
  const range = `${minutesToTime(window.startMinute)}–${minutesToTime(window.endMinute)}`;
  return `${describeDays(window.days)} ${range}${isOvernight(window) ? " (overnight)" : ""}`;
}

export function sameWindow(left: TimeWindow, right: TimeWindow): boolean {
  return left.startMinute === right.startMinute
    && left.endMinute === right.endMinute
    && [...left.days].sort().join() === [...right.days].sort().join();
}
