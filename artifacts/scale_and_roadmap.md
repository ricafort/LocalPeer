# LocalPeer — `iroh 1.5` Traffic Scalability Architecture & Master To-Do Roadmap

> **Purpose:** Engineering truth table for scaling LocalPeer from **100 early adopters → 100,000+ active nodes** on `iroh 1.5` without ever introducing a central video server or YouTube-style CDN bills — paired with a prioritized engineering roadmap.
>
> For end-user setup & 24/7 hardware guides, see [`docs/USER_MANUAL.md`](../docs/USER_MANUAL.md) and [`docs/HARDWARE_GUIDE.md`](../docs/HARDWARE_GUIDE.md).

---

## 1. Can `iroh 1.5` Handle Viral Traffic? (Honest Architecture Breakdown)

**Yes — architecturally.** Unlike traditional YouTube clones (which pay punishing egress bills the moment a 4K video goes viral), `iroh 1.5` gives LocalPeer three built-in scaling superpowers:
1. **Direct QUIC NAT Hole-Punching:** ~85–90% of residential peers punch direct UDP/QUIC tunnels and exchange bytes peer-to-peer with **zero central bandwidth cost**.
2. **BLAKE3 + Bao Verified Streaming (`iroh-blobs 0.105`):** Every 16 KiB chunk group is cryptographically verified against the immutable `BlobHash`. Any co-seeding fan, home server, or cheap mirror can legally & safely serve chunks without being able to tamper with a single frame.
3. **Serverless Mainline DHT (`iroh-mainline-address-lookup 0.6` + `pkarr 9.0`):** Peer lookup piggybacks on the 10–20M+ node global BitTorrent Mainline DHT at \$0/month to LocalPeer.

### Traffic Tier Matrix (Current `v0.4.x` Reality vs. Scale Upgrades)

| Scale Tier | Concurrent Viewers / Active Nodes | What Works Today (`v0.4.x`) | Where Bottlenecks Hit | Engineering Fix & Cost |
| :--- | :--- | :--- | :--- | :--- |
| **Tier 1: Early Traction** | 1–500 concurrent viewers per channel; < 5,000 total nodes | Works out of the box on `iroh 1.5` + LAN mDNS + Mainline DHT + n0 default relays. | Creator's home upload pipe (e.g., 25–50 Mbps supports ~5–10 concurrent 1080p viewers directly from a home PC). | Creator runs a \$5/mo 1 Gbps VPS `localpeerd` seedbox, or fans enable Auto-Pinning. |
| **Tier 2: Viral Video / Popular Live Stream** | 500–5,000+ concurrent viewers on one video or livestream | `HttpRangeGateway` & `ChunkedBlobLive` function cleanly on LAN & small rooms. | 1. **`gateway.rs` single-source fetch:** `ensure_range_present` dials only `hint.creator`.<br>2. **`live.rs` direct broadcaster fan-out & RAM buffer:** `ChunkedBlobLive` serves segments from one node and accumulates live segments in memory until `end_stream`. | 1. Upgrade `gateway.rs` to **multi-peer Bao chunk swarming** + passive HTTP/R2 `blossom_mirrors` fallback.<br>2. Add **P2P tree/mesh segment re-seeding** (or **`iroh-live` / MoQ**) + disk-backed VOD concatenation. |
| **Tier 3: Mass Platform Scale** | 10,000–100,000+ total online nodes | Global discovery works for small/medium meshes. | 3. **n0's free default relays (~10–15% strict NAT/CGNAT fallback):** n0 rate-limits heavy video bandwidth on public relays.<br>4. **Global gossip & DHT slot congestion:** `global_directory_topic_id()` puts all public nodes in one gossip room, and the single 1,000-byte BEP-44 `"global"` DHT slot caps at ~25–30 `ChannelId`s. | 3. Deploy **2–4 community/LocalPeer `iroh-relay` boxes** (Hetzner/OVH ~\$10–\$20/mo each, stateless packet forwarding) via `RelaySetting::Custom`.<br>4. Shard discovery strictly into **`tag_topic_id("#topic")`** + per-channel topics + time/topic-sharded DHT buckets. |

