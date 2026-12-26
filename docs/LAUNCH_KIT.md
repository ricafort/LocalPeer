# LocalPeer `v0.7.4` — Community Launch Kit

> Ready-to-paste, community-tailored launch posts written for each audience's culture — zero marketing fluff, honest technical architecture, and strictly original-creator / zero-central-server framing.
>
> **Pre-Launch 2-Minute Checklist:**
> 1. Confirm `v0.7.4` GitHub Actions release binaries (Windows `.zip`, macOS M1–M4 `.dmg`/`.tar.gz`, Linux `x86_64` `.tar.gz`, Docker `ghcr.io/ricafort/localpeerd:0.7.4`) are green at `https://github.com/ricafort/LocalPeer/releases/tag/v0.7.4`.
> 2. Run `sh scripts/check-version-sync.sh` and fill exact `SHA256SUMS.txt` digests when publishing `packaging/homebrew/Casks/localpeer.rb`, `packaging/winget/`, and the Umbrel/CasaOS App Store PRs (`deploy/APP_STORE_PR_GUIDE.md`).
> 3. Confirm your GitHub Sponsors profile (`https://github.com/sponsors/ricafort`) is active and matches `.github/FUNDING.yml`.
> 4. Attach 2–3 screenshots from `docs/screenshots/` (`p2p-discovery.png`, `studio-publish-vault.png`, `studio-earn-memberships.png`).

---

## 1. `iroh` (`n0`) Discord — `#showcase` *(Post First!)*

> **Why first:** Warm Rust/P2P engineers, real-world QUIC/NAT feedback, and direct visibility with the `iroh` team before plugging in `iroh-live` (MoQ) once an `iroh 1.5`-aligned crate ships.

```markdown
Hey everyone! Sharing **LocalPeer (`v0.7.4`)** — an open-source (`MIT OR Apache-2.0`), zero-server P2P creator video publishing & seedbox suite built end-to-end in Rust on **`iroh 1.5`**, **`iroh-blobs 0.105`**, **`iroh-gossip 0.103`**, **`irpc 1.0`**, **`iroh-mainline-address-lookup 0.6`**, and **`iroh-mdns-address-lookup 0.6`**.

Think *"OBS Studio meets Git for original creator video"*: your machine owns the master vault, fans and home seedboxes co-seed over QUIC + BLAKE3/Bao verified streaming, and platforms become optional syndication outputs instead of a single point of deplatforming.

**Highlights of how we're using `iroh 1.5` (`v0.7.4`):**
- **Progressive HTTP `206` Streaming Gateway over `iroh-blobs 0.105`:** Pooled per-peer QUIC connections, 512 KiB progressive Bao byte-range windows, multi-peer failover, deterministic graceful `FsStore` shutdown, and optional BLAKE3-verified passive Cloudflare R2 / Blossom HTTP mirror fallback when a creator's PC sleeps.
- **Zero-Install Creator Web Links (`--public-web` + Static Export):** Creators can set their own HTTPS site URL in Studio so **Copy Share Link** defaults to an instant Chrome/Safari/iPhone watch page (`/watch/<slug>.html` with OpenGraph cards, RSS 2.0, WebFinger/ActivityPub discovery, and an *Open in LocalPeer P2P* upgrade link) — while keeping members-only videos strictly on private P2P links and zero third-party hosting on the project domain.
- **Honest 3-Tier Privacy-Preserving View Analytics (`EventSender` + Unlinkable 30s PoW `ViewReceipt`):** Uses `BlobsProtocol` `EventSender` strictly locally to count unique outbound peer streams & bytes seeded, paired with per-video BLAKE3-derived unlinkable Ed25519 view receipts (`16-bit` micro-PoW after 30s playback) synced over `LOCALPEER_SYNC_ALPN`.
- **Peer-Tree Live Re-Seeding Mesh (`iroh-gossip 0.103`) & Calm Million-Peer Feed:** Sibling viewers re-seed 2s CMAF segments for subscribed/owned channels (with broadcaster failover and disk-backed VOD archival), paired with trust-weighted discovery eviction (`subscribe/direct > lan-mdns > topic:* > gossip/dht`) and non-flickering paginated Home feeds.
- **Waves 1–6 Hardening + 7-Layer Zero-Server Safety:** PoW author binding, `relay_only` (`clear_ip_transports`) IP-hiding Privacy Mode + zero-leak dial sanitization, BadBits double-hashed opaque refusal lists with `FsStore` physical disk purge, 8-frame decoded visual `dHash`, 100% offline visual NSFW bait-and-switch frame guard, Family PIN mode, and 1-click zero-custody reporting receipts.

**Repo, Cross-OS Releases & 1-Line Installers (Windows, macOS M1–M4, Linux `x86_64`, Multi-Arch Docker):**
https://github.com/ricafort/LocalPeer

`99/99` offline integration & unit tests green (`cargo check`, `wasm32`, `clippy -D warnings`, `cargo test --workspace`). Would love feedback from the `iroh` community — especially on self-hosted `iroh-relay` sizing and future `iroh-live` MoQ integration!
```

