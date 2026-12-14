# LocalPeer Legal Compliance & Illegal Content Prevention Guide

> **100% Free & Open Source (`MIT OR Apache-2.0`) · Zero Central Servers · Safety by Design**
>
> *Informational Notice: This document describes LocalPeer's technical safety architecture and compliance design principles across Australia, the United States, the United Kingdom, and the European Union. It does not constitute formal legal advice.*

---

## 1. Core Legal Posture: Neutral Open-Source Software, Not a Content Host

LocalPeer is architected along the established open-source tool model of **`Syncthing`**, **`OBS Studio`**, **`VLC`**, and **`qBittorrent`** — fundamentally distinct from centralized file-indexing services (*Napster*) or piracy-inducement platforms (*Grokster*):

- **Zero Central Server or Content Index:** The LocalPeer developers operate **zero** servers storing, indexing, curating, or routing user videos.
- **Zero Platform Commission (0% Cut):** Creators receive 100% of tips, sponsorships, and supporter passes directly; developers never profit from user media traffic.
- **100% On-Device Local AI:** Captioning (`whisper.cpp`), full-text search (`tantivy`), and advisory safety classification run strictly on the user's own hardware with **zero project-operated cloud AI endpoints** (aligned with Australia's *Online Safety Amendment (Digital Duty of Care) Act 2026* Section 25B).
- **Creator-Origin & Anti-Piracy Positioning:** LocalPeer is built and documented strictly for **original creators, educators, journalists, open-source projects, and businesses** backing up and publishing their own licensed work—backed by cryptographic `Ed25519` provenance, perceptual hashing (`pHash`), and signed peer-to-peer `DisputeNotice` workflows.

---

## 2. Multi-Jurisdiction Regulatory Alignment (AU, US, UK, EU)

| Jurisdiction | Key Framework | LocalPeer Technical Alignment |
| :--- | :--- | :--- |
| **Australia** | *Criminal Code Act 1995 (Cth)* Div 474 (`ss 474.22`, `474.23`); *Online Safety Act 2021 (Cth)* Phase 1 Class 1A Standards; *Digital Duty of Care Act 2026* | • **No unsolicited media caching:** Devices never auto-pin strangers' video libraries; unverified 0-trust media previews are gated behind explicit user interaction.<br>• **Physical disk purge:** Refused hashes purge local tags, `FsStore` blocks, and search index entries.<br>• **Zero-custody reporting:** Reports generate cryptographic metadata receipts directly for **eSafety** / **AFP ACCCE** without transmitting illegal media bytes to third-party developers.<br>• **Class 1A search deterrence:** Client-side search intercepts high-risk prohibited terms and signposts help/reporting resources (*Stop It Now!*, *eSafety*). |
| **United States** | `18 U.S.C. § 2258A` (NCMEC); `17 U.S.C. § 512` (DMCA); *Sony Betamax* & *Grokster* doctrines | • Pure local software distribution involves zero user data custody (outside ECS/RCS scope unless a separate commercial entity operates hosted vaults under KYB contracts).<br>• Direct user reporting handoff to **NCMEC CyberTipline**.<br>• Anti-freebooter `pHash` provenance + signed `DisputeNotice` copyright resolution. |
| **United Kingdom** | *UK Online Safety Act 2023* (Ofcom Illegal Harms Codes) | • **Safety-by-Design discovery:** Default Discover, Search, and Live views prioritize Verified (`@domain` / GitHub) and Web-of-Trust channels rather than amplifying anonymous 0-reputation burner keys.<br>• Direct reporting signposts to the **Internet Watch Foundation (IWF)**. |
| **European Union** | *Digital Services Act (DSA)* Arts. 4–6; *Terrorist Content Online (TCO) Reg (EU) 2021/784* | • End-to-end encrypted stateless `iroh-relay` packet forwarding operates passively without inspecting or storing media.<br>• Optional `--public-web` portals and Static Channel Sites are self-hosted by each creator on their own domain and strictly serve only that owner's explicitly allowlisted channels. |

---

## 3. Defense-in-Depth Against Illegal, Heinous & Mislabeled Content

Even without a central ban server, LocalPeer combines **7 client-side and protocol-level layers** drawn from best practices across **IPFS (`BadBits`)**, **Bluesky (`Ozone`)**, **PeerTube (`Sepia Search`)**, **YouTube (`Christchurch Call` livestream gates)**, **Nostr (`Web-of-Trust` media gating)**, and **Mastodon/Matrix (cache purging)**:

