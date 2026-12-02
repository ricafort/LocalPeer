# LocalPeer `v0.6.3` — Community Launch Kit

> Ready-to-paste, community-tailored launch posts written specifically for each audience's culture (zero marketing fluff, 100% honest technical architecture).
>
> **Pre-Launch 2-Minute Checklist:**
> 1. Confirm `v0.6.3` GitHub Actions release binaries (Windows `.zip`, macOS M1–M4 `.dmg`, Linux `.tar.gz`, Docker `ghcr.io/ricafort/localpeerd`) are green at `https://github.com/ricafort/LocalPeer/releases/tag/v0.6.3`.
> 2. Confirm your GitHub Sponsors profile (`https://github.com/sponsors/ricafort`) is active and matches `.github/FUNDING.yml`.
> 3. Attach 2–3 screenshots from `docs/screenshots/` (`p2p-discovery.png`, `studio-publish-vault.png`, `studio-earn-memberships.png`).

---

## 1. `iroh` (`n0`) Discord — `#showcase` *(Post First!)*

> **Why first:** Warm Rust/P2P engineers, real-world QUIC/NAT feedback, and direct visibility with the `iroh` team before plugging in `iroh-live` (MoQ) once an `iroh 1.5`-aligned crate ships.

```markdown
Hey everyone! Sharing **LocalPeer (`v0.6.3`)** — an open-source (`MIT OR Apache-2.0`), zero-server P2P creator video publishing & seedbox suite built end-to-end in Rust on **`iroh 1.5`**, **`iroh-blobs 0.105`**, **`iroh-gossip 0.103`**, **`irpc 1.0`**, **`iroh-mainline-address-lookup 0.6`**, and **`iroh-mdns-address-lookup 0.6`**.

Think *"OBS Studio meets Git for video"*: your machine owns the master vault, fans and home seedboxes co-seed over QUIC + BLAKE3/Bao verified streaming, and platforms like YouTube become optional syndication outputs instead of a single point of deplatforming.

**Highlights of how we're using `iroh 1.5`:**
- **Progressive HTTP `206` Streaming Gateway over `iroh-blobs 0.105`:** Pooled per-peer QUIC connections, 512 KiB progressive Bao byte-range windows, multi-peer failover, and optional BLAKE3-verified passive Cloudflare R2 / Blossom HTTP mirror fallback when a creator's PC sleeps.
- **Honest 3-Tier Privacy-Preserving View Analytics (`iroh-blobs` `EventSender` + Unlinkable 30s PoW `ViewReceipt`):** Uses `BlobsProtocol` `EventSender` strictly locally to count unique outbound peer streams & bytes seeded, paired with per-video BLAKE3-derived unlinkable Ed25519 view receipts (`16-bit` micro-PoW after 30s playback) synced over `LOCALPEER_SYNC_ALPN`.
- **Peer-Tree Live Re-Seeding Mesh (`iroh-gossip 0.103`):** Viewers cache & re-seed 2s CMAF live segments (`LiveSegmentSeeder`) with automatic broadcaster failover and disk-backed VOD archival (ready for `iroh-live` MoQ drop-in once aligned with `iroh 1.5`).
- **Sharded `#topic` Gossip + Rotating BEP-44 DHT + Privacy Mode (`clear_ip_transports`):** Plus a 1-command self-hosted `iroh-relay` Docker Compose so heavy communities don't lean on n0's free default relays.
- **Zero-Server Safety & Multi-Device Sync:** Family PIN mode, composable Ed25519 safety labelers, 60s ephemeral `LPPAIR1-...` P2P device pairing with 4-digit SAS + revocable sub-keys, and swarm-seeded offline `tantivy 0.27` Knowledge Packs.

**Repo & Cross-OS Releases (Windows, macOS M1–M4, Linux, Multi-Arch Docker):**
https://github.com/ricafort/LocalPeer

Would love feedback from the `iroh` community — especially on our self-hosted `iroh-relay` guidance and future `iroh-live` MoQ integration!
```

---

## 2. Hacker News — `Show HN`

- **Title:** `Show HN: LocalPeer – Zero-server P2P video studio and seedbox in Rust (iroh 1.5)`
- **URL:** `https://github.com/ricafort/LocalPeer`
- **First Comment (post immediately after submitting):**

