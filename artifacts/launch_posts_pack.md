# LocalPeer — Stage 1 Free Launch Posts Pack & Organic Distribution Calendar

> **Purpose:** Ready-to-paste, anti-spam, community-native posts to launch LocalPeer (`v0.4.2` + `v0.5.0` scale upgrades) across every high-ROI free channel — turning your real YouTube ban into an authentic builder story without spending \$1 on paid ads.
>
> **Links to Include Where Appropriate:**
> - GitHub Repo: `https://github.com/ricafort/LocalPeer`
> - Landing Page: `https://ricafort.github.io/LocalPeer`
> - Latest Release (`v0.4.2`): `https://github.com/ricafort/LocalPeer/releases/tag/v0.4.2`
> - 90-Second Video Clip: [`artifacts/LocalPeer_Pitch_Trailer_90s.mp4`](./LocalPeer_Pitch_Trailer_90s.mp4)

---

## 0. Crowdfunding Verdict (Why Skip GoFundMe / Kickstarter Right Now)

- **Skip GoFundMe:** Associated with personal/charity fundraising; lowers trust with technical developers, self-hosters, and corporate IT buyers.
- **Skip Kickstarter / Indiegogo for software:** Takes ~8–10% fees and brings little cold traffic unless you already supply ~30% of the goal in 48 hours. *(Save Kickstarter ONLY if you later launch a physical plug-and-play "LocalPeer Mini PC Seedbox" hardware bundle.)*
- **Use Instead (0%–5% Fees + Highest Trust):**
  1. **GitHub Sponsors (0% platform fee)** — already wired via `.github/FUNDING.yml`.
  2. **0%-Equity Open-Source Grants (`NLnet / NGI Zero`, `Sovereign Tech Fund`, `Protocol Labs`)** — apply right after your Day 1–7 public launch traction.
  3. **Live Managed Vault / Enterprise Pilot Waitlist** — already live on `ricafort.github.io/LocalPeer`.

---

## 1. Anti-Spam 14-Day Free Launch Calendar

> **Golden Rule:** Never blast 10 subreddits in one hour (AutoMod/mods ban cross-posting spammers). Space posts out, tailor every post to that specific community, and reply thoughtfully to every comment.

| Day | Channel | Asset to Attach |
| :---: | :--- | :--- |
| **Day 1** | `iroh` (`n0`) Discord `#showcase` + Rust Discord | GitHub link + stack summary |
| **Day 2** | Hacker News (`Show HN`) *(best time: Tue–Thu 13:00–15:00 UTC)* | Direct link to GitHub repo + top-level founder comment |
| **Day 3** | X (Twitter) + Bluesky + Mastodon | 4-post thread + `LocalPeer_Pitch_Trailer_90s.mp4` (or 60s live screen capture) |
| **Day 5** | Reddit `r/selfhosted` | Screenshot of Studio / 24/7 Docker + Umbrel/CasaOS angle |
| **Day 7** | Reddit `r/rust` | Technical deep-dive on 8-crate `iroh 1.5` architecture |
| **Day 9** | Reddit `r/LocalLLaMA` | Local Whisper captions + `tantivy` search + local GPU AV1 + 9 MCP tools |
| **Day 11** | Reddit `r/degoogle` & `r/PartneredYoutube` *(check sub rules first)* | Authentic YouTube ban story + "Parallel Channel Insurance" |
| **Day 12** | Targeted Facebook Groups *(Homelab/NAS + Indie Creators)* | Honest feedback ask + 60s clip |
| **Day 13** | Email 10–15 Homelab / Mini PC / Privacy YouTubers | 4-sentence email + 90s clip *(gets LocalPeer onto YouTube organically!)* |
| **Day 14** | Permanent SEO Listings (`AlternativeTo.net`, `awesome-selfhosted`, `awesome-rust`, `Dev.to`) | Concise directory blurb + technical write-up |

---

## 2. Ready-to-Paste Posts (Tailored Per Platform)

