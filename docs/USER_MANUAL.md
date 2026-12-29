# LocalPeer — Ultimate User Manual

> **Version:** `v0.9.0+` · **License:** `MIT OR Apache-2.0` · **Architecture:** Zero-Server P2P (`iroh 1.5` + `irpc 1.0`)
>
> **Watch the Video Walkthroughs Inside LocalPeer:** Subscribe to our official **`@localpeerdemos`** channel *(verified via `ricafort.github.io`)* to stream narrated 60–120s demos of every feature directly over P2P!

---

## Table of Contents

1. [Official `@localpeerdemos` Video Tutorial Index](#1-official-localpeerdemos-video-tutorial-index)
2. [Installation & 60-Second Quick Start](#2-installation--60-second-quick-start)
3. [Protecting Your Identity & Stopping Impersonators](#3-protecting-your-identity--stopping-impersonators)
4. [Viewer Guide: Discovery, Playback & Co-Seeding](#4-viewer-guide-discovery-playback--co-seeding)
5. [Creator Studio: Publishing 4K Video, Devlogs & Asset Drops](#5-creator-studio-publishing-4k-video-devlogs--asset-drops)
6. [YouTube Lifeboat, Takeout Import & Two-Way Sync](#6-youtube-lifeboat-takeout-import--two-way-sync)
7. [Live Streaming, Live Chat & 0%-Cut Donations (OBS + Browser)](#7-live-streaming-live-chat--0-cut-donations-obs--browser)
8. [0%-Cut Monetization: Multi-Sponsor Campaigns, Local-LLM Media Kit & Memberships](#8-0-cut-monetization-multi-sponsor-campaigns-local-llm-media-kit--memberships)
9. [100% On-Device AI & MCP Agent Automation](#9-100-on-device-ai--mcp-agent-automation)
10. [24/7 Seedboxes, Zero-Install Web Links & Scaling](#10-247-seedboxes-zero-install-web-links--scaling)
11. [How P2P Availability Works & Real-World Scenarios](#11-how-p2p-availability-works--real-world-scenarios)
12. [Trust, Safety, Anti-Scam & Protecting Your Family, Friends & Colleagues](#12-trust-safety-anti-scam--protecting-your-family-friends--colleagues)
13. [Troubleshooting & Quick FAQ](#13-troubleshooting--quick-faq)

---

## 1. Official `@localpeerdemos#tzcz` Video Tutorial Index

> **Official Channel Handle:** `@localpeerdemos#tzcz` (`✓ Verified @ricafort.github.io`)  
> **Permanent `ChannelId`:** `d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a`  
> *(Paste this `ChannelId` into LocalPeer's Search bar to subscribe & auto-pin all 8 narrated 1080p episodes — ~11.4 MB total!)*

| Episode | Topic | Length | Direct P2P Watch Link (`#watch/<creator>/<blake3>`) |
| :---: | :--- | :---: | :--- |
| **Featured** | **Keep 100% — LocalPeer for Creators (0 Min Subs, Multi-Sponsors, Local AI & Ban Insurance)** | 2m 23s | [Watch Creator Overview in LocalPeer](https://ricafort.github.io/LocalPeer/#watch/d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a/d248e7369c7b749e50189667c1ff17465448a9fb32047cc738b763ff9e6536b7) |
| **Ep 1** | Welcome to LocalPeer — Zero-Server P2P Tour & 3-Theme UI | 48s | [Watch Ep 1 in LocalPeer](https://ricafort.github.io/LocalPeer/#watch/d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a/3dcf236e14cc360ebeede8de66251771d96c701d587f8b8dc4005d73723a5f31) |
| **Ep 2** | 60-Second Channel Insurance — `LP1-...` Key Backup & Lifeboat Link | 45s | [Watch Ep 2 in LocalPeer](https://ricafort.github.io/LocalPeer/#watch/d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a/3b9dab3095d16d6899f3b00d23898d3bf10440f9e4c43fc0ba934d986221f7ba) |
| **Ep 3** | Publishing 4K AV1, Multi-Quality Switcher & Takeout `.zip` Import | 50s | [Watch Ep 3 in LocalPeer](https://ricafort.github.io/LocalPeer/#watch/d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a/b1b7012e709db90d74568099c4f819e1c058a9386e7828f2d23ca0dd9cf18c34) |
| **Ep 4** | Going Live — OBS RTMP, Live Chat, 0%-Cut SuperChats & Auto-VOD | 50s | [Watch Ep 4 in LocalPeer](https://ricafort.github.io/LocalPeer/#watch/d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a/ecbd8605f42ae89c352d86f637f3b73279d3f8a7afe87d012b295b570346bdc8) |
| **Ep 5** | 0%-Cut Monetization — Sponsor Swaps, `XChaCha20` Passes & Asset Drops | 47s | [Watch Ep 5 in LocalPeer](https://ricafort.github.io/LocalPeer/#watch/d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a/1c011548e2ea6f7e9bc6b4812986280faaf14a5c85e5d4f977a9cec3688db1d6) |
| **Ep 6** | Anti-Impersonation — Free `✓ Verified @domain`, Lookalike Shield & `pHash` | 46s | [Watch Ep 6 in LocalPeer](https://ricafort.github.io/LocalPeer/#watch/d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a/e2f2e2bd5314e3533c6018d30b9e9ce083359af45b2ed2d0c7f508b97c2a001d) |
| **Ep 7** | 100% Offline AI Studio — Whisper Captions, Transcript Search & 9 MCP Tools | 45s | [Watch Ep 7 in LocalPeer](https://ricafort.github.io/LocalPeer/#watch/d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a/b43bda4c929d8a08e70cd11a9380709db8bad8ef642de8e24fa742db32565203) |
| **Ep 8** | 24/7 Seedboxes & Scale — Mac Mini / Mini PC / Umbrel / Custom `iroh-relay` | 57s | [Watch Ep 8 in LocalPeer](https://ricafort.github.io/LocalPeer/#watch/d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a/0cbbd3fb2d4b50169c83cada4e576bb9ae748584da501d5187b47cf0a406b30b) |
| **Ep 9** | Staying Safe on LocalPeer — Scammers, Family, Workplace, Copyright & Legal Guide | 2m 35s | [Watch Ep 9 in LocalPeer](https://ricafort.github.io/LocalPeer/#watch/d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a/416e20b612968816f0b83e98979d05423a063f677b18bfc41356d15687a6b406) |
| **Ep 10** | Legal Compliance & 7-Layer Illegal Content Prevention (AU/US/UK/EU Architecture) | 2m 20s | Included in `@localpeerdemos` (`ep10_legal_compliance_and_safety.mp4`) · [Read Guide](./LEGAL_COMPLIANCE_AND_SAFETY.md) |
| **Ep 11** | **How & When to Use Safety Shields, Trusted Discovery & 1-Click Reporting (`v0.7.2`)** | 3m 13s | Included in `@localpeerdemos` (`ep11_how_to_use_safety_and_reporting.mp4`) · [Jump to Step-by-Step Guide](#12-trust-safety-anti-scam--protecting-your-family-friends--colleagues) |

---

## 2. Installation & 60-Second Quick Start

### Windows (1-Line Installer, Portable or Local Install — Zero Admin Required)
1. **Easiest (1-Line PowerShell Installer — No Admin / Zero UAC):**
   ```powershell
   irm https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-windows.ps1 | iex
   ```
   Downloads `LocalPeer-windows-x86_64.zip` over TLS 1.2+, verifies **`SHA256SUMS.txt`** (fail-closed), and installs into `%LOCALAPPDATA%\Programs\LocalPeer` with Start Menu/Desktop shortcuts and `localpeer://` deep links.
2. **Or Manual `.zip` Install:** Download `LocalPeer-windows-x86_64.zip` from [GitHub Releases](https://github.com/ricafort/LocalPeer/releases/latest) (verified against `SHA256SUMS.txt`), extract, and double-click `LocalPeer.exe` (Portable) or right-click `Install-LocalPeer.ps1` → **Run with PowerShell**.
3. Your default browser opens automatically to `http://127.0.0.1:4780` (automatically selecting `4780..=4795` if another instance is running).
4. **System Tray 24/7 Seeding:** Closing the browser tab does **not** stop LocalPeer—your node keeps seeding quietly from the Windows System Tray. Right-click the tray icon anytime to reopen, toggle **Start with Windows**, or **Quit**.

### macOS (Apple Silicon — Native `LocalPeer.app` + Menu Bar Seeding)
1. **Easiest (1-Line Zero-Gatekeeper Install — No Admin Needed):**
   ```bash
   curl -fsSL https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-macos.sh | sh
   ```
   Verifies `SHA256SUMS.txt`, installs `LocalPeer.app` into `/Applications` (or `~/Applications`), registers `localpeer://` links with Launch Services, links the `localpeerd` CLI, and launches LocalPeer.
2. **Or Manual `.dmg` Install:**
   - Download `LocalPeer-aarch64-apple-darwin.dmg` from [GitHub Releases](https://github.com/ricafort/LocalPeer/releases/latest) and drag **`LocalPeer.app`** into **Applications**.
   - **Unsigned open-source Gatekeeper note:** If macOS shows *"Apple could not verify 'LocalPeer'"* when downloaded through a web browser, open **System Settings → Privacy & Security → Open Anyway**, or run `xattr -cr /Applications/LocalPeer.app` once in Terminal.
3. **Menu Bar 24/7 Seeding:** Closing the browser tab does **not** stop LocalPeer—click the LocalPeer icon in your **macOS Menu Bar** anytime to reopen Viewer/Studio, toggle **Start at Login**, or **Quit**.
4. **Build `.app` + `.dmg` locally on your Mac:** Run `./scripts/build-macos-release.sh` from a source checkout (and `./scripts/uninstall-macos.sh` to uninstall while preserving your vault).

### Linux (`x86_64` — 1-Line Installer, No `sudo` Required)
```bash
curl -fsSL https://raw.githubusercontent.com/ricafort/LocalPeer/main/scripts/install-linux.sh | sh
```
- Downloads the official `LocalPeer-x86_64-unknown-linux-gnu.tar.gz` release, verifies **`SHA256SUMS.txt`** (fail-closed), atomically installs **`LocalPeer`** and **`localpeerd`** into `~/.local/bin`, copies the browser companion to `~/.local/share/localpeer/browser-companion`, and registers `localpeer://` deep-link handling via `.desktop` + `xdg-mime`.
- On Linux `arm64`, use the multi-arch seedbox Docker image (`ghcr.io/ricafort/localpeerd:latest`) or build from source below.

### Package Managers (Homebrew & `winget`)
Ready-to-publish manifests for **Homebrew Cask** (macOS Apple Silicon) and **`winget`** (Windows `x64`) live in [`packaging/README.md`](../packaging/README.md).

### Building From Source (Windows / macOS / Linux — Rust `1.91+`)
```bash
git clone https://github.com/ricafort/LocalPeer.git
cd LocalPeer
cargo run --release -p localpeer-app
```

### Where Your Vault Lives on Disk
- **Windows:** `%LOCALAPPDATA%\LocalPeer`
- **macOS:** `~/Library/Application Support/LocalPeer`
- **Linux:** `~/.local/share/localpeer`
- Override anytime via `--data-dir <PATH>` (handy for running a second channel like `@localpeerdemos`!).

---

## 3. Protecting Your Identity & Stopping Impersonators

> See also the dedicated 2-minute [Channel Security Guide](./CHANNEL_SECURITY_GUIDE.md).

Because LocalPeer has **zero central servers**, nobody can ban your account—and nobody holds a "Forgot Password" button if your drive dies.

### Step 1 — Back Up Your `LP1-...` Recovery Key (60 Seconds, Livestream-Safe)
1. Open **Studio → 1. Dashboard** (or **6. Customization**).
2. Click **1-Click Download Backup (.txt)** or **Print Paper Recovery Card** *(works without exposing your secret on screen if you are livestreaming)*.
3. Store the backup offline in a password manager (Bitwarden, 1Password, KeePass), encrypted USB drive, or safe paper folder. **Never share your `LP1-...` key.**
4. **Restoring on a New PC:** Open **Studio → 6. Customization → Restore Identity**, paste your `LP1-...` key (or 12+ word passphrase), and restart LocalPeer. Your previous key is automatically backed up to `identity.key.bak.*`.

### Step 2 — 3-Layer Anti-Impersonation Shield
- **Layer 1 (`@handle#TAG`):** Every handle appends a cryptographic 4-character suffix derived from your permanent Ed25519 `ChannelId`. Subscriptions bind to your `ChannelId`, so a mimic can never hijack your followers.
- **Layer 2 (`✓ Verified @domain` — Free Forever):** Open **Studio → 6. Customization → Official Channel Verification**, enter your custom domain or free GitHub Pages domain (`username.github.io`), click **1. Save & Generate Proof**, upload `.well-known/localpeer.json` (or add the single DNS TXT record `_localpeer.<domain>`), and click **2. Verify Live Now**.
- **Layer 3 (Lookalike Shield & First-Seen `pHash`):** Newer mimic channels display a `⚠ Unverified Lookalike` banner, and re-uploaded rips show `⚠ Earlier Original Detected (pHash)` pointing viewers to the original creator.

---

## 4. Viewer Guide: Discovery, Playback & Co-Seeding

### Navigating & Customizing Themes
- Use the top-bar theme switcher to pick **Obsidian Cinema** *(default dark)*, **Midnight Slate**, or **Daylight Light**.
- Toggle the left sidebar (`☰`) between **Home**, **Shorts**, **Posts**, **Asset Drops**, **Subscriptions**, **History**, **Watch Later**, **Liked Videos**, and **Playlists**.

### Finding Creators & Videos (Zero Central Search Server · Million-Peer Ready)
- **Calm, Non-Jumping Home Feed (`v0.7.3+`):** Unlike noisy P2P dashboards, your Home video grid **never** auto-refreshes or flickers while you browse. When new P2P videos arrive in the background, LocalPeer shows a calm **`N new videos discovered — ↻ Show New Videos`** banner pill at the top (plus a manual **`↻ Refresh`** button in the toolbar).
- **Paginated Feed & Creator Diversity:** Home loads **24 videos per page** with a **Load More Videos** button and automatic creator-diversity interleaving so one bulk-imported channel never buries your other subscriptions.
- **Scoped Channel Strip (No Raw Peer Dump):** The Homepage strip shows only your **Followed, `✓ Verified @domain`, 2-Hop Web-of-Trust, and LAN** channels (up to 12). Raw swarm peers live neatly inside the collapsed **Swarm Network Peers** drawer at the bottom of Discover.
- **Top Search Bar:** Search by title, spoken transcript word (`tantivy`), `@handle`, `#topic`, or paste a 64-character `ChannelId` / Peer Ticket JSON.
- **Discovery Layers:** LocalPeer discovers peers simultaneously via **LAN mDNS**, **sharded `#topic` `iroh-gossip` rooms**, and **rotating 7-day BEP-44 BitTorrent Mainline DHT slots**.
- **Importing Existing Subscriptions (100% Offline):** Go to **Subscriptions** and import:
  - Google Takeout `subscriptions.csv`
  - **FreeTube** `.db`
  - **NewPipe** `.json`
  - Standard **OPML** XML
  LocalPeer polls unauthenticated public Atom RSS feeds locally (zero Google login) and automatically upgrades any mirrored video to your creator's official native P2P mirror!

### Cinema Watch Player Controls & Hotkeys
- **Instant Progressive 4K Seeking:** Powered by loopback HTTP `206` Bao chunk ranges over pooled QUIC connections—serves the prefetched faststart header immediately, streams missing 512 KiB verified windows on demand across the internet, and shows live buffering status with automatic reconnect + 1-click **↻ Retry Stream** recovery if a peer drops mid-playback.
- **Quality Switcher:** Switch between uploaded renditions (`2160p AV1`, `1080p`, `720p`, etc.) while preserving your exact playback timestamp.
- **Keyboard Shortcuts:** `Space` / `K` (Play/Pause), `J` (-10s), `L` (+10s), `T` (Theater Mode), `F` (Fullscreen), `M` (Mute).
- **Interactive Features:** Clickable timestamp chapters, WebVTT captions, Watch Later, Playlists, transparent Likes/Dislikes, and threaded comments.

### Controlling Your Co-Seeding Disk Budget
- Open **Studio → 6. Customization → Storage Vault Manager**.
- Toggle **Auto-Pin Subscribed Channels** on/off, slide your cache limit (`1 GiB – 500 GiB`), or click **Clear Cached Fan Blobs** (always preserves your own uploaded creations!).

### Setting a Home-ISP Upload Bandwidth Cap (`v0.8.0+`)
Want to help co-seed channels without slowing down Zoom calls, gaming, or your home Wi-Fi?
1. Open **Studio → 6. Customization → Storage Vault Manager → Home-ISP Upload Bandwidth Cap**.
2. Enter your desired ceiling in **Mbps** (e.g., `15` on a 25 Mbps cable uplink, or `0` for **Unlimited**) and click **Save Upload Cap**.
3. The cap applies immediately across **both** P2P `iroh-blobs` seeding and optional `--public-web` streaming, and persists across restarts. *(Tip: On a headless seedbox, pass `--max-upload-mbps 15` or set `LOCALPEER_MAX_UPLOAD_MBPS=15` in Docker / Umbrel / CasaOS.)*

---

## 5. Creator Studio: Publishing 4K Video, Devlogs & Asset Drops

Click **+ Create** in the top bar (or open **Studio → 2. Content**):

1. **Publish Video / Short / Audio:**
   - Select your local `.mp4`, `.mkv`, `.webm`, `.mov`, or `.flac` file and optional 16:9 thumbnail + `.vtt` subtitles.
   - Choose your encoding preset:
     - **Keep Original (Instant Zero-Reencode):** Fastest if already rendered with faststart MP4/AV1/H.264.
     - **Local GPU Optimize (`av1_nvenc` / `av1_amf` / `av1_qsv` / `videotoolbox`):** Uses your own GPU to produce crisp faststart streaming files at \$0 cloud cost.
     - **Multi-Rendition Bundle:** Generates multiple quality tiers for the Watch Page Quality Switcher.
   - Add `#topic` tags (automatically announces into those sharded `#topic` gossip & DHT rooms!) and optional timestamp chapters.
2. **Publish Markdown Devlogs / Community Posts (`Posts` tab):**
   - Write formatted Markdown articles, patch notes, or announcements signed by your Ed25519 key—stored and synced identically to videos.
3. **Publish Signed Asset Drops (`Asset Drops` tab):**
   - Distribute `.zip`, `.blend`, `.godot`, sample packs, PDFs, or game builds with automatic `X-LocalPeer-BLAKE3` integrity verification—free or gated behind an encrypted `XChaCha20-Poly1305` supporter pass (0% platform cut!).
4. **Community & Human-to-Human Copyright Dispute Inbox (`Studio → 4. Community`):**
   - Heart, Pin, or thread-hide comments inside your own videos (thread-scoped living-room moderation; never bans any user globally).
   - Review and resolve signed peer-to-peer copyright notices delivered directly creator-to-creator over `LOCALPEER_SYNC_ALPN` (with offline outbox retry and BLAKE3 micro-PoW anti-spam for unknown claimants) in the **Dispute Inbox** — strictly informational, never gossiped publicly, and never triggering global bans.
5. **Honest 3-Tier View Analytics (`Studio → 3. Analytics`):**
   - Because LocalPeer has **zero central tracking servers** and fans co-seed your videos for each other, LocalPeer gives you a **transparent breakdown** instead of a single black-box counter:
     - **Direct P2P Streams & Outbound Seeded (MB/GB):** Real unique viewers who streamed video data directly from your PC or 24/7 seedbox (deduplicated once per peer per 24 hours after `>= 2 MiB` or `>= 20%` transferred — scrubbing never double-counts!).
     - **Swarm Views (30-Second Unlinkable Receipts):** Real human plays across fan co-seeders and Cloudflare R2 mirrors (even when your PC was asleep!). Background Auto-Pinning never fakes a view, viewers can opt out anytime via **Watch Privately**, and unlinkable per-video keys mean nobody can ever track a viewer's watch history across videos.
     - **Web Portal Plays (`--public-web`):** Privacy-preserving browser play counts deduplicated by a daily rotating salted hash (zero raw IPs or cookies stored).
   - Your **Views**, **Outbound Seeded**, **Likes/Dislikes**, **Comments**, and **Verified Subscribers** flow straight into your **1-Click Brand Media Kit** (`Studio → 5. Earn`) so sponsors get verifiable, fraud-resistant proof alongside real UTM + Promo Code conversions!

---

## 6. YouTube Lifeboat, Takeout Import & Two-Way Sync

LocalPeer is designed to run **parallel** to YouTube—never forcing you to abandon your existing audience:

1. **Google Takeout `.zip` Batch Import:** While your YouTube channel is active, export via Google Takeout and drop the `.zip` into **Studio → 2. Content → Batch Import** (or point at your local rendered Masters folder).
2. **Paste Your 60-Second YouTube Lifeboat Link:** Copy `localpeer:@yourhandle#tag` from **Studio → 6. Customization** into your YouTube **About** bio. Anyone running LocalPeer or the included **MV3 Browser Companion** (`extensions/browser-companion`) is automatically routed to your P2P channel—even if YouTube ever terminates your account!
   - **Installing the Browser Companion (Firefox & Chromium):**
     1. **Firefox (Recommended — Independent of Google):** Install the signed `.xpi` from **Firefox Add-ons (AMO)** or download `localpeer-companion-firefox.xpi` from [GitHub Releases](https://github.com/ricafort/LocalPeer/releases/latest) (`about:debugging#/runtime/this-firefox` → *Load Temporary Add-on…* for quick testing).
     2. **Chrome / Brave / Edge / Arc:** Download & extract `localpeer-companion-chrome.zip` from GitHub Releases (or use the `browser-companion` folder installed alongside LocalPeer), open `chrome://extensions`, toggle **Developer mode**, and click **Load unpacked**.
     3. When a creator mirrors a video, the floating badge displays **"Open Creator's Official LocalPeer Mirror"** at your exact timestamp (and offers 1-click Lifeboat recovery on deleted/404 pages).
3. **Two-Way & Outbox Folder Sync:** Configure an **Outbox Auto-Sync Folder** in Studio so any new video rendered by DaVinci Resolve / Premiere / OBS is automatically hashed, signed, and published into LocalPeer (with optional `localpeer_to_youtube`, `youtube_to_localpeer`, or `bidirectional` sync targets).

---

## 7. Live Streaming, Live Chat & 0%-Cut Donations (OBS + Browser)

Open **Studio → Go Live (OBS / Web)**:

### Option A — OBS Studio (Recommended for Pro Streams)
1. In OBS → **Settings → Stream**, choose **Custom**:
   - **Server:** `rtmp://127.0.0.1:19350/live`
   - **Stream Key:** Copy the key shown in LocalPeer Studio.
2. *(Optional)* Enter a secondary RTMP URL (e.g., Twitch/YouTube/Kick) for **single-encode `tee` simulcasting**—zero extra GPU load!
3. Click **Start Broadcast** in LocalPeer, then **Start Streaming** in OBS. LocalPeer packages rolling 2-second CMAF/fMP4 P2P segments and streams them to viewers.

### Option B — Browser Go-Live (Zero OBS Setup) & Continuous MSE/SSE Playback (`v0.9.0+`)
- Click **Broadcast Screen** or **Broadcast Webcam** to stream directly from the LocalPeer tab — choose **Low Latency (1s chunks)** or **Standard (2s chunks)** in the chunk selector (`#live-chunk-ms`).
- Viewers stream continuously with **MSE (`MediaSource` + `SourceBuffer`) + real-time SSE push (`/api/live/events/{creator}/{slug}`)**, automatic live-edge catch-up, and seamless chunked fallback.
- **Zero-Install Live Watch (`--public-web`):** When running `localpeerd start --public-web <bind>`, active streams automatically appear in a **`● LIVE NOW`** banner on `/` and play in any browser/phone at **`/live/<slug>`** with zero app install required.

### Live Chat, 0%-Cut SuperChats & OBS Overlay
- Viewers send signed live chat messages (`Enter` to send), while creators can **Pin** or **Hide** messages inline.
- **0%-Cut Ko-fi & Stripe Donation Webhooks:**
  - Configure your secret webhook token in **Studio → Go Live → Donation Webhooks** (`POST /api/webhooks/kofi` or `/api/webhooks/stripe`; invalid tokens are rejected with `401`).
  - Verified donations trigger color-coded **SuperChat tiers** (`cyan` / `emerald` / `amber`) inside live chat and emit Ed25519 creator-countersigned alerts to your **OBS Browser Source Overlay** (`http://127.0.0.1:<gateway_port>/obs-overlay`).
- **Automatic Disk-Backed VOD Replay:** The instant you click **End Broadcast**, LocalPeer streams all ordered 2-second segments straight on disk (near-zero RAM even for 6-hour 4K streams!) into a permanent BLAKE3 VOD replay on your channel.

---

## 8. 0%-Cut Monetization: Multi-Sponsor Campaigns, Local-LLM Media Kit & Memberships

**Earn From Video #1 & Subscriber #1 (Zero Gatekeepers):** YouTube requires **500–1,000 subscribers and 3,000–4,000 watch hours** before letting you monetize (and Twitch requires Affiliate thresholds before taking 50%). On **LocalPeer, there are ZERO subscriber minimums and ZERO watch-hour gates**—you can stack **multiple sponsors, ad agencies, affiliate links, paid memberships, digital downloads, and direct tips on Day 1** right alongside YouTube and Twitch, while keeping **100% (0% platform cut)**.

Open **Studio → 5. Earn**:

### Beginner Quick-Start (Never Monetized Before? Start With Any of These 3 Examples)
Inside **Studio → 5. Earn**, click any of the **1-Click Real-World Example** buttons to pre-fill the form and preview what viewers see:
1. **Affiliate Link (Best Starting Point — 0 Subs Needed):** Sign up free for an affiliate program for gear or software you already use (Amazon Associates, B&H, web hosting, dev tools). Paste your referral link + discount code—every time a viewer buys through your link, that company pays you a 5%–30% commission.
2. **Direct Brand Sponsor or Ad Agency (Highest Income — Stack Multiple!):** Brands or sponsor agencies pay you a flat fee (e.g., \$200–\$1,000+/month) to place their banner and promo code under your videos. Run Brand A on `#homelab` videos and Brand B on `#gaming` videos simultaneously.
3. **Promote Your Own Tip Jar / Merch / Course (No Brand Needed!):** Link your own Ko-fi page, digital asset pack, or merch store right under every video in your catalog—100% yours.

### 1. Multi-Sponsor Campaigns (Run Multiple Brands & Agencies Simultaneously)
- **Zero Video Re-Encoding:** Swap expired sponsor offers across 500 evergreen back-catalog videos in 1 second—without re-uploading or re-rendering a single MP4.
- **Run Multiple Sponsors at Once:** Create separate signed `SponsorSlotManifest` campaigns for different direct brands, sponsorship agencies, or affiliate partners:
  - **Entire Back Catalog (`All Videos`):** Great for a channel-wide headline sponsor or your own merch/membership fallback.
  - **By `#Topic` Tag (e.g., `#homelab`, `#rust`, `#gaming`):** Assign different brands to different niches inside the same channel automatically.
  - **Specific Videos:** Pick exact video slugs for premium placements.
- **Automatic Scheduling & Instant End:** Choose 7, 30, 90, or 365 days—or click **Edit** / **End** anytime to cryptographically expire a campaign across the entire P2P swarm immediately.
- **No Spyware Ad Pixels:** Viewers see clean, transparent, creator-signed sponsor cards with a 1-click **Copy** button for your promo code—zero third-party ad-tracker scripts and zero ad-blocker loss.

### 2. Clicks, Conversions & Your Local-LLM Media Kit (Two-Sided Attribution)
How do brands verify clicks and conversions without spying on your viewers?
- **Side 1 — Brand / Ad Company Owns Click & Conversion Truth (100% Fraud-Proof):**
  - Keep **Auto-add UTM tracking link** checked when creating a campaign (`?utm_source=localpeer&utm_medium=creator&utm_campaign=...`) and include the sponsor's **Unique Promo Code**.
  - The sponsor's own analytics and checkout server (GA4, Plausible, Shopify, Impact, PartnerStack, etc.) verifies real clicks and sales directly—making LocalPeer **100% click-fraud-proof** while preserving **100% viewer privacy**.
- **Side 2 — Your Local LLM Owns Pricing, Pitching & ROI Reports (100% Private on Your GPU):**
  - In **Studio → 5. Earn**, click **Copy Brand Media Kit (Markdown)** or **Copy Local-LLM Pitch & Pricing Prompt** (or connect Ollama / Claude / Cursor directly to `localpeerd`'s 10 MCP tools).
  - Your local LLM reads your `#topic` inventory and catalog analytics to calculate niche CPM packages, match back-catalog videos to sponsors, and analyze end-of-month brand conversion CSVs without leaking a single dollar of revenue data to cloud AI.

### 3. 0%-Cut Encrypted Memberships (`LPENC1` Chunked `XChaCha20-Poly1305`)
- Keep **100%** instead of losing 12%–30% to Patreon, YouTube Memberships, or Apple's in-app cut:
  1. When uploading a supporter-only video or asset drop (or private company training video), select a **Member Tier**. LocalPeer stream-encrypts the file locally using the **`LPENC1` 256 KiB chunked `XChaCha20-Poly1305`** container before hashing.
  2. In **Studio → 5. Earn**, enter a paying supporter's (or employee's) 64-hex `ChannelId`, tier name, and duration, then click **Issue Membership Pass**.
  3. Send them the generated X25519-sealed `LP_PASS1...` token—only their Ed25519 identity can unseal and stream multi-GB 4K content in **O(1) RAM** with instant HTTP `206` timeline seeking!

### 4. Direct Tips & 0%-Cut Live SuperChats
- Connect Stripe, Ko-fi, PayPal, Buy Me a Coffee, Bitcoin Lightning (`BOLT 12`), or Monero links in **Studio → 6. Customization** (and preview them directly inside **Studio → 5. Earn**). Live Ko-fi/Stripe webhooks also trigger cryptographically signed OBS SuperChat alerts at **0% platform cut**.

---

## 9. 100% On-Device AI & MCP Agent Automation

- **Local Whisper `.vtt` Captions:** Drop a GGML Whisper model (e.g., `ggml-base.en.bin`) into `<data_dir>/models/` to generate accurate `.vtt` subtitles and clickable auto-chapters 100% offline.
- **Full-Transcript Instant Search (`tantivy`):** Every caption file is indexed locally so viewers can search inside spoken dialogue across your entire library with zero cloud API calls.
- **Advisory Local Spam Shield:** Client-side heuristic labeling that *never* bans accounts globally and *never* filters channels you directly subscribed to.
- **10 Built-In MCP Tools (`localpeerd`):** Connect Claude, Antigravity, Cursor, or local AI agents to `localpeerd` over MCP stdio to inspect node status, vault stats, analytics, live status, publish posts, set upload bandwidth caps (`localpeer_set_upload_limit`), or swap sponsor slots automatically.

---

## 10. 24/7 Seedboxes, Zero-Install Web Links & Scaling

### Step-by-Step: Let Anyone Watch Without Installing an App (`v0.7.4+`)
Cold viewers clicking a link on X, Discord, Reddit, or iMessage can watch instantly in **Chrome, Safari, iPhone, or Android** — while keeping LocalPeer as a 100% zero-central-server platform! Pick **either** creator-owned path below (takes ~2 minutes):

#### Path A — \$0/mo Static Website + Optional Free Cloudflare R2 *(Easiest for Most Creators)*
1. *(Optional, for large 4K files)* Open **Studio → 6. Customization → 24/7 Free Auto-Mirror**, enter your own free-tier **Cloudflare R2** bucket (10 GB free, \$0 egress forever) or Blossom URL, save, and click **Sync Entire Catalog Now**.
2. In **Studio → 6. Customization → 1-Click Static Channel Website Export**, enter your website URL (e.g. `https://alice.github.io/videos` or `https://videos.yourdomain.com`) and click **Download Ready-to-Host .zip**.
3. Deploy the extracted folder to free **GitHub Pages** or **Cloudflare Pages** (drag-and-drop).
4. In **Studio → 6. Customization → Zero-Install Web Links**, paste that exact `https://...` URL and click **Save Default Web Link**.
5. Done! Clicking **Share** on any *public* video now copies `{your-url}/watch/<slug>.html` — with instant HTML5 playback, rich X/Discord/iMessage preview cards, RSS/ActivityPub discovery, and a 1-click *Open in LocalPeer P2P* upgrade button. *(Members-only encrypted videos always stay on private `#watch/...` P2P links.)*

#### Path B — 24/7 Home Seedbox / Umbrel / CasaOS / Tunnel (`--public-web`)
1. Run `localpeerd` with `--public-web` and your canonical public HTTPS URL:
   ```bash
   localpeerd --vault ./seedbox start --pin-budget-gb 100 \
     --mirror <YOUR_64_HEX_CHANNEL_ID> \
     --public-web 0.0.0.0:4780 \
     --public-base-url https://videos.yourdomain.com
   ```
2. Expose port `4780` safely over HTTPS using **Cloudflare Tunnel**, **Tailscale Funnel**, **Caddy**, or **Nginx**.
3. Paste `https://videos.yourdomain.com` into **Studio → 6. Customization → Zero-Install Web Links** and click **Save Default Web Link**.
4. Both `/watch/<slug>` and `/watch/<slug>.html` work identically on `--public-web` portals, so share links stay interchangeable with Path A!

> **Creator Responsibility Note:** Because LocalPeer runs zero central servers, you host your own public website or R2 bucket under your hosting provider's Terms and local laws. Only publish content you own or have rights to distribute.

### Step-by-Step: Remote-Controlling Your 24/7 Seedbox Over `irpc 1.0` (`v0.8.0+`)
Control your always-on Mini PC, NAS, Raspberry Pi, or VPS seedbox directly from your desktop Studio or terminal over encrypted QUIC (`localpeer/rpc/1`) — **zero SSH tunnels, zero web admin passwords, and never copying your root `LP1-...` key onto the server**:

1. **Authorize your Studio PC on the seedbox (one-time, least-privilege `seedbox` role):**
   ```bash
   localpeerd --vault ./seedbox device-sync authorize \
     --device-key <YOUR_WORKSTATION_64_HEX_CHANNEL_ID> \
     --name "My Studio PC" \
     --role seedbox
   ```
   *(Security note: `viewer` sub-keys are intentionally blocked from remote seedbox RPCs so a paired phone/tablet cannot change your budgets or upload caps.)*
2. **Manage from Desktop Studio (no terminal required):**
   - Open **Studio → 6. Customization → Pair & Sync to Your 24/7 Headless Seedbox**.
   - Paste your seedbox's 64-hex `ChannelId` (or JSON Peer Ticket) and click **Inspect Live Status (`irpc`)**.
   - Adjust the remote **Auto-Pin Budget (GiB)**, **Auto-Pin** toggle, and **Upload Cap (Mbps)**, click **Apply Remote Settings**, trigger **Mirror on Seedbox**, or click **Refresh Remote Disputes** to review your seedbox's P2P dispute inbox.
3. **Or manage headlessly from the CLI:**
   ```bash
   localpeerd remote --peer <SEEDBOX_ID_OR_TICKET> status
   localpeerd remote --peer <SEEDBOX_ID_OR_TICKET> set-budget --budget-gb 100
   localpeerd remote --peer <SEEDBOX_ID_OR_TICKET> set-upload-limit --mbps 15
   localpeerd remote --peer <SEEDBOX_ID_OR_TICKET> mirror --channel <CREATOR_ID>
   localpeerd remote --peer <SEEDBOX_ID_OR_TICKET> disputes
   ```
4. **Revoke instantly anytime:** If a workstation is lost or retired, run:
   ```bash
   localpeerd --vault ./seedbox device-sync revoke --device-key <WORKSTATION_CHANNEL_ID>
   ```
   Revocation cuts off even an already-open QUIC session before the very next command executes.

### 24/7 Always-On Seedbox (`localpeerd`)
Keep your channel online 24/7 from a 5W Apple Mac Mini, Intel N100/N150 Mini PC, NAS, Raspberry Pi, or \$5/mo VPS:
```bash
# Direct CLI (with optional 15 Mbps home-ISP upload cap)
localpeerd --vault ./seedbox start --pin-budget-gb 100 --max-upload-mbps 15 --mirror <YOUR_64_HEX_CHANNEL_ID>

# Docker Compose
MIRROR_CHANNEL=<YOUR_64_HEX_CHANNEL_ID> PIN_BUDGET_GB=100 MAX_UPLOAD_MBPS=15 docker compose up -d
```
- **1-Click Home Server Stores:** See [`deploy/umbrel/localpeer/`](../deploy/umbrel/localpeer/), [`deploy/casaos/localpeer/`](../deploy/casaos/localpeer/), and [docs/HARDWARE_GUIDE.md](./HARDWARE_GUIDE.md).

### Custom Self-Hosted `iroh-relay` & Passive Blossom/R2 Mirrors
Open **Studio → 6. Customization → Network Scale**:
- **Privacy Mode (`--relay-only` — Hide Home IP):** Toggle **Privacy Mode: Hide Home IP (Relay-Only)** (or launch with `--relay-only`) to disable direct UDP hole-punching and LAN mDNS, routing all end-to-end encrypted QUIC traffic strictly through your default or self-hosted `iroh-relay`.
- **Custom `iroh-relay`:** Deploy your own stateless TLS relay in 1 command using [`deploy/iroh-relay/docker-compose.yml`](../deploy/iroh-relay/docker-compose.yml) (`RELAY_DOMAIN=relay.yourdomain.com docker compose up -d`), then enter `https://relay.yourdomain.com` in **Relay Mode → Custom** (or launch with `--relay-url https://relay.yourdomain.com`).
- **24/7 Free Auto-Mirror (Cloudflare R2 / S3 / Blossom):** Enter your own free-tier **Cloudflare R2** bucket (10 GB free, \$0 egress forever), S3/MinIO, or Blossom PUT endpoint in **24/7 Free Auto-Mirror** and click **Save Auto-Mirror Settings** + **Sync Entire Catalog Now** (or run `localpeerd mirror-sync` headlessly). New public uploads mirror automatically keyed by BLAKE3 hash (`/{blake3_hex}`), keeping your channel online 24/7 as a BLAKE3-verified P2P fallback and powering instant Chrome/Safari/iPhone playback on your own **Static Channel Website** (`export-site`). *(The project's static `ricafort.github.io/LocalPeer` launcher stays strictly a local `127.0.0.1` app handoff page.)*
- **Instant Browser Playback & Mobile PWA (`localpeerd --public-web` + Static Site Export):** Run `localpeerd start --public-web 0.0.0.0:4780` on a seedbox/NAS/VPS (or click **Export Static Channel Website (.zip)** / `localpeerd export-site` for \$0 GitHub/Cloudflare Pages hosting) to serve Google-searchable `/watch/<slug>.html` pages, OpenGraph X/Discord preview cards, `/rss.xml`, `sitemap.xml`, and an installable Mobile PWA (`Add to Home Screen`).
- **Sharded `#topic` Discovery:** Join focused interest rooms (`#local-ai`, `#hardware`, `#rust`, `#gamedev`) directly from the **Network Scale** panel.

---

## 11. How P2P Availability Works & Real-World Scenarios

Because LocalPeer has **zero central video servers**, at least **one** copy of your video's BLAKE3 blobs needs to be reachable when a new viewer clicks Watch. Here is how that works in 4 real-world setups—including how your videos stay online **even when your own PC is shut down**:

| Scenario / Persona | How Your Channel Stays Online | Monthly Cost | Key Setup Tip |
| :--- | :--- | :---: | :--- |
| **1. Casual Creator on a Laptop / Desktop** | Keep LocalPeer seeding in your Windows System Tray while your PC is awake, and let subscribed fans co-seed automatically via Auto-Pinning. | **\$0 / mo** | Enable **Start LocalPeer automatically in System Tray** in Studio → 6. Customization. Once even 2–5 fans pin your videos, playback keeps working when your laptop sleeps! |
| **2. Pro Creator / Official Demo Channel (`@localpeerdemos`)** | Run a 5W Mac Mini / N100 Mini PC / NAS / \$5 VPS running `localpeerd --mirror <CHANNEL_ID>` **AND/OR** attach a free-tier **Cloudflare R2** passive `blossom_mirrors` URL (`/{blake3_hex}`). | **\$0 – \$5 / mo** | **Zero-downtime trick:** Upload blobs named by their 64-hex BLAKE3 hash to a free R2 bucket (10 GB free, \$0 egress) and paste the URL in **Network Scale → Passive Blossom Mirrors**. Even if your home PC is off at 3 AM, viewers stream BLAKE3-verified bytes and immediately re-seed them into P2P! |
| **3. Viral Video Spike (500 – 10,000+ Viewers)** | Multi-peer Bao chunk swarming pulls 512 KiB progressive windows over pooled QUIC connections from **co-seeding fans & seedboxes first** (offloading your home upload line), failing over to passive R2/Blossom mirrors if saturated. | **\$0 – \$20 / mo** | Deploy a stateless TLS `iroh-relay` (`deploy/iroh-relay/docker-compose.yml`) if many viewers sit behind strict CGNAT/corporate firewalls. |
| **4. Company / University On-Prem Training Vault** | Run `localpeerd` on an office Linux server, Kubernetes cluster, or NAS (`--private-channel`), issue `XChaCha20` team passes, and verify **`✓ Verified @company.com`**. | **\$0 SaaS fees** | Employees on the office LAN automatically co-seed an all-hands recording over local gigabit Ethernet — zero internet WAN bottleneck and zero cloud AI leaks! |

### Quick Rule of Thumb for Viewers & Creators
* **To watch native `#watch/...` P2P links:** Viewers install LocalPeer once. Clicking any `https://ricafort.github.io/LocalPeer/#watch/<creator>/<blake3>` link detects their running LocalPeer node automatically and starts streaming in 1 click.
* **No private key on 24/7 seedboxes:** When running `localpeerd --mirror <YOUR_CHANNEL_ID>` on a home NAS or cheap VPS, you **never** copy your private `LP1-...` key onto that server — it acts strictly as a read-only high-speed co-seeder!

---

## 12. Trust, Safety, Anti-Scam & Protecting Your Family, Friends & Colleagues

> **Dedicated Guides:** [Viewer, Creator & Family Safety Guide](./SAFETY_GUIDE.md) · [Legal Compliance & Illegal Content Prevention](./LEGAL_COMPLIANCE_AND_SAFETY.md) · [FAQ](./FAQ.md#5-trust-safety-anti-scam--stopping-bad-actors)

Because LocalPeer is **100% zero-server open-source software** with no central ban server, safety is enforced through **on-device shields, cryptography, and 1-click viewer controls** you own completely.

### Quick Decision Guide: How & When to Use Each Safety Control (`v0.7.2+`)

| Situation | Which Feature to Use | Where to Find It | What Happens Immediately |
| :--- | :--- | :--- | :--- |
| **Everyday browsing (default)** | **Trusted Only ✓** + **0-Trust Click-to-Preview** | Top of **Discover** (`Trusted Only ✓` pill, ON by default) | Shows only your own videos, subscriptions, **`✓ Verified @domain`** channels, 2-hop Web-of-Trust peers, and LAN peers. Unverified strangers' thumbnails **never** auto-download onto your disk until you explicitly click to preview. |
| **Exploring brand-new unverified creators** | Toggle **All Public (Unverified)** | Click `Trusted Only ✓` pill in **Discover** | Temporarily includes unverified global-gossip/DHT channels while keeping 0-trust thumbnails gated behind click-to-preview and keeping live-mesh auto-reseeding blocked for strangers. |
| **Misleading title / fake cover (e.g. adult video titled `"gts6"`)** | **On-Device Visual Frame Guard (`v0.7.3+`)** | Automatic on **Watch Page** (Safe Mode ON, unsubscribed channels) + **Studio Publish** + `localpeerd safety scan-visual` | Inspects `64×64` decoded keyframes 100% locally on your device. If explicit frames appear after a clean intro on an unsubscribed channel, LocalPeer **auto-pauses & blurs** playback behind **Reveal & Continue** / **Block, Purge & Report**. Direct subscriptions are **never** interrupted. |
| **Annoying spam, clickbait, or unlabeled adult content** | **Mute Channel** or **Safe Mode Blur** | **Watch Page** / **Studio → 6. Customization → Zero-Server Safety Suite** | Hides the channel locally on your device or blurs unlabeled NSFW/scam content from unknown channels (never affects channels you explicitly subscribed to). |
| **Serious illegal content (CSAM, extreme violence, terrorism)** | **1-Click "Block, Purge & Report"** | **Watch Page → `Report Illegal`** button (or `localpeerd safety block-and-report` CLI / MCP) | **1)** Permanently refuses the `BLAKE3` hash, multi-frame visual `dHash`, and `ChannelId` locally (blocking QUIC, HTTP `451`, and Auto-Pin).<br>**2)** Physically wipes cached bytes from `FsStore`, SQLite, and `tantivy` within `<= 2s`.<br>**3)** Optionally signs a **BadBits double-hashed (`--opaque`)** Web-of-Trust warning.<br>**4)** Generates a **metadata-only** forensic receipt (**zero media bytes sent to developers**) with 1-click links to **Australia eSafety**, **AFP ACCCE**, **US NCMEC**, **UK IWF**, and **INHOPE**. |
| **Shared living-room PC or kids' device** | **Family / Kids PIN Mode** | **Studio → 6. Customization → Zero-Server Safety Suite** | Locks Discover & Watch strictly to your parent-allowlisted `ChannelId`s, hides comments & external links, and disables global search behind a salted 65,536-round `BLAKE3` PIN. |
| **Community steward sharing an illegal-content blocklist** | **BadBits Opaque Refusal List (`--opaque`)** | CLI: `localpeerd safety sign-label-list --opaque ...` | Double-hashes every refused `BlobHash`, `ChannelId`, and visual `dHash` (`BLAKE3("localpeer:badbits:*:v1:" || raw)`) so subscribers block illegal media without the list ever exposing raw illegal hashes. |

### Step-by-Step: Using the 1-Click "Block, Purge & Report Illegal Content" Flow
1. **In the Desktop App:** On any video's Watch Page, click **`Report Illegal`**, choose a category (e.g., `CSAM / Child Exploitation`, `Violent Extremism / Terrorism`, `Non-Consensual / Illegal`), optionally check **Generate Signed Opaque BadBits Refusal List**, and click **Block, Physically Purge Disk & Generate Receipt**.
2. **Copy the Metadata-Only Receipt:** Click **Copy Metadata Receipt (JSON)** — it contains only the cryptographic `ChannelId`, `BlobHash`, visual `dHash`, and timestamp (**never** video frames or media files).
3. **Submit to Statutory Authorities:** Click the direct link for your region (**eSafety Commissioner**, **AFP ACCCE**, **NCMEC CyberTipline**, **UK IWF**, or **INHOPE**).
4. **Headless Seedbox / CLI / AI Agent Equivalent:**
   ```bash
   # Refuse, physically purge disk, and print metadata-only authority receipt + BadBits opaque list
   localpeerd --vault ./seedbox safety block-and-report \
     --blob <64_HEX_BLOB_HASH> \
     --channel <64_HEX_CHANNEL_ID> \
     --reason "Suspected illegal content" \
     --emit-opaque-list
   ```
   *(AI/automation agents connected via MCP can invoke `localpeer_safety_block_and_report` with the same parameters.)*

### Always-On Background Protections (Zero Setup Needed)
- **Zero Unsolicited Private DMs & Zero User Profiling:** No global stranger inbox and zero age/location/friend graphs stored on any server.
- **3-Layer Anti-Impersonation & Multi-Frame Visual `dHash`:** Cryptographic `@handle#TAG`, free **`✓ Verified @domain`**, **`⚠ Unverified Lookalike`** banners, and 128-bit 2D multi-frame visual `dHash` matching (catching re-encodes and spliced-intro evasion across up to 8 frames).
- **Safe Auto-Pinning & *Christchurch Call* Live-Mesh Gate:** Your PC **never** auto-pins random strangers' VODs or live-stream segments—only channels you explicitly subscribed to.
- **Class 1A Search Deterrence:** Searching for explicit CSAM terms is blocked locally on-device with immediate helpline & reporting signposts (*Stop It Now!* and *eSafety*).

---

## 13. Troubleshooting & Quick FAQ

- **Port `4780` is already in use:** LocalPeer automatically chooses the next free port (`4780..=4795`), or pass `--port 4785` explicitly (great for running two channels side by side!).
- **Browser shows "No videos found yet":** Click **+ Create** to publish your first video, subscribe to **`@localpeerdemos`**, or paste any online peer's 64-hex `ChannelId` / Peer Ticket in the search bar.
- **Can I run two channels on the same PC (e.g., personal + `@localpeerdemos`)?** Yes! Launch the second instance with a separate `--data-dir`, `--handle`, and `--port`:
  ```powershell
  .\LocalPeer.exe --data-dir C:\LocalPeerDemos --handle localpeerdemos --port 4785
  ```
- **Are my identity and memberships tied to one device? Do subscriptions sync across devices?**
  - **Identity & Encrypted Passes:** Never locked to hardware! Restoring your `LP1-...` Recovery Key on a second PC gives you the exact same `ChannelId`, so your `LP_PASS1...` encrypted memberships unlock on every device.
  - **Subscriptions, Playlists & Watch History (`v0.5.2+` Zero-Server Encrypted Multi-Device Sync):** Open **Studio → 6. Customization → Multi-Device Sync** to move or sync your library with zero central servers:
    - **1-Click Encrypted `.lpsync` Bundle (`XChaCha20-Poly1305`):** Export and import subscriptions, playlists, watch-later, watch history, supporter passes, and safety settings encrypted under your passphrase.
    - **60-Second Ephemeral P2P Pairing (`LPPAIR1-...`):** Pair a second device directly over `iroh 1.5` with a matching 4-digit visual verification code.
    - **Revocable Viewer Sub-Keys:** Keep your root `LP1-...` creator key strictly on your main workstation while authorizing secondary devices individually (revoke anytime in 1 click!).
- **Does LocalPeer work behind strict corporate firewalls?** Yes — ~85–90% of connections punch directly over UDP/QUIC, and strict NATs automatically fail over to `iroh-relay` (or your company's own self-hosted `iroh-relay` inside your VPC/LAN).
- **A remote peer's video buffers briefly or shows `↻ Retry Stream`:** Cross-internet streams start immediately over `iroh-relay` and automatically upgrade to faster direct UDP over the reused QUIC connection. If a creator's laptop goes offline (with no co-seeders or Blossom mirror configured), the player shows an error banner with **↻ Retry Stream** once the peer comes back online.
- **Need help or found a bug?** Open an issue at https://github.com/ricafort/LocalPeer/issues.