```markdown
Hi HN — I built LocalPeer (`MIT OR Apache-2.0`) to answer a simple question: what if creator video publishing worked like **OBS Studio meets Git**? Your machine owns the canonical vault, fans and cheap home seedboxes co-seed over QUIC (`iroh 1.5` + BLAKE3/Bao verified streaming), and centralized platforms become optional distribution mirrors rather than a kill switch.

A few engineering problems that were surprisingly fun to solve without a central server:

1. **How do you count views honestly in P2P without tracking viewers or letting bots fake numbers?**
   We built a 3-tier system (`v0.6.1`):
   - **Tier 1 (Direct P2P Streams & Outbound Seeded):** Hooks `iroh-blobs`'s local `EventSender` to log unique remote peers transferring `>= min(2 MiB, 20% of file)` per 24h (eliminating HTTP `206` scrubbing inflation) + exact bytes seeded.
   - **Tier 2 (Unlinkable 30-Second Swarm View Receipts):** Captures views served indirectly by fan co-seeders or R2 mirrors while your PC sleeps. After 30s of active playback, the viewer derives a deterministic *per-video* Ed25519 key (`BLAKE3_derive_key("localpeer/v1/unlinkable-view-key", root_seed || creator || epoch || slug)`) + `16-bit` BLAKE3 micro-PoW. Repeat plays on the same video deduplicate to 1 view, while linking a viewer across two different videos is cryptographically impossible (plus a 1-click "Watch Privately" toggle).
   - **Tier 3 (Web Portal Plays):** Optional `--public-web` HTML5 watch server deduplicates plays with an in-memory daily rotating salted hash (zero raw IPs or cookies stored).

2. **Instant browser playback without forcing viewers to install an app:**
   `localpeerd --public-web` serves standard HTML5 `<video>`, OpenGraph social cards, `/rss.xml`, ActivityPub discovery (`/.well-known/webfinger`), and a mobile PWA. You can also export your entire channel as a $0/mo static site for GitHub/Cloudflare Pages (`localpeerd export-site`).

3. **Zero-server discovery without SEO spam or residential scraping:**
   Signed human `CuratedLinkEntry` endorsements ranked strictly by your 1-hop / 2-hop Ed25519 Web-of-Trust follow graph (`Unknown` = `0.0` weight by default), plus downloadable swarm-seeded offline `tantivy 0.27` Knowledge Packs.

4. **Creator safety & multi-device sync without accounts:**
   60-second ephemeral `LPPAIR1-...` P2P device pairing with 4-digit visual SAS + revocable viewer/seedbox sub-keys (so your root `LP1-...` channel key never leaves your main PC), PIN-locked Family Mode, composable Ed25519 safety labelers, and a Chrome/Firefox MV3 companion extension that detects `localpeer:@handle#tag` in YouTube bios and rescues deleted/404 videos locally.

Everything ships as single-file cross-OS builds (Windows, macOS Apple Silicon, Linux) + a multi-arch `amd64`/`arm64` Docker seedbox (`64/64` offline integration tests passing, zero central servers, zero platform cuts). Happy to answer any questions about `iroh 1.5`, Bao range streaming, or the unlinkable view-receipt cryptography!
```

---

## 3. `r/selfhosted`

- **Title:** `LocalPeer v0.6.3: Open-source, zero-server P2P video studio & 24/7 home-server seedbox (Docker amd64/arm64, Umbrel & CasaOS manifests, --public-web HTML5 portal, Cloudflare R2 mirror)`
- **Body:**

```markdown
I've been building **LocalPeer** (`MIT OR Apache-2.0`, written in Rust on `iroh 1.5`) for creators and self-hosters who want YouTube-grade video publishing and 24/7 home-server hosting without paying CDN egress bills or maintaining a massive federated database stack.

