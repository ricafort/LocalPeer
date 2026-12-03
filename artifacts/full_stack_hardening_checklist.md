# LocalPeer — Exhaustive Full-Stack Audit & Master Hardening Checklist

> **Coverage:** 100% of the repository — all 8 Rust crates (`localpeer-proto`, `localpeer-node`, `localpeer-media`, `localpeer-ai`, `localpeer-bridge`, `mock-youtube`, `localpeerd`, `localpeer-app`), Studio/Viewer UI (`apps/localpeer-app/ui/index.html`), MV3 Browser Companion (`extensions/browser-companion/*`), GitHub Pages launcher (`docs/index.html`), OS installers/packaging scripts (`scripts/*`), CI/CD workflows (`.github/workflows/*`), and Docker / Umbrel / CasaOS / `iroh-relay` deployment manifests.
>
> **Execution Rule:** Work strictly bottom-up (**Wave 1 → Wave 2 → Wave 3 → Wave 4 → Wave 5 → Wave 6**) and pass all 4 mandatory verification gates (`cargo check --workspace`, `wasm32`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`) after every wave.

---

## Verified Clean Invariants (Already Passing)
- [x] **Offline YouTube Quarantine:** Zero embedded Google OAuth client IDs/secrets, zero hardcoded `googleapis.com` calls, `mock-youtube` enforces loopback-only `SocketAddr`, all 67 tests pass 100% offline.
- [x] **Dual License (`MIT OR Apache-2.0`):** Zero GPL/AGPL crates or copied proprietary assets.
- [x] **`--public-web` Media Streaming & XSS:** `route_public_media` streams via `Body::from_stream` (no full-video RAM buffering); `gateway.rs` never sniffs `text/html` or `image/svg+xml`; `docs/index.html` uses `.textContent` (no `innerHTML` DOM XSS).

---

## Audit Totals & Bottom-Up Execution Order

| Wave | Scope | P0 (Critical) | P1 (Functional) | P2 (Edge / Mem) | P3 (Tech Debt) | Target Release |
| :---: | :--- | :---: | :---: | :---: | :---: | :--- |
| **Wave 1** | Core Protocol & P2P Node (`localpeer-proto`, `localpeer-node`) | 9 | 10 | 6 | 4 | `v0.6.6` |
| **Wave 2** | Middle & Daemon (`media`, `ai`, `bridge`, `localpeerd`) | 8 | 11 | 5 | 3 | `v0.6.7` |
| **Wave 3** | Desktop App Security & Lifecycle (`localpeer-app/src/**`) | 8 | 4 | 4 | — | `v0.6.8` |
| **Wave 4** | Studio UI, Refresh Navigation & Browser Companion (`ui/`, `extensions/`) | — | 10 | 3 | — | `v0.6.8` |
| **Wave 5** | Web Launcher, Installers, CI/CD, Docker & Deploy (`docs/`, `scripts/`, `.github/`, `deploy/`) | 4 | 13 | 4 | 3 | `v0.6.9` |
| **Wave 6** | Structural Modularity & God-File Refactoring (`node.rs`, `lib.rs`, `index.html`) | — | — | — | 6 | `v0.7.0` |

---

## Wave 1 — Core Protocol & P2P Node (`localpeer-proto` + `localpeer-node`) — **COMPLETE (`v0.6.6`, 76/76 offline tests)**

### P0 — Critical Security, Privacy, Crashes & Data Loss
- [x] **W1-P0-1 · PoW Anti-Sybil Author Binding (`localpeer-proto` + `localpeer-node`)** — `crates/localpeer-proto/src/schema.rs`, `crates/localpeer-node/src/store.rs`, `crates/localpeer-node/src/node.rs`. Bound `author: &ChannelId` + type tag into `CommentEntry`, `ReactionEntry`, and `SubscribeEntry` `pow_binding_bytes(&author)`.
- [x] **W1-P0-2 · Zero Home-IP Leaks in Privacy Mode (`relay_only`) + Blossom SSRF Cap** — `crates/localpeer-node/src/node.rs`, `gateway.rs`. Disabled UDP `DhtDirectory` & direct HTTP Blossom fallback when `relay_only == true`; blocked private/link-local/metadata/loopback SSRF + HTTP redirects & enforced 2 GiB cap when `expected_size == 0`.
- [x] **W1-P0-3 · Sanitize Remaining 6 Dial Paths in `relay_only` Mode** — `node.rs`. Routed `bootstrap_peers`, `connect_and_discover_peer`, `ensure_blob_available`, `sync_to_remote_seedbox`, `redeem_ephemeral_pairing_code`, and `install_search_pack` through `sanitize_peer_addr()` + bounded dial timeouts.
- [x] **W1-P0-4 · Atomic Config Writes (Stop Silent Family PIN & Refusal List Wipe)** — `lib.rs` (`atomic_write_file`), `safety.rs`, `device_sync.rs`, `wot_search.rs`. Atomic temp + `0o600` creation + `sync_all` + `rename`, plus `.bak` recovery and fail-closed corruption protection for `safety_policy.json`.
- [x] **W1-P0-5 · Revoked `DeviceSubKeyGrant` Bypass Fix** — `device_sync.rs`. Deduplicated grants by highest verified `seq` per `(root_channel, device_key)` in both `load_device_grants` and `is_device_authorized`.
- [x] **W1-P0-6 · X25519 Small-Order Point Rejection in `MembershipPass` DH KEK** — `membership.rs`. Rejected all-zero DH output (`[0u8; 32]`) and zeroized stack secret buffers.
- [x] **W1-P0-7 · Stretched Passphrase KDF (`derive_identity_from_passphrase`) + Zeroization** — `recovery.rs`. Added 65,536-round stretched BLAKE3 KDF, strict non-zero trailing Base32 padding rejection, and volatile stack secret wiping.
- [x] **W1-P0-8 · Authenticate `LiveSegmentSeeder` Gossip Announcements** — `node.rs`. Verified gossip transport `msg.delivered_from` matches `seeder` in both global and `#topic` gossip loops.
- [x] **W1-P0-9 · Bounded Streaming for Search Packs & Member Media** — `node.rs`. Streamed `install_search_pack` blobs directly to disk with incremental BLAKE3 hashing instead of buffering whole `.zip` archives in RAM.

### P1 — Core Functional Bugs
- [x] **W1-P1-1 · Fix `sync_channel_social` Outbox Flush on Reused Single-Stream QUIC Conn** — `sync.rs`, `node.rs`. Looped bounded `accept_bi()` (up to 16 streams/conn with 15s timeouts) in `LocalPeerSyncHandler::accept`.
- [x] **W1-P1-2 · Fix OBS SuperChat Replay + SSE Graceful Shutdown Hang + JSON Escaping** — `store.rs` (`put_signed_boost_dedup`), `sync.rs`, `gateway.rs` (`shutdown_watch` + `serde_json::json!`).
- [x] **W1-P1-3 · Respect Persisted `public_discovery = false` on Startup DHT Announce** — `node.rs`. Used `effective_public_discovery` in startup DHT announcer.
- [x] **W1-P1-4 · Paginate `RecordsSince` Beyond 500 Records** — `node.rs`. Added `fetch_all_records_paginated` across `subscribe_and_sync`, `sync_channel_social`, `pull_peer_metadata_into_discovery`, and paginated `sync_to_remote_seedbox`.
- [x] **W1-P1-5 · SQLite `u64` Sign-Wrap, LWW, `put_comment` Hijack Logging & Overflow Fixes** — `store.rs`. Added `u64_to_sql_i64`, `affected > 0` check before `sync_log`, monotonic `membership_passes`/`release_manifests`, `saturating_add` analytics, and `sync_log` pruning on `delete_creation`.
- [x] **W1-P1-6 · Enforce `seq` Monotonicity in `ingest_profile` & `import_signed_labeler`** — `discovery.rs` (`profile_seq`), `safety.rs`.
- [x] **W1-P1-7 · Fix UTF-8 Byte-Length & Truncation Bug in `normalize_crockford_tag`** — `localpeer-proto/src/handle.rs`. Enforced `s.is_ascii() && s.len() == 4`.
- [x] **W1-P1-8 · Fix `gateway.rs` RFC 9110 `206` on Non-Range `GET` & Missing-Hint Partial Truncation** — `gateway.rs`. Only clamp & return `206` when the client sent a `Range` header.
- [x] **W1-P1-9 · Validate `CuratedLinkEntry` URL & `link_id` on Import + Canonicalize Scheme/Host** — `localpeer-node/src/wot_search.rs`, `localpeer-proto/src/wot_search.rs`.
- [x] **W1-P1-10 · Reclaim Live Segment Tags, Live-Mesh Tags & Expired Pairing Blobs + Verify Pairing Host** — `live.rs`, `node.rs`.

### P2 — Core Concurrency, Memory Bounds & SQLite Hygiene
- [x] **W1-P2-1 · Cap All In-Memory Maps & Caches** — `discovery.rs`, `store.rs` (`rate_limiter`), `gateway.rs`, `live.rs`.
- [x] **W1-P2-2 · Track `join_topic_mesh` & Background Tasks in `bg_tasks`** — `node.rs`.
- [x] **W1-P2-3 · Add Missing Network Timeouts & `PushRecords` Batch Cap** — `sync.rs`, `node.rs`.
- [x] **W1-P2-4 · Wrap Multi-Step SQLite Writes in Transactions + Add Missing Indexes (`blob_creation_index`, etc.)** — `store.rs`.
- [x] **W1-P2-5 · Replace `discovery.rs` `.expect("rwlock poisoned")` with Poison-Tolerant Helpers** — `discovery.rs`.
- [x] **W1-P2-6 · Cache `LocalSafetyPolicy` in Memory & Authenticate `.lpsync` Header `source_channel`** — `node.rs`, `device_sync.rs`.

---

## Wave 2 — Middle & Daemon Hardening (`localpeer-media`, `localpeer-ai`, `localpeer-bridge`, `localpeerd`) — **COMPLETE (`v0.6.7`, 82/82 offline tests)**

### P0 — Critical Security & Data Loss
- [x] **W2-P0-1 · Fix FFmpeg `tee` Muxer Injection & Path Traversal in `package_vod` / `pack-index`** — `localpeer-media/src/lib.rs`, `localpeerd/src/main.rs`.
- [x] **W2-P0-2 · Zip Decompression Bomb & Symlink Traversal Guards** — `knowledge_pack.rs`, `takeout.rs`, `static_export.rs`.
- [x] **W2-P0-3 · Hardened `0o600` Atomic Writes for `identity.key` & `mirror_upload.json`** — `localpeerd/src/lib.rs`, `mirror_sync.rs`.
- [x] **W2-P0-4 · Fix SSRF, Cross-Origin Bearer Leak & Redirects in `localpeer-bridge`** — `syndication.rs`, `rss.rs`, `social_announce.rs`, `mirror_upload.rs`.
- [x] **W2-P0-5 · HTML-Escape `public_base_url` in `public_web.rs` & Guard BYO Banner** — `public_web.rs`, `static_export.rs`, `activitypub.rs`.
- [x] **W2-P0-6 · Block Vault Secret Exfiltration in MCP `localpeer_publish`** — `mcp.rs`.

### P1 — Middle & Daemon Functional Bugs
- [x] **W2-P1-1 · Fix Whisper `.vtt` Filename Bug (`with_extension`) & Subprocess Cleanup (`.kill_on_drop(true)` + `-nostdin`)** — `localpeer-ai/src/lib.rs`, `localpeer-media/src/lib.rs`.
- [x] **W2-P1-2 · Fix FFmpeg `probe_encoders` Fallback, `hls_list_size=0` & `force_divisible_by=2`** — `localpeer-media/src/lib.rs`.
- [x] **W2-P1-3 · Fix `public_web.rs` CSP Blocking `/sw.js`, Image MIME Sniffing, `HEAD` Play Count & `X-Forwarded-For` Spoofing** — `public_web.rs`, `gateway.rs`.
- [x] **W2-P1-4 · Fix `static_export.rs` Relative Paths (`public_base_url: None`), Caption Lang/Label, Domain Hostname & ActivityPub Note Route** — `static_export.rs`, `activitypub.rs`, `public_web.rs`.
- [x] **W2-P1-5 · Atomic Knowledge Pack Extraction (Prevent Permanent Cache Poisoning)** — `knowledge_pack.rs`.
- [x] **W2-P1-6 · Handle Unix `SIGTERM` in `localpeerd start`, Fix `clap` Bool Flags, Guard Members-Only `Announce` & Warn on Invalid `--mirror`** — `localpeerd/src/main.rs`.
- [x] **W2-P1-7 · Fix Bridge Edge Cases (`unescape_xml` Order, `head_exists` 401/403, SigV4 Path Encoding, Atom Attributes/CDATA, Takeout Collisions)** — `subscriptions.rs`, `mirror_upload.rs`, `rss.rs`, `takeout.rs`.
- [x] **W2-P1-8 · Fix VTT Milliseconds (`00:01.5` → `500ms`), Lenient Tantivy Query Parser, & WoT Author Dedup** — `localpeer-ai/src/lib.rs`, `knowledge_pack.rs`.
- [x] **W2-P1-9 · Fix MCP JSON-RPC 2.0 Compliance (`id: null`, `ping`, `isError`) & Guard `renditions.first()`** — `mcp.rs`, `main.rs`.

### P2 — Middle & Daemon Memory, Concurrency & Secret Hygiene
- [x] **W2-P2-1 · Eliminate Full-File RAM Reads in `DefaultPerceptualHasher` & `ResumableUploadClient` + Clean Temp Files on Drop** — `localpeer-media/src/lib.rs`, `syndication.rs`, `mirror_sync.rs`.
- [x] **W2-P2-2 · Reuse `tantivy::IndexReader` + Offload Sync Indexing/Commits to `spawn_blocking`** — `localpeer-ai/src/lib.rs`, `knowledge_pack.rs`.
- [x] **W2-P2-3 · Redact Secrets in `Debug` Impls & Add Env-Var Alternatives for Sensitive CLI Flags + Cap MCP Line Length** — `mirror_upload.rs`, `social_announce.rs`, `syndication.rs`, `mcp.rs`, `main.rs`.

---

## Wave 3 — Desktop App Security & Lifecycle (`apps/localpeer-app/src/**`) — **COMPLETE (83/83 offline tests; ships in `v0.6.8` with Wave 4)**

### P0 — Critical Security, Data Loss & Lifecycle
- [x] **W3-P0-1 · Fix `safeHref()` DOM XSS (Blocks Recovery Key Theft via Remote P2P Metadata)** — `ui/index.html`, `src/lib.rs`.
- [x] **W3-P0-2 · Fix LAN Mobile Companion XSS, Missing Security Headers & PIN Rate Limiting** — `src/lib.rs`.
- [x] **W3-P0-3 · Close Complete Family PIN Mode Bypass** — `src/lib.rs`.
- [x] **W3-P0-4 · Fix Unix Path Traversal in `cleanup_staged_upload`** — `src/lib.rs`.
- [x] **W3-P0-5 · Fix DNS Rebinding (`Host` Validation), Cross-Port Loopback CSRF, PNA `OPTIONS` Preflight & `#[cfg(any(test, debug_assertions))]` Gate on `dns_txt_override`** — `src/lib.rs`.
- [x] **W3-P0-6 · Graceful Shutdown (`daemon.shutdown()`, Stop FFmpeg & LAN Server, Join Tray)** — `src/lib.rs`, `src/main.rs`, `src/tray.rs`.
- [x] **W3-P0-7 · Cap `api_live_ingest_segment` Body Limit (`16 MiB`) & Fix Member Stream MIME** — `src/lib.rs`.
- [x] **W3-P0-8 · Atomic `0o600` Writes for `identity.key`, `social_announce.json`, `network_settings.json` & `verified_domains.json`** — `src/lib.rs`.

### P1 — App Backend Reliability Bugs
- [x] **W3-P1-1 · Fix Broken Single-Instance Handoff (256-Byte Header Truncation + `4780..=4795` Port Range)** — `src/main.rs`.
- [x] **W3-P1-2 · Persist `UiState.imported_subs` & Lifeboat Links Across Restarts** — `src/lib.rs`.
- [x] **W3-P1-3 · Fix Static Site ZIP Export Deleting Folder Exports & Concurrent Races** — `src/lib.rs`.
- [x] **W3-P1-4 · Fix Misc Backend Bugs (`auto_announce_on_publish`, Whisper `--` Flag Guard, Profile Validation Order, Unique Staging Names, Shared `reqwest::Client`, Cache `MountedKnowledgePack`)** — `src/lib.rs`.

---

## Wave 4 — Studio UI, Refresh Navigation Persistence & Browser Companion (`ui/index.html` + `extensions/`) — **COMPLETE (`v0.6.8`, 84/84 offline tests)**

### P1 — User-Facing UI & Extension Bugs
- [x] **W4-P1-1 · Persist Active Page / Studio Tab Across Browser Refresh (`F5`)** *(User-reported!)* — `ui/index.html` (`#studio/<tab>`, `#watch/<creator>/<blob>`, `#channel/<creator>`, `#viewer/<view>`, plus `hashchange` & `popstate` support).
- [x] **W4-P1-2 · Fix Browser Companion Extension on Firefox MV3 (Promise vs Callback API) + Stale SPA Context + Dynamic Timestamp `t`** — `extensions/browser-companion/{content.js,background.js,popup.js}`.
- [x] **W4-P1-3 · Fix Playlist Video Clicks Breaking Queue & Double-Loading (`e.stopPropagation()`)** — `ui/index.html`.
- [x] **W4-P1-4 · Fix Upload Modal State Leakage (`generatedVttPath` etc.) & Pre-Filled Title Overwrite** — `ui/index.html`.
- [x] **W4-P1-5 · Stop Per-Video "Unlisted" Selector from Disabling Channel-Wide Public Discovery** — `ui/index.html`.
- [x] **W4-P1-6 · Scope `<video>` Hotkeys Strictly to Active Watch View** — `ui/index.html`.
- [x] **W4-P1-7 · Preserve Monero & Extra Payment Links When Saving Profile** — `ui/index.html`.
- [x] **W4-P1-8 · Fix `loadCreation` Race Condition, `historyTimer` Leak, `pollLiveWatch` Overlap, Unchecked `res.json()` & `URL.revokeObjectURL()`** — `ui/index.html`.

---

## Wave 5 — Web Launcher, Installers, CI/CD, Docker & Deploy Manifests — **COMPLETE (`v0.6.9`, 88/88 offline tests)**

### P0 — Critical Security
- [x] **W5-P0-1 · Fail-Closed SHA-256 Verification & `--version` Validation in `scripts/install-macos.sh`** — `scripts/install-macos.sh`.
- [x] **W5-P0-2 · Fix `?m=` URL Allowlist Bypass (`http://127.0.0.1:@evil`) + `preload="none"` + CSP & `no-referrer` in `docs/index.html`** — `docs/index.html`.
- [x] **W5-P0-3 · Scope Minimal Per-Job `GITHUB_TOKEN` Permissions, Eliminate `${{ }}` Shell Injection & Always Delete `dev-id.p12`** — `.github/workflows/{ci,release,docker}.yml`.

### P1 — Functional Bugs in CI, Docker, Installers & Deploy
- [x] **W5-P1-1 · Fix `sync-release-notes.yml` Wiping `SHA256SUMS.txt` From Every Published Release** — `.github/workflows/sync-release-notes.yml`.
- [x] **W5-P1-2 · Rewrite `deploy/iroh-relay/docker-compose.yml` for Actual `iroh-relay 1.5` TOML Config & Port `7842/udp`** — `deploy/iroh-relay/{docker-compose.yml,iroh-relay.toml.example}`.
- [x] **W5-P1-3 · Add `.dockerignore`, Fix CasaOS `/data` First-Boot Permissions, Add `init: true`, Guard `:latest` Tag & Update App Store Manifests (`@sha256:` Pin)** — `.dockerignore`, `Dockerfile`, `docker-compose.yml`, `.github/workflows/docker.yml`, `deploy/{umbrel,casaos}/`.
- [x] **W5-P1-4 · Fix Windows & macOS Installers, Uninstaller & Release Builder Bugs** — `scripts/{install-localpeer.ps1,uninstall-localpeer.ps1,install-macos.sh,uninstall-macos.sh,build-macos-release.sh,build-release.ps1,package-extension.ps1}`.
- [x] **W5-P1-5 · Fix `docs/index.html` `hashchange`, Second `?` Parsing, Concurrent Port Probe, `channel_id` Check & Stale `v0.4` Label** — `docs/index.html`.
- [x] **W5-P1-6 · Dedicated `pages.yml` Trigger + Fix `PREV_TAG` Calculation in `release.yml`** — `.github/workflows/{pages.yml,release.yml}`.
- [x] **W5-P1-7 · Harden `crates/mock-youtube` (Remove 2 MiB Body Limit, Add `Range:` on 308, Add Unit Tests)** — `crates/mock-youtube/src/lib.rs`.

---

## Wave 6 — Structural Modularity & Technical Debt Refactoring (P3 — Post-Hardening) — **COMPLETE (`v0.7.0`, 89/89 offline tests)**

- [x] **W6-P3-1 · Split `crates/localpeer-node/src/node.rs` (4,718 lines)** into `node/{mod,live,publishing,discovery_sync,safety_wot}.rs`, consolidated duplicated hex codecs into `localpeer-node/src/lib.rs`, and unified global + `#topic` gossip loops into `run_discovery_gossip_loop`.
- [x] **W6-P3-2 · Split `apps/localpeer-app/src/lib.rs` (9,800 lines)** into `lib.rs`, `middleware.rs`, `dto.rs`, `persistence.rs`, and `routes/{studio_core,social_live,network_sync,safety_wot}.rs`.
- [x] **W6-P3-3 · Split `apps/localpeer-app/ui/index.html` (7,451 lines)** into static `/assets/app.css` + `/assets/app.js`, eliminated the last inline `onclick`, and dropped `script-src 'unsafe-inline'` permanently from Studio CSP.
- [x] **W6-P3-4 · Split `crates/localpeer-node/src/store.rs` (2,800 lines)** into `store/{mod,social,analytics,vault,replica}.rs` & added `compact_retention_logs` + unit tests for `sync_log` and view tables.
- [x] **W6-P3-5 · Remove Unused Direct Dependencies & Stale TODOs** (`localpeer-node`, `localpeerd`, `localpeer-bridge`, `mock-youtube`).
- [x] **W6-P3-6 · Pin GitHub Actions to Full Commit SHAs** across all 5 workflows + added `timeout-minutes` & `concurrency` to `ci.yml`.
