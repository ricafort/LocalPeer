#!/usr/bin/env bash
# Builds and packages LocalPeer for macOS as a native `LocalPeer.app` bundle,
# a drag-to-Applications `.dmg`, and a portable `.tar.gz` archive (with SHA256SUMS.txt).
#
# Signing & Notarization:
# - Default (zero-cost): ad-hoc signs `LocalPeer.app` and `localpeerd` with `codesign --sign -`
#   so Apple Silicon executes them cleanly without an Apple Developer ID certificate.
# - Automatic Developer ID upgrade: if `APPLE_SIGNING_IDENTITY` is set in the environment,
#   signs with Hardened Runtime + secure timestamp. If `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`,
#   and `APPLE_TEAM_ID` (or `APPLE_NOTARY_PROFILE`) are also set, notarizes and staples both
#   `LocalPeer.app` and the `.dmg` automatically via `xcrun notarytool` + `xcrun stapler`.
#
# Usage:
#   ./scripts/build-macos-release.sh [--skip-build] [--target aarch64-apple-darwin] [--version 0.4.4]

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "${REPO_ROOT}"

SKIP_BUILD=0
TARGET=""
VERSION=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    --target)
      TARGET="${2:?--target requires a Rust target triple}"
      shift 2
      ;;
    --version)
      VERSION="${2:?--version requires a semver string}"
      shift 2
      ;;
    -h|--help)
      sed -n '2,18p' "$0"
      exit 0
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 1
      ;;
  esac
done

if [ -z "${TARGET}" ]; then
  case "$(uname -m)" in
    arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
    x86_64)        TARGET="x86_64-apple-darwin" ;;
    *)             TARGET="$(uname -m)-apple-darwin" ;;
  esac
fi

if [ -z "${VERSION}" ]; then
  # Extract `[workspace.package] version = "..."` cleanly without external TOML tools.
  VERSION="$(awk -F'"' '/^version = "/ { print $2; exit }' Cargo.toml)"
  VERSION="${VERSION:-0.6.9}"
fi

# Strip any leading "v" and validate semver so Info.plist XML stays strictly well-formed.
PLIST_VERSION="${VERSION#v}"
if ! printf '%s' "${PLIST_VERSION}" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$'; then
  echo "Error: invalid version '${VERSION}' for Info.plist (expected semver like 0.6.9)." >&2
  exit 1
fi

BIN_DIR="${REPO_ROOT}/target/release"
if [ -f "${REPO_ROOT}/target/${TARGET}/release/localpeer-app" ]; then
  BIN_DIR="${REPO_ROOT}/target/${TARGET}/release"
fi

if [ "${SKIP_BUILD}" -eq 0 ]; then
  echo "==> Building optimized macOS release binaries (${TARGET})..."
  # Pass `--target` explicitly so cross-builds (e.g., x86_64 on Apple Silicon) never
  # accidentally package a host-architecture binary under the wrong target archive name.
  cargo build --release --target "${TARGET}" -p localpeer-app -p localpeerd
  BIN_DIR="${REPO_ROOT}/target/${TARGET}/release"
fi

APP_BIN="${BIN_DIR}/localpeer-app"
DAEMON_BIN="${BIN_DIR}/localpeerd"

if [ ! -x "${APP_BIN}" ] || [ ! -x "${DAEMON_BIN}" ]; then
  echo "Error: expected compiled binaries at ${APP_BIN} and ${DAEMON_BIN}" >&2
  exit 1
fi

BUNDLE_NAME="LocalPeer-${TARGET}"
DIST_DIR="${REPO_ROOT}/dist"
STAGE_DIR="${DIST_DIR}/${BUNDLE_NAME}"
DMG_STAGE="${DIST_DIR}/${BUNDLE_NAME}-dmg"
APP_BUNDLE="${STAGE_DIR}/LocalPeer.app"
TAR_PATH="${DIST_DIR}/${BUNDLE_NAME}.tar.gz"
DMG_PATH="${DIST_DIR}/${BUNDLE_NAME}.dmg"
CHECKSUM_PATH="${DIST_DIR}/SHA256SUMS.txt"

