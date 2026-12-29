# LocalPeer

**Local-first, global P2P creator media app, Studio, Live Streaming control room, and 24/7 sovereign seed node.**

`LocalPeer` is a 100% open-source (`MIT OR Apache-2.0`), zero-server peer-to-peer platform built in Rust on **`iroh 1.5`**, **`iroh-blobs 0.105`**, **`iroh-gossip 0.103`**, **`irpc 1.0`**, **`pkarr 9.0`**, and **`tantivy 0.27`**.

Creators run LocalPeer **alongside YouTube, Twitch, PeerTube/Mastodon, Bluesky, Nostr, Patreon, and Gumroad today** as their **sovereign media vault, pre-YouTube Creator Studio, and free Universal Creator Insurance**: publish unlimited 4K VODs (no Twitch 100-hour purge or expiration), OBS live streams, Markdown devlogs, signed asset drops, and 0%-cut encrypted memberships directly from your own hardware—with zero central platform servers, zero server landlords, zero cloud hosting bills, and zero automated AI account bans.

> **Documentation:** [Ultimate User Manual (`docs/USER_MANUAL.md`)](./docs/USER_MANUAL.md) · [Safety & Family Guide (`docs/SAFETY_GUIDE.md`)](./docs/SAFETY_GUIDE.md) · [Legal Compliance & Illegal Content Prevention (`docs/LEGAL_COMPLIANCE_AND_SAFETY.md`)](./docs/LEGAL_COMPLIANCE_AND_SAFETY.md) · [Channel Security & Domain Verification](./docs/CHANNEL_SECURITY_GUIDE.md) · [24/7 Hardware & Seedbox Guide](./docs/HARDWARE_GUIDE.md) · [FAQ (`docs/FAQ.md`)](./docs/FAQ.md) · [Protocol Spec (`SPEC.md`)](./SPEC.md)

---

## LocalPeer's Role in the Open Ecosystem (Bridge, Not Rival)

> **LocalPeer does for creator publishing and hosting what OBS Studio did for broadcasting and Git did for source code: your machine owns the master copy, every platform becomes an optional output, and nobody can deplatform your work.**

- **For Creators & General Industry (*"The OBS Studio Pitch"*):** LocalPeer is like OBS Studio for your entire channel catalog, publishing, and monetization—100% free and open-source (`MIT OR Apache-2.0`), running locally on your own hardware with zero platform fees or lock-in. Keep publishing to YouTube, Twitch, PeerTube, Mastodon, Bluesky, and Nostr as usual, while your subscribers automatically co-seed a sovereign, unbannable backup of your work.
- **For Developers & Technical Leadership (*"The Git Pitch"*):** Like Git's distributed origin and remotes model—rebuilt on `iroh 1.5` for multi-gigabyte media and P2P social graphs. Your local hardware holds the canonical Ed25519-signed, BLAKE3-addressed repository, swarms bandwidth directly across subscribed peers without central servers, and pushes outward to YouTube or open protocols as replaceable remotes—without needing a centralized "GitHub" in the middle.

LocalPeer is **not** asking creators to abandon their existing audiences or pick sides in protocol wars. Instead, LocalPeer serves as **the sovereign, zero-landlord media vault and Creator Studio underneath every network**:

