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
   below. If you set up updates, then approve the waiting `update` job.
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

The workflow signs in a second job, `update`, on a fresh Mac that installs nothing
from npm but the Tauri CLI and runs no install scripts. The build job, which runs
code from every dependency, never gets the key. It stops if it can see it.

### Set up the key

1. In the repository's **Settings → Environments**, create `updater-signing`.
2. Turn on **Required reviewers** and add yourself. Leave **Prevent self-review**
   off if you are the only one.
3. Under **Deployment branches and tags**, choose **Selected branches and tags**
   and add `main`.
4. Add the two secrets to that environment, not to the repository:

| Secret | Value |
| --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY` | The contents of `~/.tauri/memoprism-updater.key` |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | The contents of `~/.tauri/memoprism-updater.password` |

This sets them without printing them:

```sh
gh secret set TAURI_SIGNING_PRIVATE_KEY --env updater-signing < ~/.tauri/memoprism-updater.key
gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD --env updater-signing < ~/.tauri/memoprism-updater.password
```

Create the environment before the first run. Otherwise GitHub makes an empty one
without approval.

Back up both files somewhere safe, such as a password manager. **If the key is lost,
nobody who has the app can be updated from within it**: they have to install a
DMG with a new public key by hand. If it leaks, replace it the same way.

With neither secret the `update` job says so and adds nothing. With one of them it
stops. `npm run build:desktop` never needs the key.

### What the update job does

The first job leaves a draft with the DMG, as before. The `update` job then waits
for your approval, which is a good moment to try that DMG. Until you approve or
reject it, the next release build waits too.

Once approved, it downloads the DMG from the draft, compares its SHA-256 with the
one the first job recorded, and takes the app out. With a Developer ID it staples
Apple's ticket to the app. `apps/desktop/scripts/make-update.sh` packs and signs it,
and the job adds three files to the draft: the archive, its `.sig` and
`latest.json`. Keep the release's tag as it is when you publish, because the
download address and the website's check depend on it.

**If the `update` job fails,** the draft is still complete as a DMG release. To try
the update again, open the run and choose **Re-run failed jobs**, then approve it.
Don't choose **Re-run all jobs**: that stops because the draft already exists. The
job only adds to a draft. If you have already published the release, turn it back
into a draft first.

- **To withdraw an update,** turn the release back into a draft or delete its
  `latest.json`. Within about five minutes the website stops offering it. The app
  asks again when someone presses **Update and restart**, so a notice that is
  already on screen no longer installs it either. Only a download that has already
  started goes on. While GitHub can't be reached, the website keeps giving its last
  answer. Apps that already installed it stay on it, since older versions are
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
