#!/usr/bin/env bash
# Signs the bundled llama-server and its libraries with a Developer ID, and
# refreshes SHA256SUMS so fetch-llama.sh accepts the signed files.
#
# Tauri signs the app and its helpers but not executables under
# Contents/Resources, and Apple rejects an app for notarization when any
# executable inside it lacks a Developer ID signature. Run this after
# fetch-llama.sh and before `tauri build`. Ad-hoc builds don't need it.
set -euo pipefail

: "${APPLE_SIGNING_IDENTITY:?Set APPLE_SIGNING_IDENTITY to a Developer ID Application identity}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LLAMA_DIR="${SCRIPT_DIR}/../src-tauri/resources/llama"
cd "${LLAMA_DIR}"

# Libraries first, then the executable that loads them.
for binary in *.dylib llama-server; do
  codesign --force --options runtime --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${binary}"
  codesign --verify --strict "${binary}"
done

# Library validation applies now that the runtime is hardened; prove it loads.
./llama-server --version >/dev/null 2>&1 || {
  echo "sign-llama: llama-server does not run after signing" >&2
  exit 1
}

find . -mindepth 1 -type f ! -name SHA256SUMS | sed 's|^\./||' | sort | xargs shasum -a 256 > SHA256SUMS
echo "sign-llama: signed llama-server and its libraries."
