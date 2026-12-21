/** Browsers the companion runs in. */
export type BrowserKey = "chrome" | "brave" | "edge";

export const BROWSER_NAMES: Record<BrowserKey, string> = {
  chrome: "Google Chrome",
  brave: "Brave Browser",
  edge: "Microsoft Edge"
};

/** Prefixes the Mac app gives profile IDs of browsers other than Chrome. */
const DESKTOP_PROFILE_NAMES: Record<string, string> = {
  ...BROWSER_NAMES,
  arc: "Arc",
  vivaldi: "Vivaldi",
  chromium: "Chromium"
};

interface NavigatorLike {
  userAgent?: string;
  userAgentData?: { brands?: { brand: string }[] };
  brave?: unknown;
}

/**
 * The browser this extension is running in. Brave reports Chrome's user agent
 * but exposes `navigator.brave`; Edge names itself in the client-hint brands
 * and with `Edg/` in the user agent.
 */
export function detectBrowser(
  nav: NavigatorLike = globalThis.navigator as NavigatorLike
): BrowserKey {
  if (!nav) return "chrome";
  const brands = nav.userAgentData?.brands?.map((entry) => entry.brand) ?? [];
  if (nav.brave !== undefined || brands.includes("Brave")) return "brave";
  if (brands.includes("Microsoft Edge") || / Edg\//.test(nav.userAgent ?? "")) {
    return "edge";
  }
  return "chrome";
}

/**
 * Which browser a Knov profile ID belongs to: `brave:Default` is Brave's,
 * a bare `Default` is Chrome's, and so is any unknown prefix, as in the Mac app.
 */
export function profileBrowser(profileId: string): string {
  const separator = profileId.indexOf(":");
  if (separator < 0) return "chrome";
  const prefix = profileId.slice(0, separator);
  return prefix !== "chrome" && Object.hasOwn(DESKTOP_PROFILE_NAMES, prefix) ? prefix : "chrome";
}

/** Why `profileId` cannot be used in `browser`, or null when it can. */
export function profileMismatch(profileId: string, browser: BrowserKey): string | null {
  const owner = profileBrowser(profileId.trim());
  if (!profileId.trim() || owner === browser) return null;
  const ownerName = DESKTOP_PROFILE_NAMES[owner] ?? owner;
  return `"${profileId.trim()}" belongs to ${ownerName}, but this extension is running in ${BROWSER_NAMES[browser]}. Copy the ID of a ${BROWSER_NAMES[browser]} profile from Knov Settings.`;
}
