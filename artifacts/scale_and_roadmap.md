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

### Phase 2 — Scale Foundations, Multi-Device Sync & Multi-Platform (`v0.5.0`)
- [x] **Disk-Backed Live VOD Finalization (`live.rs`):** Eliminated in-memory `Vec<u8>` segment buffering (`BTreeMap<u64, iroh_blobs::Hash>` + streaming on-disk concatenation so multi-hour 4K livestreams use near-zero RAM).
- [x] **Multi-Peer Swarm Fetching + Blossom/R2 Mirror Fallback (`gateway.rs` & `node.rs`):** Fetches missing 2 MiB Bao windows from co-seeding fans/seedboxes first (offloading creator's upload pipe and failing over seamlessly if the creator goes offline), falling back to BLAKE3-verified passive HTTP `blossom_mirrors` (proven by 3-node swarm & tamper-rejection offline tests).
- [x] **Custom `iroh-relay` Settings UI + `deploy/iroh-relay/docker-compose.yml`:** Persisted `network_settings.json`, `--relay-url` CLI flag, Studio Network Scale UI (`GET/POST /api/network/settings`), live Blossom/R2 mirrors, and 1-click stateless TLS `iroh-relay` Docker Compose.
- [x] **Sharded `#topic` Gossip & Sharded BEP-44 DHT Discovery (`discovery.rs` / `dht_directory.rs` / `node.rs`):** Per-hashtag `tag_topic_id("#topic")` gossip rooms (`join_topic_mesh`, `POST /api/network/topics/join`, auto-fan-out on tagged publish) + rotating 7-day BEP-44 topic shards (`topic:<tag>:d<0..6>`), verified offline.
- [ ] **PeerTube Gap-Closure Suite (see [`peertube_gap_closure_plan.md`](./peertube_gap_closure_plan.md)):**
  - [x] **Privacy Mode (`--relay-only` / `clear_ip_transports`):** 1-click IP-hiding relay-only mode in Studio & `localpeerd` (hides home IP from connected peers).
  - [x] **Instant Browser & iPhone Playback (`docs/index.html` + `localpeerd --public-web`):** Zero-install `<video>` playback via creator R2/Blossom mirrors or self-hosted read-only `localpeerd --public-web` (with OpenGraph `og:image` social cards & `/rss.xml`).
  - [x] **1-Click Static Channel Site Export (`localpeerd export-site` + Studio `.zip` download):** \$0/month GitHub/Cloudflare Pages site with OpenGraph `og:image` social cards, Google-indexable Whisper transcripts, `sitemap.xml`, `rss.xml`, and `.well-known/localpeer.json`.
  - [ ] **1-Click Free R2 / Blossom Auto-Mirror:** Automatic S3/Blossom upload on publish for \$0-egress 24/7 uptime.
- [ ] **Zero-Server Encrypted Multi-Device Sync (Subscriptions, Passes, Playlists & Watch History):** 1-click `.lpsync` export/import + 60-second ephemeral QR/code P2P device pairing with 4-digit visual verification, revocable Viewer Sub-Keys (keeps root `LP1-...` key off phones), and optional encrypted seedbox sync.
- [ ] **Zero-Server Safety Suite (Family PIN Mode, Composable Safety Labelers & `✓ Channel Owner` Badge):** PIN-protected allowlist-only Family/Kids Mode (disables global search, comments, and external links locally), opt-in client-side Safety Labeler subscriptions (Safe Mode NSFW default, scam/phishing domain/channel lists, and client-side illegal BLAKE3/`pHash` refusal lists), Web-of-Trust default discovery ranking, and cryptographic `✓ Channel Owner` comment verification badges.
- [ ] **macOS (Apple Silicon M1–M4) & Linux (`x86_64` + `arm64`) Release Builds:** Unlock Mac Mini 24/7 seedboxes and Raspberry Pi / Linux Mini PC adopters (now free via public GitHub Actions runners!).
- [ ] **Publish Multi-Arch Docker Image (`ghcr.io/ricafort/localpeerd:latest`):** Required before submitting official PRs to Umbrel App Store & CasaOS/ZimaOS BigBear store.

### Phase 3 — Ecosystem Distribution & Viral Live Scale (`v0.6.0` – `v1.0`)
- [ ] **Submit Official 1-Click App Store PRs** to **Umbrel (`getumbrel/umbrel-apps`)** and **CasaOS / ZimaOS (`IceWhaleTech/CasaOS-AppStore`)** using the manifests already staged in `deploy/`.
- [ ] **Upgrade Live Streaming to `MoqIrohLive` (`iroh-live` MoQ)** behind `LiveTransport` for sub-second latency & 10,000+ viewer tree fan-out.
- [ ] **Browser Companion Extension (Chrome/Firefox/Brave):** Auto-detect `localpeer:@handle#tag` in YouTube channel descriptions & redirect terminated/404 YouTube videos directly to LocalPeer.
- [ ] **Dual-Rail Auto-Updater UI:** Wire existing `verify_release_artifact` (pinned Ed25519 key + BLAKE3 check) into Tauri so users update seamlessly via GitHub Releases OR peer-seeded blobs.
- [ ] **Hardware Affiliate & B2B Pilot Outreach:** Apply to UGREEN NASync / GMKtec / Minisforum / Beelink affiliate programs and send 10 targeted B2B outreach pitches (cybersecurity/AI/dev-tool companies) once `v0.5.0` macOS/Linux + Docker images are live.
- [ ] **Enterprise Features (Trigger *only* on first paid B2B lead):** Delegated revocable Team Publisher Sub-Keys, private LAN/VPN organization mode UI, and exportable BLAKE3/pHash provenance audit certificates.
- [ ] **Mobile Companion (`apps/localpeer-app` Tauri v2 iOS/Android):** On-the-go viewer + co-seeding on Wi-Fi/charging.
