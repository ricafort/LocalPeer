#!/bin/sh
# LocalPeer 1-Command Linux Installer (No sudo Required · Fail-Closed SHA-256 Verification)
#
# Why this installer exists:
# Gives Linux x86_64 users parity with macOS (`install-macos.sh`) and Windows (`install-localpeer.ps1`):
# downloads the official GitHub Release tarball over HTTPS, verifies SHA-256 against `SHA256SUMS.txt`
# before installing anything, atomically installs `LocalPeer` + `localpeerd` into `~/.local/bin`,
# copies the MV3 companion extension, and registers per-user `localpeer://` deep-link handling.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-linux.sh | sh
#   ./scripts/install-linux.sh [--version v0.7.4] [--dir ~/.local/bin] [--no-launch]

set -eu

REPO="ricafort/LocalPeer"
VERSION=""
INSTALL_DIR="${HOME}/.local/bin"
LAUNCH_AFTER=1

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version)
      VERSION="${2:?--version requires a tag such as v0.7.4}"
      shift 2
      ;;
    --dir)
      INSTALL_DIR="${2:?--dir requires a target directory}"
      shift 2
      ;;
    --no-launch)
      LAUNCH_AFTER=0
      shift
      ;;
    -h|--help)
      sed -n '2,13p' "$0"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

# Validate `--version` strictly against semver tag format so crafted input cannot inject
# path traversal (`../`) or query parameters into the GitHub Releases download URL.
if [ -n "${VERSION}" ]; then
  if ! printf '%s' "${VERSION}" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$'; then
    echo "Error: invalid --version '${VERSION}' (expected tag like v0.7.4)." >&2
    exit 1
  fi
fi

if [ "$(uname -s)" != "Linux" ]; then
  echo "Error: scripts/install-linux.sh is for Linux only." >&2
  exit 1
fi

ARCH="$(uname -m)"
case "${ARCH}" in
  x86_64|amd64)
    TARGET="x86_64-unknown-linux-gnu"
    ;;
  aarch64|arm64)
    echo "No prebuilt Linux arm64 desktop archive is published yet." >&2
    echo "Options:" >&2
    echo "  1. 24/7 headless seedbox (multi-arch Docker): ghcr.io/ricafort/localpeerd:latest" >&2
    echo "  2. Build desktop app from source (Rust 1.91+):" >&2
    echo "     git clone https://github.com/${REPO}.git && cd LocalPeer && cargo build --release -p localpeer-app -p localpeerd" >&2
    exit 1
    ;;
  *)
    echo "Error: unsupported Linux architecture: ${ARCH}" >&2
    exit 1
    ;;
esac

if [ "${INSTALL_DIR}" = "/" ]; then
  echo "Error: refusing to install directly into '/'." >&2
  exit 1
fi
mkdir -p "${INSTALL_DIR}"

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

ASSET="LocalPeer-${TARGET}.tar.gz"
if [ -n "${VERSION}" ]; then
  BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
else
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
fi

echo "Downloading ${ASSET} from ${BASE_URL}..."
curl -fsSL "${BASE_URL}/${ASSET}" -o "${WORK_DIR}/${ASSET}"

# Fail-closed SHA-256 verification: never install an unverified remote archive.
echo "Verifying SHA-256 checksum against ${BASE_URL}/SHA256SUMS.txt..."
curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${WORK_DIR}/SHA256SUMS.raw"
tr -d '\r' < "${WORK_DIR}/SHA256SUMS.raw" > "${WORK_DIR}/SHA256SUMS.txt"
EXPECTED_SHA="$(awk -v f="${ASSET}" '$2 == f || $2 == "*"f { print tolower($1); exit }' "${WORK_DIR}/SHA256SUMS.txt")"
if ! printf '%s' "${EXPECTED_SHA}" | grep -Eq '^[0-9a-f]{64}$'; then
  echo "Error: SHA256SUMS.txt did not contain a valid 64-hex SHA-256 entry for ${ASSET}. Refusing unverified install." >&2
  exit 1
fi
ACTUAL_SHA="$(sha256sum "${WORK_DIR}/${ASSET}" | awk '{ print tolower($1) }')"
if [ "${ACTUAL_SHA}" != "${EXPECTED_SHA}" ]; then
  echo "Error: SHA-256 mismatch for ${ASSET}!" >&2
  echo "  Expected: ${EXPECTED_SHA}" >&2
  echo "  Actual  : ${ACTUAL_SHA}" >&2
  exit 1
fi
echo "Verified SHA-256: ${ACTUAL_SHA}"

tar -xzf "${WORK_DIR}/${ASSET}" -C "${WORK_DIR}"
EXTRACTED="${WORK_DIR}/LocalPeer-${TARGET}"

if [ ! -f "${EXTRACTED}/LocalPeer" ] || [ ! -f "${EXTRACTED}/localpeerd" ]; then
  echo "Error: extracted archive did not contain expected LocalPeer and localpeerd binaries." >&2
  exit 1
fi

# Atomic install alongside target names so an interrupted upgrade never leaves partial binaries.
cp "${EXTRACTED}/LocalPeer" "${INSTALL_DIR}/.LocalPeer.installing.$$"
chmod 755 "${INSTALL_DIR}/.LocalPeer.installing.$$"
mv -f "${INSTALL_DIR}/.LocalPeer.installing.$$" "${INSTALL_DIR}/LocalPeer"

cp "${EXTRACTED}/localpeerd" "${INSTALL_DIR}/.localpeerd.installing.$$"
chmod 755 "${INSTALL_DIR}/.localpeerd.installing.$$"
mv -f "${INSTALL_DIR}/.localpeerd.installing.$$" "${INSTALL_DIR}/localpeerd"

DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/localpeer"
if [ -d "${EXTRACTED}/browser-companion" ]; then
  mkdir -p "${DATA_DIR}"
  rm -rf "${DATA_DIR}/browser-companion"
  cp -R "${EXTRACTED}/browser-companion" "${DATA_DIR}/browser-companion"
fi

APPS_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/applications"
mkdir -p "${APPS_DIR}"
cat > "${APPS_DIR}/localpeer.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=LocalPeer
Comment=Local-first, global P2P creator media app and Studio
Exec="${INSTALL_DIR}/LocalPeer" %u
Terminal=false
Categories=AudioVideo;Network;
MimeType=x-scheme-handler/localpeer;
EOF

if command -v xdg-mime >/dev/null 2>&1; then
  xdg-mime default localpeer.desktop x-scheme-handler/localpeer 2>/dev/null || true
fi

echo ""
echo "LocalPeer installed cleanly on Linux!"
echo "  App Binary        : ${INSTALL_DIR}/LocalPeer"
echo "  Seedbox CLI       : ${INSTALL_DIR}/localpeerd"
echo "  Browser Companion : ${DATA_DIR}/browser-companion"
echo "  Desktop Entry     : ${APPS_DIR}/localpeer.desktop"
echo "  Your Vault        : ${DATA_DIR} (preserved across upgrades)"
echo ""
case ":${PATH}:" in
  *:"${INSTALL_DIR}":*) ;;
  *)
    echo "Note: add ${INSTALL_DIR} to your PATH to invoke LocalPeer / localpeerd from any shell:"
    echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    ;;
esac

if [ "${LAUNCH_AFTER}" -eq 1 ]; then
  echo "Launching LocalPeer in background..."
  nohup "${INSTALL_DIR}/LocalPeer" >/dev/null 2>&1 &
fi
