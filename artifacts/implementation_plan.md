# LocalPeer — Master Implementation Plan (M1A – M4)

> **Repository:** `https://github.com/ricafort/LocalPeer`
> **Canonical Specs:** [VISION_AND_PRD.md](../VISION_AND_PRD.md) · [SPEC.md](../SPEC.md) · [AGENTS.md](../AGENTS.md)
> **OS Targets:** Windows, macOS (Apple Silicon & Intel), Linux (+ Android APK & static GitHub Pages launcher in M4)

---

## Status Overview

| Milestone | Status | Summary |
| :--- | :--- | :--- |
| **M1A — Workspace & Protocol Core** | **Done** (`f902ba3`) | 8-crate Rust 2024 workspace (MSRV `1.91`), `wasm32`-pure `localpeer-proto`, unified `iroh 1.5.0` / `irpc 1.0.0` / `ed25519-dalek 3.0.0` tree, locked traits, 3-OS GitHub Actions CI. |
| **M1B — Headless Two-Node P2P Core** | **Done** | `SqliteReplicaStore`, two-tier `localpeer-sync` (gossip + QUIC `SyncRecordsSince`), `iroh 1.5` `LocalPeerNode`, subscriber auto-pinning LRU, loopback HTTP `206` streaming gateway + `/obs-alerts` SSE, `localpeerd` CLI, and two-node E2E P2P test. |
| **M2 — Studio & Viewer Desktop MVP** | **Done** | `localpeer-media` (FFmpeg HW probe + `-movflags +faststart`), `localpeer-bridge` + `mock-youtube` (Takeout `.zip`, FreeTube/NewPipe/OPML/CSV, offline Atom RSS & resumable upload), `apps/localpeer-app` (clean-room Cinema Player + 6-tab Studio + Tauri 2.12 config), `docs/index.html`. |
| **M3 — Discovery, Provenance & Monetization** | Planned | `localpeer-ai` (`tantivy` search + local advisory labels), Pkarr 1,000-byte DHT + subscriber republishing, DNS/HTTPS `@domain` verification, Lookalike shield, `pHash` anti-freebooter, `SignedBoost` OBS alerts, `MembershipPass` (`XChaCha20-Poly1305`), `localpeerd mcp`. |
| **M4 — Live, Edge AI & Sovereign Distribution** | Planned | `LiveTransport` (`ChunkedBlobLive` 2s CMAF + `iroh-live` MoQ 4–8 peer tree fanout), OBS RTMP simulcast (`127.0.0.1:19350`), local Whisper `.vtt` + ONNX labels, Android APK (Obtainium), dual-rail Ed25519 updater. |

---

## Milestone 1B — Headless Two-Node P2P Core (Detailed Plan)

### 1. `crates/localpeer-node/src/store.rs` — `SqliteReplicaStore`
- Persistent WAL-mode SQLite store implementing `ReplicaStore`:
  - Tables: `channel_profiles`, `creations`, `comments`, `reactions`, `thread_moderation`, `sponsor_slots`, `signed_boosts`, `subscriptions`, `sync_log`, `auto_pin_ledger`.
  - **Pre-storage security gates (enforced BEFORE SQLite `INSERT`):**
    1. Max serialized payload size guard (`256 KiB`).
    2. Strict `SignedEnvelope::verify()` (`Ed25519` `verify_strict`).
    3. Per-author sliding-window rate cap on inbound untrusted records.
    4. BLAKE3 micro-PoW verification on `CommentEntry` and `ReactionEntry` when `author` is outside the local Web-of-Trust / subscriptions list.
    5. `SignedBoost::verify_countersig()` against `creation_author` (prevents spoofed SuperChats).
    6. `ThreadModerationList` verifies `envelope.author == creation_author` (strictly thread-scoped; zero global ban capability).
  - **Direct Subscription Guarantee:** `subscriptions` table stores subscribed `ChannelId`s + `auto_pin` flags; queries for subscribed channels bypass all heuristic filters.
  - **Auto-Pin LRU Ledger:** Tracks pinned blob byte sizes and `last_used_at` timestamps; computes exact eviction set whenever total pinned bytes exceed `auto_pin_budget_bytes`.
  - **Historical Catch-Up Cursor:** Every accepted `SyncRecord` appends to `sync_log(local_seq, channel_id, created_at, record_cbor)` so offline peers can catch up deterministically via `SyncRecordsSince`.

