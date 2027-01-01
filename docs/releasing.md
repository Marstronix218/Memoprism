# Tester builds

The [Tester build workflow](../.github/workflows/release.yml) builds Memoprism on
an Apple Silicon runner and attaches a DMG to a draft GitHub Release. The guide
for the people who install it is [TESTERS.md](../TESTERS.md).

## Make a build

1. Raise the version for every build after the first. It must match in
   `apps/desktop/src-tauri/tauri.conf.json`, `apps/desktop/src-tauri/Cargo.toml`
   (and its `Cargo.lock` entry) and `apps/desktop/package.json`.
2. In GitHub, open **Actions → Tester build → Run workflow** on `main`. The button
   appears once the workflow is on `main`.
3. Open the draft under **Releases**, download the DMG and go through the checklist
   below.
4. Send testers the DMG yourself, or publish the draft and send the link.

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