rm -rf "${STAGE_DIR}" "${DMG_STAGE}" "${TAR_PATH}" "${DMG_PATH}"
mkdir -p \
  "${APP_BUNDLE}/Contents/MacOS" \
  "${APP_BUNDLE}/Contents/Resources/browser-companion" \
  "${STAGE_DIR}/browser-companion"

echo "==> Generating clean-room LocalPeer.icns macOS app icon..."
ICON_WORK="$(mktemp -d)"
# Clean up temporary icon work and DMG staging directories even if signing/notarization fails mid-run.
trap 'rm -rf "${ICON_WORK}" "${DMG_STAGE}"' EXIT

# Pure-Python stdlib generator rendering LocalPeer's Obsidian/Cyan/Emerald squircle emblem
# (matching docs/favicon.svg) directly into an Apple `.icns` container with native PNG
# entries for 16..1024px (works reliably across all macOS versions without `iconutil` quirks).
python3 - "${APP_BUNDLE}/Contents/Resources/LocalPeer.icns" <<'PYEOF'
import math
import struct
import sys
import zlib

out_path = sys.argv[1]

def clamp(v, lo=0.0, hi=1.0):
    return lo if v < lo else (hi if v > hi else v)

def lerp(a, b, t):
    return a + (b - a) * t

def mix_rgb(c1, c2, t):
    t = clamp(t)
    return (lerp(c1[0], c2[0], t), lerp(c1[1], c2[1], t), lerp(c1[2], c2[2], t))

def blend(dst, src_rgb, src_a):
    a = clamp(src_a)
    if a <= 0.0:
        return dst
    out_a = a + dst[3] * (1.0 - a)
    if out_a <= 1e-6:
        return (0.0, 0.0, 0.0, 0.0)
    r = (src_rgb[0] * a + dst[0] * dst[3] * (1.0 - a)) / out_a
    g = (src_rgb[1] * a + dst[1] * dst[3] * (1.0 - a)) / out_a
    b = (src_rgb[2] * a + dst[2] * dst[3] * (1.0 - a)) / out_a
    return (r, g, b, out_a)

def sd_rounded_box(px, py, cx, cy, hx, hy, r):
    qx = abs(px - cx) - hx + r
    qy = abs(py - cy) - hy + r
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - r

def sd_segment(px, py, ax, ay, bx, by):
    pax, pay = px - ax, py - ay
    bax, bay = bx - ax, by - ay
    h = clamp((pax * bax + pay * bay) / (bax * bax + bay * bay))
    return math.hypot(pax - bax * h, pay - bay * h)

def sd_triangle(px, py, ax, ay, bx, by, cx, cy):
    e0x, e0y = bx - ax, by - ay
    e1x, e1y = cx - bx, cy - by
    e2x, e2y = ax - cx, ay - cy
    v0x, v0y = px - ax, py - ay
    v1x, v1y = px - bx, py - by
    v2x, v2y = px - cx, py - cy
    d = min(
        sd_segment(px, py, ax, ay, bx, by),
        sd_segment(px, py, bx, by, cx, cy),
        sd_segment(px, py, cx, cy, ax, ay),
    )
    s = 1.0 if (e0x * e2y - e0y * e2x) < 0 else -1.0
    if (
        s * (v0x * e0y - v0y * e0x) >= 0
        and s * (v1x * e1y - v1y * e1x) >= 0
        and s * (v2x * e2y - v2y * e2x) >= 0
    ):
        return -d
    return d

CYAN = (34.0, 211.0, 238.0)
EMERALD = (16.0, 185.0, 129.0)
BG = (15.0, 15.0, 18.0)
BG_INNER = (11.0, 18.0, 32.0)

