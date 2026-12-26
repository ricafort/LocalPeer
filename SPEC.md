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
    /// Multi-frame 128-bit 2D visual `dHash` digests across up to 8 sampled video frames (`v0.7.2+`).
    /// Omitted from canonical CBOR when empty so earlier `v0.7.1` envelopes remain wire-compatible.
    pub frame_phashes: Vec<PerceptualHash>,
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

/// Composable opt-in safety list target (`localpeer/v1/safety_label_list`).
/// `Opaque*` variants implement IPFS `BadBits`-style double-hashing
/// (`BLAKE3("localpeer:badbits:<kind>:v1:" || raw_bytes)`) so illegal-content refusal lists
/// never expose raw illegal `BlobHash`, `ChannelId`, or `PerceptualHash` values on the wire.
pub enum SafetyLabelTarget {
    Blob(BlobHash),
    Channel(ChannelId),
    PerceptualHash(PerceptualHash),
    OpaqueBlob(BlobHash),
    OpaqueChannel(BlobHash),
    OpaquePerceptualHash(BlobHash),
}

/// Privacy-preserving, unlinkable swarm playback receipt (`v0.6.1`, domain `"localpeer/v1/view_receipt"`).
///
/// Privacy & Anti-Sybil design:
/// - Signed by a per-video derived ephemeral Ed25519 key:
///   `ephemeral_seed = BLAKE3_derive_key("localpeer/v1/unlinkable-view-key", viewer_root_seed || creator_id || creation_slug)`.
/// - Rewatching the same video derives the exact same `author` (deduplicating cleanly to 1 unique view),
///   while watching two different videos yields completely unrelated keys (zero cross-video surveillance)
///   and the creator cannot link the key back to the viewer's real `ChannelId`.
/// - Emitted ONLY after `>= 30s` of active playback (`>= 50%` for clips < 60s), NEVER by background auto-pinning,
///   and fully disabled when the viewer enables "Watch Privately".
/// - Bound to a `16-bit` BLAKE3 micro-PoW stamp (`pow_binding_bytes`) to deter zero-cost Sybil view farms.
pub struct ViewReceipt {
    pub creation_author: ChannelId,
    pub creation_slug: String,
    /// Optional month bucket (`YYYYMM`, e.g. `202612`) or `0` for lifetime-unique deduplication.
    pub epoch_bucket: u32,
    /// Verified playback seconds reached before emitting (`>= 30`, or `>= 50%` of short clip duration).
    pub watch_secs: u32,
    pub pow: Option<PowStamp>,
}
```

#### Direct Origin Telemetry (`iroh-blobs` `EventSender` + `--public-web`)
- `LocalPeerNode` wires `iroh-blobs 0.105`'s non-blocking `EventSender` (`ConnectMode::Notify`, `RequestMode::NotifyLog`) to accumulate outbound bytes served per `(creation_slug, remote_endpoint_id, utc_day)` strictly in local SQLite (`video_direct_streams` / `video_view_stats`).
- Counts `+1` **Direct P2P Stream** once per `(creation_slug, remote_endpoint_id, utc_day)` only when cumulative payload transferred meets `>= min(2 MiB, total_byte_len / 5)` (eliminating HTTP `206` range-window & scrubbing inflation).
- `--public-web` increments **Web Portal Plays** per `(creation_slug, daily_salted_hash)` using an in-memory daily rotating random salt (never persisting raw IP addresses).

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

/// Signed peer-to-peer copyright/takedown notice delivered to a creator's Studio Inbox over `localpeer/sync/1`.
pub struct DisputeNotice {
    pub target_blob: BlobHash,
    pub target_slug: String,
    pub claimant_name: String,
    pub claimant_contact: String,
    pub claim_summary: String,
    pub evidence_url: Option<String>,
    pub target_creator: Option<ChannelId>, // v0.8.0+ recipient binding (omitted when None for CBOR compat)
    pub pow: Option<PowStamp>,             // v0.8.0+ anti-spam BLAKE3 micro-PoW for unknown claimants
}

/// Signed cryptographic "Lifeboat Claim" anchoring a legacy YouTube `UC...` Channel ID
/// to a permanent `ChannelId` over deterministic Mainline DHT keys (wrapped in `SignedEnvelope`).
///
/// Why this survives a YouTube ban:
/// Even after YouTube deletes a channel page (404), subscribers' Takeout `subscriptions.csv`,
/// FreeTube `.db`, and NewPipe `.json` backups still hold the `UC...` ID, allowing automatic
/// recovery via Tier 1 (pre-ban bio witness) or Tier 2 (verified `@domain` + `pHash` proof)
/// while blocking unverified Tier-3 hijackers from auto-redirecting traffic.
pub struct LifeboatClaim {
    pub youtube_channel_id: String,          // e.g. "UC29czJJhZSwKqMWJceoVOiA"
    pub verified_vanity_domain: Option<String>, // e.g. "ricafort.github.io" for Tier-2 post-ban proof
    pub seq: u64,
}

/// Per-channel viewer routing preference when a creator exists on both YouTube and LocalPeer.
pub enum ChannelRoutingMode {
    /// Default: stream native LocalPeer P2P whenever mirrored; fall back to public RSS for older videos.
    PreferLocalPeer,
    /// Watch via YouTube normally; auto-switch to LocalPeer on block, takedown, age-gate, or channel ban.
    FailoverOnly,
    /// Silently co-seed newest LocalPeer releases in background as off-site insurance regardless of player.
    VaultCoSeed,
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
| `localpeer/rpc/1` | `irpc 1.0` endpoint | Authenticated Studio-to-`localpeerd` remote seedbox control (`SeedboxMirror` `DeviceSubKeyGrant` auth, re-checked per request) |

### 3.2 Subscriber Auto-Pinning, Private Device Sync & Storage Budget

- Viewers configure a single **Auto-Pin Storage Budget** (default `10 GB`, slider `0 GB`–`2 TB`).
- Subscribing to a `ChannelId` pins the channel's `ChannelProfile`, latest `N` `CreationManifest`s, active `SponsorSlotManifest`s, and newest media renditions up to the budget using LRU eviction (always prioritizing lowest-seeded subscribed creations first).
- **Private Multi-Device Subscription Sync:** A user's own subscription list, watch progress, and muted labels are encrypted with a key derived from their `ChannelId` secret and synced privately between their desktop, mini-node, and phone via QR pairing over `localpeer/sync/1` (never exposed publicly on gossip).
- Mobile builds default to **download-only on cellular** and permit background co-seeding strictly on **unmetered Wi-Fi + charging**.

### 3.3 Local HTTP `206 Partial Content` Gateway & OBS Alert Endpoint

- `localpeerd` binds a loopback-only HTTP server (`127.0.0.1:<ephemeral_port>`) with a per-session bearer token.
- `GET /blob/<blake3-hash>` serves `Accept-Ranges: bytes` and HTTP `206 Partial Content` directly from `iroh-blobs` (reading local verified chunks or streaming missing Bao chunk ranges on-demand in bounded 512 KiB windows over pooled per-peer QUIC connections with a progress-aware stall watchdog, immediately returning already-cached faststart prefixes for open-ended `Range: bytes=0-` requests, and applying loopback-only CORS headers to all responses).
- `GET /obs-alerts` serves a lightweight local Browser Source overlay + SSE stream that fires on-screen SuperChat / TTS alerts **only** after the creator's node verifies payment (`BOLT 12` preimage or local read-only Stripe webhook) and countersigns a `SignedBoost`.
- **Home-ISP Upload Bandwidth Cap (`max_upload_kbps`):** Shared lock-light async token bucket (`1 Mbps = 1_000 kbps = 125_000 B/s`, `0` = unlimited) enforced uniformly across `iroh-blobs` `ThrottleMode::Intercept` and `--public-web` streaming, persisted in SQLite (`"max_upload_kbps"`).
- Keeps RAM footprint tiny (< 64 MB buffer overhead) even for multi-gigabyte 4K AV1 files while giving `<video>` and native players instant scrubbing.
- **Chunked Streaming Member Encryption (`LPENC1`, `v0.8.0+`):** Members-only media uses a 44-byte `LPENC1` header + 256 KiB `XChaCha20-Poly1305` authenticated chunks (per-chunk `XNonce`, 53-byte AAD, legacy single-shot read compatibility) so `/api/member-stream/{creator}/{blob}/{tier_id}` streams multi-GB 4K files in O(1) RAM with exact HTTP `206` / `416` seeking.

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
- **Cryptographic "Lifeboat Link", Deterministic DHT Rescue & Routing Modes:** Imports `subscriptions.csv`, FreeTube `.db`/`.ndjson`, NewPipe `.json`, and **OPML** feeds. Supports per-channel `ChannelRoutingMode` (`PreferLocalPeer`, `FailoverOnly`, `VaultCoSeed`). Creators and co-seeders announce signed `LifeboatClaim`s under deterministic Mainline DHT keys (`SHA1("localpeer:yt-channel:" + uc_id)` and `SHA1("localpeer:yt-video:" + video_id)`) so dead `UC...` subscriptions and broken links heal even *after* a YouTube ban. Clients enforce 3-tier anti-hijack verification (Tier 1 pre-ban witness -> auto-redirect; Tier 2 verified `@domain` + `pHash` match -> auto-redirect with Verified Recovery badge; Tier 3 unverified claim -> block auto-redirect + warning banner). Optional `extensions/browser-companion/` Manifest V3 extension queries loopback `127.0.0.1` `localpeerd` to offer 1-click P2P switching or automatic dead-page recovery (tested offline against `mock-youtube`).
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
- `localpeerd start [--vault <dir>] [--pin-budget-gb <n>] [--max-upload-mbps <n>] [--http-port <p>]` — Start 24/7 P2P seedbox, HTTP 206 gateway, upload bandwidth limiter, and `irpc 1.0` server (`localpeer/rpc/1`).
- `localpeerd remote --peer <target> [--offline] [--json] <status|creations|set-budget|set-upload-limit|mirror|unmirror|disputes>` — Control an authorized remote 24/7 seedbox over `irpc 1.0` (`SeedboxMirror` sub-key required).
- `localpeerd publish <file> --title <t> [--kind video|audio|article|bundle] [--encode auto|copy]` — Hash, sign `CreationManifest`, seed, and announce over gossip.
- `localpeerd subscribe <channel-id-or-handle> [--auto-pin]` — Subscribe and co-seed a channel.
- `localpeerd comment <channel>/<slug> --body <md>` — Compute micro-PoW if needed, sign, and broadcast `CommentEntry`.
- `localpeerd sponsor set --target all --clip <file> --cta-title <t> --cta-url <u> --expires <ts>` — Sign and broadcast a hot-swappable `SponsorSlotManifest`.
- `localpeerd safety block-and-report [--blob <hash>] [--channel <id>] [--reason <r>] [--emit-opaque-list]` — Locally refuse, physically purge `FsStore` / SQLite / `tantivy`, optionally emit a BadBits opaque `SafetyLabelList`, and output a metadata-only `ZeroCustodyEvidenceReceipt` with statutory authority links (`eSafety`, `ACCCE`, `NCMEC`, `IWF`, `INHOPE`).
- `localpeerd safety scan-visual <file> [--duration-ms <ms>] [--max-frames 8]` — Run the 100% offline multi-frame `64×64` visual NSFW / bait-and-switch classifier (`VULN-7`) on a local media file with zero cloud calls.
- `localpeerd safety sign-label-list ... [--opaque]` — Sign an opt-in `SafetyLabelList` (with `--opaque` double-hashing targets for safe BadBits distribution).
- `localpeerd mcp` — Expose read/publish/analytics/moderation/safety tools (including `localpeer_safety_block_and_report` and `localpeer_safety_scan_visual`) over Model Context Protocol (`stdio`) for coding and creator agents.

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

| Milestone | Status | Scope | Exit Gate |
| :--- | :--- | :--- | :--- |
| **M1A — Workspace & Protocol Core** | **Done** | 8-crate Cargo workspace (`edition = "2024"`, MSRV `1.91`) + full `localpeer-proto` (`wasm32`-pure Ed25519, canonical CBOR `SignedEnvelope<T>`, 3-layer handles, BLAKE3 PoW, all schemas) + locked trait stubs + 3-OS GitHub Actions CI. | `wasm32`, `cargo check`, `clippy -D warnings`, `cargo test` green; single `iroh v1.5.0`, `irpc v1.0.0`, `ed25519-dalek v3.0.0`, `blake3 v1.8.8` in `cargo tree`. |
| **M1B — Headless Two-Node P2P Core** | **Done** | `localpeer-node` (`iroh 1.5` Router, `iroh-blobs 0.105`, `iroh-gossip 0.103`, `irpc 1.0` `SyncRecordsSince`, `SqliteReplicaStore`, auto-pinning LRU, loopback HTTP `206` gateway + `/obs-alerts` SSE) + `localpeerd` CLI. | Automated two-node integration test: Node A publishes a video + `SponsorSlotManifest`; Node B subscribes, auto-pins, streams via HTTP `206` byte ranges, and posts a PoW-verified comment + Like/Dislike synced back to Node A. |
| **M2 — Studio & Viewer Desktop MVP** | **Done** | `localpeer-media` (FFmpeg HW probe + `-movflags +faststart` AV1/H.264) + `localpeer-bridge` (Takeout `.zip`, FreeTube/NewPipe/OPML/CSV import, offline Atom RSS & resumable upload via `mock-youtube`) + `apps/localpeer-app` (clean-room Viewer + 6-tab Studio + Tauri v2 config) + `docs/index.html` (`#watch/<hash>`). | Single-player Day-1 value: creator imports Takeout or encodes local video with GPU, publishes to `localpeerd`, watches with `J/K/L` + `SponsorSlot` card + comments. |
| **M3 — Discovery, Provenance & Monetization** | **Done** | `localpeer-ai` (`tantivy` search + WebVTT chaptering + local advisory labels) + Pkarr 1,000-byte DHT & subscriber republishing + Lookalike shield + `pHash` anti-freebooter + 3-tier `LifeboatClaim` + `SignedBoost` OBS alerts + `MembershipPass` (`XChaCha20-Poly1305`) + `localpeerd mcp`. | End-to-end tests verifying Pkarr 1KB republish, anti-freebooter provenance, Lifeboat Tier 1/2/3, encrypted member blob playback, countersigned SuperChat OBS alert, and MCP JSON-RPC tools. |
| **M4 — Live, Edge AI & Sovereign Distribution** | **Done** | `LiveTransport` (`ChunkedBlobLive` 2s CMAF + auto-VOD finalization; `MoqIrohLive` plugin-ready) + local `whisper-cli` `.vtt` runner + `extensions/browser-companion/` Manifest V3 + `ReleaseManifest` dual-rail Ed25519 updater + 3-OS GitHub Releases & Pages workflow. | All workspace gates green (`wasm32`, `clippy -D warnings`, 24/24 offline tests including live CMAF -> VOD & dual-rail updater verification) + `release.yml` ready for `github.com/ricafort/LocalPeer`. |