---

## 2. The 4 Concrete `iroh 1.5` Scaling Upgrades (File-Level Blueprint)

### Upgrade A — Multi-Peer Swarm Chunk Fetching + Passive Blossom/R2 Mirror Fallback
- **Target File:** `crates/localpeer-node/src/gateway.rs` (`ensure_range_present`, `RemoteBlobHint`)
- **Current Behavior (`v0.4.x`):** `RemoteBlobHint` stores a single `creator: ChannelId`, so every 2 MiB Bao range request dials only the creator's `EndpointAddr`.
- **Target Architecture (`v0.5.0`):**
  1. Expand `RemoteBlobHint` to hold an ordered list of candidate seeders (`creator` + discovered co-seeding fans/seedboxes advertising the blob hash over gossip/sync) + optional `blossom_mirrors: Vec<String>` (already present on `ChannelProfile` in `localpeer-proto`!).
  2. When fetching a missing 2 MiB window, attempt direct QUIC fetch across healthy candidate peers (preferring lowest RTT / LAN peers, failing over automatically on timeout or saturation).
  3. If all P2P seeders are temporarily offline or saturated during a massive spike, fall back cleanly to verified HTTP `Range:` downloads from the creator's own passive **Blossom / Cloudflare R2 / Backblaze B2** mirror, verifying every chunk against the exact BLAKE3/Bao root hash before serving to `<video>`.

### Upgrade B — Scalable Live Streaming (`ChunkedBlobLive` → P2P Mesh / `iroh-live` MoQ)
- **Target File:** `crates/localpeer-node/src/live.rs` (`ChunkedBlobLive`, `LiveTransport` trait)
- **Current Behavior (`v0.4.x`):**
  - Broadcaster stores 2-second CMAF blobs in `FsStore` AND keeps raw bytes in `active_streams: BTreeMap<u64, Vec<u8>>` in RAM until `end_stream()`. (A 4-hour 6 Mbps stream would consume ~10.8 GB RAM!)
  - Live viewers fetch segments directly from the broadcaster.
- **Target Architecture (`v0.5.0` – `v0.6.0`):**
  1. **Immediate (`v0.5.0`) — Disk-Backed VOD Finalization:** Store only `BTreeMap<u64, BlobHash>` in `active_streams` (zero segment bytes in RAM) and stream-concatenate blobs from `FsStore` into the finalized VOD replay on `end_stream()`.
  2. **Immediate (`v0.5.0`) — Viewer Re-Seeding Mesh:** As viewers download live segment `seq`, announce availability on the stream's per-channel `iroh-gossip` topic so newly arriving / downstream viewers fetch segments from sibling viewers as well as the broadcaster.
  3. **Next (`v0.6.0`) — `MoqIrohLive` (`iroh-live` Media-over-QUIC):** Plug n0's `iroh-live` MoQ peer-tree relay directly behind the existing `LiveTransport` trait for sub-second latency and 10,000+ viewer fan-out.

### Upgrade C — Self-Hosted / Community `iroh-relay` Fleet (Eliminating Free-Relay Throttling)
- **Target Files:** `crates/localpeer-node/src/node.rs` (`NodeConfig` / `RelaySetting`), `apps/localpeer-app/src/lib.rs`, `deploy/`
- **Why:** ~10–15% of users sit behind symmetric NAT, corporate firewalls, or mobile CGNAT and rely on an `iroh-relay` server. n0's free default relays are intended for dev/early adoption, not terabytes of video traffic.
- **Target Architecture (`v0.5.0`):**
  1. Expose **Custom Relay URL(s)** cleanly in Studio Settings (`RelaySetting::Custom`) so creators, companies, and community volunteers can run their own `iroh-relay` binary.
  2. Publish a 1-command `deploy/iroh-relay/docker-compose.yml` template (stateless TLS relay costing ~\$10–\$20/mo on Hetzner/OVH for 20 TB+ monthly bandwidth).
  3. Coordinate with `n0` (`number0`) once monthly active nodes cross ~5,000 to either run a dedicated LocalPeer regional relay pool (funded by GitHub Sponsors) or adopt n0's managed relay tier.

