#!/usr/bin/env bash
# Package LocalPeer Companion MV3 extension for Chrome Web Store (.zip) & Firefox AMO (.xpi)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC="${ROOT}/extensions/browser-companion"
DIST="${ROOT}/dist"
mkdir -p "${DIST}"

# 1. Chrome / Brave / Edge (.zip)
CHROME_STAGE="${DIST}/_stage-chrome"
rm -rf "${CHROME_STAGE}" "${DIST}/localpeer-companion-chrome.zip"
mkdir -p "${CHROME_STAGE}/icons"
cp "${SRC}/manifest.json" "${SRC}/background.js" "${SRC}/content.js" "${SRC}/popup.html" "${SRC}/popup.js" "${CHROME_STAGE}/"
cp "${SRC}/icons/"* "${CHROME_STAGE}/icons/"
(cd "${CHROME_STAGE}" && zip -qr "${DIST}/localpeer-companion-chrome.zip" .)
rm -rf "${CHROME_STAGE}"

# 2. Firefox AMO (.xpi)
FF_STAGE="${DIST}/_stage-firefox"
rm -rf "${FF_STAGE}" "${DIST}/localpeer-companion-firefox.xpi"
mkdir -p "${FF_STAGE}/icons"
cp "${SRC}/manifest.firefox.json" "${FF_STAGE}/manifest.json"
cp "${SRC}/background.js" "${SRC}/content.js" "${SRC}/popup.html" "${SRC}/popup.js" "${FF_STAGE}/"
cp "${SRC}/icons/"* "${FF_STAGE}/icons/"
(cd "${FF_STAGE}" && zip -qr "${DIST}/localpeer-companion-firefox.xpi" .)
rm -rf "${FF_STAGE}"

echo "Packaged:"
echo "  Chrome/Brave/Edge -> ${DIST}/localpeer-companion-chrome.zip"
echo "  Firefox AMO       -> ${DIST}/localpeer-companion-firefox.xpi"
