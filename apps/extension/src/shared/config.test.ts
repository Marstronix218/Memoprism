import { describe, expect, it } from "vitest";
import {
  DEFAULT_CONFIG,
  effectiveCollectionEnabled,
  isExcludedUrl,
  normalizeDomain,
  normalizeDomains,
  normalizeLoopbackEndpoint
} from "./config";

describe("domain exclusions", () => {
  it("starts disabled and unbound until the user approves a profile", () => {
    expect(DEFAULT_CONFIG.collectionEnabled).toBe(false);
    expect(DEFAULT_CONFIG.browserProfileId).toBe("");
  });

  it("stops tracking while bound to another browser's profile", () => {
    // Test runs outside Brave and Edge, so this is Chrome.
    const on = { ...DEFAULT_CONFIG, collectionEnabled: true };
    expect(effectiveCollectionEnabled({ ...on, browserProfileId: "Default" })).toBe(true);
    expect(effectiveCollectionEnabled({ ...on, browserProfileId: "brave:Default" })).toBe(false);
  });

  it("normalizes, deduplicates, and sorts domains", () => {
    expect(
      normalizeDomains([" Example.com ", "https://private.example/path", "example.com"])
    ).toEqual(["example.com", "private.example"]);
  });

  it("round trips desktop hosts including IPv6, IDN and www", () => {
    for (const [input, host] of [
      ["::1", "::1"], ["http://[::1]:8080/", "::1"],
      ["2001:db8::1", "2001:db8::1"], ["https://WWW.Example.com.:443/path", "example.com"],
      ["bücher.de", "xn--bcher-kva.de"], ["*.example.com", "example.com"],
      ["https://example.com@other.com/", "other.com"]
    ] as const) {
      expect(normalizeDomain(input)).toBe(host);
      expect(normalizeDomain(host)).toBe(host);
    }
    expect(isExcludedUrl("http://[::1]:8080/", normalizeDomains(["::1"]))).toBe(true);
    expect(isExcludedUrl("http://[::2]/", ["::1"])).toBe(false);
    expect(isExcludedUrl("https://example.com", ["www.example.com"])).toBe(true);
    expect(isExcludedUrl("https://notexample.com", ["www.example.com"])).toBe(false);
    expect(normalizeDomain("ftp://example.com")).toBeNull();
    expect(isExcludedUrl("file:///private/path", [])).toBe(true);
  });

  it("matches only exact hosts and subdomains", () => {
    expect(isExcludedUrl("https://docs.example.com/a", ["example.com"])).toBe(true);
    expect(isExcludedUrl("https://example.com/a", ["example.com"])).toBe(true);
    expect(isExcludedUrl("https://notexample.com/a", ["example.com"])).toBe(false);
  });
});

describe("loopback endpoint validation", () => {
  it("accepts supported loopback addresses", () => {
    expect(normalizeLoopbackEndpoint("http://127.0.0.1:48321/")).toBe(
      "http://127.0.0.1:48321"
    );
    expect(normalizeLoopbackEndpoint("http://localhost:48321")).toBe(
      "http://localhost:48321"
    );
  });

  it("rejects remote and encrypted endpoints", () => {
    expect(() => normalizeLoopbackEndpoint("https://127.0.0.1:48321")).toThrow();
    expect(() => normalizeLoopbackEndpoint("http://example.com:48321")).toThrow();
  });
});
