# Tester builds

The [Tester build workflow](../.github/workflows/release.yml) builds Memoprism on
an Apple Silicon runner and attaches a DMG to a draft GitHub Release. With the
[updater secrets](#in-app-updates) set, it also attaches an update for people who
already have the app. **Publishing the draft is what ships that update.** The guide
for the people who install it is [TESTERS.md](../TESTERS.md).

## Make a build

1. Raise the version for every build after the first. It must match in
   `apps/desktop/src-tauri/tauri.conf.json`, `apps/desktop/src-tauri/Cargo.toml`
   (and its `Cargo.lock` entry) and `apps/desktop/package.json`.
2. In GitHub, open **Actions → Tester build → Run workflow** on `main`. The button
   appears once the workflow is on `main`. Under **What's new**, write a sentence
   or two of plain text for the update notice in the app.
3. Open the draft under **Releases**, download the DMG and go through the checklist
   below.
4. Send testers the DMG yourself, or publish the draft and send the link. Publishing
   also offers the version to everyone who has the app, if the draft holds
   `latest.json`.

Only people with write access can see a draft. This repository is public, so
once you publish, anyone can download the DMG. Publishing also creates the
`v<version>` tag.

## Signed or not

The workflow picks the mode from the repository's Actions secrets.

| | No Apple secrets | All six Apple secrets |
| --- | --- | --- |
| Signature | Ad-hoc | Developer ID, notarized by Apple |
| Cost | None | Apple Developer Program membership |
| First launch | macOS blocks the app until the tester clicks **Open Anyway** in System Settings | Opens after the usual download prompt |
| Updates | macOS treats each build as a new app, so testers may have to grant Accessibility again | Permissions carry over |

With only some of the secrets set, the workflow stops.

| Secret | Value |
| --- | --- |
| `APPLE_CERTIFICATE` | The Developer ID Application certificate and key, exported as `.p12` and base64-encoded |
| `APPLE_CERTIFICATE_PASSWORD` | The password chosen for that export |
| `APPLE_SIGNING_IDENTITY` | The full name, such as `Developer ID Application: Name (TEAMID)` |
| `APPLE_ID` | The Apple Account used for notarization |
| `APPLE_PASSWORD` | An app-specific password for that account |
| `APPLE_TEAM_ID` | The team ID |

To prefill the recipient of the feedback report in Settings, set the Actions variable
`MEMOPRISM_FEEDBACK_EMAIL`. The address is readable inside the app.

## In-app updates

Installed apps ask `https://memoprism.com/api/update` for the newest version. The
website looks through this repository's published releases, prereleases included,
and passes on `latest.json` from the one with the highest version that has it. It
caches the answer for about five minutes. Apps ask once a day, so most people see a
new version within a day.

Updates are signed with their own key, separate from Apple's. The app holds the
public half, in `plugins.updater` of `tauri.conf.json`, and refuses anything else.

| Secret | Value |
| --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY` | The contents of `~/.tauri/memoprism-updater.key` |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | The contents of `~/.tauri/memoprism-updater.password` |

Set them without printing them:

```sh
gh secret set TAURI_SIGNING_PRIVATE_KEY < ~/.tauri/memoprism-updater.key
gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD < ~/.tauri/memoprism-updater.password
```

Back up both files somewhere safe, such as a password manager. **If the key is lost,
nobody who has the app can be updated from within it**: they have to install a
DMG with a new public key by hand. If it leaks, replace it the same way.

With neither secret the workflow builds the DMG only and says so. With one of them
it stops. `npm run build:desktop` never needs the key.

With both, the workflow packs the finished app with
`apps/desktop/scripts/make-update.sh`, after Apple has notarized the DMG and the
ticket is stapled to the app too, and attaches three files: the archive, its `.sig`
and `latest.json`. Keep the release's tag as it is when you publish, because the
download address and the website's check depend on it.

- **To withdraw an update,** turn the release back into a draft or delete its
  `latest.json`. Apps that already installed it stay on it, since older versions are
  refused. Publish a higher version to fix them.
- **Ad-hoc signed updates** make macOS ask for Accessibility again, because each
  version counts as a new app. Going from ad-hoc to Developer ID does too, once.
- **Version 0.1.1 and earlier** have no updater. Those testers install the
  next version from its DMG.

## Check it before testers get it

The workflow checks that the DMG holds the app, the `memoprism-mcp` helper, the
model runtime, the permission text and a valid signature. It never opens the
app, so try these on a Mac, best from a macOS account that has never run
Memoprism:

1. Download the DMG with a browser, install it and open it as TESTERS.md says.
2. Finish setup. Allow System Events and Accessibility, and confirm that apps and
   window titles show up in **Activity**.
3. Let the model download finish and ask a question on **Now**.
4. Connect an agent and approve it. The app and its helpers carry the browser's
   quarantine mark, so this is where a blocked helper would show.
5. Quit, reopen, and confirm that the data is still there.
6. If the draft holds an update, install the previous version first, publish, then
   use **Check for updates** in Settings and **Update and restart**. Confirm the new
   version number, your data, recording and a connected agent. The first release
   with the updater has nothing older to update from, so try this with the second.
