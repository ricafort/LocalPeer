# Bridging & Closing the Gap With PeerTube — Zero-Central-Server Engineering Plan

> Last updated: December 2026 · Target Milestones: `v0.5.0` – `v0.6.0`
> **Positioning:** *Bridge, Not Rival.* LocalPeer respects PeerTube & the Fediverse as an allied open-web discovery funnel while keeping 100% of LocalPeer's serverless invariants (`AGENTS.md`): **`MIT OR Apache-2.0`**, **zero central LocalPeer servers**, **zero server landlords**, **zero global ban lists**, and **100% Ed25519 key sovereignty**.
> See also: [`fediverse_and_wot_search_plan.md`](./fediverse_and_wot_search_plan.md).

---

## 1. Honest Comparison: LocalPeer vs. PeerTube

| Dimension | LocalPeer | PeerTube |
| :--- | :--- | :--- |
| **Architecture** | Local-first P2P desktop app + Rust seedbox (`iroh 1.5` QUIC, Mainline DHT, `iroh-blobs` + BLAKE3) | Federated web servers (ActivityPub + Node.js + PostgreSQL + Redis + Nginx, WebTorrent/WebRTC HLS) |
| **Identity & Ownership** | Cryptographic Ed25519 keypair (`@handle#tag`, `LP1-...` recovery key) — no admin can suspend your channel or take subscribers | Server-hosted account (`@user@instance.tld`) — instance admin can ban accounts, shut down the server, or be defederated |
| **Setup & Ops** | 1 desktop binary or 1 Rust daemon (`localpeerd`); zero PostgreSQL/Redis/Nginx required | Linux server, domain, TLS/Nginx, PostgreSQL, Redis, and ongoing server admin (or trusting a third-party instance) |
| **License** | `MIT OR Apache-2.0` (permissive) | `AGPLv3` (strong copyleft) |
| **Creator Monetization & Backup** | Built-in 0%-cut multi-sponsors, `XChaCha20-Poly1305` supporter passes, 0%-cut SuperChats, offline Google Takeout `.zip` & YouTube Lifeboat | External links / third-party plugins |
| **On-Device AI & Search** | Local GPU AV1, local Whisper `.vtt`, local `tantivy` search, MCP server | Server-side FFmpeg; centralized Sepia Search index |

---

## 2. The 5 Honest Gaps Where PeerTube Leads Today — & Zero-Server Fixes

### Gap 1: Network Privacy (Home IP Exposure Over Direct UDP)
- **Why PeerTube currently wins:** Viewing a PeerTube video over plain HTTPS (with WebRTC P2P disabled) hides the viewer's home IP from other viewers. Direct QUIC hole-punching in P2P reveals connected peers' public IP addresses.
- **Zero-Server Fix (`v0.5.0` — Priority 1):**
  - Expose **`NodeConfig.relay_only: bool`** backed directly by `iroh 1.5`'s `EndpointBuilder::clear_ip_transports()`, and automatically skip `MdnsAddressLookup` when `relay_only` is enabled so neither public nor LAN IP addresses are advertised.
  - Persist `relay_only` in `<data_dir>/network_settings.json` (`GET/POST /api/network/settings`), expose `--relay-only` in `localpeer-app` and `localpeerd`, and add a 1-click **"Privacy Mode: Hide Home IP (Relay-Only)"** toggle in **Studio → Customization → Network**.
  - Works with both default public relays and creator self-hosted `--relay-url` (`deploy/iroh-relay/docker-compose.yml`).

### Gap 2: Viewer Friction (Instant Browser & iPhone Playback Without Installing an App)
- **Why PeerTube currently wins:** Sharing a PeerTube URL plays immediately in Chrome, Safari, iPhone, or Android with zero install.
- **Zero-Server Fix (`v0.5.0` — Priority 2, Two-Pronged):**
  1. **Instant Web Watch in `docs/index.html` (Zero LocalPeer Backend):**
     - Support an optional creator-supplied mirror parameter (`#watch/<creator>/<blob>?m=<mirror_base>` or `&m=<mirror_base>`) pointing to the creator's own passive **Cloudflare R2** (10 GB free, \$0 egress forever) or **Blossom** HTTP mirror.
     - Automatically include the creator's configured mirror URL when generating Share links in Studio.
     - On `docs/index.html`, if a mirror is present, immediately render an embedded HTML5 `<video controls playsinline>` player (instant iPhone/Android/Chrome playback!) alongside the **Open in LocalPeer P2P App** button for full swarming, subscriptions, and 0%-cut tipping.
  2. **Optional Public Read-Only Web Watch Server in `localpeerd` (`--public-web <bind>`):**
     - Add a lightweight, zero-JS-framework, read-only public web mode to `localpeerd` (e.g., `localpeerd start --public-web 0.0.0.0:8080`, ideal behind Cloudflare Tunnel, Tailscale Funnel, Caddy, or Nginx):
       - `GET /` — Clean dark Obsidian/Cyan channel home page listing all public videos with thumbnails and durations.
       - `GET /watch/<slug>` — Instant browser & mobile `<video>` watch page with **OpenGraph (`og:title`, `og:description`, `og:image`, `twitter:card`)** tags for rich X/Discord/iMessage previews, chapters, sponsor cards, and a 1-click `localpeer://watch/...` P2P upgrade button.
       - `GET /media/<blob_hex>` — Streams locally stored public blobs with native HTTP `206 Partial Content` range seeking (strictly serving only published, non-members-only public catalog blobs/thumbnails/captions — never private keys or encrypted passes!).
       - `GET /rss.xml` — Standard Atom/RSS feed so any RSS reader, podcast client, or Fediverse bridge can subscribe automatically.