def render_png(size):
    raw = bytearray()
    inv = 64.0 / size
    aa = inv * 0.9
    for y in range(size):
        raw.append(0)
        gy = (y + 0.5) * inv
        for x in range(size):
            gx = (x + 0.5) * inv
            grad_t = clamp((gx + gy) / 128.0)
            accent = mix_rgb(CYAN, EMERALD, grad_t)

            d_box = sd_rounded_box(gx, gy, 32.0, 32.0, 26.5, 26.5, 13.5)
            px = (0.0, 0.0, 0.0, 0.0)

            a_bg = clamp(0.5 - d_box / aa)
            if a_bg > 0.0:
                bg_col = mix_rgb(BG_INNER, BG, clamp(gy / 64.0))
                px = blend(px, bg_col, a_bg)

            d_ring = abs(d_box + 1.5) - 1.5
            a_ring = clamp(0.5 - d_ring / aa)
            if a_ring > 0.0:
                px = blend(px, accent, a_ring)

            d_tri = sd_triangle(gx, gy, 27.0, 19.0, 47.0, 32.0, 27.0, 45.0)
            a_tri = clamp(0.5 - d_tri / aa)
            if a_tri > 0.0:
                px = blend(px, accent, a_tri)

            d_line = sd_segment(gx, gy, 18.4, 21.0, 18.4, 43.0) - 1.4
            a_line = clamp(0.5 - d_line / aa)
            if a_line > 0.0:
                px = blend(px, accent, a_line)

            d_c1 = math.hypot(gx - 18.4, gy - 21.0) - 4.2
            a_c1 = clamp(0.5 - d_c1 / aa)
            if a_c1 > 0.0:
                px = blend(px, CYAN, a_c1)

            d_c2 = math.hypot(gx - 18.4, gy - 43.0) - 4.2
            a_c2 = clamp(0.5 - d_c2 / aa)
            if a_c2 > 0.0:
                px = blend(px, EMERALD, a_c2)

            raw.append(int(clamp(px[0] / 255.0) * 255.0 + 0.5))
            raw.append(int(clamp(px[1] / 255.0) * 255.0 + 0.5))
            raw.append(int(clamp(px[2] / 255.0) * 255.0 + 0.5))
            raw.append(int(clamp(px[3]) * 255.0 + 0.5))

    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )

# Render each unique resolution once and map to standard macOS ICNS PNG OSTypes.
png_by_size = {sz: render_png(sz) for sz in (16, 32, 64, 128, 256, 512)}
entries = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"ic11", 32),   # 16x16@2x
    (b"icp6", 64),
    (b"ic12", 64),   # 32x32@2x
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic13", 256),  # 128x128@2x
    (b"ic09", 512),
    (b"ic14", 512),  # 256x256@2x
]

body = bytearray()
for ostype, sz in entries:
    png = png_by_size[sz]
    body.extend(ostype)
    body.extend(struct.pack(">I", 8 + len(png)))
    body.extend(png)

icns = b"icns" + struct.pack(">I", 8 + len(body)) + bytes(body)
with open(out_path, "wb") as f:
    f.write(icns)
PYEOF

echo "==> Assembling LocalPeer.app bundle (v${PLIST_VERSION})..."
cp "${APP_BIN}" "${APP_BUNDLE}/Contents/MacOS/LocalPeer"
cp "${DAEMON_BIN}" "${APP_BUNDLE}/Contents/MacOS/localpeerd"
chmod +x "${APP_BUNDLE}/Contents/MacOS/LocalPeer" "${APP_BUNDLE}/Contents/MacOS/localpeerd"

cp LICENSE-MIT LICENSE-APACHE "${APP_BUNDLE}/Contents/Resources/"
cp -R extensions/browser-companion/. "${APP_BUNDLE}/Contents/Resources/browser-companion/"

