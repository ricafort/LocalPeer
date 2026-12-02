# LocalPeer — Product Vision, User Needs & Functional Requirements (`VISION_AND_PRD.md`)

> **Tagline:** *Local-first, global P2P creator platform.*
> **License:** Dual `MIT OR Apache-2.0` (100% Free & Open-Source Software; zero source-available restrictions, zero CLAs).
> **Suite Components:** `LocalPeer` (Desktop, Android & WebAssembly Viewer), `LocalPeer Studio` (Creator Dashboard & Local GPU Media Pipeline), and `localpeerd` (Headless 24/7 Seedbox, Edge-AI Indexer, CLI, `irpc` & MCP Daemon).
> **Canonical Distribution:** `https://github.com/ricafort/LocalPeer` and `https://ricafort.github.io/LocalPeer` (`io.github.ricafort.LocalPeer`; transferable to a dedicated `localpeer` GitHub organization later).

---

## 1. Origin, Problem Statement & Core Philosophy

### 1.1 The Problem We Are Solving

Independent creators on centralized platforms like YouTube operate as disposable tenants under opaque, automated enforcement:

- **Industrial-Scale Automated False Bans:** YouTube terminates over 30,000 channels per day (~2.73 million per quarter), driven heavily by blunt "spam, deceptive practices, and scams" classifiers. Legitimate educators, engineers, and artists routinely have entire multi-year libraries wiped out overnight over benign external links in comments, with appeals rejected by automated macros, signed-in viewing blocked, and Google Takeout video exports locked immediately upon termination.
- **Where Existing Centralized, Federated & Protocol Alternatives Leave an Open Gap:**
  - *Centralized Startups:* Hosting strangers' video files centrally creates crippling bandwidth bills and exposes operators to strict regulatory liability (such as Australia's November 2026 *Online Safety Amendment (Digital Duty of Care) Act* and the UK *Online Safety Act*), inevitably forcing any central host to deploy the exact same aggressive AI censorship or shut down.
  - *Federated Web Servers (PeerTube / ActivityPub Fediverse):* Build a wonderful multi-app open social ecosystem (~1M+ MAU across Mastodon, PeerTube, Lemmy, Pixelfed), but still rely on a web-server "landlord" model—creators either pay for and maintain Linux VPS/PostgreSQL/Redis/Nginx/TLS stacks or rely on an instance admin who can suspend accounts, shut down the server, or get defederated, and native creator monetization is largely left to external links.
  - *AT Protocol (Bluesky):* Delivers great mainstream microblogging UX (~15M+ MAU) and custom feeds, but remains centered on text microblogging and VC-operated relays/AppViews rather than serverless multi-peer 4K video swarming.
  - *Nostr + Blossom:* Delivers uncensorable cryptographic key identities (`npub`) and Lightning Zaps, but relies on paid/volunteer WebSocket relays and plain HTTP Blossom servers without multi-peer P2P chunk swarming or mainstream zero-jargon creator studio UX.
  - *Client Scrapers (e.g., FreeTube, NewPipe, Grayjay):* Either viewer-only frontends that lose access the instant YouTube deletes the upstream channel, or locked behind non-FOSS source-available licenses without native P2P hosting or a local-GPU Studio pipeline.

### 1.2 The "ArtCraft" Playbook Applied to Creator Media

`LocalPeer` applies the open-source disruption principles proven by Brandon Thomas's `ArtCraft` suite against Adobe:

1. **100% User-Machine Execution ($0 Central Infrastructure):** Like `qBittorrent`, `Syncthing`, and `Blender`, `LocalPeer` ships pure open-source client and daemon binaries. User machines store, encode, index, swarm, and moderate media peer-to-peer across the global internet. Neither the project authors nor any third party operate a central database or possess an "off switch" capable of banning a channel.
2. **Muscle-Memory Parity First, Zero Protocol Jargon:** Everyday viewers and creators must never be asked to "choose a server," paste WebSocket relay URLs, buy tokens, or manage raw cryptographic keys. Standard player shortcuts, subscriptions, and a familiar 6-tab Studio dashboard work out of the box on launch.
3. **Human-Locked Schemas + Headless CLI/MCP First:** Protocol data structures, security boundaries, and non-ban invariants remain strictly deterministic (`SPEC.md`). Every Studio and Player capability executes cleanly via `localpeerd` CLI flags, `irpc`, and Model Context Protocol (MCP) tools before touching GUI code, allowing power users and AI agents to automate creative publishing workflows directly.