### Upgrade D — Sharded Discovery (`#topic` Gossip + Sharded DHT Buckets)
- **Target Files:** `crates/localpeer-node/src/discovery.rs`, `crates/localpeer-node/src/dht.rs`
- **Current Behavior (`v0.4.x`):** All public nodes join `global_directory_topic_id()` and share one 1,000-byte BEP-44 `"global"` DHT slot.
- **Target Architecture (`v0.5.0`):**
  1. Make **`tag_topic_id("#topic")`** (already implemented in `discovery.rs`!) the primary broadcast & subscription path—nodes join only the 3–8 topic rooms matching their channel tags and viewer interests (`#local-ai`, `#hardware`, `#gamedev`, etc.).
  2. Keep `global_directory_topic_id()` rate-limited strictly to low-frequency sampled announcements (e.g., max 1 digest/peer/15 min with micro-PoW for unknown keys).
  3. Shard BEP-44 Mainline DHT directory keys by `#topic` + rotating daily bucket (`localpeer/dir/<topic>/<day-mod-7>`) so discovery scales cleanly past 100k+ creators without 1,000-byte slot collisions.

### Upgrade E — Zero-Server Encrypted Multi-Device Sync (Easy + Ultra-Secure Design)
- **Target Files:** `crates/localpeer-proto/src/schema.rs`, `crates/localpeer-node/src/sync.rs`, `apps/localpeer-app/src/lib.rs`
- **Problem Solved:** Viewers should keep their **Subscriptions, Held `LP_PASS1` Membership Passes, Watch Later, Playlists, Mute Lists, and Watch History** seamlessly across Desktop, Laptop, and Mobile — with **zero central account database** and **zero risk of losing a creator's root `LP1-...` channel key if a phone is stolen**.
- **3-Tier Easy + Ultra-Secure Architecture (`v0.5.0` – `v0.6.0`):**
  1. **1-Click Ephemeral P2P Device Pairing (Signal / Syncthing UX):**
     - On your primary desktop, click **Pair New Device** → displays a **60-second single-use QR code / 6-word pairing code** (direct `iroh 1.5` QUIC + ephemeral X25519 key exchange).
     - On your phone or laptop, scan the QR and confirm a matching **4-digit visual safety number** on both screens (prevents man-in-the-middle or shoulder-surfing attacks).
     - Devices exchange a compact (~10–50 KB) **end-to-end encrypted (`XChaCha20-Poly1305`) `ViewerSyncBundle`** containing subscriptions, held `LP_PASS1` passes, playlists, watch history, and topic shards.
  2. **Revocable Viewer Sub-Keys (Never Expose Your Root Creator Key!):**
     - Pairing a secondary device issues a **scoped, revocable Viewer Device Key** rather than copying your root `LP1-...` channel publishing key (unless you explicitly opt into "Full Creator Device").
     - If a phone or travel laptop is lost or stolen, click **Revoke Device** on your primary PC — your creator channel stays 100% untouched.
  3. **Async Offline Sync + 1-Click `.lpsync` Fallback:**
     - **Offline-friendly sync:** Devices automatically mirror their `XChaCha20-Poly1305`-encrypted CRDT/LWW `ViewerSyncBundle` to your own 24/7 `localpeerd` home seedbox (or any passive R2/cloud folder — even the storage provider only ever sees opaque ciphertext!).
     - **Zero-network fallback:** 1-click **Export / Import Encrypted `.lpsync` File** (sealed to your `LP1-...` key or passphrase) works over USB, AirDrop, Syncthing, or Nextcloud with zero setup.