### 2.1 `iroh` (`n0`) Discord `#showcase`

> Hey everyone! Sharing **LocalPeer** — a 100% open-source (`MIT OR Apache-2.0`), zero-server P2P video platform, local-GPU Creator Studio, live streaming room, and 24/7 headless seedbox built in pure Rust on **`iroh 1.5` + `iroh-blobs 0.105` + `iroh-gossip 0.103` + `irpc 1.0` + `pkarr 9.0`**.
>
> - **Repo:** https://github.com/ricafort/LocalPeer
> - **Landing Page:** https://ricafort.github.io/LocalPeer
> - **Latest Release (`v0.4.2`):** https://github.com/ricafort/LocalPeer/releases/tag/v0.4.2
>
> **What's already working & tested offline (36/36 workspace tests):**
> - Progressive 4K playback & instant scrubbing over a loopback HTTP `206` Bao range gateway with **multi-peer co-seeder failover** + **BLAKE3-verified passive Blossom/R2 HTTP fallback** (`crates/localpeer-node/src/gateway.rs`)
> - **Sharded `#topic` `iroh-gossip` discovery** + 7-day rotating BEP-44 Mainline DHT slots + LAN mDNS
> - **Custom self-hosted `iroh-relay` settings** in Studio UI + 1-click `deploy/iroh-relay/docker-compose.yml` so heavy communities never overload n0's free public relays
> - 2-second CMAF P2P live streaming with disk-backed VOD archiving, signed live chat, secret-verified Ko-fi/Stripe SuperChat webhooks & OBS overlay
> - Local GPU AV1/HEVC encode, offline Whisper `.vtt` + `tantivy` search, and 9 built-in MCP tools in `localpeerd`
>
> Two quick questions for the `iroh` team as we head toward `v0.5.0`:
> 1. Any recommended sizing/tuning tips for self-hosted `iroh-relay` nodes carrying media-heavy workloads?
> 2. We kept live streaming behind a `LiveTransport` trait specifically to plug in **`iroh-live` (MoQ)** — any canonical `iroh-live` multi-viewer fan-out example you recommend following?
>
> Feedback, code reviews, and Rust/P2P contributors are super welcome!

---

### 2.2 Hacker News (`Show HN`)

**Title:**
`Show HN: LocalPeer – Zero-server P2P video, live streaming, and studio in Rust (iroh 1.5)`

**URL:**
`https://github.com/ricafort/LocalPeer`

**Top-Level Founder Comment (Post Immediately After Submitting):**
> Hi HN! I built LocalPeer after my own YouTube channel was banned overnight—and I realized two painful truths: Google Takeout locks your videos the instant you're terminated, and traditional video alternatives either burn \$30k–\$50k/mo on CDN bills or attach crypto tokens mainstream creators hate.
>
> So instead of asking creators to quit YouTube, LocalPeer is positioned as **zero-cost "Parallel Channel Insurance"** (and an on-prem, zero-SaaS video vault for companies under `MIT OR Apache-2.0`).
>
> **Architecture highlights (8-crate Rust workspace, MSRV 1.91+):**
> - **Transport:** Built on `iroh 1.5` (direct QUIC NAT hole-punching), `iroh-blobs 0.105` (BLAKE3/Bao verified chunks), `iroh-gossip 0.103`, `irpc 1.0`, and `pkarr 9.0` (Mainline DHT).
> - **Instant 4K seeking without full downloads:** A loopback `127.0.0.1` HTTP `206 Partial Content` gateway lazily fetches bounded 2 MiB Bao chunk windows on demand, fails over across co-seeding fans/seedboxes, and supports optional creator-owned passive Blossom/Cloudflare R2 HTTP mirrors verified chunk-by-chunk with BLAKE3.
> - **Scale hygiene:** Discovery shards by `#topic` gossip rooms and 7-day rotating BEP-44 DHT slots; users/companies can point to their own self-hosted `iroh-relay` (`deploy/iroh-relay/docker-compose.yml`).
> - **Zero cloud transcoding / zero cloud AI:** Probes local GPU encoders (`av1_nvenc` / `av1_amf` / `av1_qsv` / VideoToolbox), runs on-device Whisper `.vtt` captions + `tantivy` transcript search, and exposes 9 MCP tools from the headless `localpeerd` daemon.
> - **Zero central bans, zero crypto required:** Permanent Ed25519 channel identity (`@handle#tag` + optional `✓ Verified @domain` via `.well-known/localpeer.json` or DNS TXT), client-side advisory filters, and micro-PoW for unknown commenters.
>
> Everything compiles and passes 36/36 offline tests (including a 3-node swarm failover test and offline `mock-youtube` bridge tests—zero live Google API calls in code or tests). Currently shipping Windows x64 (`v0.4.2`) with macOS/Linux/multi-arch Docker builds coming next in `v0.5.0`.
>
> Would love brutally honest architectural critique from HN—especially on P2P swarming, relay sizing, and UX friction!