---

## 8. Verified Engineering & Legal Refinements (Locked Nov 27, 2026)

1. **Rust MSRV `1.91` & Sovereign Discovery / Relay Independence:**
   - Workspace MSRV is `rust-version = "1.91"` (matching `iroh 1.5.0` and lookup crates).
   - Crypto aligns on a single `ed25519-dalek = "3.0"` (stable `3.0.0`, shared cleanly with `iroh 1.5.0` and `pkarr 9.0.0`) and `blake3 = "1.8.3"` with zero duplicate crypto crates.
   - `localpeer-node` explicitly wires `iroh-mainline-address-lookup = "0.6"` (serverless BEP-44 DHT), `iroh-mdns-address-lookup = "0.6"` (LAN discovery, plus explicit `EndpointAddr`/Tailscale ticket fallback for multi-NIC Windows WSL2/Hyper-V hosts), and `iroh-relay = "1.5"` (`RelayMode::Custom`) so `LocalPeer` never relies exclusively on n0's rate-limited `presets::N0` relays/DNS.
2. **Two-Tier `localpeer-sync` (Live Gossip + Historical Anti-Entropy):**
   - Because `iroh-gossip 0.103` does not replay historical messages to offline peers, `localpeer-node` pairs live gossip push with an `irpc 1.0` `SyncRecordsSince` catch-up handler + periodic `iroh-blobs` SQLite snapshot bundles.
   - Strict max-payload byte limits and per-author rate caps are enforced **before** writing any inbound record to SQLite.
