#!/usr/bin/env bash
# Checks that a built DMG holds a complete, launchable Memoprism.app: the main
# binary, the memoprism-mcp helper, the model runtime, the permission text macOS
# shows, a valid signature, and no test server. With --notarized it also checks
# that Gatekeeper accepts the app. It does not start the app itself.
#
# Usage: verify-dmg.sh path/to/Memoprism.dmg [--notarized]
set -euo pipefail

DMG="${1:?usage: verify-dmg.sh path/to/Memoprism.dmg [--notarized]}"
NOTARIZED="${2:-}"

fail() {
  echo "verify-dmg: $*" >&2
  exit 1
}

MOUNT="$(mktemp -d)"
trap 'hdiutil detach "${MOUNT}" -quiet || true' EXIT
hdiutil attach "${DMG}" -nobrowse -readonly -quiet -mountpoint "${MOUNT}"

APP="${MOUNT}/Memoprism.app"
[[ -d "${APP}" ]] || fail "Memoprism.app is not in the DMG"

for binary in MacOS/memoprism-desktop MacOS/memoprism-mcp Resources/llama/llama-server; do
  [[ -x "${APP}/Contents/${binary}" ]] || fail "${binary} is missing or not executable"
  grep -qw arm64 <<< "$(lipo -archs "${APP}/Contents/${binary}")" || fail "${binary} is not built for Apple Silicon"
done

(cd "${APP}/Contents/Resources/llama" && shasum -a 256 -c --quiet --strict SHA256SUMS) \
  || fail "the bundled llama.cpp files don't match SHA256SUMS"
"${APP}/Contents/Resources/llama/llama-server" --version >/dev/null 2>&1 \
  || fail "the bundled llama-server does not run"

# The click-through test's copy of the app holds a server that lets other
# programs control it (src-tauri/src/e2e.rs).
if grep -qa "wdio-webdriver" "${APP}/Contents/MacOS/memoprism-desktop"; then
  fail "the app contains the test server; build it without the e2e feature"
fi

# Without both of these, macOS silently refuses the collector's requests.
/usr/libexec/PlistBuddy -c "Print :NSAppleEventsUsageDescription" "${APP}/Contents/Info.plist" >/dev/null \
  || fail "Info.plist has no NSAppleEventsUsageDescription"
ENTITLEMENTS="$(codesign -d --entitlements - --xml "${APP}" 2>/dev/null)" || fail "the app is not signed"
grep -q "com.apple.security.automation.apple-events" <<< "${ENTITLEMENTS}" \
  || fail "the app lacks the Apple Events entitlement"

codesign --verify --deep --strict --verbose=2 "${APP}" || fail "the app's signature is not valid"

if [[ "${NOTARIZED}" == "--notarized" ]]; then
  xcrun stapler validate "${DMG}" || fail "no notarization ticket is stapled to the DMG"
  spctl --assess --type execute --verbose=2 "${APP}" || fail "Gatekeeper rejects the app"
fi

echo "verify-dmg: ${DMG##*/} contains a complete Memoprism.app."