### Gap 3: Always-Online by Default (24/7 Availability When Creator's Laptop Sleeps)
- **Why PeerTube currently wins:** Hosted on a 24/7 web server by default.
- **Zero-Server Fix (`v0.5.0` – `v0.6.0` — Priority 3):**
  - **1-Click Auto-Mirror to Creator's Own R2 / Blossom Bucket:** Add S3-compatible / Blossom PUT upload in Studio so publishing a video automatically syncs a BLAKE3-verified copy to the creator's free Cloudflare R2 bucket (10 GB free + \$0 egress) for 24/7 availability + instant mobile web playback.
  - **1-Click Fan Co-Seed Guild & Seedbox Templates:** Surface 1-click "Help Co-Seed This Channel" controls in the Viewer UI and publish multi-arch `ghcr.io/ricafort/localpeerd:latest` Docker images for Umbrel, CasaOS/ZimaOS, Synology/UGREEN NAS, and \$4/mo VPS hosts.

### Gap 4: Discovery, Google SEO & Social Preview Cards
- **Why PeerTube currently wins:** Public HTML pages are indexed by Google/Bing and federate into Mastodon feeds.
- **Zero-Server Fix (`v0.5.0` – `v0.6.0` — Priority 4):**
  - **`localpeerd --public-web`** immediately gives self-hosters Google-indexable `/watch/<slug>` HTML pages, `og:image` social cards, and `/rss.xml`.
  - **1-Click "Export Static Channel Site" in Studio:** Generates a standalone static folder (`index.html`, `watch/<slug>.html`, `rss.xml`, `sitemap.xml`, `.nojekyll`, `.well-known/localpeer.json`) with OpenGraph tags, chapters, and Whisper transcripts ready to host for **\$0/month** on GitHub Pages or Cloudflare Pages.
  - **Optional Fediverse/Mastodon Bridge:** Expose static ActivityPub outbox / RSS-to-Mastodon webhook templates so PeerTube/Mastodon audiences can discover LocalPeer videos.

### Gap 5: Ecosystem & Distribution Maturity
- **Why PeerTube currently wins:** 8+ years of community adoption, mobile apps, and package distribution.
- **Zero-Server Fix (`v0.6.0` – `v1.0` — Priority 5):**
  - Native package managers: **Homebrew Cask tap** (macOS), **`winget`** (Windows), **AppImage/Flatpak** (Linux), and **Umbrel / CasaOS App Store PRs**.
  - **Mobile Viewer App:** Installable PWA served directly by `localpeerd --public-web` / Static Channel Export, followed by native Tauri v2 iOS/Android P2P viewer.
  - **Bridge Into Existing Tools:** Continue expanding zero-lock-in bridges (Google Takeout, FreeTube, NewPipe, OPML, Atom RSS, OBS RTMP, Ko-fi/Stripe webhooks, Nostr NIP-71/Blossom, MCP).

---

## 3. Execution Tracker

- [x] **Plan & Architecture Documented** (`artifacts/peertube_gap_closure_plan.md` + `artifacts/scale_and_roadmap.md`)
- [x] **Phase A (Priority 1 — Privacy Mode):** `NodeConfig.relay_only` (`iroh` `clear_ip_transports()`), `network_settings.json`, `--relay-only` CLI flags, Studio toggle, and offline test
- [x] **Phase B (Priority 2 — Instant Browser Playback):** `docs/index.html` instant mirror `<video>` player + `localpeerd --public-web` read-only channel/watch/media/RSS/OpenGraph server + offline tests
- [x] **Phase C (Priority 3 — 24/7 Zero-Cost Mirroring):** 1-click Cloudflare R2 / S3 SigV4 & Blossom auto-mirror uploader (`crates/localpeer-bridge/src/mirror_upload.rs`, `localpeerd mirror-sync`, Studio auto-mirror on publish + catalog backfill), 1-click **Help Co-Seed Channel** button in Watch UI, multi-arch `ghcr.io/ricafort/localpeerd` (`amd64` + `arm64`) Docker workflow, and updated Umbrel/CasaOS manifests
- [x] **Phase D (Priority 4 — Free SEO, Static Export & Fediverse Bridge):** 1-click Static Channel Site export (`index.html`, `watch/<slug>.html`, `og:image`, Whisper transcripts, `sitemap.xml`, `rss.xml`, `.nojekyll`, `.well-known/localpeer.json` + `.zip` download & `localpeerd export-site` CLI) + clean-room read-only **WebFinger & ActivityPub discovery bridge** (`/.well-known/webfinger`, `/ap/actor.json`, `/ap/outbox.json` on both `--public-web` and Static Site Export)
- [x] **Phase E (Priority 5 — Packaging, Creator QA & Mobile):** Installable Mobile PWA (`manifest.webmanifest`, `icon.svg`, range-safe `sw.js`), **1-Click In-Place Video Replacement**, **256 KiB Citation Show Notes**, **Outbound Mastodon/Bluesky Announcer**, **v0.7.4 Zero-Install Creator Web Links Wizard** (`public_base_url` + `/watch/<slug>.html` parity), **Linux 1-line installer** (`scripts/install-linux.sh`), **Homebrew Cask & `winget` manifests** (`packaging/`), and **CI version-sync gate** (`scripts/check-version-sync.sh`) **done**; next: publish Homebrew tap, submit `winget`/Umbrel/CasaOS App Store PRs, and explore creator-hosted `iroh` WASM web player / optional Tauri Mobile viewer
