#!/usr/bin/env bash
# Packs a finished Memoprism.app for the in-app updater: the archive, its
# signature and latest.json, which https://memoprism.com/api/update passes on
# once the release is published. Notarize and staple the app first: what goes in
# here is what replaces the installed app.
#
# The signing key comes from TAURI_SIGNING_PRIVATE_KEY and
# TAURI_SIGNING_PRIVATE_KEY_PASSWORD. NOTES is plain text shown in the app, cut
# after 500 characters. Run it from a folder where npm has installed the Tauri CLI.
#
# Usage: NOTES=... make-update.sh path/to/Memoprism.app VERSION DOWNLOAD_URL_FOLDER OUTPUT_FOLDER
set -euo pipefail

USAGE="usage: make-update.sh path/to/Memoprism.app VERSION DOWNLOAD_URL_FOLDER OUTPUT_FOLDER"
APP="${1:?${USAGE}}"
VERSION="${2:?${USAGE}}"
URL="${3:?${USAGE}}"
OUT="${4:?${USAGE}}"
: "${TAURI_SIGNING_PRIVATE_KEY:?is not set}"
# The public key the built app trusts. Tests use another.
PUBLIC_KEY="${UPDATER_PUBLIC_KEY:-$(jq -r .plugins.updater.pubkey "$(dirname "$0")/../src-tauri/tauri.conf.json")}"

mkdir -p "${OUT}"
ARCHIVE="${OUT}/Memoprism_${VERSION}_aarch64.app.tar.gz"
# Without these, macOS adds "._" files, which would break the app's signature.
COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata -czf "${ARCHIVE}" -C "$(dirname "${APP}")" "$(basename "${APP}")"
npx --no-install tauri signer sign --app-version "${VERSION}" "${ARCHIVE}" > /dev/null

# The ID of the key that signed, and of the key installed apps trust. If they
# differ, every installed app would refuse the update.
key_id() { base64 --decode | sed -n 2p | base64 --decode | xxd -p -s 2 -l 8; }
if [[ "$(key_id < "${ARCHIVE}.sig")" != "$(key_id <<< "${PUBLIC_KEY}")" ]]; then
  echo "make-update: the signing key doesn't match the public key in tauri.conf.json" >&2
  exit 1
fi

jq -n --arg version "${VERSION}" --arg notes "${NOTES:-}" --arg date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg url "${URL}/$(basename "${ARCHIVE}")" --rawfile signature "${ARCHIVE}.sig" \
  '{version: $version, notes: $notes[0:500], pub_date: $date,
    platforms: {"darwin-aarch64": {url: $url, signature: ($signature | rtrimstr("\n"))}}}' \
  > "${OUT}/latest.json"
echo "make-update: packed and signed ${ARCHIVE##*/}."