1. **Web-of-Trust & Verified Discovery Default:**
   - Brand-new anonymous 0-trust keys do not receive automatic amplification in default Discover, Global Search, or Public Live Streams (and never auto-trigger remote thumbnail downloads onto a viewer's disk).
   - Legitimate creators verify a domain or free GitHub profile in 30 seconds (`✓ Verified`) or grow organically through direct links and 1–2 hop Web-of-Trust follows.
2. **IPFS `BadBits`-Style Double-Hashed Illegal Content Refusal (`OpaqueBlob` / `OpaquePhash`):**
   - Refusal feeds for strictly illegal material (CSAM, terrorist/extreme-violence content) hash identifiers a second time (`BLAKE3("localpeer:badbits:v1:" || target)`) so **the refusal list itself can never be scraped or reversed into a directory of illegal hashes**.
   - Matching items are blocked across discovery, playback, HTTP gateway serving, and subscriber auto-pinning.
3. **Multi-Frame Visual Perceptual Hashing:**
   - Sampling multiple decoded frames across a video's timeline (rather than hashing raw container bytes or a single frame) defeats re-encoding, cropping, and "clean intro spliced before illegal footage" evasion.
4. **On-Device Visual Frame Guardrail (Catches `"GTA 6"` Bait-and-Switch NSFW):**
   - Lightweight 100% local vision screening on unsubscribed/unverified channels detects explicit or graphic frames hidden behind clean titles or fake thumbnails, auto-pausing and blurring behind a local *"Click to Reveal"* warning without ever deleting or banning legitimate channels.
5. **Livestream Amplification Gates (*Christchurch Call* Principle):**
   - Viewer nodes never automatically re-seed live stream segments (`LiveSegmentSeeder`) for unverified 0-trust burner keys, preventing viral P2P amplification of livestreamed violence.
6. **Family / Kids PIN Mode:**
   - Salted 65,536-round `BLAKE3` PIN lock restricts viewing strictly to parent-allowlisted channels, hides comments and external links, and disables global search completely.
7. **1-Click Block, Physical Disk Purge & Authority Report:**
   - One click blocks the `BLAKE3` hash, perceptual hash, and `ChannelId` locally, **purges any cached bytes from `iroh-blobs` `FsStore`**, optionally broadcasts a signed Web-of-Trust warning to followers, and presents a **metadata-only** forensic card (`Ed25519` public key, `BLAKE3` hash, timestamp — **zero media bytes**) with direct links to:
     - **Australia:** [eSafety Commissioner](https://www.esafety.gov.au/report) & [AFP / ACCCE](https://www.accce.gov.au/report)
     - **United States:** [NCMEC CyberTipline](https://report.cybertip.org/)
     - **United Kingdom:** [Internet Watch Foundation (IWF)](https://www.iwf.org.uk/)
     - **International:** [INHOPE Hotlines](https://www.inhope.org/)

---

## 4. How & When to Use These Features Today (`v0.7.2+`)

| User Role | What to Use | Where / Command |
| :--- | :--- | :--- |
| **Everyday Viewer** | Keep **`Trusted Only ✓`** enabled in Discover; only click **Preview Thumbnail** on unverified strangers you intentionally inspect. | **Discover** header pill (ON by default) |
| **Parents & Shared Devices** | Lock viewing to allowlisted channels, hide comments & external links, and disable search with **Family / Kids PIN Mode**. | **Studio → 6. Customization → Zero-Server Safety Suite** |
| **Reporting Illegal Content** | Click **`Report Illegal`** to refuse, physically purge disk (`<= 2s`), optionally sign a BadBits opaque WoT warning, and copy a **metadata-only** receipt for eSafety / ACCCE / NCMEC / IWF / INHOPE. | **Watch Page → `Report Illegal`** · CLI: `localpeerd safety block-and-report` · MCP: `localpeer_safety_block_and_report` |
| **Community Safety Stewards** | Publish double-hashed **BadBits opaque** refusal feeds that never expose raw illegal hashes on the wire. | CLI: `localpeerd safety sign-label-list --opaque ...` |

For step-by-step screenshots, checklists, and family tips, see [`docs/USER_MANUAL.md` §12](./USER_MANUAL.md#12-trust-safety-anti-scam--protecting-your-family-friends--colleagues) and [`docs/SAFETY_GUIDE.md`](./SAFETY_GUIDE.md). For the engineering roadmap and protocol schema specification, see [`artifacts/legal_compliance_and_safety_plan.md`](../artifacts/legal_compliance_and_safety_plan.md) and [`SPEC.md`](../SPEC.md).