---

## 3. Relationship & Etiquette With `iroh 1.5` Creators (`n0` / number0)

- **Legal / Licensing:** No permission or contract needed (`iroh`, `iroh-blobs`, `iroh-gossip`, `irpc` are dual-licensed **`MIT OR Apache-2.0`**, matching LocalPeer).
- **Operational Etiquette:** Never silently overload n0's free default relays or `dns.iroh.link`. Introduce yourself proactively in the `iroh` Discord (`#showcase` / `#iroh-live`) so you get:
  1. Direct advice on self-hosted `iroh-relay` sizing & `iroh-live` (MoQ) integration.
  2. Official ecosystem visibility (n0 actively highlights real-world `iroh 1.5` apps to thousands of Rust/P2P developers).
  3. Early warning before hitting any public relay rate limits.

---

## 4. Master Engineering Roadmap

### Phase 1 — Public Launch Releases (`v0.4.2` & `v0.4.3` — Shipped on GitHub Releases)
- [x] **Cut & Publish `v0.4.3` Windows Release** (`https://github.com/ricafort/LocalPeer/releases/tag/v0.4.3`, loopback-only CORS + media MIME sniffing fix, **37/37 offline tests passing**).
- [x] **Public Repo + Live GitHub Pages (`https://ricafort.github.io/LocalPeer/`) + Verified `@localpeerdemos#tzcz` Tutorials (`docs/USER_MANUAL.md`).**
- [ ] **Post `v0.4.3` Showcase to `iroh` (`n0`) Discord `#showcase`** + `r/selfhosted`, `r/LocalLLaMA`, `r/rust`, and Hacker News (`Show HN`).
- [ ] **Verify GitHub Sponsors Profile** is live & linked cleanly to `.github/FUNDING.yml` (`ricafort`).

### Phase 2 — Scale Foundations, Ecosystem Bridges & Multi-Platform (`v0.5.0` — Shipped + `v0.5.x` Polish)
- [x] **Disk-Backed Live VOD Finalization (`live.rs`):** Eliminated in-memory `Vec<u8>` segment buffering (`BTreeMap<u64, iroh_blobs::Hash>` + streaming on-disk concatenation so multi-hour 4K livestreams use near-zero RAM).
- [x] **Multi-Peer Swarm Fetching, Pooled QUIC & Stall-Aware Streaming (`gateway.rs` & `node.rs`):** Persistent per-peer QUIC connection pooling, progress-aware stall watchdog (`6s` dial / `12s` stall / `45s` cap), immediate prefetched prefix serving, 512 KiB progressive windows from co-seeding fans/seedboxes first, falling back to BLAKE3-verified passive HTTP `blossom_mirrors`.
- [x] **Custom `iroh-relay` Settings UI + `deploy/iroh-relay/docker-compose.yml`:** Persisted `network_settings.json`, `--relay-url` CLI flag, Studio Network Scale UI (`GET/POST /api/network/settings`), live Blossom/R2 mirrors, and 1-click stateless TLS `iroh-relay` Docker Compose.
- [x] **Sharded `#topic` Gossip & Sharded BEP-44 DHT Discovery (`discovery.rs` / `dht_directory.rs` / `node.rs`):** Per-hashtag `tag_topic_id("#topic")` gossip rooms (`join_topic_mesh`, `POST /api/network/topics/join`, auto-fan-out on tagged publish) + rotating 7-day BEP-44 topic shards (`topic:<tag>:d<0..6>`), verified offline.
- [x] **PeerTube & Fediverse Bridge Suite (see [`peertube_gap_closure_plan.md`](./peertube_gap_closure_plan.md) & [`fediverse_and_wot_search_plan.md`](./fediverse_and_wot_search_plan.md)):**
  - [x] **Privacy Mode (`--relay-only` / `clear_ip_transports`):** 1-click IP-hiding relay-only mode in Studio & `localpeerd`.
  - [x] **Instant Browser & Installable Mobile PWA Playback (`docs/index.html` + `localpeerd --public-web`):** Zero-install `<video>` playback, OpenGraph `og:image` social cards, `/rss.xml`, and installable Mobile PWA (`manifest.webmanifest`, `icon.svg`, range-safe `sw.js`).
  - [x] **1-Click Static Channel Site Export (`localpeerd export-site` + Studio `.zip` download):** \$0/month GitHub/Cloudflare Pages site with OpenGraph cards, Whisper transcripts, `sitemap.xml`, `rss.xml`, `.well-known/localpeer.json`, and Mobile PWA files.
  - [x] **1-Click Free Cloudflare R2 / S3 SigV4 & Blossom Auto-Mirror:** Pure-Rust SigV4 streaming uploader (`localpeer-bridge`), `localpeerd mirror-sync` CLI, Studio auto-mirror on publish + catalog backfill, and 1-click **Help Co-Seed Channel** button.
  - [x] **Read-Only Fediverse / ActivityPub Discovery Bridge:** `/.well-known/webfinger`, `/ap/actor.json`, and `/ap/outbox.json` on both `--public-web` and Static Channel Site Export.
