# LocalPeer — Frequently Asked Questions (Q&A)

> Everything creators, viewers, families, media companies, and developers ask about LocalPeer — answered clearly in plain English.

---

## Table of Contents
1. [General & Getting Started](#1-general--getting-started)
2. [Monetization, Sponsors & Zero Minimum Subscribers](#2-monetization-sponsors--zero-minimum-subscribers)
3. [How P2P Streaming & Availability Work](#3-how-p2p-streaming--availability-work)
4. [Identity, Multi-Device & Channel Insurance](#4-identity-multi-device--channel-insurance)
5. [Trust, Safety, Anti-Scam & Stopping Bad Actors](#5-trust-safety-anti-scam--stopping-bad-actors)
6. [Local AI, Privacy & Media Companies](#6-local-ai-privacy--media-companies)

---

## 1. General & Getting Started

### Q: What is LocalPeer in one sentence?
LocalPeer is a **100% free, open-source (`MIT OR Apache-2.0`), zero-server peer-to-peer video platform and Creator Studio** that runs right beside YouTube and Twitch — giving you permanent ban insurance, 4K local-GPU publishing, and **0%-cut monetization** from Video #1.

### Q: Do I have to quit YouTube, Twitch, or Patreon to use LocalPeer?
**No!** LocalPeer is designed to run **in parallel** with your existing platforms. Keep 100% of your YouTube, Twitch, and Patreon income, mirror your videos to LocalPeer (via 1-click Google Takeout `.zip` import or your local masters folder), and paste your `localpeer:@yourhandle#tag` Lifeboat link in your bio.

### Q: How does LocalPeer relate to PeerTube, Mastodon (Fediverse), Bluesky, and Nostr? Is it a rival?
**Not a rival — a bridge!** Each open network shines at something different:
- **PeerTube & the Fediverse (`ActivityPub`)** excel at community-moderated federated web apps (~1M+ MAU). LocalPeer complements them by removing server "landlord" risk and VPS/PostgreSQL ops (your channel is an Ed25519 key + single desktop/seedbox binary), while exposing standard **WebFinger** (`/.well-known/webfinger`), **ActivityPub** (`/ap/actor.json`, `/ap/outbox.json`), and **RSS 2.0** so Mastodon & PeerTube users can discover and boost LocalPeer channels directly—and LocalPeer's RSS poller follows PeerTube channels with zero login.
- **Bluesky (`ATProto`)** excels as a fast-moving public text town square (~15M+ MAU). LocalPeer's `--public-web` and \$0 Static Channel Sites emit full OpenGraph (`og:image`) cards that render crisp video previews in Bluesky/X/Discord posts and play instantly in mobile browsers or `localpeer://` P2P.
- **Nostr & Blossom** excel at key-native notes and Lightning Zaps. LocalPeer natively supports NIP-71 (`kind: 21/22`) export, 1-click Cloudflare R2 / Blossom auto-mirroring, and `BOLT 12` tipping—adding multi-peer 4K `iroh 1.5` swarming, 0%-cut multi-sponsors, and 100% local Whisper/`tantivy` AI underneath.

### Q: Do viewers have to install LocalPeer just to watch my videos?
**No — not when you enable Zero-Install Web Links (`v0.7.4+`, takes 2 minutes)!** You have two free, creator-owned options:
1. **Path A — \$0/mo Static Website + Optional Free Cloudflare R2 (Easiest):** Export your channel via **Studio → 6. Customization → 1-Click Static Channel Website Export** (`.zip`), drop it on free **GitHub Pages** or **Cloudflare Pages**, and optionally attach your free-tier **Cloudflare R2** bucket (10 GB free, \$0 egress).
2. **Path B — 24/7 Home Seedbox (`--public-web`):** Run `localpeerd start --public-web 0.0.0.0:4780 --public-base-url https://videos.yourdomain.com` behind Cloudflare Tunnel, Tailscale Funnel, or Caddy.

Paste your `https://...` URL into **Studio → 6. Customization → Zero-Install Web Links** and click **Save Default Web Link**. From then on, **Copy Share Link** on every *public* video shares `{your-url}/watch/<slug>.html` — playing instantly in Chrome, Safari, iPhone, and Android with rich X/Discord/iMessage preview cards and a 1-click *Open in LocalPeer P2P* upgrade button. *(Members-only encrypted videos always stay on private P2P links.)*

*Why doesn't `ricafort.github.io/LocalPeer` stream strangers' videos itself?* Because LocalPeer stays strictly open-source software (like WordPress, Hugo, or OBS Studio) — never operating a central video portal preserves our zero-server architecture and legal safe harbor.

### Q: Does LocalPeer cost anything? Do I need an account or credit card?
**\$0 forever.** No account signup, no email required, no credit card, and zero platform fees. Download from [GitHub Releases](https://github.com/ricafort/LocalPeer/releases/latest), run our 1-line **macOS** / **Linux** / **Windows** installers, or grab the **Homebrew Cask** / **`winget`** manifests in [`packaging/README.md`](../packaging/README.md) — you're live in 60 seconds.

---

## 2. Monetization, Sponsors & Zero Minimum Subscribers

### Q: YouTube requires 1,000 subscribers and 4,000 watch hours to monetize. Does LocalPeer have minimums?
**NO! LocalPeer has ZERO minimum subscribers and ZERO watch-hour gates.** You can earn from **Video #1 and Subscriber #1** using affiliate links, direct brand sponsors, your own tip jar/merch, paid memberships, signed asset drops, and 0%-cut live SuperChats.

### Q: Can LocalPeer be an *additional* income stream alongside YouTube and Twitch?
**Yes!** You keep everything you earn on YouTube/Twitch and stack **0%-cut direct income** on LocalPeer:
- **You keep \$100 out of every \$100** (vs. Twitch taking up to 50%, YouTube taking 30%–45%, and Patreon/Gumroad/Substack taking 10%–12%+).
- You can even resell your evergreen **back catalog** by swapping fresh sponsors across 500 old videos in 1 second with zero re-encoding.

### Q: I've never had a sponsor or monetized before — how do I start?
Open **Studio → 5. Earn** and click any of the **3 built-in 1-Click Beginner Examples**:
1. **Affiliate Link (0 Subs Needed):** Sign up free for an affiliate program for gear or tools you already use (Amazon, B&H, web hosting, software) and paste your referral link. Earn 5%–30% commission when viewers buy.
2. **Direct Brand Sponsor or Ad Agency:** A brand pays you a flat fee (e.g., \$200–\$1,000+/month) to place their banner + discount code under your videos.
3. **Your Own Tip Jar, Merch, or Course:** Link your own Ko-fi, Stripe, PayPal, or store directly under every video — no outside brand needed!

### Q: Can I run *multiple* sponsors, affiliate links, and ad agencies at the same time?
**Yes — unlimited!** In **Studio → 5. Earn**, you can run multiple active campaigns simultaneously:
- Assign **Brand A** to `#homelab` videos, **Brand B** to `#gaming` videos, **Brand C** to specific videos, and a channel-wide fallback to your **Entire Back Catalog** — and edit or end any campaign in 1 click.

### Q: How are clicks and conversion rates tracked? Who generates the reports — the ad company or my Local AI?
LocalPeer uses **Two-Sided Zero-Surveillance Attribution**:
1. **The Brand / Ad Company owns click & conversion truth (100% fraud-proof):** LocalPeer automatically appends clean UTM tags (`?utm_source=localpeer&utm_medium=creator&utm_campaign=...`) and shows your **Unique Promo Code**. The brand's own analytics & checkout server verifies every real click and sale — with **zero viewer spyware** and **zero fake clicks**.
2. **Your Local LLM owns pricing, pitching & ROI reports (100% private on your GPU):** Click **Copy Brand Media Kit (Markdown)** or **Copy Local-LLM Pitch & Pricing Prompt** in **Studio → 5. Earn** (or connect Ollama/Claude via LocalPeer's 9 MCP tools) to price sponsor packages, match back-catalog `#topics` to brands, and analyze brand sales CSVs offline.

### Q: How are video views counted on LocalPeer without a central server? Are they private and bot-proof?
Unlike YouTube (which tracks every viewer through a central surveillance database and shows one mysterious black-box number full of autoplay noise), **LocalPeer uses Honest 3-Tier Privacy-Preserving View Analytics** inside **Studio → 3. Analytics** — designed for **everyday viewers, creators, AND brand sponsors**:

| View Bucket Shown in Studio | What It Counts (Plain English) | How It Protects Viewer Privacy & Stops Fake Bots |
| :--- | :--- | :--- |
| **1. Direct P2P Streams** *(Served by You)* | Counts how many unique peer devices streamed real video data directly from your PC or 24/7 seedbox — plus total **Outbound Seeded (MB/GB)**. | Only counts a view after real video bytes transfer (`>= 2 MiB` or `>= 20%` of the file) and deduplicates **once per peer per 24 hours** — so scrubbing or multi-chunk streaming never inflates views. Stays 100% private on your own disk. |
| **2. Swarm Views** *(30-Second Unlinkable Receipts)* | Counts real human plays across the **entire swarm** — including fans watching from **co-seeders** or your **Cloudflare R2 mirror** while your PC is asleep! | Fires **only** after a human watches `>= 30 seconds` (or `>= 50%` for short clips); background Auto-Pinning **never** counts as a view! Each receipt is signed by a **one-time unlinkable per-video key** derived locally + a tiny `16-bit` BLAKE3 anti-bot micro-PoW (~20 ms). Viewers can also toggle **Watch Privately** to send zero receipts. |
| **3. Web Portal Plays** *(`--public-web`)* | Counts mobile/browser plays served through your optional `--public-web` portal. | Deduplicated using a rotating daily salted hash — **zero raw viewer IP addresses or cookies are ever stored**. |

**Why Every Group Wins:**
- **For Viewers:** Because every Swarm View Receipt uses a **unique unlinkable key per video**, nobody — not even the creator — can link a view back to your `@handle` or connect which two videos you watched! And **Watch Privately** turns view receipts completely off in 1 click.
- **For Creators:** You finally see real **per-video views**, **total GB seeded outbound**, and how much reach your fan co-seeders & web portal bring in — automatically included in your **1-Click Brand Media Kit**.
- **For Brand Sponsors:** Instead of guessing how many YouTube views were silent autoplay bots, sponsors see transparent, verifiable proof (**actual GB streamed + 30-second PoW-verified views + Ed25519 Likes/Comments/Subscribers + real UTM & Promo Code sales on their own server**).

### Q: Can I use Google AdSense, EthicalAds, or Carbon Ads with LocalPeer? How do I earn passive income?
It depends on **which surface** your viewers are watching on — and LocalPeer keeps the boundary crystal-clear:

1. **Inside the Native Desktop / P2P App (`localpeer-app` on `127.0.0.1`) → 100% AdSense-Free & Spyware-Free:**
   - Google AdSense strictly forbids running inside `localhost` (`127.0.0.1`), desktop apps, or raw P2P protocols (it requires a public `https://` website with `ads.txt`), and passive "pay-per-1,000-views" (CPM) ad networks cannot work in a zero-server P2P app without inviting bot fraud and centralized "advertiser-friendly" censorship.
   - Instead, for **set-and-forget passive income** inside LocalPeer, paste **1 evergreen affiliate / CPA offer** (e.g., gear, software, hosting, Amazon kit) in **Studio → 5. Earn** across your `Entire Back Catalog` or by `#topic` (`#homelab`, `#rust`, `#local-ai`). Because brands pay on verified clicks/sales (UTM + promo code), it is **100% immune to P2P view-bot fraud**, **0% LocalPeer cut**, and often pays **5×–10× more than AdSense** at the same audience size.
2. **On Your OWN Public Website (`1-Click Static Channel Site Export` on your own custom domain like `https://videos.mychannel.com`) → Optional Bring-Your-Own (BYO) `ads.txt` & Web Banner Slot:**
   - Just like WordPress or Hugo, if you export your LocalPeer channel to your **own** custom domain on Cloudflare Pages / GitHub Pages and want display banners from **EthicalAds**, **Carbon Ads**, or your own **Google AdSense** publisher account around your `<video>` player, expand **Optional: Bring-Your-Own Web Portal `ads.txt` & Banner Slot** in **Studio → 6. Customization** (or pass `--ads-txt-file` / `--web-banner-file` to `localpeerd export-site`).
   - LocalPeer never ships any Google keys, never runs an ad server, and takes **0% cut** — and if an ad network ever demonetizes your website, your P2P channel, subscribers, Sponsor Slots, and 0%-cut Memberships remain 100% untouched.
3. **Keep YouTube AdSense Running Alongside LocalPeer:**
   - You never have to quit YouTube! Keep earning YouTube AdSense on YouTube for mass reach while stacking **0%-cut memberships, direct sponsors, SuperChats, and ban-proof backups** on LocalPeer.

---

## 3. How P2P Streaming & Availability Work

### Q: What happens to my videos when I turn my PC off?
Because there is no central video server, at least **one copy** needs to be online when a viewer clicks Watch. You have 3 easy options:
1. **Free Fan Co-Seeding (\$0/mo):** Subscribed fans who enable Auto-Pinning keep copies of your videos online automatically — once even a few fans pin your videos, playback keeps working while your PC sleeps.
2. **Free-Tier Cloudflare R2 / Blossom Mirror (\$0/mo up to 10 GB, \$0 egress):** Paste your passive mirror URL in **Studio → 6. Customization → Network Scale**. If all P2P peers are offline at 3 AM, viewers seamlessly stream BLAKE3-verified bytes (1-bit tamper is rejected!) and immediately re-seed into P2P.
3. **24/7 Always-On Seedbox (\$0 hardware you own or \$5/mo VPS):** Run `localpeerd --mirror <YOUR_CHANNEL_ID>` on a 5W Mac Mini, N100 Mini PC, NAS, Umbrel/CasaOS box, or cheap VPS — **without ever putting your private key on that server**.

### Q: Do I have to download a giant 4 GB video before it starts playing?
**No!** LocalPeer streams progressively using HTTP `206` byte ranges + BLAKE3 Bao verified 512 KiB windows over pooled QUIC connections (automatically upgrading from relay to direct UDP) — playback starts in ~1 second and lets you scrub straight to minute 45 without downloading the middle first.

### Q: Will co-seeding slow down my home Wi-Fi or saturate my ISP upload speed?
**No — you can cap it in 10 seconds (`v0.8.0+`)!** Open **Studio → 6. Customization → Storage Vault Manager → Home-ISP Upload Bandwidth Cap**, enter your limit in **Mbps** (for example, `15` Mbps on a 25 Mbps cable uplink, or `0` for unlimited), and click **Save Upload Cap**. The same cap enforces evenly across both P2P `iroh-blobs` seeding and optional `--public-web` streaming, and persists across restarts. On headless seedboxes, pass `--max-upload-mbps 15` or set `LOCALPEER_MAX_UPLOAD_MBPS=15`.

### Q: Can I manage my 24/7 Raspberry Pi / NAS / VPS seedbox from my desktop without SSH or putting my private key on the server?
**Yes (`v0.8.0+`)!** Authorize your desktop's 64-hex `ChannelId` on the seedbox with the revocable **`seedbox`** (`SeedboxMirror`) role (`localpeerd device-sync authorize --role seedbox`). Then open **Studio → 6. Customization → Pair & Sync to Your 24/7 Headless Seedbox → Inspect Live Status (`irpc`)** — or run `localpeerd remote --peer <SEEDBOX_ID> status` — to change storage budgets, upload caps, mirrored channels, and inspect P2P disputes over encrypted QUIC (`localpeer/rpc/1`). `viewer` sub-keys are denied for least privilege, and revoking a key cuts off even active sessions immediately.

### Q: Can I stream huge 4K encrypted members-only videos without running out of RAM?
**Yes (`v0.8.0+`)!** Members-only media is encrypted in 256 KiB authenticated **`LPENC1`** `XChaCha20-Poly1305` chunks, allowing **O(1)-RAM** streaming with exact HTTP `206 Partial Content` timeline seeking on multi-gigabyte 4K files.

### Q: Is it really "zero-server" if it uses an `iroh` relay?
More precisely, LocalPeer has **zero central platform or backend servers**: there is no central video host, user/account database, search server, or ban/kill switch—identity, discovery (LAN mDNS + `iroh-gossip` + BitTorrent Mainline DHT), media blobs, comments, and search all live on peers.

For NAT traversal, `iroh 1.5` uses relays **only as an optional, blind transport helper**:
1. **Direct P2P first:** Peers coordinate hole-punching and upgrade to direct UDP/QUIC (~85–90% of internet connections bypass the relay once established, and LAN peers connect directly via mDNS).
2. **Stateless & end-to-end encrypted fallback:** When both peers sit behind strict symmetric NATs or corporate firewalls, the relay only forwards end-to-end QUIC-encrypted packets—it stores zero videos or accounts and cannot read traffic or ban channels.
3. **Disableable or self-hostable:** You can disable relays completely (pure direct UDP/LAN) or point LocalPeer at your own stateless `iroh-relay` via `--relay-url` or **Studio → 6. Customization → Network Scale** ([`deploy/iroh-relay/docker-compose.yml`](../deploy/iroh-relay/docker-compose.yml)), so you never depend on any single relay operator.

---

## 4. Identity, Multi-Device & Channel Insurance

### Q: What happens if my computer breaks or I switch to a new PC?
In **Studio → 1. Dashboard**, back up your **`LP1-...` Recovery Key** once (takes 60 seconds, livestream-safe). Restoring that key on a new PC recovers your exact permanent `ChannelId`, handle, verified domain badge, and encrypted memberships immediately. **Keep your `LP1-...` key strictly offline and secret.**

### Q: Where can I see my subscribed channels, and how do creators see their total subscribers?
- **Channels You Subscribed To:** Open **Subscriptions** in the left Viewer sidebar — your native P2P subscribed channels appear right at the top with Online status, video counts, click-to-open Channel Page, and 1-click **Unsubscribe**.
- **Your Channel's Total Subscribers (Creators):** Open **Studio → Dashboard** (or **Studio → Community → Verified Public Subscribers**, your public **Channel Page**, or your **1-Click Local-LLM Media Kit**). When viewers click **Subscribe & Co-Seed**, their app signs a per-channel Ed25519 + **BLAKE3 Micro-PoW** receipt (`SubscribeEntry`) so counts are unfakeable and Sybil-resistant without any central server. Viewers who want 100% invisible privacy can click **Subscribe Privately** to follow and co-seed strictly locally without broadcasting any receipt!

### Q: Are my subscriptions tied to one device?
- **Identity & Paid Passes:** Restore your `LP1-...` key on another computer to keep the same identity and unlock all your `LP_PASS1` passes.
- **Zero-Server Encrypted Multi-Device Sync (Live in `v0.5.2+`):** Sync subscriptions, playlists, watch-later, watch history, supporter passes, and safety labelers across your desktop, laptop, and seedbox using **1-click encrypted `.lpsync` bundles** (`XChaCha20-Poly1305`), **60-second ephemeral P2P pairing** (`LPPAIR1-...` + 4-digit visual verification), and **revocable Viewer Sub-Keys** — without ever putting your root `LP1-...` key on secondary devices!

### Q: How do viewers find my channel if YouTube bans me tomorrow?
Paste `localpeer:@yourhandle#tag` in your YouTube/Twitch/X bio **before** any ban happens. Viewers using LocalPeer or the MV3 Browser Companion link straight to your cryptographic `ChannelId` permanently.

---

## 5. Trust, Safety, Anti-Scam & Stopping Bad Actors

> See our full **[Viewer, Creator & Family Safety Guide](./SAFETY_GUIDE.md)**, **[Legal Compliance & Illegal Content Prevention Guide](./LEGAL_COMPLIANCE_AND_SAFETY.md)**, and **[User Manual §12](./USER_MANUAL.md#12-trust-safety-anti-scam--protecting-your-family-friends--colleagues)** for step-by-step instructions!

### Q: If I don't play a video in Search or Discover, could a copy of it still end up on my hard drive?
**No!** LocalPeer protects your disk in three layers (`v0.7.2+`):
1. **You NEVER co-seed unsubscribed channels:** Auto-Pinning ONLY caches channels you explicitly subscribed to.
2. **Default `Trusted Only ✓` Discovery & 0-Trust Thumbnail Gate:** Unverified anonymous burner keys are quarantined out of default Discover, and even if you switch to **All Public (Unverified)**, remote thumbnails from 0-trust channels are **never auto-downloaded** until you explicitly click **Preview Thumbnail** (and even then, they are fetched ephemerally via a temporary `TempTag` with `Cache-Control: private, no-store` — never permanently pinned).
3. **Automatic Physical Disk Purge:** If a hash is refused locally or via a subscribed BadBits opaque refusal feed, LocalPeer physically erases any cached bytes from `FsStore`, SQLite, and `tantivy` within 2 seconds and blocks inbound QUIC (`AbortReason::Permission`) and HTTP (`451 Unavailable For Legal Reasons`).

### Q: How do I report illegal content safely without keeping a copy on my device?
Click **`Report Illegal`** on the Watch Page (or run `localpeerd safety block-and-report` on a seedbox):
1. LocalPeer immediately refuses the video's `BLAKE3` hash, multi-frame visual `dHash` (up to 8 timeline frames, defeating spliced-intro evasion), and `ChannelId` locally and **physically wipes** any cached bytes from your disk.
2. It generates a **metadata-only** `ZeroCustodyEvidenceReceipt` (`ChannelId`, `BlobHash`, `pHash`, timestamp — **zero media bytes ever sent to developers**) with direct links to **Australia eSafety**, **AFP ACCCE**, **US NCMEC CyberTipline**, **UK IWF**, and **INHOPE**.
3. You can also optionally export an IPFS `BadBits`-style **double-hashed opaque** warning list (`--opaque`) for trusted followers without ever exposing raw illegal hashes on the wire.

### Q: Can LocalPeer stop bad people, scammers, groomers, terrorists, or porn without a central ban button?
Just like a web browser, BitTorrent, OBS Studio, or Email, no zero-server open-source app can delete software off someone else's personal computer — **and yet LocalPeer uses 6 strong defenses to deter bad actors and protect everyday viewers & families:**
1. **Zero Unsolicited Private DMs (Stops Groomers):** There is no global private DM inbox where predators can secretly message viewers or kids.
2. **Zero Central User Profiling (Protects Kids):** LocalPeer stores zero ages, locations, real names, or friend graphs on any server — predators cannot browse or target minors.
3. **Zero Free Algorithmic Reach ("Empty Room" Deterrent):** Anonymous burner accounts do not get pushed into innocent people's home feeds.
4. **3-Layer Anti-Impersonation & Anti-Scam Shield (Already Built):** Cryptographic `@handle#TAG`, free **`✓ Verified @domain`**, **`⚠ Unverified Lookalike`** warnings, first-seen **`pHash`** rip detection, and **BLAKE3 Micro-PoW** to stop comment scam bots.
5. **Safe Auto-Pinning (You Never Accidentally Host Bad Files):** Your computer ONLY co-seeds channels you explicitly subscribed to — never random strangers. Plus, direct P2P QUIC is **not** Tor anonymity against law enforcement.
6. **On-Device Advisory AI + Creator Moderation + Zero-Server Safety Suite (`v0.7.2+`):** Built-in local Advisory Spam/NSFW Shield, cryptographic **`✓ Channel Owner`** comment badges, 1-click creator comment hiding (`HideCommentList`), salted-BLAKE3 PIN-protected **Family/Kids Mode**, **Trusted Only ✓** default Discover + 0-trust click-to-preview thumbnails, **BadBits double-hashed (`--opaque`)** illegal-content refusal feeds, **multi-frame visual `dHash`** splice-evasion detection, **Class 1A CSAM search deterrence & helplines**, and **1-Click Block, Purge Disk & Authority Report**.

### Q: Can users upload copyrighted movies, TV shows, or commercial music? Is LocalPeer liable if someone does?
**No — users may NOT legally upload pirated movies, TV shows, sports streams, or copyrighted music they don't have rights to, and LocalPeer is NOT liable for third-party misuse:**
- **Zero central servers does NOT suspend the law:** Every creator/uploader is solely responsible for publishing original, properly licensed, or lawful Fair Use content. Because direct P2P QUIC is **not** Tor anonymity, anyone seeding pirated movies exposes their own IP/server directly to rights holders and ISP DMCA notices.
- **Innocent viewers are protected:** Auto-Pinning ONLY co-seeds channels you explicitly subscribed to — never random strangers' files.
- **Neutral Software Safe Harbor (`MIT OR Apache-2.0`):** Just like VLC, OBS Studio, qBittorrent, Git, or a web browser, LocalPeer operates **zero central video servers**, **zero central search index**, and takes a **0% cut** of user monetization — developers never host, store, profit from, or control third-party media.
- **Built-In Creator & Rights-Holder Protections:** LocalPeer includes first-seen **`pHash`** rip detection (`⚠ Earlier Original Detected`) and human-to-human cryptographically signed **`DisputeNotice`** messages delivered straight to **Studio → 4. Community → Dispute Inbox** (without automated bot strikes).

---

## 6. Local AI, Privacy & Media Companies

### Q: Does LocalPeer send my videos, voice, or transcripts to OpenAI or any cloud AI?
**Never.** `localpeer-ai` runs **100% on-device** using local GGML Whisper models (`.vtt` subtitles), local `tantivy` transcript search, and local MCP tools for Ollama / `llama.cpp`. That makes LocalPeer ideal for **investigative journalists, newsrooms, and enterprises** handling confidential footage.

### Q: Can independent media companies, newsrooms, or universities use LocalPeer?
**Yes!** LocalPeer is licensed **`MIT OR Apache-2.0`** (enterprise-legal-friendly, zero AGPLv3 friction), cuts 4K hosting/CDN bills by 80%–98% via `localpeerd` seedboxes + LAN/WAN co-seeding + R2 fallback, verifies outlets via **`✓ Verified @newsroom.com`**, and supports encrypted `XChaCha20` paywalls/team access at 0% cut.