---

### 2.3 Reddit — `r/selfhosted` & `r/homelab`

**Title:**
`I built LocalPeer: a zero-server, MIT-licensed Rust P2P video platform & 24/7 home seedbox (with Umbrel/CasaOS/Docker manifests)`

**Body:**
> Hey `r/selfhosted`! After losing a YouTube channel to an automated ban (and finding out too late that Google Takeout locks your archive once banned), I built **LocalPeer** — a 100% open-source (`MIT OR Apache-2.0`), zero-server P2P video, live streaming, and creator archival app written in Rust on `iroh 1.5`.
>
> **Why homelabbers / self-hosters might like it:**
> - **No central server or complex NGINX/Postgres stack:** Runs as a single Rust binary (`LocalPeer` desktop or headless `localpeerd` daemon) using SQLite + `iroh-blobs` + direct QUIC hole-punching (no manual port forwarding needed on most NATs).
> - **Built for 24/7 Mini PCs / NAS / Mac Minis:** Idle RAM stays tiny, all encoding happens on local hardware GPU (NVENC / AMF / QSV / VideoToolbox), and live VOD archiving streams straight to disk.
> - **1-Click Home Server Manifests:** Includes Docker Compose + staged **Umbrel** (`deploy/umbrel/localpeer`), **CasaOS / ZimaOS** (`deploy/casaos/localpeer`), and even a 1-click self-hosted **`iroh-relay`** (`deploy/iroh-relay/docker-compose.yml`) if you want your own private relay!
> - **100% Offline AI & Privacy:** Local Whisper `.vtt` captions + `tantivy` full-transcript search + `XChaCha20-Poly1305` encrypted private video passes (great for family archives or internal company training without Vimeo/Wistia bills).
> - **Zero crypto / zero tokens / MIT OR Apache-2.0.**
>
> Repo: https://github.com/ricafort/LocalPeer
> Site: https://ricafort.github.io/LocalPeer
>
> Right now Windows x64 (`v0.4.2`) has a portable zip + 1-click installer, and Linux/macOS/multi-arch GHCR Docker builds are top of my `v0.5.0` list. Would love feedback from the self-hosted community on our Docker/Umbrel/CasaOS setup and what would make you actually run this on your home server!

---

### 2.4 Reddit — `r/rust`

**Title:**
`LocalPeer: An 8-crate zero-server P2P video & live streaming platform built on iroh 1.5, iroh-blobs 0.105, iroh-gossip 0.103, and irpc 1.0`

