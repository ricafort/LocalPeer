# LocalPeer — Technical Architecture & Protocol Specification (`SPEC.md`)

> **Status:** v0.1 Canonical Draft (Human-Locked Schemas & Crate Boundaries)
> **License:** `MIT OR Apache-2.0`
> **Aligned Stack:** Rust 2024 edition · `iroh 1.5` · `iroh-blobs 0.105` · `iroh-gossip 0.103` · `irpc 1.0` · `pkarr 9.0` · `Tauri 2.12` · `SQLite` + `tantivy 0.27`

---

## 1. Architectural Overview

`LocalPeer` is a 100% user-machine, peer-to-peer all-media publishing, archiving, and viewing suite. There are **no central servers, databases, or administrative kill switches**.

```text
┌────────────────────────────────────────────────────────────────────────────┐
│  UI & Automation Layer                                                     │
│  ┌──────────────────────┐  ┌─────────────────────┐  ┌───────────────────┐  │
│  │ LocalPeer App/Studio │  │ localpeerd CLI/MCP  │  │ docs/index.html   │  │
│  │ (Tauri v2 Desktop)   │  │ (Headless / Agents) │  │ (#watch/<hash>)   │  │
│  └──────────┬───────────┘  └──────────┬──────────┘  └─────────┬─────────┘  │
└─────────────┼─────────────────────────┼───────────────────────┼────────────┘
              │ irpc 1.0 (in-process or LAN/Tailscale QUIC)     │
┌─────────────▼─────────────────────────▼───────────────────────▼────────────┐
│  Core Node Runtime (crates/localpeer-node)                                 │
│  • iroh 1.5 Endpoint + ALPN Router (Pkarr Mainline DHT + mDNS + Relays)    │
│  • iroh-blobs 0.105 (16 KiB BLAKE3 streaming + Subscriber Auto-Pinning)    │
│  • iroh-gossip 0.103 (Topic feeds, channel updates, comments, live chat)   │
│  • ReplicaStore (Ed25519 + PoW-verified SQLite store + blob snapshots)     │
│  • 127.0.0.1 HTTP 206 Partial Content Gateway + OBS Alerts SSE             │
└───────────┬──────────────────────────┬──────────────────────────┬──────────┘
            │                          │                          │
┌───────────▼──────────┐ ┌─────────────▼────────────┐ ┌───────────▼──────────┐
│ localpeer-media      │ │ localpeer-ai             │ │ localpeer-bridge     │
│ • FFmpeg HW probe    │ │ • Whisper .vtt captions  │ │ • Takeout .zip vault │
│ • 2s CMAF segmenter  │ │ • Chapter suggester      │ │ • FreeTube/NewPipe   │
│ • 16-byte pHash      │ │ • tantivy + vector index │ │ • Atom RSS + RTMP    │
│ • MP4 faststart      │ │ • Advisory spam labeler  │ │ • Blossom/NIP-71 opt │
└──────────────────────┘ └──────────────────────────┘ └──────────────────────┘
```

### Key Design Decision: Signed Gossip + Blob Sync Instead of `iroh-docs`

As of November 2026, `iroh-docs 0.101` remains pinned to legacy `iroh-blobs 0.103` and `irpc 0.17`, conflicting with `iroh-blobs 0.105` and `irpc 1.0`. More importantly, `LocalPeer` requires **pre-storage cryptographic validation** (Ed25519 signature + BLAKE3 micro-PoW verification) before persisting untrusted comments or reactions from unknown keys. Therefore, `localpeer-node` implements a clean, deterministic **`localpeer-sync`** layer directly over `iroh-gossip 0.103` (real-time broadcast) + `iroh-blobs 0.105` (catch-up state snapshots) + local `SQLite` storage.

---

## 2. Canonical Wire Schemas (`crates/localpeer-proto`)

`localpeer-proto` MUST compile cleanly to both native targets and `wasm32-unknown-unknown` with zero filesystem, OS, or async networking dependencies.

### 2.1 Serialization & Cryptographic Primitives