| Ecosystem | What It Excels At | How LocalPeer Works *With* It (While Keeping Your Independence) |
| :--- | :--- | :--- |
| **YouTube & Twitch** | Mass discovery & ad reach | **Creator Insurance & Pre-YouTube QA Studio:** Import Google Takeout `.zip` archives, add your `localpeer:@handle#tag` Lifeboat Link, publish early cuts to LocalPeer first with **1-click in-place video file replacement** (keeping your URL, comments, likes & sponsors intact) and **256 KiB citation-grade Markdown show notes** (50× YouTube's 5,000-char limit), and recover banned channels via the MV3 Companion. |
| **PeerTube & the Fediverse** *(Mastodon, Lemmy, Pixelfed)* | Community-moderated multi-app federation (~1M+ MAU) | **Free Discovery Funnel (Zero Server Landlord):** `localpeerd --public-web` and 1-Click Static Channel Site Export serve standard **WebFinger** (`/.well-known/webfinger`), **ActivityPub** (`/ap/actor.json`, `/ap/outbox.json`), and **RSS 2.0** so Mastodon & PeerTube users can discover and share LocalPeer channels—while LocalPeer's unauthenticated Atom RSS poller follows PeerTube channels natively and the **Outbound Social Announcer** posts directly to your Mastodon account. |
| **Bluesky (ATProto)** | Fast-moving public text town square (~15M+ MAU) | **Rich Social Preview Cards & 1-Click Promote:** Static Channel Sites and `--public-web` watch pages emit full OpenGraph (`og:image`, `twitter:card`) cards that render crisp video previews in Bluesky/X/Discord posts, paired with 1-click **Promote** share links in Studio. |
| **Nostr & Blossom** | Key-native social graph & Lightning Zaps | **Native Interop:** Built-in NIP-71 (`kind: 21/22`) video export, 1-click Cloudflare R2 / Blossom auto-mirroring, and non-custodial `BOLT 12` Bitcoin Lightning tips. |

### What LocalPeer Aims to Achieve for Everyone
- **For Creators & Sponsors (YouTube, Twitch, Indie & Research):** Permanent Ed25519 channel ownership (`LP1-...`), zero-cost 4K local-GPU publishing, **0%-cut monetization from Video #1 & Subscriber #1** (unlimited sponsors, `XChaCha20` supporter passes, verified SuperChats), **Honest 3-Tier View Analytics** (Direct P2P Streams + Outbound GB Seeded, Unlinkable 30s Swarm View Receipts, and Web Portal Plays — with zero tracking cookies and fraud-proof UTM/promo attribution), and 24/7 availability via fan co-seeding, home seedboxes, or your own free-tier Cloudflare R2 bucket.
- **For Fediverse, Bluesky & Nostr Communities:** Keep your favorite text town squares while plugging in a **zero-ops, zero-landlord 4K P2P video engine** backed by `iroh 1.5` QUIC swarming and 100% on-device AI (Whisper `.vtt` captions, local `tantivy` transcript search, Web-of-Trust Curated Links & Offline Knowledge Packs, and 9 MCP tools).
- **For Viewers & Families:** Zero-login instant playback, optional **Privacy Mode (`--relay-only`)** to hide your home IP, unlinkable view privacy + **Watch Privately** opt-out, 1-click **Help Co-Seed Channel** support, **Trusted Only ✓** default Discover + **0-Trust Click-to-Preview Thumbnails**, **Family PIN Mode**, **BadBits opaque refusal lists** + **1-Click Block, Physical Disk Purge & Authority Report**, installable **Mobile PWA** watch portals, and zero surveillance.
- **For Studios, Teams & Universities:** Permissive dual license (`MIT OR Apache-2.0`), LAN-speed gigabit co-seeding for internal training vaults, verified `@company.com` badges, and zero cloud AI data leaks.

---

## Screenshots (Live Desktop & Studio Preview)

### Zero-Server P2P Discovery (`iroh 1.5` + Mainline DHT + `HW: av1_nvenc`)
<p align="center">
  <img src="docs/screenshots/p2p-discovery.png" alt="LocalPeer Zero-Server P2P Discovery" width="100%" />
</p>

### LocalPeer Studio — Earn From Subscriber #1 (0% Cut, Multi-Sponsors & Local-LLM Media Kit)
<p align="center">
  <img src="docs/screenshots/studio-earn-memberships.png" alt="LocalPeer Studio Multi-Sponsor Hub and 0%-Cut Memberships" width="100%" />
</p>

<details>
<summary><strong>More Full-Width Screenshots (YouTube Lifeboat Link &amp; BLAKE3 Publishing Vault)</strong></summary>

#### YouTube "Lifeboat Link" &amp; Public P2P Channel Setup
<p align="center">
  <img src="docs/screenshots/studio-channel-lifeboat.png" alt="LocalPeer Channel Customization and YouTube Lifeboat Link" width="100%" />
</p>

#### Local Media Publishing &amp; BLAKE3 Content-Addressed Vault
<p align="center">
  <img src="docs/screenshots/studio-publish-vault.png" alt="LocalPeer Content Publishing and BLAKE3 Vault" width="100%" />
</p>

</details>

---

## 60-Second Quick Start

### Option A — Desktop App (Windows, macOS & Linux)
- **Windows (`x86_64` — 1-Line Installer, No Admin Required, Recommended):**
  ```powershell
  irm https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-windows.ps1 | iex
  ```
  Verifies `SHA256SUMS.txt` (fail-closed) over TLS 1.2+, extracts to a temp folder, and runs the per-user installer into `%LOCALAPPDATA%\Programs\LocalPeer` with Start Menu/Desktop shortcuts and `localpeer://` deep links. *(Prefer manual? Download `LocalPeer-windows-x86_64.zip` from [GitHub Releases](https://github.com/ricafort/LocalPeer/releases), extract, and run `LocalPeer.exe` or `Install-LocalPeer.ps1`.)*
- **macOS (Apple Silicon — 1-Line Zero-Gatekeeper Installer, Recommended):**
  ```bash
  curl -fsSL https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-macos.sh | sh
  ```
  Installs `LocalPeer.app` to `/Applications` (with native Menu Bar seeding + `localpeer://` deep links), verifies `SHA256SUMS.txt`, clears browser quarantine, and exposes the `localpeerd` CLI. *(Prefer dragging a `.dmg`? Download `LocalPeer-aarch64-apple-darwin.dmg` from [GitHub Releases](https://github.com/ricafort/LocalPeer/releases), drag `LocalPeer.app` to Applications, and if macOS Gatekeeper warns on unsigned open-source builds, click **System Settings → Privacy & Security → Open Anyway** or run `xattr -cr /Applications/LocalPeer.app`. You can also package locally via `./scripts/build-macos-release.sh`.)*
- **Linux (`x86_64` — 1-Line Installer, No `sudo` Required):**
  ```bash
  curl -fsSL https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-linux.sh | sh
  ```
  Verifies `SHA256SUMS.txt`, installs `LocalPeer` + `localpeerd` into `~/.local/bin`, copies the companion extension, and registers `localpeer://` desktop handling via `xdg-mime`.
- **Windows / Portable & Package Managers:**
  1. Download `LocalPeer-windows-x86_64.zip` from [GitHub Releases](https://github.com/ricafort/LocalPeer/releases), extract, and run `LocalPeer.exe` or `Install-LocalPeer.ps1` (or build locally with `.\scripts\build-release.ps1`).
  2. Ready-to-publish **Homebrew Cask** (macOS) and **`winget`** (Windows) manifests live in [`packaging/`](./packaging/README.md).
  3. Launch **`LocalPeer`** (`LocalPeer.exe` on Windows, `LocalPeer.app` on macOS, `LocalPeer` on Linux):
     - Your default browser opens automatically to `http://127.0.0.1:4780`.
     - LocalPeer keeps seeding quietly from the **Windows System Tray** or **macOS Menu Bar** even after you close the browser tab.
     - Your Ed25519 identity and BLAKE3 vault persist cleanly in `%LOCALAPPDATA%\LocalPeer` (Windows), `~/Library/Application Support/LocalPeer` (macOS), or `~/.local/share/localpeer` (Linux).
     - Registers `localpeer://watch/...` native deep-link handling automatically (per-user, no admin required).

### Option B — Build & Run From Source (Rust `1.91+`)
```bash
git clone https://github.com/ricafort/LocalPeer.git
cd LocalPeer
cargo run -p localpeer-app
```

### Option C — 24/7 Headless Seedbox (Mini-PC / Raspberry Pi / NAS / VPS)
Keep your channel online 24/7 even while your main workstation is asleep:
```bash
# Docker Compose (optional 15 Mbps home-ISP upload cap)
MIRROR_CHANNEL=<YOUR_64_HEX_CHANNEL_ID> MAX_UPLOAD_MBPS=15 docker compose up -d

# Or direct CLI binary + zero-SSH irpc 1.0 remote control
localpeerd --vault ./seedbox start --pin-budget-gb 50 --max-upload-mbps 15 --mirror <YOUR_64_HEX_CHANNEL_ID>
localpeerd remote --peer <SEEDBOX_ID_OR_TICKET> status
```

---

## Protecting Your Channel Identity (`LP1-...` Recovery Key)

> **Full Step-by-Step Guide:** Read [docs/CHANNEL_SECURITY_GUIDE.md](./docs/CHANNEL_SECURITY_GUIDE.md) for the complete 2-minute walkthrough on Recovery Keys, Printable Paper Cards, and Free GitHub Pages / DNS Domain Verification.

Because LocalPeer has **zero central servers**, nobody can ban your channel—and nobody has a "Forgot Password" button if your hard drive dies. **Your one security responsibility is backing up your private `LP1-...` Recovery Key:**

1. **Back Up in 1 Click (Livestream-Safe):** Open **Studio → 1. Dashboard** (or **6. Customization**) and click **1-Click Download Backup (.txt)** or **Print Paper Recovery Card**. You do not even need to reveal the key on screen while screen-sharing.
2. **Store Safely Offline:** Save it in a password manager (1Password, Bitwarden, KeePass), on an encrypted USB drive, or as a printed paper card.
3. **Never Share It:** Never post your `LP1-...` key in chat, screenshot it on stream, or commit it to GitHub—whoever holds that key controls your channel.
4. **Restore on Any New PC:** Open **Studio → 6. Customization → Restore Identity**, paste your `LP1-...` Recovery Key (or 12+ word passphrase), and restart LocalPeer. Your previous `identity.key` is automatically backed up to `identity.key.bak.*`.

### How LocalPeer Protects Your Channel Name From Impersonators
- **Layer 1 (`@handle#TAG`):** Every handle includes a cryptographic 4-character suffix derived from your Ed25519 `ChannelId`. Subscribers follow your permanent `ChannelId`, so a copycat using the same display name can never hijack your audience.
- **Layer 2 (Verified Domain):** Bind your `ChannelId` to a domain you control (e.g., DNS TXT `_localpeer.<domain>` or `.well-known/localpeer.json`) for unmistakable official proof.
- **Layer 3 (Lookalike Shield & First-Seen `pHash`):** Newer mimic channels are flagged locally, and re-uploaded videos display **`⚠ Earlier Original Detected (pHash)`** pointing viewers back to the original creator.

---

## What's Inside

### Viewer & Discovery (Zero Central Servers)
- **Global Serverless Discovery:** LAN mDNS + `iroh-gossip` mesh + `BEP-44` BitTorrent Mainline DHT keyword, `@handle`, and `#topic` search.
- **Instant Progressive 4K Streaming & 1-Click Co-Seeding:** `iroh-blobs` BLAKE3-verified Bao chunk-range streaming (`HTTP 206 Partial Content`) over pooled QUIC connections with a progress-aware stall watchdog starts playback and seeks mid-file in ~1 second—even across internet relays—with a 1-click **Help Co-Seed Channel** button, configurable **Home-ISP Upload Bandwidth Cap (`Mbps`)**, and optional **Privacy Mode (`--relay-only`)** to hide your home IP.
- **Zero-Install Browser & Mobile PWA Playback:** Share `#watch/...` links backed by your own free Cloudflare R2/Blossom auto-mirror, run `localpeerd start --public-web 0.0.0.0:8080` (with OpenGraph X/Discord cards, `/rss.xml`, and installable Mobile PWA), or export a \$0/month **Static Channel Website** (`localpeerd export-site` / Studio `.zip`) for GitHub or Cloudflare Pages.
- **Familiar Clean-Room Watch Experience:** 2-column Watch Page, Up Next + Autoplay, Theater Mode (`T`), Playback Speed, PiP, `J`/`K`/`L` hotkeys, Timeline Chapters, WebVTT Subtitles, Clickable Timestamps, Threaded Replies, Watch History, Watch Later, Liked Videos, and binge-watching **Playlists / Series**.
- **Day-1 RSS Subscriptions Feed:** Import YouTube `subscriptions.csv`, FreeTube `.db`, NewPipe `.json`, or OPML (100% offline, zero Google login) and poll unauthenticated public Atom feeds—automatically upgrading mirrored videos to a creator's official native P2P mirror.

### LocalPeer Studio (0% Platform Cut)
- **Channel Insurance Batch Importers:** 1-click offline Google Takeout `.zip` and local Master Video Folder batch importers with auto-captured 16:9 thumbnails and optional local GPU encoding (`av1_nvenc`, `av1_amf`, `av1_qsv`, `videotoolbox`, `-movflags +faststart`).
- **Live Streaming Studio (OBS RTMP + Browser Go-Live):**
  - Stream from OBS Studio to `rtmp://127.0.0.1:19350/live` (2-second CMAF/fMP4 P2P chunks + optional single-encode RTMP simulcast) OR go live directly from your browser screen/webcam with zero OBS setup.
  - Transparent **OBS Browser Source SuperChat Overlay** (`/obs-overlay`) driven by Ed25519 creator-countersigned `SignedBoost` alerts—immune to spoofing.
  - Automatically concatenates every live stream into a permanent BLAKE3 VOD replay the instant you end.
- **Earn From Video #1 & Subscriber #1 (Zero 1,000-Sub Gate · 0% Platform Cut):** No YouTube 1,000-subscriber / 4,000-hour minimums or Twitch Affiliate gates. Run **unlimited concurrent sponsors, ad agencies, and affiliate links** targeted to your full catalog, specific `#topics`, or individual videos—plus 1-click beginner examples, Auto-UTM brand attribution (zero viewer spyware), and a 1-click **Local-LLM Sponsor Media Kit** exporter.
- **0%-Cut Encrypted Members-Only Videos (`LPENC1` Chunked `XChaCha20-Poly1305`) & Direct Tips:** Publish multi-GB 4K supporter-only videos stream-encrypted locally (O(1) RAM HTTP `206` seeking) and issue X25519-sealed `LP_PASS1` pass tokens directly to fans (zero 12%–30% Patreon/YouTube cut), plus direct Stripe/Ko-fi/PayPal and Bitcoin Lightning `BOLT 12` / Monero links.
- **Authenticated `irpc 1.0` Remote Seedbox Control & Modular ES-Module UI:** Control any 24/7 `localpeerd` seedbox directly from Studio or `localpeerd remote` over `LOCALPEER_RPC_ALPN` using revocable `SeedboxMirror` sub-keys (zero SSH, zero root key copying), inside a zero-bundler native ES-module UI tested by an offline Playwright Chromium E2E suite.
- **100% On-Device AI (`localpeer-ai`):** Local `tantivy` full-text search (indexing spoken `.vtt` dialogue), local Whisper `.vtt` auto-captions (`<data_dir>/models/ggml-base.en.bin`), 1-click chapter suggestion, and a toggleable client-side Advisory Spam Shield that **never** bans accounts or filters direct subscriptions.
- **Checksummed `LP1-...` Recovery Key:** Back up or restore your permanent Ed25519 `@handle#tag` across devices cleanly.

### YouTube Lifeboat Browser Companion (MV3 — Firefox AMO & GitHub Releases)
1. Install the signed Firefox `.xpi` (recommended) or extract `localpeer-companion-chrome.zip` from [GitHub Releases](https://github.com/ricafort/LocalPeer/releases) (or load `extensions/browser-companion` unpacked in Developer mode).
2. Visit any YouTube video or channel while LocalPeer is running:
   - Mirrored videos display **"Open Creator's Official LocalPeer Mirror"** at your exact playback timestamp.
   - Terminated YouTube channels display **"Channel Removed — Recover in LocalPeer P2P"**.

---

## Architecture & Workspace Map

```text
crates/localpeer-proto    Pure Rust + wasm32 schemas, Ed25519 envelopes, BLAKE3 PoW, LP1 recovery keys
crates/localpeer-node     iroh 1.5 router, progressive Bao HTTP 206 gateway, SQLite sync, Live & XChaCha20 memberships
crates/localpeer-media    Local GPU FFmpeg probe/encoder, 2s CMAF RTMP ingest & simulcast tee, pHash provenance
crates/localpeer-ai       100% local tantivy transcript search, Whisper .vtt captioner, chapter suggester, spam shield
crates/localpeer-bridge   Offline Google Takeout .zip & FreeTube/NewPipe/OPML importers, unauthenticated Atom RSS
crates/mock-youtube       100% offline localhost test double for resumable uploads & Atom XML RSS (dev/test only)
crates/localpeerd         Headless 24/7 daemon: CLI, irpc 1.0, MCP server, --mirror seedbox mode
apps/localpeer-app        Zero-terminal launcher, hardened loopback Studio/Viewer shell, localpeer:// URI handler
docs/index.html           Zero-server GitHub Pages #watch/<creator>/<blake3> deep-link launcher
extensions/browser-companion  Manifest V3 YouTube Lifeboat Companion extension
```

---

## Security & Non-Ban Guarantees

- **Zero Central Platform Servers / Zero Kill Switch:** No central video host, account database, search server, or ban switch. Direct subscriptions (`ChannelId`) always bypass heuristic filters and rate limits.
- **Direct P2P First · Optional Blind Relays:** `iroh 1.5` punches direct UDP/QUIC peer-to-peer (~85–90% of connections, plus LAN mDNS). Stateless `iroh-relay` nodes only assist NAT hole-punching or forward end-to-end QUIC-encrypted packets for strict symmetric NATs—they store zero data, cannot inspect or ban traffic, and can be disabled or self-hosted (`--relay-url` / [`deploy/iroh-relay/docker-compose.yml`](./deploy/iroh-relay/docker-compose.yml)).
- **Hardened Loopback Shell:** Strict `127.0.0.1` binding, same-origin CSRF protection (`Origin` + `Sec-Fetch-Site`), `CSP`, `X-Frame-Options: DENY`, `nosniff`, and `https://`/`http://` URL allowlisting.
- **Strict Offline Google/YouTube Quarantine:** Zero embedded Google OAuth client secrets, zero Google login required, and 100% offline test suite.

---

## Verification Gates

```bash
sh scripts/check-version-sync.sh
cargo check --workspace
cargo check -p localpeer-proto --target wasm32-unknown-unknown
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
# Optional real-browser offline E2E smoke test (requires Python playwright + Chromium)
cargo build --bin localpeer-app --bin localpeerd
python tests/e2e/studio_smoke.py
```

---

## Documentation

- **[docs/USER_MANUAL.md](./docs/USER_MANUAL.md)** — Complete Viewer, Creator Studio, Go-Live, 0%-Cut Monetization, Local AI & Seedbox manual (with 9 narrated P2P video walkthroughs).
- **[docs/SAFETY_GUIDE.md](./docs/SAFETY_GUIDE.md)** — Practical Viewer, Creator, Family & Workplace Safety Guide: avoiding scammers, impersonators, groomers, and unwanted content.
- **[docs/FAQ.md](./docs/FAQ.md)** — Plain-English Q&A covering 0-sub-minimum monetization, multi-sponsors, offline availability, multi-device sync, safety, and media companies.
- **[docs/CHANNEL_SECURITY_GUIDE.md](./docs/CHANNEL_SECURITY_GUIDE.md)** — 2-minute guide to 1-click `LP1-...` Recovery Key backups and Free GitHub Pages / DNS Domain Verification.
- **[docs/HARDWARE_GUIDE.md](./docs/HARDWARE_GUIDE.md)** — Recommended 24/7 low-wattage seedboxes & Mini AI PCs (Mac mini M4, Intel N100/N150, UGREEN NASync, AMD Strix Halo) + 1-click Umbrel & CasaOS/ZimaOS manifests in [`deploy/`](./deploy/).
- **[VISION_AND_PRD.md](./VISION_AND_PRD.md)** — Product vision, ecosystem positioning, personas, non-ban philosophy, monetization, and reference hardware.
- **[SPEC.md](./SPEC.md)** — Canonical Rust wire schemas, ALPN protocols, Studio architecture, and roadmap.
- **[artifacts/scale_and_roadmap.md](./artifacts/scale_and_roadmap.md)** — `iroh 1.5` traffic scalability blueprint and master roadmap (`v0.5.0` → `v1.0`).
- **[artifacts/fediverse_and_wot_search_plan.md](./artifacts/fediverse_and_wot_search_plan.md)** — "Bridge, Not Rival" Fediverse/PeerTube ActivityPub discovery bridge & `v0.6.0` Web-of-Trust Search / BLAKE3 Knowledge Packs architecture.
- **[AGENTS.md](./AGENTS.md)** — Engineering invariants, dependency baseline, and workspace guardrails.

---

## Support & Contribute

LocalPeer is 100% free, open-source (`MIT OR Apache-2.0`), and charges **0% platform fees** forever.
- **Sponsor Development:** Click the **`♥ Sponsor`** button at the top of this GitHub repository (via [`.github/FUNDING.yml`](./.github/FUNDING.yml)) to support ongoing maintenance, macOS/Linux/mobile builds, and P2P R&D.
- **Contribute Code or Packaging:** Read [CONTRIBUTING.md](./CONTRIBUTING.md) for dev setup, verification gates, and open areas like Umbrel/CasaOS packages, macOS/Linux tray icons, and hardware encoder presets.

---

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](./LICENSE-APACHE))
- MIT License ([LICENSE-MIT](./LICENSE-MIT))

at your option.