**Body:**
> Sharing a Rust project I've been building: **LocalPeer** (`MIT OR Apache-2.0`) — a zero-server P2P video platform, local-GPU Creator Studio, live streaming room, and 24/7 seedbox daemon (`localpeerd`).
>
> **Repo:** https://github.com/ricafort/LocalPeer
>
> **Crate layout (strict downward dependency graph, Rust edition 2024, MSRV 1.91):**
> - `localpeer-proto`: Pure Rust + `wasm32-unknown-unknown` verified; deterministic canonical CBOR envelopes, Ed25519 (`ed25519-dalek 3.0`), BLAKE3 micro-PoW anti-spam, `XChaCha20-Poly1305` membership passes.
> - `localpeer-node`: Unified `iroh 1.5` + `iroh-blobs 0.105` + `iroh-gossip 0.103` + `irpc 1.0` + `pkarr 9.0` + `rusqlite 0.43`. Includes:
>   - Loopback HTTP `206 Partial Content` gateway lazily fetching bounded 2 MiB Bao chunk windows over QUIC with **multi-peer co-seeder failover** and streaming **BLAKE3-verified passive Blossom/R2 HTTP fallback**.
>   - **Sharded `#topic` gossip rooms** + 7-day rotating BEP-44 DHT slots (strictly <= 1,000 bytes).
>   - Disk-backed CMAF live VOD concatenation (stores only 32-byte segment hashes in RAM instead of buffering multi-GB streams).
> - `localpeer-media`: FFmpeg hardware encoder probe (`av1_nvenc` / `av1_amf` / `av1_qsv` / VideoToolbox), 2s CMAF segmenter, perceptual hash provenance.
> - `localpeer-ai`: On-device Whisper `.vtt` parser, auto-chapters, `tantivy 0.27` offline transcript search.
> - `localpeer-bridge` + `mock-youtube`: 100% offline Google Takeout `.zip`, FreeTube/NewPipe/OPML importers, and offline `mock-youtube` resumable API test double.
> - `localpeerd` + `apps/localpeer-app`: Headless daemon (`CLI` + `irpc 1.0` + 9 MCP tools) and clean-room desktop shell.
>
> All 36 workspace tests run 100% offline (including 3-node swarm failover when the creator shuts down, tampered Blossom mirror rejection, and `wasm32` purity checks) with `clippy -D warnings` clean.
>
> Would really appreciate Rust architectural feedback—especially around our `HttpRangeGateway` swarming strategy and plugging `iroh-live` (MoQ) behind `LiveTransport`!

---

### 2.5 Reddit — `r/LocalLLaMA`

**Title:**
`Built a 100% local, zero-server P2P video & AI creator studio in Rust (offline Whisper captions, tantivy transcript search, local GPU AV1, 9 MCP tools)`

**Body:**
> Since so many of us here already run RTX / AMD / Mac Mini boxes 24/7—and technical AI/open-source YouTube channels keep getting hit by automated spam bans—I built **LocalPeer** (`MIT OR Apache-2.0`), a zero-server P2P video & creator hub that runs 100% locally on your own hardware.
>
> **Why `r/LocalLLaMA` folks might find it useful:**
> - **Zero cloud AI:** Local Whisper `.vtt` captioning + instant offline `tantivy` full-transcript search + auto-chapter suggestions.
> - **9 Built-in MCP Tools (`localpeerd`):** Control your video vault, analytics, live status, sponsor slots, and publishing directly from local AI agents over MCP stdio/HTTP!
> - **Hardware GPU AV1/HEVC Encoding:** Auto-detects `av1_nvenc` / `av1_amf` / `av1_qsv` / VideoToolbox so you stream sharp 4K without cloud transcoding or YouTube re-compression.
> - **Channel Insurance:** Runs alongside YouTube (imports Google Takeout `.zip` + FreeTube/NewPipe subs) so an automated strike can never erase your benchmarks, tutorials, or weights/asset drops.
>
> GitHub: https://github.com/ricafort/LocalPeer
> Site: https://ricafort.github.io/LocalPeer
>
> Open to any feedback—especially on what local AI / MCP agent workflows you'd want built into a creator media vault!

---

### 2.6 Reddit — `r/degoogle` & `r/PartneredYoutube` *(Check Sub Rules Before Posting!)*

**Title:**
`After losing my YouTube channel to an automated ban (and realizing Takeout locks your videos after termination), I built a free open-source P2P "Channel Insurance" app`