- **Canonical Signing Bytes:** All signed objects serialize deterministically using canonical CBOR (`ciborium` / RFC 8949 deterministic encoding) wrapped in a domain-separated envelope `SignedEnvelope<T>` to prevent cross-type signature replay:
  - Domain prefix: `b"localpeer/v1/" || type_tag`
  - Signatures: `Ed25519` (64 bytes)
  - Content Hashes: `BLAKE3` (32 bytes, hex or base32 encoded in URIs)
- **Channel Identity (`ChannelId`):** 32-byte `Ed25519` public key. All subscriptions, provenance records, and cryptographic proofs bind strictly to `ChannelId` — never to mutable display names or domains.

### 2.2 Core Data Types

```rust
/// 32-byte Ed25519 public key uniquely identifying a creator or viewer.
pub struct ChannelId(pub [u8; 32]);

/// 32-byte BLAKE3 content hash matching an iroh-blobs Hash.
pub struct BlobHash(pub [u8; 32]);

/// 16-byte perceptual fingerprint (audio + keyframe) for anti-freebooter provenance.
pub struct PerceptualHash(pub [u8; 16]);

/// Domain-separated signed wrapper for all protocol objects.
pub struct SignedEnvelope<T> {
    pub version: u16,            // Currently 1
    pub author: ChannelId,       // Signer public key
    pub created_at: u64,         // Unix timestamp (seconds)
    pub payload: T,
    pub signature: [u8; 64],     // Ed25519 over domain_prefix || canonical_cbor(version, author, created_at, payload)
}
```

### 2.3 Handles & Anti-Impersonation (`HandleSpec`)

- **Layer 1 (`@slug#tag`):** `slug` is lowercase ASCII `[a-z0-9_-]{3,32}`. `tag` is 4-character Crockford Base32 encoding the first 20 bits of `ChannelId.0`. Deterministic, zero network calls, zero collisions.
- **Layer 2 (`@domain`):** Verified client-side via:
  - DNS-over-HTTPS TXT record at `_localpeer.<domain>` containing `v=lp1; id=<base32-channel-id>`, OR
  - HTTPS GET `https://<domain>/.well-known/localpeer.json` signed by `ChannelId`.
- **Layer 3 (Client Lookalike Shield):** Local heuristic comparing local Web-of-Trust distance, DHT first-seen timestamp, co-seeder count, and avatar `PerceptualHash`. Never bans; displays an `Unverified Lookalike` UI warning badge.

### 2.4 Channel Profile & Creation Manifests

```rust
pub struct ChannelProfile {
    pub display_name: String,
    pub slug: String,
    pub vanity_domain: Option<String>,
    pub bio: String,
    pub avatar_blob: Option<BlobHash>,
    pub avatar_phash: Option<PerceptualHash>,
    pub banner_blob: Option<BlobHash>,
    pub topics: Vec<String>,
    /// Optional creator-supplied passive HTTP / Blossom mirror endpoints (e.g. BYO Cloudflare R2).
    pub blossom_mirrors: Vec<String>,
    /// Optional non-custodial payment endpoints (Stripe Payment Link, Ko-fi, BOLT 12 lno1..., Monero).
    pub payment_links: Vec<PaymentMethod>,
    /// Latest manifest sequence number (monotonic LWW).
    pub seq: u64,
}

pub enum MediaKind {
    Video,          // Long-form VOD (MP4 / CMAF / AV1 / HEVC / H.264)
    ShortClip,      // Vertical / short-form video
    LiveStream,     // Live session (transitions to VOD on end)
    Audio,          // FLAC, WAV, Opus, MP3, M4A
    Article,        // Markdown devlog / essay with embedded blob refs
    AssetBundle,    // .zip, WASM demo, .blend/.glb, PDF, source archive
}

pub enum LicenseKind {
    AllRightsReserved,
    CcBy4,
    CcBySa4,
    Mit,
    Apache2,
    RemixAllowed { attribution_required: bool },
}

pub struct MediaRendition {
    pub label: String,           // e.g. "1080p-av1", "720p-h264", "lossless-flac"
    pub mime_type: String,
    pub blob: BlobHash,
    pub byte_len: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bitrate_bps: Option<u32>,
    pub sha256_mirror: Option<[u8; 32]>, // Optional Blossom BUD-01 hash
}

pub struct ChapterSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub title: String,
}

pub struct CreationManifest {
    pub slug: String,                   // Stable creator-scoped identifier
    pub kind: MediaKind,
    pub title: String,
    pub description_md: String,
    pub published_at: u64,
    pub updated_at: u64,
    pub duration_ms: Option<u64>,
    pub renditions: Vec<MediaRendition>,
    pub thumbnail_blob: Option<BlobHash>,
    pub captions: Vec<CaptionTrack>,    // .vtt BlobHash + BCP-47 lang tag
    pub chapters: Vec<ChapterSegment>,
    pub tags: Vec<String>,
    pub license: LicenseKind,
    pub provenance_phash: Option<PerceptualHash>,
    pub remixed_from: Vec<CreationRef>, // Renders "Built with @Creator" attribution card
    pub member_tier_key_id: Option<String>, // If Some, renditions are XChaCha20-Poly1305 encrypted
}
```