### Why self-hosters might like it
- **1-Command 24/7 Multi-Arch Docker Seedbox (`amd64` + `arm64`):** Runs as non-root `UID 1000:1000` on an Intel N100 mini PC, Raspberry Pi 4/5, NAS, or $5 VPS (~128 MB RAM reservation). Ready-to-import manifests for **Umbrel**, **CasaOS / ZimaOS**, and standard Docker Compose are in `deploy/`.
- **Zero-SSH Configuration:** Configure `LOCALPEER_MIRROR_CHANNELS`, `LOCALPEER_PIN_BUDGET_GB`, `LOCALPEER_PUBLIC_BASE_URL`, and `LOCALPEER_RELAY_ONLY` directly from your container UI, with a built-in onboarding status page and `/health` JSON endpoint on port `4780`.
- **Built-in Read-Only `--public-web` Watch Portal:** Visitors who don't have LocalPeer installed can watch straight in Chrome/Safari with HTTP `206` seeking, OpenGraph preview cards, `/rss.xml`, ActivityPub discovery (`/.well-known/webfinger`), and installable Mobile PWA support.
- **Optional Free-Tier Cloudflare R2 / S3 SigV4 Auto-Mirror:** Pure-Rust SigV4 uploader mirrors public blobs automatically as a BLAKE3-verified fallback when your home pipe is busy (and strictly skips encrypted members-only blobs).
- **Honest 3-Tier Privacy-Preserving View Analytics:** Counts Direct P2P streams, Unlinkable 30-second PoW Swarm View Receipts (for fan co-seeders & R2 mirrors), and salted-hash Web Portal plays — zero tracking cookies, zero raw IP logs.
- **Privacy Mode (`--relay-only`):** Strips direct IPv4/IPv6 transports via `clear_ip_transports` so your home IP stays private, plus a 1-command `deploy/iroh-relay/docker-compose.yml` if you want to run your own relay.

**GitHub & Releases:** https://github.com/ricafort/LocalPeer
**Home Server Deployment Manifests:** https://github.com/ricafort/LocalPeer/tree/main/deploy

Quick Docker tryout:
```bash
docker run -d --name localpeer-seedbox -p 4780:4780 \
  -v localpeer_vault:/data \
  -e LOCALPEER_PIN_BUDGET_GB=100 \
  ghcr.io/ricafort/localpeerd:latest
```

Feedback, bug reports, and home-lab stress tests are super welcome!
```

---

## 4. `r/rust` & `r/LocalLLaMA`

- **Title (`r/rust`):** `LocalPeer v0.6.3: Pure-Rust zero-server P2P video studio, seedbox & offline tantivy Knowledge Packs built on iroh 1.5 + irpc 1.0`
- **Body:**

```markdown
Sharing **LocalPeer (`v0.6.3`)**, an 8-crate Rust workspace (`MIT OR Apache-2.0`, MSRV `1.91+`) implementing a zero-server peer-to-peer video publishing studio, 24/7 headless seedbox (`localpeerd`), and swarm-seeded offline `tantivy 0.27` Knowledge Pack search engine.

### Rust Stack & Architecture Highlights
- **Networking (`iroh 1.5` + `irpc 1.0`):** `iroh-blobs 0.105` (BLAKE3/Bao verified byte-range streaming + `EventSender` transfer telemetry), `iroh-gossip 0.103` (sharded `#topic` discovery + peer-tree live segment re-seeding), `iroh-mainline-address-lookup 0.6` (serverless BEP-44 DHT), and `iroh-mdns-address-lookup 0.6` (LAN mDNS).
- **WASM-Pure Protocol Crate (`localpeer-proto`):** Zero OS/networking/FS dependencies (CI-gated with `cargo check -p localpeer-proto --target wasm32-unknown-unknown`), canonical CBOR (`ciborium`), `ed25519-dalek 3.0`, BLAKE3 micro-PoW, `XChaCha20-Poly1305` encrypted memberships & `.lpsync` multi-device bundles, and per-video unlinkable `ViewReceipt` key derivation.
- **100% Local AI & Offline Search (`localpeer-ai`):** Local Whisper `.vtt` caption generation, chapter suggester, advisory client-side safety labeling, and BLAKE3-verified downloadable `tantivy 0.27` Knowledge Packs (`localpeerd pack-index | pack-install | pack-search`).
- **64/64 100% Offline Integration Tests:** Multi-node P2P QUIC sync, 3-node live mesh re-seeding after broadcaster disconnect, HTTP `206` progressive streaming, offline mock-YouTube resumable upload/Atom RSS quarantine, and CSRF/XSS/Ed25519+BLAKE3 dual-rail updater verification.

**Repo:** https://github.com/ricafort/LocalPeer

Would love any Rust/async/iroh architectural feedback from folks here!
```
