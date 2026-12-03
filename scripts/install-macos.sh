#!/bin/sh
# LocalPeer 1-Command macOS Installer (Zero Admin / Zero Gatekeeper Prompt)
#
# Why this installer exists:
# Downloading an unsigned open-source archive through a macOS web browser attaches
# `com.apple.quarantine`, causing macOS Gatekeeper to block launch with only "Done / Move to Bin".
# Installing via `curl | sh` (or running this script locally) downloads directly over HTTPS,
# verifies SHA-256 checksums against GitHub Releases, installs `LocalPeer.app` into `/Applications`
# (or `~/Applications` if `/Applications` is not writable), clears any quarantine flags, registers
# the `localpeer://` URI handler with Launch Services, and exposes the `localpeerd` CLI.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-macos.sh | sh
#   ./scripts/install-macos.sh [--version v0.6.9] [--dir ~/Applications] [--no-launch]

set -eu

REPO="ricafort/LocalPeer"
VERSION=""
INSTALL_DIR=""
LAUNCH_AFTER=1

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version)
      VERSION="${2:?--version requires a tag such as v0.6.9}"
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
      sed -n '2,14p' "$0"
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
    echo "Error: invalid --version '${VERSION}' (expected tag like v0.6.9)." >&2
    exit 1
  fi
fi

if [ "$(uname -s)" != "Darwin" ]; then
  echo "Error: scripts/install-macos.sh is for macOS (Darwin) only." >&2
  exit 1
fi

ARCH="$(uname -m)"
case "${ARCH}" in
  arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
  x86_64)        TARGET="x86_64-apple-darwin" ;;
  *)
    echo "Error: unsupported macOS architecture: ${ARCH}" >&2
    exit 1
    ;;
esac

if [ -z "${INSTALL_DIR}" ]; then
  if [ -w "/Applications" ]; then
    INSTALL_DIR="/Applications"
  else
    INSTALL_DIR="${HOME}/Applications"
    mkdir -p "${INSTALL_DIR}"
  fi
elif [ "${INSTALL_DIR}" = "/" ]; then
  echo "Error: refusing to install directly into '/'." >&2
  exit 1
else
  mkdir -p "${INSTALL_DIR}"
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

SOURCE_APP=""
SOURCE_DAEMON=""
SOURCE_COMPANION=""

# 1. Check if we are running from an extracted macOS release folder or local `dist/` build.
SCRIPT_PATH="${0:-}"
if [ -f "${SCRIPT_PATH}" ]; then
  SCRIPT_DIR="$(cd "$(dirname "${SCRIPT_PATH}")" && pwd)"
  if [ -d "${SCRIPT_DIR}/LocalPeer.app" ]; then
    SOURCE_APP="${SCRIPT_DIR}/LocalPeer.app"
    [ -x "${SCRIPT_DIR}/localpeerd" ] && SOURCE_DAEMON="${SCRIPT_DIR}/localpeerd"
    [ -d "${SCRIPT_DIR}/browser-companion" ] && SOURCE_COMPANION="${SCRIPT_DIR}/browser-companion"
  elif [ -d "${SCRIPT_DIR}/../dist/LocalPeer-${TARGET}/LocalPeer.app" ]; then
    SOURCE_APP="${SCRIPT_DIR}/../dist/LocalPeer-${TARGET}/LocalPeer.app"
    [ -x "${SCRIPT_DIR}/../dist/LocalPeer-${TARGET}/localpeerd" ] && SOURCE_DAEMON="${SCRIPT_DIR}/../dist/LocalPeer-${TARGET}/localpeerd"
    [ -d "${SCRIPT_DIR}/../dist/LocalPeer-${TARGET}/browser-companion" ] && SOURCE_COMPANION="${SCRIPT_DIR}/../dist/LocalPeer-${TARGET}/browser-companion"
  fi
fi