### 2.5 Social Graph, Micro-PoW & Scoped Moderation

```rust
/// BLAKE3 leading-zero proof-of-work stamp for comments/reactions from unknown keys.
/// Verified against: blake3("localpeer/pow/v1" || canonical_entry_bytes || nonce_le).
pub struct PowStamp {
    pub nonce: u64,
    pub difficulty_bits: u8, // Default 18–20 bits (~80–150ms on consumer CPU; 0 bits for WoT peers)
}

pub struct CommentEntry {
    pub creation_author: ChannelId,
    pub creation_slug: String,
    pub comment_id: [u8; 32],        // Deterministic hash of initial comment
    pub parent_id: Option<[u8; 32]>,
    pub body_md: String,
    pub timestamp_ref_ms: Option<u64>,
    pub deleted: bool,
    pub seq: u64,
    pub pow: Option<PowStamp>,
}

pub struct ReactionEntry {
    pub creation_author: ChannelId,
    pub creation_slug: String,
    /// +1 = Like, -1 = Dislike, 0 = Cleared. Deterministic 1-slot LWW per (creation, voter).
    pub vote: i8,
    pub seq: u64,
    pub pow: Option<PowStamp>,
}

/// Signed ONLY by creation_author. Hides specific comments in default view of THAT creation only.
/// Architecturally incapable of banning or affecting the commenter's own channel.
pub struct ThreadModerationList {
    pub creation_slug: String,
    pub pinned_comment: Option<[u8; 32]>,
    pub hearted_comments: Vec<[u8; 32]>,
    pub hidden_comments: Vec<[u8; 32]>,
    pub seq: u64,
}

/// Client-side advisory label emitted by local AI or opt-in WoT labelers. Never deletes data.
pub struct AdvisoryLabel {
    pub target_hash: BlobHash,
    pub label: String,               // e.g. "spam-link", "nsfw", "ai-slop"
    pub confidence_bps: u16,         // 0..=10000
}
```

### 2.6 Sovereign Monetization & Proportional Copyright Disputes

```rust
pub enum SponsorTarget {
    AllCatalog,
    Slugs(Vec<String>),
}

/// Hot-swappable dynamic sponsor clip & CPA card synced without re-encoding master videos.
pub struct SponsorSlotManifest {
    pub campaign_id: String,
    pub target: SponsorTarget,
    pub sponsor_name: String,
    pub clip_blob: Option<BlobHash>,     // Optional short video/audio spot
    pub insert_at_chapter_index: Option<u32>,
    pub insert_at_ms: Option<u64>,
    pub cta_title: String,
    pub cta_url: String,
    pub promo_code: Option<String>,
    pub active_from: u64,
    pub expires_at: u64,                 // Automatically stops rendering after expiry
    pub seq: u64,
}

/// Unspoofable SuperChat / paid boost — ONLY rendered as verified when creator_countersig is valid.
pub struct SignedBoost {
    pub creation_author: ChannelId,
    pub creation_slug: String,
    pub sender: ChannelId,
    pub message: String,
    pub display_amount: String,          // e.g. "5.00 USD" or "5000 sats"
    pub payment_rail: String,            // "bolt12" | "stripe" | "kofi"
    pub receipt_hash: [u8; 32],
    pub creator_countersig: [u8; 64],    // Ed25519 signature by creation_author after verifying funds
}

/// Time-bound paid membership pass signed by creator node to decrypt member-only blobs.
pub struct MembershipPass {
    pub creator: ChannelId,
    pub member: ChannelId,
    pub tier_id: String,
    pub valid_until: u64,
    pub encrypted_tier_key: Vec<u8>,     // Sealed to member's X25519 key derived from Ed25519
}

/// Signed peer-to-peer copyright/takedown notice delivered to a creator's Studio Inbox.
pub struct DisputeNotice {
    pub target_blob: BlobHash,
    pub target_slug: String,
    pub claimant_name: String,
    pub claimant_contact: String,
    pub claim_summary: String,
    pub evidence_url: Option<String>,
}
```