cat > "${APP_BUNDLE}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>LocalPeer</string>
  <key>CFBundleDisplayName</key>
  <string>LocalPeer</string>
  <key>CFBundleIdentifier</key>
  <string>io.github.ricafort.LocalPeer</string>
  <key>CFBundleVersion</key>
  <string>${PLIST_VERSION}</string>
  <key>CFBundleShortVersionString</key>
  <string>${PLIST_VERSION}</string>
  <key>CFBundleExecutable</key>
  <string>LocalPeer</string>
  <key>CFBundleIconFile</key>
  <string>LocalPeer</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>LSMinimumSystemVersion</key>
  <string>12.0</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.video</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key>
      <string>io.github.ricafort.LocalPeer.uri</string>
      <key>CFBundleURLSchemes</key>
      <array>
        <string>localpeer</string>
      </array>
    </dict>
  </array>
</dict>
</plist>
EOF

# Stage standalone files for the .tar.gz portable archive as well.
cp "${DAEMON_BIN}" "${STAGE_DIR}/localpeerd"
chmod +x "${STAGE_DIR}/localpeerd"
cp LICENSE-MIT LICENSE-APACHE "${STAGE_DIR}/"
cp -R extensions/browser-companion/. "${STAGE_DIR}/browser-companion/"
cp "${SCRIPT_DIR}/install-macos.sh" "${STAGE_DIR}/install-macos.sh"
cp "${SCRIPT_DIR}/uninstall-macos.sh" "${STAGE_DIR}/uninstall-macos.sh"
chmod +x "${STAGE_DIR}/install-macos.sh" "${STAGE_DIR}/uninstall-macos.sh"

cat > "${STAGE_DIR}/README-QUICKSTART.txt" <<'EOF'
LocalPeer — Sovereign Peer-to-Peer Video & Studio (macOS)
=========================================================