**Body:**
> Sharing a hard lesson I learned the painful way—and the free open-source tool I built so it doesn't happen to other creators.
>
> When my channel was banned on YouTube, I discovered two brutal traps too late:
> 1. **Google Takeout locks your videos the instant you are terminated.** If you wait until after a ban to export your library, it's already gone.
> 2. **YouTube's Terms of Service are non-exclusive** — you are completely allowed to archive and mirror your own original videos in parallel while continuing to grow on YouTube.
>
> So I built **LocalPeer** — a 100% free, open-source (`MIT OR Apache-2.0`), zero-server P2P backup & publishing app in Rust (no crypto, no platform cuts, no central ban switch):
> - **Don't quit YouTube:** Drop your Google Takeout `.zip` or local rendered MP4s into LocalPeer while your channel is still active.
> - **60-Second Lifeboat Link:** Paste one line (`localpeer:@yourhandle#tag`) in your YouTube About bio so viewers can always find your unbannable parallel channel (and verify your real domain with `✓ Verified @yourdomain.com`).
> - **Keep 100% of direct support:** 0% cut on Ko-fi/Stripe live SuperChat alerts, hot-swappable sponsor cards, encrypted supporter passes, and signed file drops.
> - **For Viewers:** Import your FreeTube, NewPipe, OPML, or Takeout `subscriptions.csv` and co-seed creators you care about inside a disk budget you choose.
>
> Code & Release (Windows x64 `v0.4.2` live, macOS/Linux coming in `v0.5.0`):
> - GitHub: https://github.com/ricafort/LocalPeer
> - Overview: https://ricafort.github.io/LocalPeer
>
> Even if you never use my app, **please back up your master MP4s and run Google Takeout while your channel is still active!** Happy to answer any questions or hear what backup features would actually fit your workflow.

---

### 2.7 X (Twitter) / Bluesky / Mastodon (4-Post Thread — Attach `LocalPeer_Pitch_Trailer_90s.mp4`)

**Post 1 (Hook + Attach 90s Video):**
> YouTube banned my channel overnight—and I learned the hard way that Google Takeout locks your videos the instant you're terminated.
>
> So I built **LocalPeer**: a 100% open-source (`MIT OR Apache-2.0`), zero-server P2P video, 4K live streaming & creator studio in pure Rust on `iroh 1.5`.
>
> Zero CDN burn. Zero platform cuts. Zero central ban switch. 🧵👇
> https://github.com/ricafort/LocalPeer

**Post 2 (Architecture / Tech Proof):**
> How it runs with ~$0 video CDN cost:
> • Direct QUIC NAT hole-punching (`iroh 1.5`) — ~85–90% of video flows peer-to-peer
> • Instant 4K seek via HTTP `206` Bao multi-peer swarming + optional BLAKE3-verified R2/Blossom fallback
> • Local GPU AV1/HEVC encode + 100% offline Whisper captions & `tantivy` search
> • Sharded `#topic` discovery + self-hosted `iroh-relay` Docker (`@iroh_computer` ❤️)

**Post 3 (Creator + B2B Wedge):**
> I'm NOT asking creators to quit YouTube.
>
> LocalPeer is **60-second Parallel Channel Insurance**:
> • Creators keep YouTube for discovery while fans co-seed their 4K archive, devlogs, asset drops & 0%-cut Live SuperChats
> • Companies replace \$500–\$5k/mo Vimeo/Wistia bills with encrypted on-prem training & `✓ Verified @company.com` badges

**Post 4 (CTA + Links):**
> `v0.4.2` is live today on GitHub (36/36 offline tests passing, Windows portable + 1-click installer, Umbrel/CasaOS manifests staged, macOS/Linux/Docker coming in `v0.5.0`).
>
> Try it, star the repo, or break it and open an issue:
> 🔗 Repo: https://github.com/ricafort/LocalPeer
> 🌐 Site: https://ricafort.github.io/LocalPeer
>
> `#rustlang #selfhosted #opensource #LocalAI #P2P #homelab`

