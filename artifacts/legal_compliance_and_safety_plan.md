# Zero-Server Legal Compliance & Illegal Content Prevention Engineering Plan

> Last updated: December 2026 · Target Milestones: `v0.7.2` – `v0.8.0`
> **Companion Guide:** [`docs/LEGAL_COMPLIANCE_AND_SAFETY.md`](../docs/LEGAL_COMPLIANCE_AND_SAFETY.md)
> **Core Principle:** Ruthless client-side prevention, quarantine, and physical disk purging of illegal/heinous material (CSAM, terrorist/extreme violence) and disguised NSFW bait-and-switch — while preserving 100% of LocalPeer's `AGENTS.md` invariants (**`MIT OR Apache-2.0`**, **zero central ban servers**, **zero cloud AI**, and **zero false-ban destruction of legitimate channels**).

---

## 1. Comparative Benchmark Across 8 Platforms & Decentralized Protocols

| System | Key Anti-Abuse Mechanism | Adopted Into LocalPeer Architecture |
| :--- | :--- | :--- |
| **IPFS / Kubo (`BadBits`)** | Cryptographic **double-hashed CID denylists** (`SHA256(CID)`) so public blocklists cannot be scraped by bad actors to locate illegal hashes. | **Opaque Double-Hashed Refusal Targets:** `BLAKE3("localpeer:badbits:v1:" \|\| raw_bytes)` for `BlobHash`, `PerceptualHash`, and `ChannelId` in `SafetyLabelList`. |
| **Nostr + Blossom (`Damus`, `Amethyst`)** | **Web-of-Trust Click-to-Load Media Gate:** Never auto-downloads images/videos from pubkeys outside the user's 1–2 hop follow graph. | **0-Trust Thumbnail & Preview Quarantine:** Never auto-fetch or disk-pin `/api/thumb/` blobs from unverified 0-trust keys without explicit user interaction. |
| **PeerTube + Sepia Search** | Global discovery (`Sepia Search`) only indexes trusted/moderated sources; new untrusted accounts face upload quarantine. | **Trusted & Verified Default Discover:** Default Discover, Search, and Live feeds surface Subscribed + Verified (`@domain`/GitHub) + 1–2 hop WoT channels; 0-trust keys require toggling *"Show Unverified Channels"*. |
| **Bluesky / AT Protocol (`Ozone`)** | Separates speech from reach; ships a **default-on baseline safety labeler** alongside stackable community labelers + **video frame sampling**. | **Default-On Illegal-Content Refusal Slot + Local Multi-Frame Vision Blur:** Catches `"GTA 6"` clean-title / explicit-video bait-and-switch locally. |
| **YouTube (`CSAI Match` / `GIFCT` / *Christchurch Call*)** | Multi-frame perceptual video matching + strict livestream eligibility gates preventing burner accounts from going live to mass audiences. | **8-Frame Decoded Visual `pHash`** + **Live Mesh Re-Seeding Gate** (viewer nodes never auto-reseed live segments for unverified 0-trust keys). |
| **Mastodon & Matrix** | Physical media cache purging and quarantine to prevent inadvertent possession of federated illegal files on local disks. | **`purge_refused_blob` Physical Disk Wipe:** Deletes `iroh-blobs` tags, purges `FsStore` data, and scrubs SQLite + `TantivySearchIndex` immediately upon refusal. |
| **LBRY / Odysee** | Operating a central web streaming portal (`odysee.com`) pulled the company into direct hosting liability despite an underlying P2P protocol. | **Static Launcher Isolation:** Keep `docs/index.html` (`ricafort.github.io/LocalPeer`) strictly a software download & `127.0.0.1` local-app handoff page (creators host web players on *their own* domains). |
| **`Syncthing` / `OBS` / `qBittorrent`** | Pure local open-source binaries, zero central index, 0% traffic cut, explicit user subscription/folder consent. | **Developer Safe-Harbor Baseline:** Maintained across all crates and licenses. |

---

## 2. Seven-Layer Zero-Server Prevention Architecture