EASIEST INSTALL (Zero Gatekeeper Warning — Recommended):
  Run this 1-line installer in Terminal (installs LocalPeer.app to Applications,
  registers localpeer:// links, and installs the `localpeerd` CLI):

    curl -fsSL https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-macos.sh | sh

  Or from this extracted folder:
    ./install-macos.sh

MANUAL INSTALL (From .dmg or .tar.gz):
  1. Drag `LocalPeer.app` into your `Applications` folder.
  2. Double-click `LocalPeer.app`.
     - Your default browser opens http://127.0.0.1:4780 automatically.
     - LocalPeer keeps seeding quietly from the macOS Menu Bar even after you
       close the browser tab (click the Menu Bar icon to reopen, toggle Start
       at Login, or Quit).
  3. NOTE ON UNSIGNED OPEN-SOURCE BUILDS (macOS Gatekeeper):
     If macOS displays `"LocalPeer" Not Opened` after downloading via a browser:
       - Option A: Open System Settings -> Privacy & Security -> scroll down
         and click "Open Anyway" next to LocalPeer.
       - Option B: Run in Terminal:
           xattr -cr /Applications/LocalPeer.app
         and then open LocalPeer.app normally.

NEXT STEPS:
  - Back up your `LP1-...` Recovery Key in Studio -> 6. Customization -> Reveal Key.
  - Your identity and BLAKE3 vault live in: ~/Library/Application Support/LocalPeer
  - Load `browser-companion` in Chrome/Brave/Edge (chrome://extensions -> Developer Mode
    -> Load unpacked) for 1-click YouTube Lifeboat switching & post-ban recovery.
  - Run a 24/7 headless seedbox with:
      localpeerd --vault ./seedbox start --pin-budget-gb 50 --mirror <YOUR_CHANNEL_ID>
EOF

# Code signing (Developer ID if configured; otherwise clean ad-hoc signature for Apple Silicon).
sign_binary() {
  local target_path="$1"
  if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
    codesign --force --options runtime --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${target_path}"
  else
    codesign --force --sign - "${target_path}"
  fi
}

echo "==> Signing LocalPeer.app and localpeerd..."
sign_binary "${APP_BUNDLE}/Contents/MacOS/localpeerd"
sign_binary "${APP_BUNDLE}/Contents/MacOS/LocalPeer"
if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
  codesign --force --options runtime --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${APP_BUNDLE}"
  codesign --verify --deep --strict --verbose=2 "${APP_BUNDLE}"
else
  codesign --force --deep --sign - "${APP_BUNDLE}"
  codesign --verify --deep --strict "${APP_BUNDLE}"
fi
sign_binary "${STAGE_DIR}/localpeerd"

# Optional Apple notarization helper (runs automatically when Apple credentials are configured).
notarize_artifact() {
  local artifact="$1"
  if [ -n "${APPLE_NOTARY_PROFILE:-}" ]; then
    xcrun notarytool submit "${artifact}" --keychain-profile "${APPLE_NOTARY_PROFILE}" --wait
  else
    xcrun notarytool submit "${artifact}" \
      --apple-id "${APPLE_ID}" \
      --password "${APPLE_APP_SPECIFIC_PASSWORD}" \
      --team-id "${APPLE_TEAM_ID}" \
      --wait
  fi
}

WILL_NOTARIZE=0
if [ -n "${APPLE_SIGNING_IDENTITY:-}" ] && {
  [ -n "${APPLE_NOTARY_PROFILE:-}" ] || {
    [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_APP_SPECIFIC_PASSWORD:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ]
  }
}; then
  WILL_NOTARIZE=1
fi

# Notarize and staple `LocalPeer.app` BEFORE building the `.dmg` so the `.app` embedded inside
# the disk image carries its stapled Apple notarization ticket for offline Gatekeeper checks.
if [ "${WILL_NOTARIZE}" -eq 1 ]; then
  echo "==> Submitting LocalPeer.app for Apple notarization..."
  APP_NOTARY_ZIP="${ICON_WORK}/LocalPeer-app-notary.zip"
  ditto -c -k --keepParent "${APP_BUNDLE}" "${APP_NOTARY_ZIP}"
  notarize_artifact "${APP_NOTARY_ZIP}"
  xcrun stapler staple "${APP_BUNDLE}"
fi

# Build drag-to-Applications DMG using native macOS hdiutil (from the signed/stapled bundle).
echo "==> Creating macOS disk image (${DMG_PATH})..."
mkdir -p "${DMG_STAGE}"
cp -R "${APP_BUNDLE}" "${DMG_STAGE}/LocalPeer.app"
ln -s /Applications "${DMG_STAGE}/Applications"
cp -R "${STAGE_DIR}/browser-companion" "${DMG_STAGE}/browser-companion"
cp "${STAGE_DIR}/README-QUICKSTART.txt" "${STAGE_DIR}/LICENSE-MIT" "${STAGE_DIR}/LICENSE-APACHE" "${DMG_STAGE}/"

hdiutil create \
  -volname "LocalPeer ${PLIST_VERSION}" \
  -srcfolder "${DMG_STAGE}" \
  -ov \
  -format UDZO \
  "${DMG_PATH}" >/dev/null

if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
  codesign --force --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${DMG_PATH}"
fi

if [ "${WILL_NOTARIZE}" -eq 1 ]; then
  echo "==> Submitting macOS .dmg for Apple notarization..."
  notarize_artifact "${DMG_PATH}"
  xcrun stapler staple "${DMG_PATH}"
else
  echo "==> Skipping Apple notarization (ad-hoc unsigned build; set APPLE_SIGNING_IDENTITY + notary secrets to enable)."
fi

# Package final .tar.gz AFTER signing/stapling so the archived .app carries any stapled ticket.
echo "==> Creating portable macOS tarball (${TAR_PATH})..."
tar -czf "${TAR_PATH}" -C "${DIST_DIR}" "${BUNDLE_NAME}"

# Record SHA-256 verification checksums.
(
  cd "${DIST_DIR}"
  shasum -a 256 "${BUNDLE_NAME}.dmg" "${BUNDLE_NAME}.tar.gz" > "${CHECKSUM_PATH}"
)

rm -rf "${DMG_STAGE}"

echo ""
echo "Packaged macOS release cleanly:"
echo "  App Bundle : ${APP_BUNDLE}"
echo "  DMG Image  : ${DMG_PATH}"
echo "  Tarball    : ${TAR_PATH}"
echo "  Checksums  : ${CHECKSUM_PATH}"
cat "${CHECKSUM_PATH}"