# 2. Otherwise download the verified release tarball from GitHub Releases.
if [ -z "${SOURCE_APP}" ]; then
  ASSET="LocalPeer-${TARGET}.tar.gz"
  if [ -n "${VERSION}" ]; then
    BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
  else
    BASE_URL="https://github.com/${REPO}/releases/latest/download"
  fi

  echo "Downloading ${ASSET} from ${BASE_URL}..."
  if ! curl -fsSL "${BASE_URL}/${ASSET}" -o "${WORK_DIR}/${ASSET}"; then
    echo "Error: failed to download ${ASSET} from ${BASE_URL}." >&2
    if [ "${TARGET}" = "x86_64-apple-darwin" ]; then
      echo "Hint: if no Intel macOS binary was published for this release, build locally with:" >&2
      echo "  git clone https://github.com/${REPO}.git && cd LocalPeer && ./scripts/build-macos-release.sh" >&2
    fi
    exit 1
  fi

  # Fail-closed SHA-256 verification: never install an unverified remote tarball.
  # Strip any CR (`\r`) bytes so Windows-generated checksum files parse identically on macOS.
  echo "Verifying SHA-256 checksum against ${BASE_URL}/SHA256SUMS.txt..."
  if ! curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${WORK_DIR}/SHA256SUMS.raw"; then
    echo "Error: failed to download SHA256SUMS.txt from ${BASE_URL}. Refusing unverified install." >&2
    exit 1
  fi
  tr -d '\r' < "${WORK_DIR}/SHA256SUMS.raw" > "${WORK_DIR}/SHA256SUMS.txt"
  EXPECTED_SHA="$(awk -v f="${ASSET}" '$2 == f || $2 == "*"f { print tolower($1); exit }' "${WORK_DIR}/SHA256SUMS.txt")"
  if ! printf '%s' "${EXPECTED_SHA}" | grep -Eq '^[0-9a-f]{64}$'; then
    echo "Error: SHA256SUMS.txt did not contain a valid 64-hex SHA-256 entry for ${ASSET}. Refusing unverified install." >&2
    exit 1
  fi
  ACTUAL_SHA="$(shasum -a 256 "${WORK_DIR}/${ASSET}" | awk '{ print tolower($1) }')"
  if [ "${ACTUAL_SHA}" != "${EXPECTED_SHA}" ]; then
    echo "Error: SHA-256 mismatch for ${ASSET}!" >&2
    echo "  Expected: ${EXPECTED_SHA}" >&2
    echo "  Actual  : ${ACTUAL_SHA}" >&2
    exit 1
  fi
  echo "Verified SHA-256: ${ACTUAL_SHA}"

  tar -xzf "${WORK_DIR}/${ASSET}" -C "${WORK_DIR}"
  EXTRACTED="${WORK_DIR}/LocalPeer-${TARGET}"

  if [ -d "${EXTRACTED}/LocalPeer.app" ]; then
    SOURCE_APP="${EXTRACTED}/LocalPeer.app"
    [ -x "${EXTRACTED}/localpeerd" ] && SOURCE_DAEMON="${EXTRACTED}/localpeerd"
    [ -d "${EXTRACTED}/browser-companion" ] && SOURCE_COMPANION="${EXTRACTED}/browser-companion"
  elif [ -x "${EXTRACTED}/LocalPeer" ]; then
    # Backward compatibility with v0.4.4 and earlier raw-binary macOS tarballs:
    # wrap the downloaded binary in a clean LocalPeer.app bundle on the fly!
    echo "Wrapping legacy macOS release binary into LocalPeer.app..."
    SOURCE_APP="${WORK_DIR}/LocalPeer.app"
    mkdir -p "${SOURCE_APP}/Contents/MacOS" "${SOURCE_APP}/Contents/Resources"
    cp "${EXTRACTED}/LocalPeer" "${SOURCE_APP}/Contents/MacOS/LocalPeer"
    chmod +x "${SOURCE_APP}/Contents/MacOS/LocalPeer"
    if [ -x "${EXTRACTED}/localpeerd" ]; then
      cp "${EXTRACTED}/localpeerd" "${SOURCE_APP}/Contents/MacOS/localpeerd"
      chmod +x "${SOURCE_APP}/Contents/MacOS/localpeerd"
      SOURCE_DAEMON="${SOURCE_APP}/Contents/MacOS/localpeerd"
    fi
    cat > "${SOURCE_APP}/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>LocalPeer</string>
  <key>CFBundleDisplayName</key><string>LocalPeer</string>
  <key>CFBundleIdentifier</key><string>io.github.ricafort.LocalPeer</string>
  <key>CFBundleExecutable</key><string>LocalPeer</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSUIElement</key><true/>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key><string>io.github.ricafort.LocalPeer.uri</string>
      <key>CFBundleURLSchemes</key><array><string>localpeer</string></array>
    </dict>
  </array>
