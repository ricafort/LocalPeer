---
trigger: glob
globs:
  - "crates/localpeer-proto/**"
  - "crates/localpeer-node/**"
  - "crates/localpeerd/**"
description: "Guardrails for deterministic cryptography, wasm32 purity, pre-storage PoW verification, iroh 1.5 dependency alignment, and the protocol-level non-ban invariants."
---

# Protocol & Node Guardrails

When modifying `crates/localpeer-proto/**`, `crates/localpeer-node/**`, or `crates/localpeerd/**`, enforce every rule below without exception:

1. **`wasm32` Purity in `localpeer-proto`:**
   - Never add OS, filesystem, `tokio` runtime, `iroh` networking, or non-deterministic time/RNG dependencies to `localpeer-proto`.
   - Always verify `cargo check -p localpeer-proto --target wasm32-unknown-unknown` passes.
2. **Deterministic Canonical Signing:**
   - Every signed struct must use domain-separated canonical CBOR (`"localpeer/v1/<type>"`) so identical structs hash and sign identically across Windows, macOS, Linux, Android, and WASM.
   - Always verify Ed25519 signatures on inbound gossip/sync envelopes before deserializing into trusted state.
3. **Pre-Storage Micro-PoW Verification:**
   - Reject untrusted `CommentEntry` and `ReactionEntry` messages from non-Web-of-Trust keys **before writing to SQLite or re-gossiping** if their `PowStamp` fails `BLAKE3` difficulty checks.
4. **Protocol-Level Non-Ban & Blast-Radius Invariants:**
   - Never add any message type, RPC, or storage flag capable of globally banning or deleting a `ChannelId`.
   - `ThreadModerationList` (`hidden_comments`) may ONLY hide specific `comment_id`s within the signing author's own creation thread and must never penalize the commenter's channel.
   - Direct subscriptions to a `ChannelId` MUST bypass all advisory spam/label filters.
5. **Unified `iroh 1.5` Stack Alignment:**
   - Keep `iroh = "1.5"`, `iroh-blobs = "0.105"`, `iroh-gossip = "0.103"`, and `irpc = "1.0"` aligned. Do NOT introduce `iroh-docs 0.101` or `irpc-iroh 0.17` (which pull conflicting older `iroh-blobs`/`irpc` versions).
6. **Memory & Streaming Hygiene:**
   - Never buffer entire video blobs into RAM. Stream via `iroh-blobs` 16 KiB chunks and serve loopback HTTP `206 Partial Content` byte ranges to keep `localpeerd` idle RAM comfortably below the 4 GB–6 GB mini-PC ceiling.
