# LocalPeer Companion — Browser Extension (Chrome, Brave, Edge & Firefox)

> **100% Free & Open Source (`MIT OR Apache-2.0`) · Zero Central Servers · Zero YouTube API Keys · Zero Telemetry**

## What It Does
1. **Auto-Detects `localpeer:@handle#tag` & `localpeer://` Creator Links:** Whenever a creator puts `localpeer:@mychannel#xxxx`, `localpeer://channel/<64-hex>`, or `localpeer://watch/<64-hex>/<64-hex>` in their YouTube bio or video description, a floating obsidian/cyan pill lets you jump directly into their sovereign LocalPeer P2P channel.
2. **Deleted, 404 & Terminated Channel Lifeboat Rescue:** Detects unavailable, removed, 404, age-gated, or terminated YouTube videos/channels and offers 1-click (or opt-in automatic) redirection to the creator's LocalPeer P2P archive.
3. **100% Local Loopback Only:** Talks strictly to your own `127.0.0.1:4780..4783` LocalPeer desktop app. Never sends your browsing history to any remote server.

---

## Install Unpacked (1 Minute)

### Chrome / Brave / Edge / Arc
1. Open `chrome://extensions` (or `brave://extensions` / `edge://extensions`).
2. Toggle **Developer mode** ON (top right).
3. Click **Load unpacked** and select this `extensions/browser-companion/` folder.

### Firefox (Temporary Add-on or Signed `.xpi`)
1. Package the Firefox build (`./scripts/package-extension.sh` or `.\scripts\package-extension.ps1`) → produces `dist/localpeer-companion-firefox.xpi`.
2. Open `about:debugging#/runtime/this-firefox` → **Load Temporary Add-on…** → select `dist/localpeer-companion-firefox.xpi` (or swap `manifest.firefox.json` as `manifest.json`).

---

## Package for Firefox Add-ons (AMO) & GitHub Releases

- **Windows (PowerShell):**
  ```powershell
  .\scripts\package-extension.ps1
  ```
- **macOS / Linux:**
  ```bash
  ./scripts/package-extension.sh
  ```

Outputs:
- `dist/localpeer-companion-firefox.xpi` — recommended distribution via **Firefox Add-ons (AMO)** and direct GitHub Releases.
- `dist/localpeer-companion-chrome.zip` — portable unpacked archive distributed directly via GitHub Releases for Chrome / Brave / Edge / Arc users (*Developer mode → Load unpacked*).
