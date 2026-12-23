/**
 * Build-time only: derives the Firefox manifest from `public/manifest.json`,
 * which stays the single source of truth for Chrome, Brave and Edge.
 */

/** Fixed add-on ID; the Mac app's Firefox host manifest allows exactly this. */
export const FIREFOX_EXTENSION_ID = "companion@memoprism-extension";

/**
 * Firefox ESR 140: covers MV3 module background scripts (112), `storage.session`
 * (115), `options_page` (126), host permissions in the install prompt (127)
 * and `data_collection_permissions` (140).
 */
export const FIREFOX_MIN_VERSION = "140.0";

type Manifest = Record<string, unknown> & {
  background?: { service_worker?: string; type?: string; scripts?: string[] };
};

export function firefoxManifest(chromium: Manifest): Manifest {
  const { minimum_chrome_version: _chromeOnly, background, ...rest } = chromium;
  if (!background?.service_worker) {
    throw new Error("The Chromium manifest must declare background.service_worker.");
  }
  return {
    ...rest,
    // Firefox has no extension service workers; it runs the same bundle as an
    // event page. `type: "module"` keeps its shared-chunk imports working.
    background: {
      scripts: [background.service_worker],
      ...(background.type ? { type: background.type } : {})
    },
    browser_specific_settings: {
      gecko: {
        id: FIREFOX_EXTENSION_ID,
        strict_min_version: FIREFOX_MIN_VERSION,
        // Activity goes only to the user's own Memoprism app on this Mac, never to
        // the developer or a third party.
        data_collection_permissions: { required: ["none"] }
      }
    }
  };
}
