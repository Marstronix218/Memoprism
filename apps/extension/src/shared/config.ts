import { detectBrowser, profileMismatch } from "./browser";
import type { ExtensionConfig } from "./types";

export const DEFAULT_ENDPOINT = "http://127.0.0.1:48321";

export const DEFAULT_CONFIG: ExtensionConfig = {
  collectionEnabled: false,
  browserProfileId: "",
  transport: "native",
  endpoint: DEFAULT_ENDPOINT,
  pairingToken: "",
  excludedDomains: [],
  desktopExcludedDomains: [],
  desktopCollectionAllowed: true
};

export function normalizeDomain(value: string): string | null {
  let candidate = value.trim().toLowerCase();
  if (!candidate) return null;
  if (candidate.startsWith("*.")) candidate = candidate.slice(2);
  // Desktop policy stores IPv6 addresses without URL brackets.
  if (!candidate.includes("://") && !candidate.startsWith("[") && candidate.split(":").length > 2) {
    candidate = `[${candidate}]`;
  }
  try {
    const url = new URL(candidate.includes("://") ? candidate : `https://${candidate}`);
    if (url.protocol !== "http:" && url.protocol !== "https:") return null;
    const hostname = url.hostname.toLowerCase().replace(/\.+$/, "").replace(/^\[|\]$/g, "").replace(/^www\./, "");
    return hostname || null;
  } catch {
    return null;
  }
}

export function normalizeDomains(values: Iterable<string>): string[] {
  return [
    ...new Set(
      [...values]
        .map(normalizeDomain)
        .filter((domain): domain is string => domain !== null)
    )
  ].sort();
}

/** The extension's own exclusions plus the Mac app's. */
export function effectiveExcludedDomains(config: ExtensionConfig): string[] {
  return normalizeDomains([
    ...config.excludedDomains,
    ...config.desktopExcludedDomains
  ]);
}

/**
 * Tracking needs the user's switch, a profile bound in this browser, and the
 * Mac app's consent. A binding saved before browser checks existed (a Chrome
 * ID inside Brave, say) stops tracking until it is corrected.
 */
export function effectiveCollectionEnabled(config: ExtensionConfig): boolean {
  return (
    config.collectionEnabled &&
    config.desktopCollectionAllowed &&
    Boolean(config.browserProfileId) &&
    profileMismatch(config.browserProfileId, detectBrowser()) === null
  );
}

export function isExcludedUrl(url: string, excludedDomains: string[]): boolean {
  try {
    const hostname = normalizeDomain(url);
    if (!hostname) return true;
    return excludedDomains.some(
      (domain) => {
        const normalized = normalizeDomain(domain);
        return normalized !== null && (hostname === normalized || hostname.endsWith(`.${normalized}`));
      }
    );
  } catch {
    return true;
  }
}

export function normalizeLoopbackEndpoint(value: string): string {
  const url = new URL(value.trim());
  const loopbackHosts = new Set(["127.0.0.1", "localhost", "[::1]"]);
  if (url.protocol !== "http:" || !loopbackHosts.has(url.hostname)) {
    throw new Error("The app address must be an http:// loopback address.");
  }

  url.username = "";
  url.password = "";
  url.hash = "";
  url.search = "";
  return url.toString().replace(/\/$/, "");
}