- [x] **macOS (Apple Silicon M1–M4), Windows & Linux (`x86_64`) Automated Releases + Multi-Arch Docker (`ghcr.io/ricafort/localpeerd`):** Cross-OS GitHub Actions release pipeline + `linux/amd64` & `linux/arm64` seedbox container builds + updated Umbrel & CasaOS manifests.
- [x] **Creator Companion Workflow Upgrades (`v0.5.1` — Shipped on `main`):**
  - [x] **1-Click In-Place Video Replacement (`replace_creation_media`):** Swap a fixed v2 video file in-place (`localpeerd replace-media` + Studio → Content → **Replace File**) while keeping permanent `slug`, comments, likes, share links, and sponsor targets 100% intact (pre-YouTube Early-Cut QA workflow).
  - [x] **256 KiB Citation-Grade Markdown Show Notes:** Raised `MAX_DESC_BYTES` from `32 KiB` → `256 KiB` (50× YouTube's 5,000-char limit) with full Markdown bibliography/timestamp rendering.
  - [x] **Optional Outbound Fediverse / Mastodon & Bluesky Announcer (`localpeer-bridge`):** 1-click post to creator's Mastodon instance (`localpeerd announce` + Studio → Content → **Promote**, `POST /api/v1/statuses` via local personal token) + zero-token Bluesky/Mastodon/X share intents.
- [x] **Zero-Server Encrypted Multi-Device Sync (`v0.5.2` — Subscriptions, Passes, Playlists & Watch History):** 1-click `XChaCha20-Poly1305` `.lpsync` encrypted export/import + 60-second ephemeral P2P device pairing (`LPPAIR1-...`) over `iroh 1.5` with 4-digit visual SAS verification + revocable `DeviceSubKeyGrant` Viewer/Seedbox sub-keys keeping root `LP1-...` keys off secondary devices (`localpeerd device-sync ...` CLI + Studio UI).
- [x] **Zero-Server Safety Suite (`v0.5.2` — Family PIN Mode, Composable Safety Labelers & `✓ Channel Owner` Badge):** Salted 65,536-round BLAKE3 PIN-protected allowlist-only Family/Kids Mode (disables global search, comments, and external links locally), opt-in Ed25519-signed `SafetyLabelList` subscriptions (Safe Mode NSFW/scam blur default, local mute lists, and client-side BLAKE3/`pHash` refusal lists blocking playback & co-seeding), Web-of-Trust default Discover ranking, and cryptographic `✓ Channel Owner` comment verification badges (`localpeerd safety ...` CLI + Studio Safety UI).

### Phase 3 — Web-of-Trust Discovery, Ecosystem Distribution & Viral Live Scale (`v0.6.0` – `v1.0`)
- [x] **Web-of-Trust Curated Links & Swarm-Seeded BLAKE3 `tantivy` Search Packs (`v0.6.0` — Shipped):** Signed human link endorsements (`CuratedLinkEntry`) ranked strictly by 1-hop/2-hop Ed25519 follow graph (`Unknown` SEO spam = `0.0` weight by default) + downloadable offline BLAKE3 `tantivy` Knowledge Packs (`SearchPackManifest`, `localpeerd pack-index|pack-install|pack-search` + integrated top Search bar UI) — zero residential web crawling.
- [x] **Honest 3-Tier Privacy-Preserving View Analytics (`v0.6.1` — Shipped):**
  - [x] **Direct P2P Streams & Outbound Seeded (`iroh-blobs 0.105` `EventSender`):** Logs unique remote peers streaming `>= min(2 MiB, 20%)` per 24h + exact outbound bytes seeded per video strictly in local SQLite.
  - [x] **Unlinkable 30-Second Swarm View Receipts (`ViewReceipt`):** Per-video derived unlinkable Ed25519 keys + `16-bit` BLAKE3 micro-PoW after 30s playback (with 1-click **Watch Privately** opt-out) capturing fan co-seeder & R2 mirror views with zero cross-video tracking.
  - [x] **Web Portal Plays (`--public-web`) + Studio Analytics, Watch Page, CLI & Brand Media Kit:** Daily salted-hash browser play counts (zero raw IPs), **Honest 3-Tier Views** & **Seeded Out** cards/columns in **Studio → 3. Analytics**, Watch Page view counts, `localpeerd analytics` CLI, and 1-Click Brand Media Kit integration.
- [x] **Official 1-Click Umbrel & CasaOS/ZimaOS App Store Packages (`v0.6.2` — Staged & Ready for Upstream PR):** Zero-SSH `LOCALPEER_*` env-var configuration, built-in seedbox onboarding page + `/health` JSON, `UID/GID 1000:1000` container, Umbrel `manifestVersion: 1.1` + CasaOS v2 `x-casaos` manifests/assets, and copy-ready PR guide in `deploy/APP_STORE_PR_GUIDE.md`.
- [x] **Peer-Tree Live Re-Seeding Mesh (`v0.6.3` — Shipped):** Viewer sibling re-seeding (`DiscoveryGossipMessage::LiveSegmentSeeder` + `fetch_live_segment_mesh`) distributes live 2s CMAF segment uploads across sibling viewers over `iroh 1.5` with BLAKE3 integrity verification & broadcaster failover, reporting live `mesh_seeders` in Watch Live UI. *(Ready for future `MoqIrohLive` drop-in behind `LiveTransport` once upstream `iroh-live` hits `crates.io` and aligns with `iroh 1.5`; standalone `irl` preview verified live Windows `mediafoundation` H.264 ↔ Apple Silicon Mac `moq-lite-06` with both `--test-source` and zero-reencode MP4 H.264+AAC passthrough. Because browser MoQ requires WebTransport — unsupported on Safari — `ChunkedBlobLive` stays the universal default while `MoqIrohLive` will serve as an opt-in low-latency upgrade.)*
- [x] **Browser Companion Extension (`v0.3.0` — Chrome, Brave, Edge & Firefox MV3):** Auto-detects `localpeer:@handle#tag`, `localpeer://channel/<64-hex>`, and `localpeer://watch/...` in YouTube bios/descriptions, detects deleted/404/terminated/age-gated videos with opt-in auto-redirect, live loopback health popup, clean-room icons, and 1-command `.zip`/`.xpi` store packaging (`scripts/package-extension.*`).
- [x] **Dual-Rail Cryptographic Auto-Updater UI (`v0.6.3` — Shipped):** Checks BOTH GitHub Releases HTTPS (with direct OS/arch asset detection) AND peer-seeded `SyncRecord::ReleaseManifest` envelopes over `iroh 1.5`, with built-in **Studio → 6. Customization** `Ed25519 + BLAKE3` verifier (`POST /api/update/verify`) staging verified updates cleanly under `<vault>/updates/`.
- [x] **7-Layer Zero-Server Illegal Content Prevention & Legal Compliance Hardening (`v0.7.2` – `v0.7.3` — Shipped):** Trusted/Verified default Discover + click-to-preview 0-trust thumbnail quarantine, IPFS `BadBits`-style double-hashed `OpaqueBlob` refusal targets, physical `FsStore` disk purge on refusal, 8-frame decoded visual `dHash`, 100% on-device visual NSFW bait-and-switch frame guard (`visual_nsfw.rs`, zero cloud calls), static launcher isolation (`docs/index.html`), and 1-click zero-custody forensic reporting to eSafety / ACCCE / NCMEC / IWF.
- [x] **Zero-Friction Launch, Zero-Install Web Links & Packaging Suite (`v0.7.4` — Shipped):** Studio **Zero-Install Web Links** wizard (`public_base_url` upgrading public `share_url`s to `{base}/watch/<slug>.html` while keeping members-only videos private & removing obsolete `?m=` embeds), `/watch/{slug}.html` parity on `--public-web`, neutral companion extension copy (Firefox AMO + GitHub Releases, skipping Chrome Web Store for Nov 2027 quarantine), `scripts/install-linux.sh`, Homebrew Cask & `winget` manifests (`packaging/`), CI version-sync gate (`scripts/check-version-sync.sh`), and refreshed `docs/LAUNCH_KIT.md` + `v0.7.4` Umbrel/CasaOS manifests.
- [x] **Streaming Encrypted Memberships, Authenticated `irpc 1.0` Remote Seedbox, Upload Cap, ES Modules & Playwright E2E (`v0.8.0` — Ready):** `LPENC1` 256 KiB chunked `XChaCha20-Poly1305` O(1)-RAM HTTP `206` streaming for multi-GB members-only 4K video, real P2P `DisputeNotice` delivery with micro-PoW & offline outbox retry, live `LOCALPEER_RPC_ALPN` `irpc 1.0` remote seedbox control authenticated per-request by revocable `SeedboxMirror` sub-keys (`localpeerd remote` + Studio panel), shared `UploadBandwidthLimiter` (`--max-upload-mbps` / `LOCALPEER_MAX_UPLOAD_MBPS` / Studio UI), zero-bundler split of `app.js` into 7 native ES modules, and 100% offline headless Chromium E2E smoke suite (`tests/e2e/studio_smoke.py`).
- [ ] **Hardware Affiliate & B2B Pilot Outreach:** Apply to UGREEN NASync / GMKtec / Minisforum / Beelink affiliate programs and send 10 targeted B2B outreach pitches (cybersecurity/AI/dev-tool companies) once `v0.5.0` macOS/Linux + Docker images are live.
- [ ] **Enterprise Features (Trigger *only* on first paid B2B lead):** Delegated revocable Team Publisher Sub-Keys, private LAN/VPN organization mode UI, and exportable BLAKE3/pHash provenance audit certificates.
- [ ] **Mobile Companion (`apps/localpeer-app` Tauri v2 iOS/Android):** On-the-go viewer + co-seeding on Wi-Fi/charging.
- [ ] **Post-Quantum Identity Migration (Long-Term / 2030+ — Upstream `iroh`-Dependent):** Add signed hybrid `Ed25519 → Ed25519 + ML-DSA` channel key-migration records via `schema_version` once upstream `iroh` standardizes post-quantum `EndpointId`s (`BLAKE3` hashes, `XChaCha20-Poly1305` member encryption, and upstream TLS 1.3 `X25519MLKEM768` are already quantum-resistant; see `SPEC.md` §8.6).