### 2. `crates/localpeer-node/src/sync.rs` — Two-Tier `localpeer-sync`
- Canonical `SyncRecord` enum covering all 7 signed protocol payloads (`ChannelProfile`, `CreationManifest`, `CommentEntry`, `ReactionEntry`, `ThreadModerationList`, `SponsorSlotManifest`, `SignedBoost`).
- **Tier 1 (Live Push):** `iroh-gossip 0.103` topic per `ChannelId` (`TopicId::from_bytes(*blake3::hash(b"localpeer/topic/channel/v1" || channel_id).as_bytes())`).
- **Tier 2 (Historical Anti-Entropy & Comment Push):** `LOCALPEER_SYNC_ALPN` (`b"localpeer/sync/1"`) QUIC `ProtocolHandler` handling:
  - `SyncWireRequest::RecordsSince { channel, since_seq, limit }` -> returns ordered `Vec<SyncRecord>` + `next_seq`.
  - `SyncWireRequest::PushRecords(Vec<SyncRecord>)` -> validates and ingests incoming records (such as subscriber PoW-verified comments & reactions pushed back to the creator's node) and returns accepted/rejected counts.

### 3. `crates/localpeer-node/src/gateway.rs` — Loopback HTTP `206` Gateway & OBS Alerts
- `axum` server bound strictly to `127.0.0.1:<port>` (refuses non-loopback binds).
- `GET /blob/{hash}`:
  - Queries blob size and serves `Accept-Ranges: bytes`.
  - Parses RFC 9110 `Range: bytes=start-end` (including open-ended `bytes=start-` and suffix `bytes=-suffix`).
  - Streams ONLY the requested byte range directly from `iroh_blobs::api::Store::blobs().reader(hash)` using `AsyncSeekExt` + bounded chunked `ReaderStream` (64 KiB chunks) — **zero full-file RAM buffering**.
  - Returns `206 Partial Content` + `Content-Range: bytes start-end/total` + `Content-Length` (or `416 Range Not Satisfiable` on invalid range).
- `GET /obs-alerts`:
  - Server-Sent Events (`text/event-stream`) stream emitting JSON payloads strictly for `SignedBoost` records that passed `verify_countersig()`.

### 4. `crates/localpeer-node/src/node.rs` — `LocalPeerNode` Runtime
- Builds `iroh 1.5` `Endpoint` supporting:
  - Configurable `RelayConfig` (`Disabled` for isolated offline tests, `Custom(Vec<RelayUrl>)` for sovereign relays, or `Default`).
  - Pluggable discovery toggles for `iroh-mainline-address-lookup 0.6.1` (BEP-44 DHT) and `iroh-mdns-address-lookup 0.6.1` (LAN), plus direct `EndpointAddr` dialing for multi-NIC Windows/Tailscale hosts.
- Mounts `iroh::protocol::Router` accepting:
  - `iroh_blobs::ALPN` -> `BlobsProtocol` backed by `FsStore::load(<data_dir>/blobs)`.
  - `iroh_gossip::ALPN` -> `Gossip`.
  - `LOCALPEER_SYNC_ALPN` -> `LocalPeerSyncHandler`.
- High-level methods:
  - `start`, `endpoint_addr`, `publish_file`, `publish_sponsor_slot`, `subscribe_and_sync` (dials peer, catches up via `RecordsSince`, downloads & auto-pins missing blobs via `iroh-blobs`, enforces LRU budget), `post_comment`, `post_reaction`, `reaction_tally`, `http_blob_url`, `shutdown`.

### 5. `crates/localpeerd` — Headless Daemon & CLI Wiring
- Persist/load Ed25519 identity seed in `<vault>/identity.key` (with `TODO(M2)` for OS keyring encryption).
- Implement `LocalDaemon` backing `DaemonRpc`.
- Wire `localpeerd init`, `start`, `publish`, `subscribe`, `comment`, and `sponsor set` commands to real `LocalPeerNode` operations.

### 6. Milestone 1B Verification & Exit Gate
- New automated integration test `crates/localpeer-node/tests/two_node_e2e.rs` (100% offline, `RelayMode::Disabled`, temp directories):
  1. Node A publishes a 64 KiB synthetic video file + `SponsorSlotManifest` (`SponsorTarget::AllCatalog`).
  2. Node B subscribes to Node A (`auto_pin = true`), syncs manifests over QUIC, and auto-pins the video blob into Node B's `FsStore`.
  3. Node B fetches `Range: bytes=1024-4095` from its loopback `127.0.0.1` HTTP `206` gateway and verifies HTTP `206`, exact `Content-Range`, and byte-for-byte equality with bytes `1024..=4095` of the original file.
  4. Node B verifies the active `SponsorSlotManifest` resolves for Node A's creation slug.
  5. Node B mines a BLAKE3 micro-PoW stamp, signs a `CommentEntry` and Like (`+1`) `ReactionEntry`, and pushes them over QUIC back to Node A.
  6. Node A verifies Node B's comment and `(likes=1, dislikes=0)` tally landed in SQLite — AND verifies an under-worked PoW comment and a forged `SignedBoost` are strictly rejected before touching SQLite.
- Mandatory gates:
  - `cargo check -p localpeer-proto --target wasm32-unknown-unknown`
  - `cargo check --workspace --all-targets`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`

---

## Milestones 2–4 Summary

- **Milestone 2 (Desktop MVP & Offline YouTube Bridge):**
  - `localpeer-media`: FFmpeg hardware encoder auto-probe (`av1_nvenc` / `av1_amf` / `av1_qsv` / `videotoolbox` / `libsvtav1`), `-movflags +faststart` VOD packager, 16-byte perceptual `pHash`.
  - `localpeer-bridge` + `mock-youtube`: 100% offline `axum` mock for `uploadType=resumable` + Atom XML RSS, Google Takeout `.zip` importer, FreeTube/NewPipe/OPML/`subscriptions.csv` importer, `SyndicationTarget` client.
  - `apps/localpeer-app` + `docs/index.html`: Clean-room Tauri 2.12 desktop shell (obsidian/slate + cyan/emerald, `Lucide` icons, runtime WebView `AV1` `canPlayType` fallback, `J/K/L` Cinema Player, 6-tab Studio) + static `#watch/<blake3>` launcher.
- **Milestone 3 (Discovery, Provenance & Monetization):**
  - `localpeer-ai`: 100% local `tantivy` search index + advisory labeler.
  - Pkarr 1,000-byte `SignedPacket` publishing + subscriber DHT republishing, DNS/HTTPS `@domain` verification, Layer-3 Lookalike banner, `pHash` anti-freebooter duplicate collapsing, **Deterministic Lifeboat DHT Rescue** (`LifeboatClaim`, 3-tier anti-hijack verification, `ChannelRoutingMode`), `SignedBoost` OBS alerts, `MembershipPass` `XChaCha20-Poly1305` decryption, `localpeerd mcp`.
- **Milestone 4 (Live, Local Whisper & Sovereign Releases):**
  - `LiveTransport`: `ChunkedBlobLive` (2s CMAF) + `MoqIrohLive` (`iroh-live` 4–8 peer tree fanout) + OBS single-encode RTMP simulcast (`127.0.0.1:19350`) + automatic VOD finalization.
  - Local `whisper.cpp` `.vtt` captions + optional sub-4B ONNX advisory model.
  - `extensions/browser-companion/` Manifest V3 extension (Firefox/Chrome/Brave) querying `127.0.0.1` `localpeerd` for 1-click P2P switching and dead YouTube link recovery (100% offline-tested via `mock-youtube`).
  - Cross-OS GitHub Releases installers (Windows `.msi`, macOS `.dmg`, Linux `.AppImage`/`.deb`, Android `.apk` for Obtainium) + dual-rail Ed25519 updater.