---

## 3. Networking, Swarming & Local Playback (`crates/localpeer-node`)

### 3.1 ALPN Protocols Multiplexed on `iroh 1.5` `Router`

| ALPN | Handler | Purpose |
| :--- | :--- | :--- |
| `iroh-blobs` ALPN | `iroh_blobs::BlobsProtocol` | 16 KiB BLAKE3 Merkle-verified chunk transfer & swarming |
| `iroh-gossip` ALPN | `iroh_gossip::net::Gossip` | Topic discovery (`#local-ai`, `#sponsor-bounties`), channel feed updates, comments, live chat |
| `localpeer/sync/1` | `LocalPeerSyncProtocol` | Catch-up delta sync of signed manifests, comments, reactions, and `SponsorSlotManifest`s |
| `localpeer/rpc/1` | `irpc 1.0` endpoint | Authenticated Studio-to-`localpeerd` remote control over LAN/Tailscale (pairing via QR/NodeId) |

### 3.2 Subscriber Auto-Pinning, Private Device Sync & Storage Budget

- Viewers configure a single **Auto-Pin Storage Budget** (default `10 GB`, slider `0 GB`–`2 TB`).
- Subscribing to a `ChannelId` pins the channel's `ChannelProfile`, latest `N` `CreationManifest`s, active `SponsorSlotManifest`s, and newest media renditions up to the budget using LRU eviction (always prioritizing lowest-seeded subscribed creations first).
- **Private Multi-Device Subscription Sync:** A user's own subscription list, watch progress, and muted labels are encrypted with a key derived from their `ChannelId` secret and synced privately between their desktop, mini-node, and phone via QR pairing over `localpeer/sync/1` (never exposed publicly on gossip).
- Mobile builds default to **download-only on cellular** and permit background co-seeding strictly on **unmetered Wi-Fi + charging**.

### 3.3 Local HTTP `206 Partial Content` Gateway & OBS Alert Endpoint

- `localpeerd` binds a loopback-only HTTP server (`127.0.0.1:<ephemeral_port>`) with a per-session bearer token.
- `GET /blob/<blake3-hash>` serves `Accept-Ranges: bytes` and HTTP `206 Partial Content` directly from `iroh-blobs` (reading local verified chunks or streaming missing byte ranges on-demand from connected swarm peers).
- `GET /obs-alerts` serves a lightweight local Browser Source overlay + SSE stream that fires on-screen SuperChat / TTS alerts **only** after the creator's node verifies payment (`BOLT 12` preimage or local read-only Stripe webhook) and countersigns a `SignedBoost`.
- Keeps RAM footprint tiny (< 64 MB buffer overhead) even for multi-gigabyte 4K AV1 files while giving `<video>` and native players instant scrubbing.

---

## 4. Local Media Pipeline & Offline YouTube Bridge

### 4.1 Hardware Encoder Detection (`crates/localpeer-media`)

Priority order probed automatically at startup via `ffmpeg`:
1. NVIDIA: `av1_nvenc` -> `hevc_nvenc` -> `h264_nvenc`
2. AMD Radeon (e.g., UM890 Pro 780M): `av1_amf` -> `hevc_amf` -> `h264_amf`
3. Intel QuickSync: `av1_qsv` -> `hevc_qsv` -> `h264_qsv`
4. Apple Silicon: `hevc_videotoolbox` -> `h264_videotoolbox`
5. Software fallback: `libsvtav1` / `libx264`

All VOD outputs include `-movflags +faststart` (or fragmented CMAF) for instant byte-range playback.

### 4.2 Offline Bridge & Strict Google Quarantine (`crates/localpeer-bridge` & `crates/mock-youtube`)