---

### 2.8 Targeted Facebook Groups (Niche Groups Only)

#### Version A — Homelab / Self-Hosted / Mini PC / NAS Groups
> Hey everyone! Looking for honest feedback from fellow homelab / Mini PC folks.
>
> I've been building a free, 100% open-source (`MIT OR Apache-2.0`) Rust app called **LocalPeer** — it turns a spare PC, Mac Mini, NAS, or Mini PC into a zero-server peer-to-peer 4K video host, live streaming room, and channel backup seedbox (no cloud fees, no port-forwarding headaches thanks to `iroh 1.5` QUIC hole-punching, and 100% offline Whisper captions/search).
>
> I just added Docker Compose + Umbrel/CasaOS manifests and a 1-click self-hosted relay option. If anyone here likes testing self-hosted media tools, I'd love your honest critique on what's missing or rough:
> https://github.com/ricafort/LocalPeer

#### Version B — Indie YouTubers / Video Editors / Filmmakers Groups
> Quick heads-up for fellow creators (learned this the hard way after my own channel got hit by an automated YouTube ban): **Google Takeout locks your videos the instant a channel is terminated.**
>
> Because I couldn't find a free, non-crypto way to mirror a channel without paying huge monthly hosting bills, I built an open-source desktop app called **LocalPeer** that lets you keep posting on YouTube as normal while maintaining an unbannable parallel backup that fans can co-seed directly (plus 0%-cut Ko-fi/Stripe live alerts and hot-swappable sponsor banners).
>
> It's 100% free & open-source (`MIT OR Apache-2.0`, zero crypto). Would love honest feedback from working creators on whether this solves a real pain point for you:
> https://ricafort.github.io/LocalPeer

---

### 2.9 4-Sentence Outreach Email to Homelab / Mini PC / Privacy YouTubers *(Organic YouTube Distribution!)*

> **Subject:** Cool 5W Mini PC / Homelab Rust Project: Zero-Server P2P Video & YouTube Backup (`MIT/Apache-2.0`)
>
> Hi [Creator Name],
>
> Big fan of your [Mini PC / self-hosting / NAS / creator rights] videos! After losing my own YouTube channel to an automated ban, I built **LocalPeer** — a 100% open-source (`MIT OR Apache-2.0`), zero-server P2P 4K video platform, live streaming room, and 24/7 seedbox in Rust on `iroh 1.5` (zero crypto, local GPU AV1, offline Whisper search, Umbrel/CasaOS/Docker ready).
>
> It makes a killer *"Turn a \$150 Mini PC / Mac Mini into an unbannable sovereign YouTube backup & private media hub"* video — and I put together a quick 90-second overview here: https://ricafort.github.io/LocalPeer (GitHub: https://github.com/ricafort/LocalPeer).
>
> Zero pressure at all, and happy to help set up a live multi-node demo if it ever fits an upcoming video!
>
> Best,
> [Your Name]

---

### 2.10 Permanent Free SEO Directory Blurbs (`AlternativeTo.net`, `awesome-selfhosted`, `awesome-rust`)

**One-Paragraph Description (AlternativeTo / Awesome Lists):**
> **LocalPeer** is a free, open-source (`MIT OR Apache-2.0`), zero-server peer-to-peer video platform, local-GPU Creator Studio, live streaming room, and 24/7 headless seedbox built in pure Rust on `iroh 1.5`. Features instant HTTP `206` Bao multi-peer streaming, optional BLAKE3-verified Blossom/R2 HTTP fallback, local GPU AV1/HEVC encoding, offline Whisper captions & `tantivy` search, YouTube Parallel Channel Insurance (Takeout/FreeTube/NewPipe/OPML import), cryptographic `@domain` verification, 0%-cut Ko-fi/Stripe live donation alerts, and 9 MCP AI-agent tools — with zero central servers, zero ads, and zero crypto required.
