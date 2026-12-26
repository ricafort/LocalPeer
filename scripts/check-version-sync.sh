#!/bin/sh
# Verifies every release, extension, deployment, and packaging manifest matches the canonical
# `[workspace.package] version` in `Cargo.toml` so version drift can never slip into a release.

set -eu

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "${REPO_ROOT}"

EXPECTED="$(awk -F'"' '/^version = "/ { print $2; exit }' Cargo.toml)"
if [ -z "${EXPECTED}" ]; then
  echo "FAIL: could not extract [workspace.package] version from Cargo.toml" >&2
  exit 1
fi

FAIL=0

check_contains() {
  file="$1"
  needle="$2"
  label="$3"
  if [ ! -f "${file}" ]; then
    echo "FAIL: missing file ${file} (${label})" >&2
    FAIL=1
    return
  fi
  if ! grep -Fq "${needle}" "${file}"; then
    echo "FAIL: ${file} does not match expected ${label} (${needle})" >&2
    FAIL=1
  else
    echo "OK:   ${file} (${label} = ${EXPECTED})"
  fi
}

check_contains "apps/localpeer-app/tauri.conf.json" "\"version\": \"${EXPECTED}\"" "tauri version"
check_contains "extensions/browser-companion/manifest.json" "\"version\": \"${EXPECTED}\"" "chrome manifest"
check_contains "extensions/browser-companion/manifest.firefox.json" "\"version\": \"${EXPECTED}\"" "firefox manifest"
check_contains "deploy/umbrel/localpeer/umbrel-app.yml" "version: \"${EXPECTED}\"" "umbrel version"
check_contains "deploy/umbrel/localpeer/docker-compose.yml" "ghcr.io/ricafort/localpeerd:${EXPECTED}" "umbrel image"
check_contains "deploy/casaos/localpeer/docker-compose.yml" "ghcr.io/ricafort/localpeerd:${EXPECTED}" "casaos image"
check_contains "deploy/casaos/localpeer/docker-compose.yml" "version: \"${EXPECTED}\"" "casaos version"
check_contains "packaging/homebrew/Casks/localpeer.rb" "version \"${EXPECTED}\"" "homebrew cask"
check_contains "packaging/winget/manifests/r/ricafort/LocalPeer/${EXPECTED}/ricafort.LocalPeer.yaml" "PackageVersion: ${EXPECTED}" "winget version"
check_contains "packaging/winget/manifests/r/ricafort/LocalPeer/${EXPECTED}/ricafort.LocalPeer.locale.en-US.yaml" "PackageVersion: ${EXPECTED}" "winget locale"
check_contains "packaging/winget/manifests/r/ricafort/LocalPeer/${EXPECTED}/ricafort.LocalPeer.installer.yaml" "PackageVersion: ${EXPECTED}" "winget installer"

if [ "${FAIL}" -ne 0 ]; then
  echo "Version consistency check FAILED (canonical Cargo.toml version: ${EXPECTED})." >&2
  exit 1
fi

echo "All manifests synchronized at v${EXPECTED}."