</dict>
</plist>
PLIST
    codesign --force --deep --sign - "${SOURCE_APP}" 2>/dev/null || true
    [ -d "${EXTRACTED}/browser-companion" ] && SOURCE_COMPANION="${EXTRACTED}/browser-companion"
  else
    echo "Error: extracted archive did not contain LocalPeer.app or LocalPeer binary." >&2
    exit 1
  fi
fi

APP_DEST="${INSTALL_DIR}/LocalPeer.app"

# Stop any running LocalPeer instance cleanly before replacing the bundle.
pkill -x "LocalPeer" 2>/dev/null || true
sleep 0.3 || true

echo "Installing LocalPeer.app into ${APP_DEST}..."
# Stage alongside target before swapping so an interrupted copy never wipes an existing install.
APP_STAGE="${INSTALL_DIR}/.LocalPeer.app.installing.$$"
rm -rf "${APP_STAGE}"
cp -R "${SOURCE_APP}" "${APP_STAGE}"
rm -rf "${APP_DEST}"
mv "${APP_STAGE}" "${APP_DEST}"

# Bundle `localpeerd` BEFORE clearing xattrs and verifying/signing `LocalPeer.app` so adding
# the daemon binary never invalidates the bundle's sealed macOS code signature.
BUNDLED_DAEMON="${APP_DEST}/Contents/MacOS/localpeerd"
if [ ! -x "${BUNDLED_DAEMON}" ] && [ -n "${SOURCE_DAEMON}" ] && [ -x "${SOURCE_DAEMON}" ]; then
  cp "${SOURCE_DAEMON}" "${BUNDLED_DAEMON}"
  chmod +x "${BUNDLED_DAEMON}"
fi

# Clear any browser-inherited quarantine flags so Gatekeeper never blocks a verified install.
xattr -cr "${APP_DEST}" 2>/dev/null || true

# Ensure valid ad-hoc signature if the bundle isn't already Developer-ID signed.
if ! codesign --verify --deep --strict "${APP_DEST}" 2>/dev/null; then
  codesign --force --deep --sign - "${APP_DEST}" 2>/dev/null || true
fi

# Register LocalPeer.app + `localpeer://` URL scheme with macOS Launch Services immediately.
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
if [ -x "${LSREGISTER}" ]; then
  "${LSREGISTER}" -f "${APP_DEST}" 2>/dev/null || true
fi

# Expose `localpeerd` CLI for 24/7 headless seedboxes.
CLI_LINK=""
if [ -x "${BUNDLED_DAEMON}" ]; then
  if [ -d "/usr/local/bin" ] && [ -w "/usr/local/bin" ]; then
    ln -sf "${BUNDLED_DAEMON}" "/usr/local/bin/localpeerd"
    CLI_LINK="/usr/local/bin/localpeerd"
  else
    mkdir -p "${HOME}/.local/bin"
    ln -sf "${BUNDLED_DAEMON}" "${HOME}/.local/bin/localpeerd"
    CLI_LINK="${HOME}/.local/bin/localpeerd"
  fi
fi

# Copy MV3 YouTube Lifeboat Browser Companion to a stable, easy-to-find folder.
DATA_DIR="${HOME}/Library/Application Support/LocalPeer"
if [ -z "${SOURCE_COMPANION}" ] && [ -d "${APP_DEST}/Contents/Resources/browser-companion" ]; then
  SOURCE_COMPANION="${APP_DEST}/Contents/Resources/browser-companion"
fi
if [ -n "${SOURCE_COMPANION}" ] && [ -d "${SOURCE_COMPANION}" ]; then
  rm -rf "${DATA_DIR}/browser-companion"
  mkdir -p "${DATA_DIR}/browser-companion"
  cp -R "${SOURCE_COMPANION}/." "${DATA_DIR}/browser-companion/"
fi

echo ""
echo "LocalPeer installed cleanly on macOS!"
echo "  App Bundle        : ${APP_DEST}"
if [ -n "${CLI_LINK}" ]; then
  echo "  Seedbox CLI       : ${CLI_LINK}"
fi
echo "  Browser Companion : ${DATA_DIR}/browser-companion"
echo "  Your Vault        : ${DATA_DIR} (preserved across upgrades)"
echo ""
echo "Tip: LocalPeer seeds quietly from your macOS Menu Bar even after you close the browser tab."

if [ "${LAUNCH_AFTER}" -eq 1 ]; then
  echo "Launching LocalPeer..."
  open "${APP_DEST}" || true
fi

