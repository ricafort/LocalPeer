# AGENTS.md — LocalPeer Workspace Engineering Rules

> Always-on workspace instructions for all coding agents working in `LocalPeer`.
> For product vision, personas, monetization, and legal context, consult `@VISION_AND_PRD.md` (loaded via `.agents/rules/product-vision.md`).
> For canonical wire schemas, crate boundaries, and protocol invariants, consult `@SPEC.md`.

---

## 1. Non-Negotiable Project Invariants

1. **Dual License Only:** Every crate and asset in this repository is licensed `MIT OR Apache-2.0`. Never add GPL/AGPL-licensed Rust crates or proprietary/source-available code (e.g., do not copy code from FreeTube, NewPipe, PeerTube, or Grayjay).
2. **Zero-Server / Zero-Ban Architecture:** Never introduce a mandatory central server, central user registry, global ban list, or account-suspension mechanism. Moderation is strictly client-side (advisory labels, viewer mute lists, micro-PoW for unknown keys) or thread-scoped (`HideCommentList`). Direct subscriptions to a `ChannelId` MUST always bypass heuristic spam filters.
3. **Strict Offline Google / YouTube Quarantine:** NEVER require a live Google/YouTube login, NEVER embed Google OAuth client IDs/secrets, and NEVER make authenticated HTTP requests to `googleapis.com` in code, tests, scripts, or CI. All upload/simulcast/RSS bridge tests MUST run 100% offline against `crates/mock-youtube` and local `127.0.0.1` servers.
4. **Clean-Room Originality:** Never copy YouTube CSS, proprietary icons, SVG assets, or `#FF0000` red play-button trade dress. Use MIT/ISC icons (`Lucide`) and LocalPeer's obsidian/slate + cyan/emerald visual identity.
5. **Headless CLI / `irpc` / MCP First:** Every Studio and Viewer capability must be implemented in library crates and exposed through `localpeerd` (`CLI` + `irpc 1.0` + `MCP`) before wiring GUI controls in `apps/localpeer-app`.
6. **Code Comments Standard:** Always include concise comments explaining **why** non-obvious code exists, any **tricky logic** (cryptography, PoW, byte-range streaming, concurrency), and clear `TODO` items with milestone tags (e.g., `// TODO(M2): ...`).

---

## 2. Verified Dependency Baseline (Late 2026 — Do Not Break Alignment)

All Rust crates in the workspace MUST align on Rust MSRV `1.91+` and the unified `iroh 1.5` / `irpc 1.0` line verified on `crates.io`:

- `iroh = "1.5"` (`iroh-base = "1.5"`, `iroh-relay = "1.5"`)
- `iroh-blobs = "0.105"`
- `iroh-gossip = "0.103"`
- `iroh-mainline-address-lookup = "0.6"` (serverless BEP-44 DHT; `0.6.1` latest)
- `iroh-mdns-address-lookup = "0.6"` (LAN mDNS; `0.6.1` latest)
- `irpc = "1.0"` (native `iroh` transport; **do NOT add legacy `irpc-iroh 0.17`**)
- `pkarr = "9.0"`
- `ed25519-dalek = "3.0"` (stable `3.0.0`, shared cleanly with `iroh 1.5` and `pkarr 9.0`)
- `blake3 = "1.8.3"`
- `tantivy = "0.27"`
- `tauri = "2.12"`

> **CRITICAL:** Do **NOT** add `iroh-docs = "0.101"` until upstream releases a version aligned with `iroh-blobs 0.105` + `irpc 1.0`. Metadata and social records sync deterministically via two-tier `localpeer-sync` (`iroh-gossip 0.103` live push + `irpc 1.0` `SyncRecordsSince` catch-up + `iroh-blobs` snapshots + local SQLite). `localpeer-ai` MUST remain 100% local/on-device with zero project-operated cloud AI endpoints.

---

## 3. 8-Crate Workspace Map & Strict Dependency Direction

Dependencies MUST flow downward only (no circular crate references):

```text
crates/localpeer-proto    (Pure Rust + wasm32; zero networking/OS/FS deps; canonical schemas, Ed25519, BLAKE3 PoW, handle parsing)
        ▲
        ├── crates/localpeer-node     (iroh 1.5 router, iroh-blobs, iroh-gossip, ReplicaStore SQLite sync, HTTP 206 local gateway, auto-pinning, LiveTransport trait)
        ├── crates/localpeer-media    (FFmpeg encoder probe & local GPU pipeline, 2s CMAF live segmenter, pHash provenance)
        ├── crates/localpeer-ai       (Local Whisper .vtt captions, chapter suggester, SQLite + tantivy + vector search, client-side advisory spam/NSFW labeler)
        ├── crates/localpeer-bridge   (Google Takeout .zip importer, FreeTube/NewPipe/OPML/CSV subscription importer, unauthenticated Atom RSS poller, SyndicationTarget trait, RTMP ingest bridge, optional Blossom/NIP-71 export)
        └── crates/mock-youtube       (100% offline test double for uploadType=resumable API, Atom XML RSS feeds, and local RTMP sink — dev/test only)
                ▲
                ├── crates/localpeerd         (Headless 24/7 daemon binary: CLI, irpc 1.0 server, MCP stdio/HTTP server, OBS alert endpoint)
                └── apps/localpeer-app        (Tauri v2 desktop + mobile shell: Viewer + 6-tab LocalPeer Studio)

docs/index.html           (Zero-cost static GitHub Pages launcher handling #watch/<blake3> deep links for https://ricafort.github.io/LocalPeer)
```

---

## 4. Mandatory Verification Gates

Before marking any coding task or PR complete, run and pass all applicable gates:

1. `cargo check --workspace`
2. `cargo check -p localpeer-proto --target wasm32-unknown-unknown` *(protects WASM purity of protocol types)*
3. `cargo clippy --workspace --all-targets -- -D warnings`
4. `cargo test --workspace`
5. For any changes touching `crates/localpeer-bridge` or `crates/mock-youtube`: verify zero outbound network calls are required by running tests offline.

---

## 5. Scoped Context Rules

- `.agents/rules/product-vision.md` — Model-decision rule pointing to `@VISION_AND_PRD.md`.
- `.agents/rules/proto-and-node.md` — Glob guardrail for `crates/localpeer-proto/**` and `crates/localpeer-node/**`.
- `.agents/rules/cleanroom-and-bridge.md` — Glob guardrail for `crates/localpeer-bridge/**`, `crates/mock-youtube/**`, and `apps/**`.
