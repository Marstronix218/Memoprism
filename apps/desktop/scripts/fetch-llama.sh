#!/usr/bin/env bash
# Fetches the pinned llama.cpp `llama-server` build that Hushprism ships inside the
# app bundle. The archive is verified against a pinned SHA-256 before anything
# is extracted; only `llama-server` and the dylibs it loads (transitively) are
# kept, and every staged file is recorded in SHA256SUMS.
#
# Idempotent: when the pinned build is already in place, every file matches
# SHA256SUMS, nothing extra is present and the server runs, it exits without
# touching the network. Anything else triggers a fresh fetch.
set -euo pipefail

LLAMA_TAG="b13545"
ARCHIVE="llama-${LLAMA_TAG}-bin-macos-arm64.tar.gz"
URL="https://github.com/ggml-org/llama.cpp/releases/download/${LLAMA_TAG}/${ARCHIVE}"
SHA256="18cc7cfc542d3acd755ae761fb1fc0f47f9ae529cedc8ea13d921f06005c87c7"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEST="${SCRIPT_DIR}/../src-tauri/resources/llama"
MARKER="${DEST}/.llama-build"

if [[ "$(uname -s)" != "Darwin" || "$(uname -m)" != "arm64" ]]; then
  echo "fetch-llama: the bundled llama-server targets Apple Silicon macOS; skipping on $(uname -s)/$(uname -m)." >&2
  exit 0
fi

# The installed files are exactly those listed in SHA256SUMS and all match.
installed_intact() {
  [[ -f "${DEST}/SHA256SUMS" ]] || return 1
  (cd "${DEST}" && shasum -a 256 -c --quiet --strict SHA256SUMS >/dev/null 2>&1) || return 1
  local listed present
  listed="$(awk '{print $2}' "${DEST}/SHA256SUMS" | sort)"
  present="$(cd "${DEST}" && find . -mindepth 1 ! -name SHA256SUMS | sed 's|^\./||' | sort)"
  [[ "${listed}" == "${present}" ]]
}

if [[ -f "${MARKER}" && "$(cat "${MARKER}")" == "${LLAMA_TAG}" ]] && installed_intact \
  && "${DEST}/llama-server" --version >/dev/null 2>&1; then
  echo "fetch-llama: llama.cpp ${LLAMA_TAG} already present and verified."
  exit 0
fi
if [[ -e "${DEST}" ]]; then
  echo "fetch-llama: the installed llama-server is missing, modified or outdated; fetching again."
fi

WORK="$(mktemp -d)"
trap 'rm -rf "${WORK}"' EXIT

echo "fetch-llama: downloading llama.cpp ${LLAMA_TAG}…"
curl --fail --location --silent --show-error --proto '=https' --tlsv1.2 \
  --output "${WORK}/${ARCHIVE}" "${URL}"

ACTUAL="$(shasum -a 256 "${WORK}/${ARCHIVE}" | awk '{print $1}')"
if [[ "${ACTUAL}" != "${SHA256}" ]]; then
  echo "fetch-llama: SHA-256 mismatch for ${ARCHIVE}: expected ${SHA256}, got ${ACTUAL}" >&2
  exit 1
fi

mkdir -p "${WORK}/extract"
tar -xzf "${WORK}/${ARCHIVE}" -C "${WORK}/extract"
SOURCE="${WORK}/extract/llama-${LLAMA_TAG}"
if [[ ! -x "${SOURCE}/llama-server" ]]; then
  echo "fetch-llama: llama-server is missing from ${ARCHIVE}" >&2
  exit 1
fi

STAGE="${WORK}/stage"
mkdir -p "${STAGE}"
cp "${SOURCE}/llama-server" "${STAGE}/"
cp "${SOURCE}/LICENSE" "${STAGE}/LICENSE-llama.cpp"
# Stage exactly the libraries llama-server loads, following @rpath references
# transitively; the archive's other libraries (cli, bench, quantize, ...)
# are left out. The archive ships each library as libX.1.2.0.dylib plus
# libX.1.dylib and libX.dylib symlinks, and the binaries reference the install
# name (libX.1.dylib). Tauri copies bundle resources by following symlinks, so
# each library is staged once, as a regular file, under that name.
pending="llama-server"
while [[ -n "${pending}" ]]; do
  next=""
  for binary in ${pending}; do
    for dependency in $(otool -L "${STAGE}/${binary}" | awk 'NR > 1 && /@rpath\// {print $1}'); do
      name="${dependency#@rpath/}"
      [[ -f "${STAGE}/${name}" ]] && continue
      if [[ "${name}" == */* || ! -e "${SOURCE}/${name}" ]]; then
        echo "fetch-llama: ${binary} needs ${dependency}, which the archive does not contain" >&2
        exit 1
      fi
      cp -L "${SOURCE}/${name}" "${STAGE}/${name}"
      chmod 0644 "${STAGE}/${name}"
      next="${next} ${name}"
    done
  done
  pending="${next}"
done

# llama-server loads its libraries through @rpath. They sit next to it, so the
# rpath must resolve relative to the binary itself, both here and in Hushprism.app.
if ! otool -l "${STAGE}/llama-server" | grep -A2 LC_RPATH | grep -qE "path @(loader|executable)_path "; then
  install_name_tool -add_rpath @executable_path "${STAGE}/llama-server"
  codesign --force --sign - "${STAGE}/llama-server"
fi

"${STAGE}/llama-server" --version >/dev/null 2>&1 || {
  echo "fetch-llama: the extracted llama-server does not run on this Mac" >&2
  exit 1
}

echo "${LLAMA_TAG}" > "${STAGE}/.llama-build"
(cd "${STAGE}" && find . -mindepth 1 -type f ! -name SHA256SUMS | sed 's|^\./||' | sort | xargs shasum -a 256 > SHA256SUMS)
rm -rf "${DEST}"
mkdir -p "$(dirname "${DEST}")"
mv "${STAGE}" "${DEST}"
echo "fetch-llama: installed llama.cpp ${LLAMA_TAG} into ${DEST}"