3. **Pkarr 1,000-Byte BEP-44 Budget & Subscriber DHT Republishing:**
   - Mainline DHT (`BEP-44`) enforces a hard 1,000-byte payload ceiling and drops unrefreshed records after a few hours.
   - `Pkarr` DNS packets stay strictly under 1,000 bytes: endpoint routing, optional vanity proof TXT, and a single 32-byte `BLAKE3` `ChannelRootManifest` hash.
   - Subscriber auto-pinners may periodically republish a creator's already-signed `Pkarr` `SignedPacket` (preserving the creator's original signature and timestamp) so DHT discovery stays alive while the creator's origin PC is offline.
4. **Strict 100% On-Device AI Invariant (AU *Digital Duty of Care Bill 2026* Risk Reduction):**
   - Under Australia's passed *Online Safety Amendment (Digital Duty of Care) Bill 2026* (Section 25B, passed Nov 25, 2026), entities exercising day-to-day control over online/internet-connected AI services face statutory duty-of-care obligations and a private right of action.
   - `localpeer-ai` MUST remain strictly 100% local/on-device with **zero project-operated cloud AI endpoints** to avoid operating an online AI service (while still treating formal Australian legal review as a pre-public-launch checkpoint rather than assuming blanket statutory immunity).
5. **Fast-Start Seeking & Cross-OS WebView Codec Guardrails:**
   - `localpeer-media` mandates `-movflags +faststart` (moving the MP4 `moov` atom to byte 0) or CMAF `fMP4` init segments so loopback `127.0.0.1` HTTP `206` requests seek instantly without fetching tail bytes.
   - `apps/localpeer-app` probes `AV1` playback at runtime via `MediaSource.isTypeSupported` / `video.canPlayType` inside Tauri 2.12 webviews (WebView2, WKWebView, WebKitGTK) and automatically selects an `H.264`/`HEVC` rendition or software fallback when hardware `AV1` decode is unavailable.
