# Official 1-Click App Store Submission Guide (Umbrel & CasaOS / ZimaOS)

> Copy-ready submission packages for:
> 1. **Umbrel Official App Store:** `https://github.com/getumbrel/umbrel-apps`
> 2. **CasaOS / ZimaOS Official App Store:** `https://github.com/IceWhaleTech/CasaOS-AppStore`

---

## 1. Umbrel App Store PR (`getumbrel/umbrel-apps`)

### Step A — Fetch the exact multi-arch `@sha256:` digest for `v0.8.0`
Umbrel CI requires every image to be pinned with both version tag AND multi-arch manifest-list digest (`ghcr.io/ricafort/localpeerd:0.8.0@sha256:<digest>`):

```bash
docker buildx imagetools inspect ghcr.io/ricafort/localpeerd:0.8.0
```
Copy the top-level `Digest: sha256:...` into `localpeer/docker-compose.yml` (`image: ghcr.io/ricafort/localpeerd:0.8.0@sha256:<digest>`).

### Step B — Copy package & run Umbrel's official linter
```bash
# Fork https://github.com/getumbrel/umbrel-apps, then:
git clone https://github.com/<YOUR_USER>/umbrel-apps.git
cd umbrel-apps
git checkout -b add-localpeer
cp -r /path/to/LocalPeer/deploy/umbrel/localpeer ./localpeer
npm ci
npm run lint:apps -- localpeer --check-images
git diff --check
git add localpeer
git commit -m "Add LocalPeer Seedbox (v0.8.0)"
git push -u origin add-localpeer
```

### Step C — Ready-to-Paste Umbrel PR Title & Description
- **PR Title:** `Add LocalPeer Seedbox (v0.8.0)`
- **PR Body:**
```markdown
### App Overview
- **App:** LocalPeer Seedbox (`v0.8.0`)
- **Upstream Repository:** https://github.com/ricafort/LocalPeer
- **Website:** https://ricafort.github.io/LocalPeer/
- **License:** Dual-licensed `MIT OR Apache-2.0`
- **Multi-Arch Image:** `ghcr.io/ricafort/localpeerd:0.8.0` (`linux/amd64` + `linux/arm64`, pinned by multi-arch digest)

### What LocalPeer Seedbox Does
LocalPeer is a zero-server peer-to-peer video publishing & creator channel platform built in Rust on `iroh 1.5` (QUIC + BLAKE3 verified streaming). Running LocalPeer Seedbox on umbrelOS keeps a creator's videos, Markdown devlogs, and signed asset drops online 24/7 inside a strict disk budget, serves a built-in read-only HTML5 watch portal (`/`, `/watch/<slug>`, `/rss.xml`, `/health`, ActivityPub discovery), and tracks honest 3-tier privacy-preserving view counts strictly locally.

### Architecture, Persistence & Security
- **Zero-SSH Browser Setup:** Opening the app on port `4780` shows live status (`● Seedbox Online`), this seedbox's Node/Channel ID, and clear 3-step setup instructions. Users can configure `LOCALPEER_MIRROR_CHANNELS`, `LOCALPEER_PIN_BUDGET_GB`, `LOCALPEER_PUBLIC_BASE_URL`, and `LOCALPEER_RELAY_ONLY` directly from umbrelOS App Settings (`environment:`).
- **Non-Root & Minimal Footprint:** Runs as `user: "1000:1000"` (`init: true`), persists all state strictly under `${APP_DATA_DIR}/data/vault:/data` (`storage.dataRoot: data`), requires **no** privileged mode, **no** Docker socket, **no** host networking, and **no** special Linux capabilities.
- **Umbrel Auth:** Default `app_proxy` authentication remains enabled.
- **Default Credentials:** None (read-only status & watch portal; no login required).

### App Store Assets (for Umbrel Gallery)
- **App Logo (SVG):** https://raw.githubusercontent.com/ricafort/LocalPeer/main/docs/favicon.svg
- **Screenshot 1 (P2P Discovery & Watch):** https://raw.githubusercontent.com/ricafort/LocalPeer/main/docs/screenshots/p2p-discovery.png
- **Screenshot 2 (Studio Publish & Vault):** https://raw.githubusercontent.com/ricafort/LocalPeer/main/docs/screenshots/studio-publish-vault.png
- **Screenshot 3 (Sovereign Creator Earn & Analytics):** https://raw.githubusercontent.com/ricafort/LocalPeer/main/docs/screenshots/studio-earn-memberships.png
```
> After opening the PR, paste the new PR URL into `umbrel-app.yml` (`submission: https://github.com/getumbrel/umbrel-apps/pull/<NUMBER>`) and push that 1-line commit.

---

## 2. CasaOS / ZimaOS App Store PR (`IceWhaleTech/CasaOS-AppStore`)

### Step A — Copy package & run official build validation
```bash
# Fork https://github.com/IceWhaleTech/CasaOS-AppStore, then:
git clone https://github.com/<YOUR_USER>/CasaOS-AppStore.git
cd CasaOS-AppStore
git checkout -b add-localpeer
mkdir -p Apps/LocalPeer
cp -r /path/to/LocalPeer/deploy/casaos/localpeer/* Apps/LocalPeer/
./scripts/build_dist.sh
git add Apps/LocalPeer
git commit -m "feat(app): add LocalPeer Seedbox v0.8.0"
git push -u origin add-localpeer
```

### Step B — Ready-to-Paste CasaOS / ZimaOS PR Title & Description
- **PR Title:** `feat(app): add LocalPeer Seedbox (v0.8.0)`
- **PR Body:**
```markdown
### Summary
- **Type:** New App (`Apps/LocalPeer`)
- **Upstream:** https://github.com/ricafort/LocalPeer (`MIT OR Apache-2.0`)
- **Image:** `ghcr.io/ricafort/localpeerd:0.8.0` (multi-arch `linux/amd64` + `linux/arm64`)

### What Changed
- Added `Apps/LocalPeer/docker-compose.yml` conforming to the v2 `x-casaos` schema (`id: io.github.ricafort.localpeer`, port `4780`, `/DATA/AppData/$AppID/vault:/data`, `user: "1000:1000"`, `128M` memory reservation).
- Added `icon.svg`, `thumbnail.png`, and `screenshot-1..3.png`.
- Exposed GUI environment variables (`LOCALPEER_MIRROR_CHANNELS`, `LOCALPEER_PIN_BUDGET_GB`, `LOCALPEER_MAX_UPLOAD_MBPS`, `LOCALPEER_PUBLIC_BASE_URL`, `LOCALPEER_RELAY_ONLY`) for zero-SSH setup on ZimaBoard / ZimaCube / CasaOS.

### Validation
- Validated compose build & metadata output via `./scripts/build_dist.sh` (`dist/index.json` and `dist/apps/io.github.ricafort.localpeer/` generated cleanly).
- Verified `/`, `/health`, `/rss.xml`, and HTTP 206 media streaming against `localpeerd` v0.8.0.
```