- **1-Click Google Takeout Vault Importer:** Parses local Google Takeout `.zip` archives (`videos/`, metadata JSON, playlists, `.vtt` captions, `subscriptions.csv`) completely offline into signed BLAKE3 `CreationManifest`s.
- **Single-Folder Dual Publishing (`SyndicationTarget` trait):** Watches a creator's local export folder, hashes and seeds the master to P2P immediately, and optionally forwards a copy via a creator-supplied `SyndicationTarget` implementation (tested 100% offline against `crates/mock-youtube`; zero Google OAuth secrets in repo).
- **Cryptographic "Lifeboat Link" & Unified Viewer Subscriptions:** Imports `subscriptions.csv`, FreeTube `.db`/`.ndjson`, NewPipe `.json`, and **OPML** feeds. Polls unauthenticated public YouTube Atom XML RSS feeds locally for creators not yet on P2P; when a YouTube channel bio lists a `localpeer:` handle verified over the DHT, maps the `UC...` Channel ID to the creator's `ChannelId` and switches automatically to native P2P swarming so followers never lose access if YouTube terminates the channel.
- **Single-Encode OBS Simulcast (`LiveTransport` trait) & Auto-VOD:**
  - Accepts one local OBS hardware encode on `127.0.0.1:19350` (zero double GPU encoding).
  - Optionally forwards raw RTMP packets to a creator-configured upstream (`mock-youtube` / local `MediaMTX` in dev/CI).
  - Simultaneously broadcasts Ed25519-signed live segments via `LiveTransport` (`ChunkedBlobLive` 2s CMAF in v0.1; pluggable `iroh-live` Media-over-QUIC **Peer Tree Fanout** via 4–8 Tier-1 subscriber relay peers targeting 0.5s–1.5s latency in v0.2).
  - Sequentially writes live segments + synced live-chat log to disk, finalizing a permanent BLAKE3 VOD replay automatically on stream end.

### 4.3 Offline Test Harness Contracts (`crates/mock-youtube`)

All bridge tests MUST pass 100% offline with zero Google credentials:

- **Resumable Upload Mock (`axum` on `127.0.0.1`):**
  1. `POST /upload/youtube/v3/videos?uploadType=resumable&part=snippet,status` validates `X-Upload-Content-Type`, `X-Upload-Content-Length`, and JSON metadata, returning `200 OK` with `Location: http://127.0.0.1:<port>/upload-session/<id>`.
  2. `PUT /upload-session/<id>` accepts `Content-Range` streamed chunks and returns `{ "id": "<mock_video_id>", "status": { "uploadStatus": "uploaded" } }`.
- **Synthetic Google Takeout `.zip` Fixture:** Matches the exact directory layout `Takeout/YouTube and YouTube Music/{videos/, playlists/playlists.json, subscriptions/subscriptions.csv}` (`Channel Id,Channel Url,Channel Title`).
- **Atom XML Feed Mock:** Serves fixture XML matching `/feeds/videos.xml?channel_id=UC...` for offline RSS parser tests.
- **Local RTMP Simulcast Mirror:** Dev/CI verifies OBS single-encode forwarding against local `MediaMTX` (`rtmp://127.0.0.1:1935/live2/test-stream-key`, previewable via `http://127.0.0.1:8888/live2/test-stream-key`).

---

## 5. `localpeerd` CLI, `irpc` & MCP Interface

Every core operation works headlessly before GUI integration:

- `localpeerd init` — Generate Ed25519 identity in OS keyring/data dir, print `@slug#tag` and `NodeId`.
- `localpeerd start [--vault <dir>] [--pin-budget-gb <n>] [--http-port <p>]` — Start 24/7 P2P seedbox, HTTP 206 gateway, and `irpc` server.
- `localpeerd publish <file> --title <t> [--kind video|audio|article|bundle] [--encode auto|copy]` — Hash, sign `CreationManifest`, seed, and announce over gossip.
- `localpeerd subscribe <channel-id-or-handle> [--auto-pin]` — Subscribe and co-seed a channel.
- `localpeerd comment <channel>/<slug> --body <md>` — Compute micro-PoW if needed, sign, and broadcast `CommentEntry`.
- `localpeerd sponsor set --target all --clip <file> --cta-title <t> --cta-url <u> --expires <ts>` — Sign and broadcast a hot-swappable `SponsorSlotManifest`.
- `localpeerd mcp` — Expose read/publish/analytics/moderation tools over Model Context Protocol (`stdio`) for coding and creator agents.

