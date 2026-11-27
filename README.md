# LocalPeer

**Local-first, global P2P creator media app, Studio, and 24/7 sovereign seed node.**

`LocalPeer` is a 100% open-source (`MIT OR Apache-2.0`), zero-server peer-to-peer platform built in Rust on top of `iroh 1.5` and `Tauri v2`. Creators publish videos, live streams, lossless audio, Markdown devlogs, and asset bundles directly from their own hardware—with subscriber auto-pinning, local-GPU encoding, client-side non-ban moderation, hot-swappable sponsor slots, and zero-risk YouTube backup/companion tooling.

---

## Core Pillars

- **Zero Central Servers / Zero Account Bans:** Channels are permanent `Ed25519` cryptographic identities (`ChannelId`). Moderation is strictly client-side (advisory labels, viewer mute lists, micro-PoW for unknown keys) or thread-scoped (`ThreadModerationList`).
- **Global P2P Swarming (`iroh 1.5`):** Direct encrypted QUIC connections with NAT traversal, 16 KiB `BLAKE3` Merkle-verified streaming (`iroh-blobs`), subscriber auto-pinning within a user-chosen disk budget, and local HTTP `206 Partial Content` playback.
- **Local-GPU Creator Studio:** Auto-detects `av1_nvenc`, `av1_amf`, `av1_qsv`, and `videotoolbox` alongside local Whisper `.vtt` captions and headless `localpeerd` CLI / `irpc 1.0` / MCP automation.
- **0%-Cut Sovereign Monetization:** Hot-swappable `SponsorSlotManifest`s (swap sponsor clips across your entire back catalog with zero re-encoding), direct Stripe/Ko-fi/PayPal + `BOLT 12` / `XMR` links, and countersigned `SignedBoost` OBS alerts.
- **Non-Exclusive YouTube Flight Recorder:** Offline Google Takeout `.zip` vault importer, unified FreeTube/NewPipe/OPML/CSV subscription inbox, single-folder dual publishing, and single-encode OBS simulcasting.

---

## Documentation

- **[VISION_AND_PRD.md](./VISION_AND_PRD.md)** — Product vision, personas, functional requirements, monetization, legal safe-harbor, and reference 24/7 mini-PC hardware targets.
- **[SPEC.md](./SPEC.md)** — Canonical Rust wire schemas, ALPN protocol architecture, offline bridge contracts, Studio layout, and phased Milestone 1–4 roadmap.
- **[AGENTS.md](./AGENTS.md)** — Engineering invariants, verified `iroh 1.5` / `irpc 1.0` crate baseline, 8-crate workspace layout, and verification gates.
- **[artifacts/research_and_validation.md](./artifacts/research_and_validation.md)** — Exhaustive competitive landscape audit, market demand validation, legal/technical risk analysis, and `crates.io` dependency verification.

---

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](./LICENSE-APACHE))
- MIT License ([LICENSE-MIT](./LICENSE-MIT))

at your option.