---

## 2. Hacker News — `Show HN`

- **Title:** `Show HN: LocalPeer – Zero-server P2P video studio and seedbox in Rust (iroh 1.5)`
- **URL:** `https://github.com/ricafort/LocalPeer`
- **First Comment (post immediately after submitting):**

```markdown
Hi HN — I built LocalPeer (`MIT OR Apache-2.0`) to give independent creators an ownership-first publishing stack: think **OBS Studio meets Git for original media**. Your machine owns the canonical Ed25519-signed vault, subscribers and home seedboxes co-seed over QUIC (`iroh 1.5` + BLAKE3/Bao verified streaming), and centralized platforms become optional distribution targets rather than a kill switch.

A few engineering problems that were fun to solve with zero central servers (`v0.7.4`):

1. **Zero-install viewing without a central streaming portal:**
   Creators can run `localpeerd start --public-web` (or export a $0/mo static HTML/OpenGraph/RSS/ActivityPub site paired with their own free-tier Cloudflare R2 bucket). Setting their site URL in Studio automatically upgrades **Copy Share Link** on public videos to an instant Chrome/Safari/iPhone watch page (`/watch/<slug>.html`), while keeping the desktop app as an optional P2P upgrade (and keeping encrypted members-only videos off the public web).

2. **Honest 3-tier view counting without viewer tracking or easy Sybil inflation:**
   - **Direct P2P Streams & Outbound Seeded:** Hooks `iroh-blobs`'s local `EventSender` to log unique remote peers transferring `>= min(2 MiB, 20% of file)` per 24h + exact bytes seeded.
   - **Unlinkable 30s Swarm View Receipts:** After 30s of active playback, the viewer derives a deterministic *per-video* Ed25519 key (`BLAKE3_derive_key("localpeer/v1/unlinkable-view-key", root_seed || creator || epoch || slug)`) + `16-bit` BLAKE3 micro-PoW. Repeat plays on one video deduplicate to 1 view, cross-video tracking is cryptographically impossible, and there is a 1-click "Watch Privately" toggle.
   - **Web Portal Plays (`--public-web`):** Daily rotating salted hash deduplication (zero raw IPs or cookies stored).

3. **Zero-server safety without global bans or cloud AI:**
   Default Discover uses `Trusted Only` (Subscribed, `✓ Verified @domain`, 2-hop WoT, LAN) with zero-trust click-to-preview thumbnails and trust-weighted LRU eviction. Refusal feeds support IPFS `BadBits`-style double-hashed opaque targets (`BLAKE3("localpeer:badbits:...")`), `FsStore` physical disk purge, 8-frame decoded visual `dHash`, a 100% offline visual NSFW bait-and-switch frame guard, PIN-locked Family Mode, and metadata-only reporting receipts.

4. **Waves 1–6 hardened, cross-OS & offline-tested:**
   8-crate Rust workspace (`edition = "2024"`, MSRV `1.91`), WASM-pure `localpeer-proto`, `99/99` 100% offline tests passing (multi-node QUIC sync, 3-node live mesh failover, mock-YouTube offline quarantine, CSRF/XSS/DNS-rebinding guards, zero-install share links, and safety purging), with single-file releases for Windows, macOS Apple Silicon, Linux `x86_64`, and multi-arch `amd64`/`arm64` Docker (`ghcr.io/ricafort/localpeerd`).

Happy to answer any questions about `iroh 1.5`, Bao range streaming, unlinkable view receipts, or the zero-server safety design!
```

---

## 3. `r/selfhosted`

- **Title:** `LocalPeer v0.7.4: Open-source, zero-server P2P video studio & 24/7 home-server seedbox (Docker amd64/arm64, Umbrel & CasaOS manifests, --public-web HTML5 portal, zero-install creator links)`
- **Body:**