---

## 6. Studio & Viewer UX Layout (`apps/localpeer-app`)

Clean-room dark obsidian/slate surfaces with cyan/emerald swarm badges (`Lucide` icons; zero YouTube assets or `#FF0000` branding):

- **Viewer Workspace:** Home feed (Subscriptions + Topic swarms), Watch page (familiar hotkeys `J/K/L`, `F`, `T`, `M`, `0–9`, `,`/`.`, chapter scrubber, transparent Likes + Dislikes, live `Watching Now` & `Peers Seeding` badges, threaded Markdown comments, non-intrusive Sponsor CTA card).
- **LocalPeer Studio (6-Tab Left Sidebar):**
  1. `Dashboard` — Live swarm viewers, total subscriber co-seeders, 24/7 `localpeerd` node health (RAM, NVMe free, % traffic offloaded to peers), latest comments.
  2. `Content` — Unified manager for Videos, Clips, Live, Audio, Articles, and Asset Bundles + drag-and-drop local GPU publish drawer & Takeout importer.
  3. `Swarm Analytics` — Concurrent peer graphs, auto-pin retention, upload bandwidth offloaded, verified reactions.
  4. `Community & Inbox` — Comment triage (Pin, Heart, Reply, thread-scoped Hide), unknown-key PoW difficulty slider, signed `DisputeNotice` inbox.
  5. `Earn` — Hot-Swappable `SponsorSlotManifest` timeline manager, direct payment links (`Stripe` / `Ko-fi` / `BOLT 12` / `XMR`), `MembershipPass` tiers, `#sponsor-bounties` gossip board, OBS alert URL.
  6. `Channel & Vault Settings` — Profile, `@slug#tag` / `@domain` verification, Auto-Pin disk budget slider, local vs. remote `localpeerd` QR/NodeId pairing, optional BYO Blossom mirror.

---

## 7. Phased Milestone Roadmap (Anti-Scope-Creep Sequence)

| Milestone | Scope | Exit Gate |
| :--- | :--- | :--- |
| **M1 — Headless P2P Core** | Cargo workspace + `localpeer-proto` (`wasm32` clean) + `localpeer-node` (`iroh 1.5`, `iroh-blobs 0.105`, `iroh-gossip 0.103`, `irpc 1.0`, SQLite sync, HTTP 206 gateway) + `localpeerd` CLI. | Automated integration test: Node A publishes a video + `SponsorSlotManifest`; Node B subscribes, auto-pins, streams via HTTP 206 byte ranges, and posts a PoW-verified comment + Like/Dislike synced back to Node A. |
| **M2 — Studio & Viewer Desktop MVP** | `localpeer-media` (FFmpeg HW probe + faststart AV1/H.264) + `localpeer-bridge` (Takeout `.zip`, FreeTube/NewPipe/CSV import, offline Atom RSS via `mock-youtube`) + `apps/localpeer-app` (Tauri v2 Viewer + 6-tab Studio). | Single-player Day-1 value: creator imports Takeout or encodes local video with GPU, publishes to `localpeerd`, watches with J/K/L + SponsorSlot card + comments. |
| **M3 — Discovery, Provenance & Monetization** | `tantivy` search + Pkarr/DNS `@domain` verification + Lookalike shield + `pHash` anti-freebooter + `SignedBoost` OBS alerts + `MembershipPass` encryption + `localpeerd mcp`. | End-to-end test verifying Lookalike detection, encrypted member blob playback, and countersigned SuperChat OBS alert. |
| **M4 — Live, Edge AI & Sovereign Distribution** | `LiveTransport` (`ChunkedBlobLive` + `iroh-live` MoQ) + local Whisper `.vtt` + ONNX advisory labels + `apps/localpeer-wasm` (`#watch/<hash>`) + Android APK + Ed25519 dual-rail updater. | Complete multi-platform release on `github.com/localpeer` + `localpeer.github.io` with zero cloud bills. |