```mermaid
flowchart TD
    A["1. Pre-Publish Studio Check"] -->|"8-Frame Visual dHash + Opaque BadBits Check"| B["2. Signed CreationManifest"]
    B --> C{"3. Viewer Trust & WoT Gate"}
    C -->|"0-Trust Burner Key"| D["Quarantined Out of Default Discover & Live Mesh (Zero Auto-Thumb Fetch)"]
    C -->|"Subscribed, Verified @domain/GitHub, or 1-2 Hop WoT"| E{"4. Opaque BadBits & 8-Frame pHash Check"}
    E -->|"Matches Refused Content"| F["Hard Transport Block + Immediate FsStore Disk Purge"]
    E -->|"Unknown Channel Visual Check"| G["5. Local ONNX Keyframe Scan (Apache-2.0, 100% On-Device)"]
    G -->|"Unlabeled Explicit Frames ('gts6' Bait)"| H["Auto-Pause & Safe-Mode Blur ('Click to Reveal')"]
    G -->|"Clean"| I["6. Normal HTTP 206 Verified Playback"]
    I -.->|"7. 1-Click Report Illegal"| J["Local Purge + WoT Warning + Metadata-Only Receipt -> eSafety / ACCCE / NCMEC / IWF"]
```

---

## 3. Phased Engineering Execution Plan

### Phase 1 — P0 Legal, Launcher & Disk-Safety Hardening (`v0.7.2`)
- [ ] **Universal Refusal Enforcement & Non-Pinning Ephemeral Previews:**
  - Enforce `is_blob_locally_refused` across `ensure_blob_available`, `read_blob_bytes`, `HttpRangeGateway` (`serve_blob_range`), and `fetch_live_segment_mesh`.
  - Do not attach permanent `autopin-<hash>` tags to unsubscribed thumbnail reads.
  - Gate remote thumbnail loading on 0-trust unverified channels behind a local click-to-preview placeholder.
- [ ] **Default Trusted & Verified Discovery + Live Re-Seeding Eligibility Gate:**
  - Default Discover, Search, and Live views filter to `is_self || is_subscribed || is_domain_verified || wot_distance <= 2` (`discover_trusted_only_default = true`), with an explicit UI filter toggle for unverified channels.
  - Restrict automatic `LiveSegmentSeeder` mesh announcements to subscribed or verified/WoT channels.
- [ ] **IPFS `BadBits`-Style Opaque Double-Hashed Refusal Targets + Physical Disk Purge:**
  - Add `OpaqueBlob(BlobHash)` and `OpaqueChannel(BlobHash)` (`BLAKE3("localpeer:badbits:v1:" || raw)`) to `SafetyLabelTarget` + default-on `IllegalContentRefusal` verification slot.
  - Implement `LocalPeerNode::purge_refused_blob` to delete `FsStore` tags/data and scrub SQLite + `tantivy` entries whenever a blob is refused locally or via labeler sync.
- [ ] **Static Launcher Hardening (`docs/index.html`):**
  - Keep `ricafort.github.io/LocalPeer` strictly a local `127.0.0.1` loopback app launcher and release download page (removing arbitrary unverified third-party `?m=` inline `<video>` embedding from the project's GitHub Pages domain).
- [ ] **1-Click Zero-Custody "Block, Purge & Report" UI + Class 1A Search Deterrence:**
  - Add 1-click Watch page action that blocks + wipes cached bytes locally, optionally signs a WoT warning, and generates a **metadata-only** forensic card (`ChannelId`, `BlobHash`, `pHash`, timestamp — zero media bytes) linking directly to **Australia eSafety / ACCCE**, **US NCMEC CyberTipline**, **UK IWF**, and **INHOPE**.
  - Add client-side Class 1A prohibited-search warning signpost (*Stop It Now!* / *eSafety*).

### Phase 2 — Decoded Multi-Frame Visual Perceptual Hashing (`v0.7.3`)
- [ ] **8-Frame Decoded Visual `dHash` / DCT `pHash` (`crates/localpeer-media`):**
  - Sample 1 thumbnail + up to 8 evenly spaced grayscale frames (`32×32`) across video duration via FFmpeg pipe so re-encodes, resolution changes, crops, and `"5 seconds of clean gameplay prepended"` splice attacks still match refused perceptual hashes within Hamming distance `<= 10`.

### Phase 3 — Local On-Device Visual NSFW/Graphic Frame Guardrail (`v0.8.0`)
- [ ] **100% On-Device `Apache-2.0` Vision Classifier (`crates/localpeer-ai`):**
  - Run lightweight offline inference (`Marqo/nsfw-image-detection-384` INT8 ONNX via pure-Rust `tract-onnx`, `MIT OR Apache-2.0`, zero cloud calls) on thumbnails and sampled first keyframes from unsubscribed/unverified channels—catching `"gts6"` bait-and-switch explicit uploads with an automatic local blur warning while leaving direct subscriptions untouched.