6. **Post-Quantum Cryptography (PQC) Posture & Crypto Agility:**
   - **Content Addressing & PoW (`BLAKE3` 256-bit):** Already post-quantum resistant (128-bit security under Grover's algorithm); permanent `BlobHash` links and vault integrity require no migration.
   - **Member-Only Media & Sync Encryption (`XChaCha20-Poly1305` 256-bit):** Already post-quantum resistant (128-bit symmetric security against "harvest now, decrypt later").
   - **P2P Transport (`iroh` QUIC / TLS 1.3 via `rustls` + `aws-lc-rs`):** Inherits hybrid post-quantum key exchange (`X25519MLKEM768`, NIST FIPS 203) automatically as upstream `iroh` / `quinn` enables it.
   - **Channel Identity & Signatures (`Ed25519` — Long-Term 2030+ Migration Path):** `Ed25519` remains the shared root identity across `iroh` (`EndpointId`), `pkarr` (1,000-byte BEP-44 DHT packets cannot hold ~2.4–3.3 KB `ML-DSA` signatures), and `LocalPeer`. Because wire records carry `schema_version` and `localpeer-proto` already supports signed delegation/revocation (`DeviceSubKeyGrant`), future hybrid `Ed25519 + ML-DSA` channel key migration can roll out cleanly once upstream `iroh` standardizes PQ `EndpointId`s — without invalidating existing channels or `BLAKE3` video hashes.