```markdown
I've been building **LocalPeer** (`MIT OR Apache-2.0`, written in Rust on `iroh 1.5`) for creators and self-hosters who want clean, ownership-first video publishing and 24/7 home-server hosting without paying CDN egress bills or maintaining a multi-service database stack.

### Highlights in `v0.7.4`
- **1-Command 24/7 Multi-Arch Docker Seedbox (`amd64` + `arm64`):** Runs as non-root `UID 1000:1000` (with automatic first-boot `/data` permissions drop via `setpriv`) on an Intel N100 mini PC, Raspberry Pi 4/5, NAS, or $5 VPS (~128 MB RAM reservation). Updated manifests for **Umbrel**, **CasaOS / ZimaOS**, and Docker Compose live in `deploy/`.
- **Zero-Install Creator Web Links (`--public-web` & Static Export):** Serve instant HTML5 `<video>` pages (`/watch/<slug>` and `/watch/<slug>.html` interchangeably) with HTTP `206` seeking, OpenGraph preview cards, `/rss.xml`, ActivityPub discovery (`/.well-known/webfinger`), and installable Mobile PWA support. Set your own HTTPS base URL in Studio and **Copy Share Link** automatically shares your browser-playable URL (never leaking encrypted members-only videos).
- **1-Line OS Installers & Native Packaging:** Zero-admin installers for **macOS** (`install-macos.sh`), **Linux `x86_64`** (`install-linux.sh`), and **Windows** (`Install-LocalPeer.ps1`), plus ready-to-publish Homebrew Cask & `winget` manifests in `packaging/`.
- **Privacy Mode (`--relay-only`) & Self-Hosted Relay:** Strips direct IPv4/IPv6 transports via `clear_ip_transports` so your home IP stays private, with a ready `deploy/iroh-relay/docker-compose.yml` (`iroh-relay 1.5`) if you want to run your own relay.
- **Hardened & Offline-Verified:** Waves 1–6 security hardening, 7-layer zero-server safety (BadBits double-hashed refusal lists, physical `FsStore` disk purge, 100% offline visual NSFW frame guard, Family PIN mode), calm paginated Home feed, and `99/99` offline tests passing.

**GitHub & Releases:** https://github.com/ricafort/LocalPeer
**Home Server Deployment Manifests:** https://github.com/ricafort/LocalPeer/tree/main/deploy

Quick Docker tryout:
```bash
docker run -d --name localpeer-seedbox -p 4780:4780 \
  -v localpeer_vault:/data \
  -e LOCALPEER_PIN_BUDGET_GB=100 \
  ghcr.io/ricafort/localpeerd:0.7.4
```

Feedback, bug reports, and home-lab stress tests are super welcome!
```

---

## 4. `r/rust` & `r/LocalLLaMA`

- **Title (`r/rust`):** `LocalPeer v0.7.4: Pure-Rust zero-server P2P video studio, seedbox & offline tantivy Knowledge Packs built on iroh 1.5 + irpc 1.0`
- **Body:**

```markdown
Sharing **LocalPeer (`v0.7.4`)**, an 8-crate Rust workspace (`MIT OR Apache-2.0`, MSRV `1.91+`, Rust `2024` edition) implementing a zero-server peer-to-peer original-creator video studio, 24/7 headless seedbox (`localpeerd`), and swarm-seeded offline `tantivy 0.27` Knowledge Pack search engine.

### Rust Stack & Architecture Highlights
- **Networking (`iroh 1.5` + `irpc 1.0`):** `iroh-blobs 0.105` (BLAKE3/Bao verified byte-range streaming + `EventSender` transfer telemetry + `InterceptLog` refusal filtering), `iroh-gossip 0.103` (sharded `#topic` discovery + peer-tree live segment re-seeding), `iroh-mainline-address-lookup 0.6` (BEP-44 DHT), and `iroh-mdns-address-lookup 0.6` (LAN mDNS).
- **WASM-Pure Protocol Crate (`localpeer-proto`):** Zero OS/networking/FS dependencies (CI-gated with `cargo check -p localpeer-proto --target wasm32-unknown-unknown`), canonical CBOR (`ciborium`), `ed25519-dalek 3.0`, BLAKE3 micro-PoW with author binding, `XChaCha20-Poly1305` encrypted memberships & `.lpsync` multi-device bundles, BadBits opaque double-hashed refusal targets, and unlinkable per-video `ViewReceipt` key derivation.
- **100% On-Device AI & Safety (`localpeer-ai`):** Local Whisper `.vtt` caption generation, chapter suggester, pure-Rust `64×64` multi-frame visual NSFW bait-and-switch classifier (`visual_nsfw.rs`, zero cloud calls), and BLAKE3-verified downloadable `tantivy 0.27` Knowledge Packs (`localpeerd pack-index | pack-install | pack-search`).
- **Modular Hardened Codebase (`v0.7.4`):** Modular `node/{mod,live,publishing,discovery_sync,safety_wot}`, `store/{mod,social,analytics,vault,replica}`, and `routes/*` architecture, strict CSP without `script-src 'unsafe-inline'`, SHA-pinned GitHub Actions CI + version-sync gate, and **`99/99` 100% offline tests passing** (zero warnings under `clippy -D warnings`).

**Repo:** https://github.com/ricafort/LocalPeer

Would love any Rust/async/`iroh` architectural feedback from folks here!
```