### 1.3 Ecosystem Positioning: "Bridge, Not Rival" (The Sovereign Media Vault Underneath Every Network)

> **Unified Elevator Pitch:** *LocalPeer does for creator publishing and hosting what OBS Studio did for broadcasting and Git did for source code: your machine owns the master copy, every platform becomes an optional output, and nobody can deplatform your work.*

- **For Creators & General Industry (*"The OBS Studio Pitch"*):** LocalPeer is like OBS Studio for your entire channel catalog, publishing, and monetization—100% free and open-source (`MIT OR Apache-2.0`), running locally on your own hardware with zero platform fees or lock-in. Keep publishing to YouTube, Twitch, PeerTube, Mastodon, Bluesky, and Nostr as usual, while your subscribers automatically co-seed a sovereign, unbannable backup of your work.
- **For Developers & Technical Leadership (*"The Git Pitch"*):** Like Git's distributed origin and remotes model—rebuilt on `iroh` for multi-gigabyte media and P2P social graphs. Your local hardware holds the canonical Ed25519-signed, BLAKE3-addressed repository, swarms bandwidth directly across subscribed peers without central servers, and pushes outward to YouTube or open protocols as replaceable remotes—without needing a centralized "GitHub" in the middle.

Rather than competing head-to-head with text-first social networks or forcing creators off YouTube overnight, `LocalPeer` is positioned as **the neutral, zero-landlord media vault and Creator Studio that plugs cleanly into every ecosystem**:

