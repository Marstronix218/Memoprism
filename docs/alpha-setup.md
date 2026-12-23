# Source beta setup

## Supported environment

The tested target is an Apple Silicon Mac running macOS 26 with Google Chrome
120 or newer. This page is for running Memoprism from source. To install a
packaged build, see the [tester guide](../TESTERS.md).

Install:

- Xcode Command Line Tools (`xcode-select --install` if absent)
- Node.js 22.23.4+ (or 24.22.1+ / 26.12.1+) and npm
- current stable Rust through `rustup`
- Google Chrome
- `sqlite3` for optional local-state diagnostics (included with macOS)

Confirm the local toolchain:

```sh
node --version
npm --version
rustc --version
cargo --version
xcode-select -p
uname -m
```

`uname -m` should print `arm64`.

## Run the desktop app

From the repository root:

```sh
npm install
npm run dev:desktop
```

The first launch creates the SQLite database in the Tauri application-data directory. Collection begins after the user finishes setup. Launch at login is off by default. The wizard guides collection, exclusions, local model download, and connecting an agent.

### macOS Accessibility

The setup wizard can open:

**System Settings → Privacy & Security → Accessibility**

Allow the running Memoprism development process when prompted. Without
Accessibility permission, collection is degraded: the app may identify
foreground applications, but it cannot reliably read active-window titles.
Permission does not give Memoprism a feature for recording keys, screenshots,
clipboard data, or document bodies.

After changing permission, restart the Tauri app if macOS does not apply it to
the active development process.

## Local model and agent setup

Memoprism downloads the pinned Qwen3 4B model on first launch. Memoprism verifies its SHA-256 and launches the bundled local llama.cpp engine. You can continue onboarding without waiting for the model. Follow the [README](../README.md#connect-an-ai-agent) to connect Claude Desktop, Claude Code, Cursor or Codex. No provider credentials are needed.

## Optional Chrome extension setup

This section is an optional compatibility/developer lane for the implemented
post-MVP active-tab experiment. Skip it for baseline MVP setup: desktop
onboarding, Chrome history import, and foreground app/window collection do not
depend on extension installation or pairing.

### 1. Build and load the extension

From the repository root:

```sh
npm run build --workspace @memoprism/chrome-extension
```

In Chrome:

1. Open `chrome://extensions`.
2. Enable **Developer mode**.
3. Choose **Load unpacked**.
4. Select the repository's `apps/extension/dist` directory.
5. Copy the 32-character extension ID shown on its card.

Keep the ID. An unpacked extension's ID may change if Chrome treats it as a new
installation, in which case the Native Messaging manifest must be regenerated.

### 2. Build the Native Messaging helper

```sh
cargo build \
  --manifest-path apps/desktop/src-tauri/Cargo.toml \
  --bin memoprism-native-host
```

### 3. Register the helper with Chrome

Run the following from the repository root after replacing the extension ID.
The Node command writes only Chrome's per-user Native Messaging manifest.

```sh
MEMOPRISM_REPO="$(pwd)"
MEMOPRISM_EXTENSION_ID="replace-with-the-32-character-id"
MEMOPRISM_HOST="$MEMOPRISM_REPO/apps/desktop/src-tauri/target/debug/memoprism-native-host"
MEMOPRISM_MANIFEST_DIR="$HOME/Library/Application Support/Google/Chrome/NativeMessagingHosts"

mkdir -p "$MEMOPRISM_MANIFEST_DIR"
node -e '
const fs = require("fs");
const [path, host, extensionId] = process.argv.slice(1);
fs.writeFileSync(path, JSON.stringify({
  name: "com.memoprism.companion",
  description: "Memoprism local activity bridge",
  path: host,
  type: "stdio",
  allowed_origins: [`chrome-extension://${extensionId}/`]
}, null, 2) + "\n");
' \
  "$MEMOPRISM_MANIFEST_DIR/com.memoprism.companion.json" \
  "$MEMOPRISM_HOST" \
  "$MEMOPRISM_EXTENSION_ID"
```

Verify the registration:

```sh
test -x "$MEMOPRISM_HOST"
node -e '
const fs = require("fs");
const path = process.argv[1];
const manifest = JSON.parse(fs.readFileSync(path, "utf8"));
if (manifest.name !== "com.memoprism.companion") process.exit(1);
console.log(manifest.path);
console.log(manifest.allowed_origins[0]);
' "$MEMOPRISM_MANIFEST_DIR/com.memoprism.companion.json"
```

Restart Chrome after creating or changing the manifest.

Start the desktop compatibility build so its optional local extension bridge is
available:

```sh
npm run dev:with-extension
```

### 4. Copy the pairing token

Keep the Tauri app running so it creates the database and its protected
per-user Native Messaging socket.

```sh
MEMOPRISM_DB="$HOME/Library/Application Support/com.memoprism.desktop/memoprism.sqlite3"
sqlite3 "$MEMOPRISM_DB" \
  'SELECT pairing_token FROM extension_state WHERE singleton=1;'
```

If that path is absent, locate the database without modifying it:

```sh
find "$HOME/Library/Application Support" \
  -name memoprism.sqlite3 -print
```

Open the extension's **Details → Extension options**, leave transport set to
**Native Messaging**, paste the token and the approved Chrome profile ID shown
in desktop Settings, save, and choose **Test connection**.
The extension popup should report that it is connected. The desktop Collection
settings continue to show the local database path; extension diagnostics remain
in the extension's own popup because this lane is outside the baseline MVP.

The token is local authentication material. Do not publish it in issues, logs,
screenshots, or source control.

### Development loopback fallback

If Native Messaging registration is unavailable, extension options can use
**Local HTTP (development only)** with:

```text
http://127.0.0.1:48321
```

Use the same pairing token. This binds only to loopback and uses bearer-token
authentication, but it has no TLS and is not the intended release transport.

## Optional companion behavior to verify manually

- Pause capture in Memoprism and confirm the extension reports the desktop pause, stops tracking, and resumes automatically on expiry or resume.
- Add a sensitive domain in desktop Settings and verify the extension merges that exclusion with its own local rules.
- Closing the development process stops collection and the local bridge.
- Launch at login is controlled from desktop Settings.

## Reset and uninstall

The in-app **Delete everything** action removes app-owned database rows, resets
settings, attempts to remove legacy provider Keychain entries, and rotates the
pairing token. It removes Memoprism's Native Messaging manifest but does not
clear Chrome extension storage.

To remove the manual host registration after stopping Chrome:

```sh
rm "$HOME/Library/Application Support/Google/Chrome/NativeMessagingHosts/com.memoprism.companion.json"
```

This removes only that exact manifest. Remove the unpacked extension from
`chrome://extensions` to clear its local pairing configuration.
See [Privacy model](privacy-model.md#pause-exclusions-and-deletion) for deletion
limits.
