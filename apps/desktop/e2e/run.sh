#!/usr/bin/env bash
# Builds the test copy of Memoprism and clicks through it. Safe on a Mac where
# Memoprism is really used: see "Click-through test" in docs/testing.md.
#
# Usage: npm run test:app [-- --no-build] [-- e2e/isolation.e2e.ts]
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "test:app: Memoprism runs on macOS only." >&2
  exit 1
fi

build=true
if [[ "${1:-}" == "--no-build" ]]; then
  build=false
  shift
fi
if [[ "${build}" == true ]]; then
  # A target folder of its own, so a running `tauri dev` keeps its binary.
  CARGO_TARGET_DIR="${PWD}/src-tauri/target/e2e" \
    npx tauri build --debug --no-bundle --features e2e --config src-tauri/tauri.e2e.conf.json
fi

rm -rf e2e/results
mkdir -p e2e/results
status=0
node --disable-warning=ExperimentalWarning --test --test-reporter=spec --test-concurrency=1 "${@:-e2e/*.e2e.ts}" || status=$?
echo "Pictures and logs: ${PWD}/e2e/results"
exit "${status}"