1. **YouTube & Twitch Companion + Pre-YouTube QA Studio:** Active creators adopt LocalPeer *before* any ban happens because it improves daily production today—supporting **in-place video file replacement** (`slug`, comments, likes, share URLs, and sponsor targets stay intact when fixing a render glitch on an early cut), **uncapped Markdown show notes & citation vaults** (escaping YouTube's 5,000-character limit), Google Takeout `.zip` backup, and 0%-cut monetization from Video #1.
2. **PeerTube & Fediverse Discovery Funnel:** `localpeerd --public-web` and 1-click Static Channel Site Export emit standard RFC 7033 WebFinger (`/.well-known/webfinger`), W3C ActivityPub (`/ap/actor.json`, `/ap/outbox.json`), and RSS 2.0 (`/rss.xml`) so Mastodon & PeerTube users can discover and boost LocalPeer channels—while LocalPeer's unauthenticated Atom RSS poller follows PeerTube channels natively, and an optional outbound Mastodon/Bluesky announcer lets creators promote new drops across existing social town squares.
3. **Nostr & Blossom Interop:** Built-in NIP-71 (`kind: 21/22`) video templates, 1-click Cloudflare R2 / S3 / Blossom auto-mirroring (`/{blake3_hex}`), and static `BOLT 12` Bitcoin Lightning support.
4. **High-Signal P2P Discovery Without Residential Web Crawling (`v0.6.0`):** LocalPeer will **never** turn user home routers into YaCy-style web scrapers (which trigger WAF blocks and DHT SEO spam). Instead, LocalPeer layers **spoken-transcript Whisper/`tantivy` search**, **Web-of-Trust Curated Links** (signed human endorsements ranked by your Ed25519 follow graph), and **Swarm-Seeded BLAKE3 Knowledge Packs** (offline read-only `tantivy` shards) directly into its Search bar (see [`artifacts/fediverse_and_wot_search_plan.md`](./artifacts/fediverse_and_wot_search_plan.md)).

---

## 2. Target Personas & Core User Needs

### Persona A: The Displaced or At-Risk Creator ("Channel Insurance & Sovereign Home")

- **Profile:** Technical educator, AI researcher, filmmaker, musician, 3D artist, or indie game developer producing high-effort original work.
- **Core Needs:**
  - **Unbannable Ownership:** Mathematical guarantee that no AI classifier, false flag campaign, corporate policy shift, or server admin can delete their channel, erase their archive, or sever communication with subscribers.
  - **Set-and-Forget YouTube Backup:** Ability to keep running an existing YouTube channel while using `LocalPeer Studio` as an automatic local flight recorder—importing existing Google Takeout `.zip` archives and dual-publishing/simulcasting new creations from one folder with zero double-encoding.
  - **All-Media Publishing:** Publish 4K/1080p videos, short clips, live streams, lossless audio tracks, Markdown articles/devlogs, high-res art, and downloadable `.zip`/code/game builds under a single unified channel profile.
  - **Real Income With 0% Platform Cut:** Earn from dynamic sponsor slots, conversion/affiliate cards, paid memberships, and direct fiat/crypto tips/SuperChats without surrendering 30%–45% platform cuts or submitting to centralized "advertiser-friendly" speech policing.

### Persona B: The Dedicated Viewer & Community Co-Seeder

- **Profile:** Viewer tired of YouTube's ad-blocker wars, missing dislike counts, algorithmic slop, and watching favorite creators vanish overnight.
- **Core Needs:**
  - **Zero-Login Instant Playback:** Download app (or open `#watch` link), import existing `subscriptions.csv` / FreeTube / NewPipe lists in one click, and watch immediately with familiar keyboard controls (`J/K/L`, `0–9`, chapter scrubbers, theater mode).
  - **Frictionless Creator Support ("Auto-Pinning"):** Allocate a simple disk cache budget (e.g., `25 GB`) via a single slider so subscribing to a channel automatically downloads and co-seeds that creator's latest uploads, keeping favorite channels fast and online globally even if the creator's PC goes offline.
  - **Transparent Signal & User-Controlled Filtering:** See genuine Like *and* Dislike counts, live swarm peer counts, and control their own spam/NSFW/AI-slop filters locally on their device.

### Persona C: The Home Mini-Node Operator (24/7 Sovereign Vault)

- **Profile:** Creator running a quiet, low-wattage mini PC at home alongside their primary editing desktop or laptop.
- **Core Needs:**
  - Run headless `localpeerd` 24/7 at under 12W idle on affordable compact hardware while controlling everything seamlessly over LAN or Tailscale from `LocalPeer Studio` on their main workstation.

---

## 3. Exhaustive Functional Requirements

### 3.1 Multi-Media Publishing & Local GPU Studio Pipeline

- **Supported Creation Types:**
  1. **Video (`MP4` / `CMAF` / `AV1` / `HEVC` / `H.264`):** Long-form 4K/1440p/1080p VODs and vertical/short clips with multi-bitrate ladder options.
  2. **Live Streams:** Low-latency (~0.5s–2s) peer-to-peer broadcasts with automatic VOD finalization and synced live-chat replay on stream end.
  3. **Audio:** Lossless (`.flac`, `.wav`) and compressed (`.opus`, `.mp3`, `.m4a`) music, podcasts, and stems with waveform scrubber.
  4. **Articles & Devlogs:** Native Markdown (`NIP-23` style) posts supporting inline images, embedded `LocalPeer` videos/audio, syntax-highlighted code blocks, and file attachments.
  5. **Asset & Release Bundles:** Downloadable `.zip` indie game builds, WebAssembly demos, `.blend`/`.glb` 3D assets, PDFs, and project source archives.
- **Zero-Cloud Local Hardware Acceleration:**
  - Detect and utilize local hardware encoders automatically via FFmpeg (`av1_nvenc` / `h264_nvenc` on NVIDIA, `av1_amf` on AMD Radeon, `av1_qsv` on Intel QuickSync, `videotoolbox` HEVC/H.264 on Apple Silicon, with CPU `libsvtav1` fallback when hardware AV1 encode is absent).
  - Run local speech-to-text (Whisper) to generate `.vtt` multi-language captions and local lightweight LLM/heuristics to suggest chapter timestamps (`ChapterSegment`) completely offline.

### 3.2 Serverless Global Networking & Availability (`iroh` Stack)

- **Public-Key Addressing & NAT Traversal:** Connect machines directly across the global internet by public key over encrypted QUIC (`iroh v1.5+`), punching through ~85%–90% of residential NATs and falling back to end-to-end encrypted packet relays (including an opt-in *"Help Relay Peers"* setting for users on open connections).
- **Verified Multi-Peer Swarming:** Stream media in 16 KiB `BLAKE3` Merkle-verified chunks (`iroh-blobs`) from multiple concurrent peers simultaneously so 100 concurrent viewers multiply available bandwidth rather than choking a creator's residential upload speed. Expose a local `127.0.0.1` HTTP `206 Partial Content` gateway for instant random-access video seeking with minimal RAM usage.
- **Decentralized Discovery:** Publish and resolve channel records via `Pkarr` on the BitTorrent Mainline DHT plus LAN mDNS discovery, and broadcast topic feeds (`#local-ai`, `#gamedev`, `#music`, `#3d-art`, etc.) over `iroh-gossip` indexed locally in SQLite + `tantivy` + local vector embeddings.
- **Optional Blossom / Nostr Mirror Export:** Allow creators to optionally mirror `SHA-256` blobs (`Blossom BUD-01/BUD-04`, e.g., Bring-Your-Own $0-egress Cloudflare R2) and `NIP-71` (`kind: 34235`) video events as passive HTTP fallbacks without making any external server mandatory.

### 3.3 Unique Channel Handles Without Central Servers or Blockchains

- **Permanent Cryptographic Root (`Guest-First`):** Generate `Ed25519` keypair (`ChannelId`) silently in OS secure storage on first Subscribe/Publish; provide optional 12-word BIP-39 recovery phrase and QR code device-to-device sync. Subscriptions bind *exclusively* to `ChannelId`.
- **3-Layer Handle Resolution:**
  1. **Layer 1 (`@slug#tag` — Free, Instant Default):** Deterministically derive a 4-character Crockford Base32 tag from the first 20 bits of `ChannelId` (e.g., `@ricafortlabs#k9x4`). Zero central registry, zero cost, mathematically collision-free.
  2. **Layer 2 (`@domain` or `@org.github.io` — Verified Vanity Handle):** Verify ownership client-side via DNS-over-HTTPS `TXT` (`_localpeer.<domain>`) or HTTPS `.well-known/localpeer.json` on free GitHub/Codeberg Pages, displaying a verified `✓` badge. Losing or changing a domain never breaks `ChannelId` subscriptions or media links.
  3. **Layer 3 (Client-Side Anti-Impersonation Shield):** Cross-check local Web-of-Trust follow distance, DHT first-seen timestamp, subscriber co-seeder count, and perceptual avatar hash (`pHash`). Display an `Unverified Lookalike` warning banner if an unfollowed key mimics an established channel's name or avatar.

### 3.4 Surgical, Non-Destructive Moderation (Zero-Ban Architecture)

- **Protocol-Level No-Ban Invariant:** It must be architecturally impossible to ban, suspend, or delete a `ChannelId` across the network.
- **Unbreakable Direct Subscription Guarantee:** Creations signed by a `ChannelId` in a viewer's subscription list *always* deliver directly to that subscriber, bypassing all third-party heuristic/spam filters.
- **Strict Blast-Radius Isolation:** Moderation actions on a comment apply strictly to that individual comment ID and can never propagate upward to penalize the author's channel or creations.
- **Advisory Client-Side Labels Only:** Local edge AI classifiers (sub-4B / ONNX) and opt-in Web-of-Trust labelers emit non-destructive tags (`spam-link`, `nsfw`, `ai-slop`) that viewers toggle on/off in local preferences.
- **Scoped Living-Room Thread Moderation:** A creator may sign a `HideComment` list hiding spam replies inside *their own creation's default comment view* (with a viewer UI toggle to inspect hidden comments).
- **Micro Proof-of-Work Anti-Bot Shield:** Require ~100ms of local `BLAKE3` leading-zero CPU Proof-of-Work on comments and reactions submitted by keys outside the viewer's Web-of-Trust graph—imperceptible to real humans sharing links, prohibitive for 50,000-bot spam/like farms.

### 3.5 Social Engagement & Honest 3-Tier Privacy-Preserving View Analytics

- **Comments & Reactions:** Markdown threaded comments (with clickable `MM:SS` video timestamps, cryptographic `✓ Channel Owner` verification badge, author edit/delete, Creator Pin & Creator Heart), live stream chat, and deterministic per-key `+1` Like and `-1` Dislike tallies displayed transparently.
- **Why Zero-Server View Counting Works Differently From YouTube:** On centralized platforms, 100% of packets pass through one corporate CDN that profiles every viewer. In a serverless P2P swarm, viewers can stream directly from the creator, indirectly from fan co-seeders, or from a passive Cloudflare R2 mirror while the creator's PC sleeps. LocalPeer therefore replaces opaque, easily spoofed black-box view counters with **Honest 3-Tier View Analytics** (`Studio → 3. Analytics` + Brand Media Kit):
  1. **Direct P2P Streams & Outbound Seeded (`iroh-blobs` `EventSender`):** Hard byte-transfer telemetry logged strictly on the creator's own node/seedbox—counting +1 stream per unique remote `EndpointId` per 24 hours only once real video payload transfers (`>= min(2 MiB, 20% of file)`), preventing range-request scrubbing inflation.
  2. **Unlinkable 30-Second Swarm View Receipts (`ViewReceipt`):** Captures real human plays across fan co-seeders and passive R2 mirrors without creating a viewing-history dossier. Fires **only** after `>= 30s` of active playback (`>= 50%` for clips under 60s; background auto-pinning NEVER emits a receipt), signed by a **per-video derived unlinkable Ed25519 key** (`BLAKE3_derive_key("localpeer/v1/unlinkable-view-key", viewer_seed || creator_id || slug)`) + `16-bit` BLAKE3 anti-bot micro-PoW. Deduplicates to 1 unique view per viewer per video while making cross-video tracking or identity deanonymization cryptographically impossible—paired with a 1-click **Watch Privately** opt-out.
  3. **Web Portal Plays (`--public-web`):** Privacy-preserving browser play counter deduplicated via a daily rotating salted hash (zero raw IPs or cookies stored).
- **Benefit for Creators, Viewers & Sponsors:** Viewers keep 100% viewing privacy; creators see real per-video reach and outbound GB seeded; sponsors get transparent, bot-resistant audience metrics paired with ground-truth UTM + Promo Code conversion tracking on their own servers.

### 3.6 Sovereign Creator Monetization (0% Platform Cut, Zero Custody)

- **Why No AdSense CPM:** Avoid passive impression-counting networks that invite P2P bot fraud and reintroduce centralized "advertiser-friendly" censorship.
- **1. Hot-Swappable Sponsor Slots (`SponsorSlotManifest`):** Keep master creations cleanly encoded without burned-in ads. Allow creators to sign dynamic sponsor manifests targeting `["*"]` (entire back catalog) or specific slugs with a short `BLAKE3` sponsor clip, chapter-aligned insertion timestamp, clickable CTA/promo card, and `expires_at` auto-removal—enabling instant catalog-wide campaign swaps with zero video re-encoding.
- **2. Consensual "Support Mode" & Conversion (`CPA`) Cards:** Enable creator sponsor playback by default with transparent chapter markers and synced affiliate/promo cards; auto-bypass sponsor clips for viewers holding an active paid membership pass.
- **3. P2P Sponsorship Bounty Board (`#sponsor-bounties`):** Built-in Studio gossip feed where brands post signed campaign briefs by topic tag and creators connect directly without agency middlemen.
- **4. Zero-Custody Tips, Memberships & Verified SuperChats:**
  - Support direct viewer-to-creator **Stripe Payment Links / Ko-fi / PayPal** alongside serverless static **Bitcoin Lightning `BOLT 12` (`lno1...`)** offers and static **Monero (`XMR`)** addresses. `LocalPeer` never touches, holds, routes, or taxes user funds (preserving non-custodial software status under AUSTRAC/FinCEN rules).
  - **Unspoofable SuperChats (`SignedBoost`) & OBS Alerts:** Highlighted paid chat cards and local OBS Browser Source sound/TTS alerts (`http://127.0.0.1:<port>/obs-alerts`) trigger *only* after the creator's 24/7 node verifies the payment (`BOLT 12` preimage or local read-only Stripe webhook) and broadcasts an `Ed25519` `creator_countersig`.
  - **Paid "Join" Memberships (`MembershipPass`):** Creator's node signs time-bound member passes that decrypt `XChaCha20-Poly1305` member-only/early-access blobs and render verified supporter badges in chat/comments.

### 3.7 Copyright Safe Harbor & Creator Provenance

- **Developer Safe Harbor (`qBittorrent` / `Blender` Model):** Maintain zero administrative control over peer traffic, zero central search server, zero developer commission on user monetization, and clear creator-origin positioning/documentation.
- **Proportional Signed Dispute Notices (`DisputeNotice`):** Allow rights holders to send cryptographically signed peer notices directly to a creator's Studio Inbox so a creator can trim or unpin a single disputed `BLAKE3` blob without automated Content ID revenue theft or 3-strike account destruction.
- **Anti-Freebooter First-Seen Provenance & Remix Attribution:** Compute a 16-byte perceptual audio/frame fingerprint (`pHash`) signed with the creator's `Ed25519` timestamped manifest at publish time. Viewer clients locally detect re-encoded freebooter rips published later by other keys, collapse duplicates, and link to the original—while valid `CC-BY` / `MIT` / `Remix-Allowed` creations automatically display interactive *"Built with @Creator"* attribution cards.

### 3.8 Non-Exclusive YouTube Backup, Simulcast & Strict Developer Quarantine

- **1-Click Google Takeout `.zip` Vault Importer:** Ingest local Takeout archives (videos, JSON metadata, `.vtt` subtitles, playlists, `subscriptions.csv`) directly into seeded `LocalPeer` manifests.
- **Unified Viewer Subscription Inbox:** Import `subscriptions.csv`, FreeTube (`.db`/`.ndjson`), and NewPipe (`.json`). Automatically switch creators who list a `LocalPeer` lifeboat handle in their bio to native P2P swarming while polling unauthenticated public YouTube Atom XML RSS feeds locally for channels not yet on P2P.
- **Single-Folder Dual Publish & Single-Encode OBS Simulcast:** Watch a local export folder to seed P2P immediately while optionally uploading to a creator-supplied `SyndicationTarget` API key; accept one local OBS hardware encode (`127.0.0.1:19350`), forwarding raw RTMP to YouTube Live while simultaneously broadcasting P2P live segments via Tier-1 subscriber fanout peers (`ChunkedBlobLive` 2s CMAF in `v0.1`; pluggable `LiveTransport` trait ready for `iroh-live` Media-over-QUIC in `v0.2`).
- **NON-NEGOTIABLE GOOGLE QUARANTINE DURING DEVELOPMENT:** To protect the founder's November 2027 YouTube *Second Chances* eligibility against Circumvention flags, the codebase, tests, CI pipelines, and dev scripts must **never** require a live Google/YouTube account login, embed Google Cloud OAuth secrets, or make authenticated calls to `googleapis.com`. All upload and simulcast bridges must test 100% offline against `crates/mock-youtube` and local `MediaMTX` (`127.0.0.1`).

---

## 4. Target Hardware Envelope & Zero-Cost Release Architecture

### 4.1 Two-Tier Creator Hardware Design

`LocalPeer` must feel instantaneous on everyday laptops/phones while supporting a reference 24/7 creator home-vault setup:

- **Reference 24/7 Seed + Edge-AI Appliance:** Optimized around compact, quiet mini PCs idling at 3W–12W—specifically the **Minisforum UM890 Pro** (Ryzen 9 8945HS, Radeon 780M `av1_amf` hardware AV1 encode, dual internal M.2 2280 PCIe 4.0 slots for 8TB–16TB internal NVMe vaults, dual 2.5GbE, 32GB DDR5), **Apple Silicon Mac minis** (M4/M5 Pro/M6 with VideoToolbox + Neural Engine and external USB4 NVMe), and **Intel N150 / QuickSync mini-NAS boxes** (e.g., Beelink ME mini / EQ14).
- **Strict Resource Ceiling for `localpeerd`:** Idle daemon + `iroh` swarm router + SQLite/`tantivy` index + lightweight ONNX/sub-4B advisory moderation/embedding models must stay comfortably **under 4 GB–6 GB RAM** and near-zero idle CPU/GPU power states so creators never need expensive datacenter/workstation hardware for 24/7 seeding.
- **Split Workstation Workflow:** Allow creators to render and GPU-encode on a primary desktop workstation (or laptop), then push signed `BLAKE3` bundles over encrypted `irpc` (LAN or Tailscale) to their 24/7 `localpeerd` mini box so the heavy desktop can power down.

### 4.2 $0 Sovereign Distribution & Self-Updating

- **Zero Domain / Zero Hosting Bill Required:** Ship entirely from `github.com/localpeer` Releases and static `https://localpeer.github.io`.
- **Privacy-Preserving Share Links:** Format social share links as `https://localpeer.github.io/#watch/<blake3-hash>`. Because browsers never transmit URL `#` fragments over HTTP, static hosting logs never see what media users open; client-side JS launches `localpeer://` or renders the installer + WebAssembly preview player.
- **Dual-Rail Signed Auto-Updater:** Verify updates via offline `Ed25519` release signatures fetched from GitHub Releases (`latest.json` for Tauri v2; Obtainium-compatible APK naming for Android) *plus* peer-seeded `iroh` release manifests so existing installations keep updating even if GitHub is ever unreachable.

---

## 5. UX & Clean-Room Design Guardrails

- **Familiar Studio & Player Ergonomics:** Provide dark-mode cinema defaults, standard transport hotkeys (`J/K/L`, `F`, `T`, `M`, `0–9`, `,`/`.`), and the 6-tab `LocalPeer Studio` sidebar (`Dashboard`, `Content`, `Swarm Analytics`, `Community & Inbox`, `Earn`, `Channel & Vault Settings`).
- **Strict Clean-Room Originality:** Never copy YouTube CSS, proprietary icons, SVG assets, or `#FF0000` red play-button trade dress. Use MIT/ISC icon packs (`Lucide`) and a distinct sovereign visual identity (deep obsidian/slate surfaces with cyan/emerald swarm status accents).
