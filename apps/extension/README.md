# Memoprism Companion

Manifest V3 extension for accurate active-tab timing in Google Chrome, Brave,
Microsoft Edge and Firefox. It observes only the browser's
tab metadata APIs and sends URL, title, focus timestamps, and duration to the
paired Memoprism app on the same computer.

This companion is a **parked experiment**. See the [product decision and
criteria for resuming work](../../memoprism_prd.md#46-optional-post-mvp-chrome-extension).
The baseline
desktop MVP does not require it for onboarding, Chrome history import, or
foreground app/window collection. Use this guide only for extension development
and compatibility evaluation.

## Screenshot

![Memoprism Chrome companion settings for Native Messaging pairing](../../docs/screenshots/chrome-companion-settings.jpg)

## Prerequisites

The companion is useful only with the native Memoprism desktop app running on the
same Mac. Complete desktop onboarding first, approve the Chrome profile you want
to pair, and leave the app open while configuring the extension. If you have not
downloaded and installed Memoprism yet, follow
[Install the app](../../README.md#install-the-app) first.

## Build, load, and pair

If you installed Memoprism from a bundle but do not have the repository locally,
download it before building the unpacked extension:

```sh
git clone https://github.com/Marstronix218/Memoprism.git
cd Memoprism
```

From the `Memoprism` repository root:

```sh
npm install
npm run build --workspace @memoprism/chrome-extension
```

When using `npm run dev:desktop`, build the Native Messaging helper as well:

```sh
cargo build \
  --manifest-path apps/desktop/src-tauri/Cargo.toml \
  --bin memoprism-native-host
```

Then, in each browser you want Memoprism to observe (Chrome, Brave or Edge):

1. Open `chrome://extensions` (`brave://extensions` in Brave,
   `edge://extensions` in Edge).
2. Enable **Developer mode**, choose **Load unpacked**, and select
   `apps/extension/dist`.
3. Copy the 32-character ID shown on the Memoprism extension card.
4. In the desktop app, open **Settings → Chrome companion pairing**, paste the
   extension ID, and choose **Register native host**.
   Memoprism registers the host in Chrome, and in Brave and Edge when they are
   installed. An unpacked extension loaded from the same `dist` folder has the
   same ID in all three, so one registration covers them. If you install
   Brave or Edge later, register again.
5. Restart the browser.
6. In desktop **Settings**, copy the **Pairing token** and the ID shown under
   the approved entry in **Browser profiles**.
7. Open the extension's **Details → Extension options** page. Select **Native
   Messaging (recommended)**, paste the token into **Pairing token**, paste the
   desktop profile ID into **Approved browser profile ID**, and choose **Save
   and verify**. The ID must belong to the browser the extension runs in:
   Chrome IDs look like `Default`, Brave's like `brave:Default` and Edge's like
   `edge:Default`. The extension refuses an ID from another browser.
8. Confirm the result says **Connected. Settings saved.**

The desktop app must remain running for connection tests and live event
delivery. Repeat the load and pairing steps inside each browser profile you
want Memoprism to observe; registration can be reused when the browser shows the same
extension ID. The alpha Native Messaging manifest authorizes one extension ID
at a time, and the Mac app accepts only the first ID that pairs. Load the same
unpacked `dist` folder in Chrome, Brave and Edge so all three share that ID; a
store-installed copy has a different ID per store and is not supported yet.

While an extension reports, the Mac app stops timing that browser as a
foreground app. This is per browser, not per profile: with two Chrome profiles
selected and the extension in only one, time in the other profile's windows is
not counted while the extension is active. Install the extension in every
selected profile of that browser.
Do not share the pairing token in screenshots, logs, issues, or source control.

## Firefox

Firefox uses its own build of the same code. From `apps/extension` (or with
`--workspace @memoprism/chrome-extension` from the repository root):

```sh
npm run build:firefox
```

This writes `apps/extension/dist-firefox/`. Its manifest is generated from
`public/manifest.json` during the build: the service worker becomes a module
background script (Firefox runs it as an event page), `minimum_chrome_version`
is dropped, and `browser_specific_settings.gecko` fixes the add-on ID to
`companion@memoprism-extension` with a minimum of Firefox 140 (ESR).

1. In the desktop app, open **Settings → Chrome companion pairing** and choose
   **Register native host** with Firefox installed. Memoprism then also writes
   `~/Library/Application Support/Mozilla/NativeMessagingHosts/com.memoprism.companion.json`,
   which allows only `companion@memoprism-extension`. Because that ID is fixed,
   there is no extension ID to copy in Firefox. If you install Firefox later,
   register again.
2. Open `about:debugging#/runtime/this-firefox`, choose **Load Temporary
   Add-on…**, and select `apps/extension/dist-firefox/manifest.json`.
3. Pair as in steps 6–8 above, using the ID of an approved Firefox profile.
   Firefox profile IDs look like `firefox:abcd1234.default-release`. Firefox
   refuses Chrome, Brave and Edge IDs, and those browsers refuse `firefox:` IDs.

A temporary add-on is removed when Firefox quits; load it again after each
restart. A permanent install needs a Mozilla-signed build, for example from
an unlisted submission on addons.mozilla.org (`web-ext sign`). Firefox
Developer Edition and Nightly can instead run unsigned add-ons after setting
`xpinstall.signatures.required` to `false`.

Private windows are not observed: the manifest sets `incognito` to
`not_allowed`, so Firefox does not offer **Run in Private Windows**, and the
extension ignores private tabs regardless.

Firefox treats Manifest V3 host permissions as revocable by the user. Native
Messaging needs none of them. The development HTTP fallback does: if it
cannot reach the loopback address, open `about:addons` → Memoprism Companion →
**Permissions** and allow access to `127.0.0.1`, `localhost` and `[::1]`.

To check the build with Mozilla's linter:

```sh
npx web-ext lint --source-dir dist-firefox
```

## Use the extension

Select the Memoprism toolbar icon to open the popup. It shows:

- whether collection is on or paused;
- whether the desktop app is connected;
- the title and domain of the page currently being timed; and
- how many completed events are waiting for delivery.

Choose **Pause collection** before browsing something you do not want recorded,
then **Resume collection** when you are ready. Collection also stops when the browser
loses focus, the active page changes to an excluded or unsupported URL, or the
desktop app pauses collection.

Choose **Settings** in the popup to reopen extension options. Under **Excluded
websites**, enter one domain per line and choose **Save and verify**. A rule such
as `example.com` also excludes its subdomains. When the active page begins
matching a saved exclusion, timing stops immediately and the event is not
queued. Desktop exclusions and extension exclusions are configured separately.

## Confirm it is working

1. Keep the desktop app running with collection active.
2. Open a normal HTTP or HTTPS page in Chrome and keep Chrome focused.
3. Open the extension popup and confirm it shows **Collection is on**, a
   connected status, and the current page.
4. Switch tabs or applications to complete the timed event.
5. In the desktop app, open **Activity** and look for a row whose source is
   `chrome`.

Incognito pages are not collected. Chrome internal pages, extension pages,
invalid URLs, and non-HTTP(S) URLs are also ignored.

## Troubleshooting

- **Native host not found or disconnected:** rebuild the native helper if
  necessary, register the current extension ID again in desktop Settings, and
  restart Chrome.
- **Authentication or pairing error:** copy the current desktop pairing token
  again and verify that the approved Chrome profile ID matches the profile in
  which the extension is loaded.
- **Connected but no page is shown:** focus a normal HTTP(S) tab, confirm
  collection is on in both apps, and check the extension exclusion list.
- **The extension ID changed:** re-register the new 32-character ID in the
  desktop app. Chrome may assign a different ID when an unpacked extension is
  installed again.
- **The desktop app is unavailable:** live timing cannot be delivered, but
  Memoprism can still use imported Chrome history after the desktop app starts.

For manual host registration and the local HTTP development fallback, see
[Chrome extension setup](../../docs/alpha-setup.md#optional-chrome-extension-setup).

## Native Messaging contract

Production communication uses Native Messaging host `com.memoprism.companion`.
Chromium host manifests list the unpacked extension's origin under
`allowed_origins`; the Firefox host manifest lists `companion@memoprism-extension`
under `allowed_extensions`. The browser provides the four-byte length framing;
the JSON request body is:

```json
{
  "protocolVersion": 1,
  "requestId": "<UUID>",
  "extensionId": "<runtime extension ID; companion@memoprism-extension in Firefox>",
  "pairingToken": "<local pairing token>",
  "sentAt": "2026-01-01T10:00:30.000Z",
  "type": "status | events",
  "browserProfileId": "<approved profile ID, optional>",
  "browser": "chrome | brave | edge | firefox",
  "payload": {}
}
```

The host replies with one framed JSON response:

```json
{
  "protocolVersion": 1,
  "requestId": "<same UUID>",
  "ok": true,
  "acceptedEventIds": ["<event UUID>"]
}
```

For an error, `ok` is false with `errorCode` (`authentication`, `protocol`,
`unavailable`, or `internal`) and a safe user-facing `message`. An events response
may omit `acceptedEventIds` to acknowledge the complete batch, or include the
complete set of submitted IDs. `authentication` failures put the extension into
an explicit pairing-error state.

The Mac app records each event under the browser of its profile ID (so a
`brave:Default` event appears as Brave Browser activity and a
`firefox:<profile folder>` event as Firefox activity). In Firefox the Mac app
accepts only requests whose `extensionId` is `companion@memoprism-extension` and
whose `browser` is `firefox`. A batch whose
`browser` field names a different browser than its selected profile's is
refused with a `protocol` error saying so (a missing field counts as `chrome`,
which builds before multi-browser support always sent). The extension also
stops tracking while its saved profile belongs to another browser.

For two minutes after the extension last reported, the Mac app stops timing
that browser as a foreground app, so its time is not counted twice. A report
counts only when it comes from a selected profile in the profile's own browser:
a status request carrying both `browser` and `browserProfileId`, or an accepted
event. Other browsers are still timed.

The `events` payload is:

```json
{
  "protocolVersion": 1,
  "source": "chrome_extension",
  "extensionId": "<runtime extension ID>",
  "sentAt": "2026-01-01T10:00:30.000Z",
  "events": [
    {
      "id": "<UUID>",
      "kind": "browser_focus",
      "source": "chrome_extension",
      "browser": "chrome | brave | edge | firefox",
      "browserProfileId": "<approved profile ID from Memoprism Settings>",
      "url": "https://example.com/page",
      "title": "Example",
      "startedAt": "2026-01-01T10:00:00.000Z",
      "endedAt": "2026-01-01T10:00:30.000Z",
      "durationMs": 30000,
      "incognito": false
    }
  ]
}
```

Completed events are held only in background memory (the service worker in
Chromium, the event page in Firefox) long enough for one
delivery attempt. Failed deliveries are discarded rather than persisted or
retried, preventing stale activity from being resent after a pause or local data
deletion. Active sessions use `chrome.storage.session` and are checkpointed
approximately every 30 seconds.

### Development HTTP fallback

Settings can explicitly select local HTTP for development. Only
`http://127.0.0.1`, `http://localhost`, or `http://[::1]` are accepted. Requests
use `Authorization: Bearer <pairing-token>`, `X-Memoprism-Protocol: 1`,
`X-Memoprism-Browser-Profile: <approved profile ID>` when one is set, and the
same status/events shapes at `GET /v1/extension/status` and
`POST /v1/extension/events`. HTTP is not the production default.

## Privacy behavior

- There are no content scripts.
- Only active-tab `url` and `title` metadata are read.
- Incognito access is disabled by the manifest.
- Non-HTTP(S), excluded, paused, unfocused, and invalid URLs are never collected.
- Completed events are never persisted by the extension.
- Collection ends as soon as the browser loses focus, the active page changes, the
  extension is paused, or a matching domain exclusion is saved.
- The pairing token is stored only in the browser's local extension storage and sent
  only through Native Messaging (or the explicitly selected loopback fallback).

## Verification

```sh
npm run typecheck
npm test
npm run build
npm run build:firefox
```
