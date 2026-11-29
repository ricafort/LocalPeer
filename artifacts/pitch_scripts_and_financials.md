# LocalPeer — Investor & Partner Pitch Scripts, Voiceover & Financial Model

> **Companion Assets in `artifacts/`:**
> - **15-Slide Executive PowerPoint Deck:** [`LocalPeer_Pitch_Deck.pptx`](./LocalPeer_Pitch_Deck.pptx) *(includes embedded Presenter View speaker notes on all 15 slides + dedicated Zero-CapEx Operations Slide 10)*
> - **90-Second 1080p Pitch Trailer:** [`LocalPeer_Pitch_Trailer_90s.mp4`](./LocalPeer_Pitch_Trailer_90s.mp4) *(1920×1080, 30 fps H.264 faststart, exact 90.0s)*

---

## 1. The 30-Second Elevator Pitch (Cold Intros, Events & Warm DMs)

> *"Traditional video startups burn millions on AWS and Cloudflare CDN bills—while YouTube creators lose 10-year channels to automated AI bans and companies spend \$500 to \$5,000 a month on Vimeo and Wistia.*
>
> *I built **LocalPeer**—an open-source (`MIT OR Apache-2.0`), zero-server P2P video, live streaming, and creator hub in Rust on `iroh 1.5`. Because ~85–90% of video flows directly peer-to-peer and encoding runs on the creator's own GPU, our infrastructure costs are ~99% lower than cloud video platforms.*
>
> *Creators use LocalPeer as free 60-second YouTube Channel Insurance with 0% cuts on tips and sponsors; companies deploy it on-prem on their own servers with encrypted team passes and offline AI transcript search. We monetize with **zero hardware CapEx** via rented pay-as-you-grow Managed Business Vaults and Enterprise On-Prem SLAs. We're shipping v0.4.2 today and raising \$400K for an 18-month runway to v1.0 and break-even."*

---

## 2. Timed 90-Second Voiceover Script (Synced to `LocalPeer_Pitch_Trailer_90s.mp4`)

*Read at a calm, confident pace (~145 words/min). You can record this in one take and merge it into `LocalPeer_Pitch_Trailer_90s.mp4` via FFmpeg (`ffmpeg -i LocalPeer_Pitch_Trailer_90s.mp4 -i voiceover.wav -map 0:v -map 1:a -c:v copy -c:a aac -shortest LocalPeer_Pitch_Narrated.mp4`).*

| Time | Scene | Spoken Voiceover Script |
| :--- | :---: | :--- |
| **0:00 – 0:10** | Scene 1 | **"Meet LocalPeer — sovereign peer-to-peer video, 4K live streaming, and a creator hub built in Rust on `iroh 1.5`. Zero CDN burn. Zero platform bans. Permissively licensed MIT and Apache-2.0."** |
| **0:10 – 0:20** | Scene 2 | **"Video has two massive broken markets. Creators lose ten-year YouTube channels overnight to automated AI bots—locking even Google Takeout. Meanwhile, companies pay up to five thousand dollars a month for Vimeo or Wistia while risking cloud AI privacy leaks."** |
| **0:20 – 0:30** | Scene 3 | **"LocalPeer doesn't ask creators to quit YouTube. In sixty seconds, they insure their channel in parallel—streaming hardware-encoded 4K AV1 directly peer-to-peer over Mainline DHT and QUIC with instant timeline scrubbing."** |
| **0:30 – 0:40** | Scene 4 | **"Inside Creator Studio, creators keep one hundred percent of hot-swappable back-catalog sponsors, XChaCha20 encrypted memberships, and YouTube-Live-grade SuperChat alerts—all backed by cryptographic verified domain badges."** |
| **0:40 – 0:50** | Scene 5 | **"Here is the unit-economics breakthrough: a cloud video startup at fifty thousand active users burns roughly fifty-five thousand dollars a month on CDN and transcoding. LocalPeer runs that network for around four hundred fifty dollars a month."** |
| **0:50 – 1:00** | Scene 6 | **"And 2026 is the inflection point. Millions of five-watt Apple Mac Minis and Mini AI PCs are sitting on desks 24/7—ready for our 1-click Umbrel and CasaOS seedbox manifests and MIT-licensed corporate deployments."** |
| **1:00 – 1:11** | Scene 7 | **"Best of all, our open-core revenue requires zero hardware CapEx—no datacenters to buy. We rent cheap Hetzner servers only as Managed Business Vault customers pay, and Enterprise SLAs run directly on the customer's own servers—projecting one-point-seven million ARR by Year 3."** |
| **1:11 – 1:21** | Scene 8 | **"We're raising a disciplined four-hundred-thousand-dollar Pre-Seed for an eighteen-month runway—funding Rust scaling, `iroh-live`, macOS and mobile apps, a security audit, and operational break-even—paired with non-dilutive open-source grants."** |
| **1:21 – 1:30** | Scene 9 | **"LocalPeer is live and shipping today. Whether you're an investor, hardware partner, or enterprise pilot—let's build the sovereign video future together at `github.com/ricafort/LocalPeer`."** |

---

## 3. Full 15-Slide Live Meeting Presenter Script (`LocalPeer_Pitch_Deck.pptx`)

*(Target runtime: 7–9 minutes live + 10 minutes Q&A)*

- **Slide 1 (Cover — 20s):** Introduce LocalPeer as zero-CDN, zero-ban sovereign video built in pure Rust on `iroh 1.5`, shipping today (`v0.4.2`).
- **Slide 2 (The Problem — 35s):** Contrast the two urgent buyers: *(1) Creators* hit by automated bans who lose Takeout access + pay 30–45% platform cuts; *(2) Companies* paying \$500–\$5,000/mo to Vimeo/Wistia who cannot use GPL/AGPL tools like PeerTube or leak private videos to cloud AI.
- **Slide 3 (The Solution — 35s):** Highlight the winning wedge: **"Parallel Channel Insurance"** (never ask creators to leave YouTube!) + **"Zero-SaaS On-Prem Corporate Video Vault"** (`✓ Verified @company.com`, encrypted team passes, 100% offline Whisper + `tantivy` search).
- **Slide 4 (Product Proof — 35s):** Emphasize these are **live screenshots** running on real NVENC hardware and BitTorrent Mainline DHT today—not Figma wireframes.
- **Slide 5 (Architecture & Economics — 30s):** Walk through the 8-crate Rust workspace, direct QUIC hole-punching (~85–90% zero-egress), local GPU encode, and 9 native MCP tools for AI-agent automation.
- **Slide 6 (Why Now — 30s):** Connect the 3 tailwinds: 2025–2026 automated YouTube bans + explosion of 5W Apple Mac Mini M4 & \$300–\$700 Mini AI PCs + production-ready `iroh 1.5` & local Whisper.
- **Slide 7 (Competitive Landscape — 30s):** Point to the top row: LocalPeer is the **only** platform combining `MIT OR Apache-2.0`, zero central server, 0% monetization cut, zero crypto baggage, local GPU/AI, and MCP automation.
- **Slide 8 (GTM Flywheel — 35s):** Explain zero-CAC growth: YouTube bio Lifeboat links turn YouTube into our acquisition channel; FreeTube/NewPipe imports pull privacy viewers; Umbrel/CasaOS 1-click stores unlock homelab hardware; permissive licensing unlocks bottom-up B2B pilots.
- **Slide 9 (Open-Core Earnings Overview — 35s):** Introduce the 4 revenue engines and say upfront: **none of them require buying server racks or building a datacenter (\$0 hardware CapEx).**
- **Slide 10 (Zero-CapEx Operations Explained — 50s — *Key Clarity Slide!*):** Walk through #1 and #2 in plain English so nobody is confused:
  - **#1 Managed Business Vaults (\$49–\$199/mo):** *"Some creators and agencies don't want to leave a PC on 24/7. So we run a read-only `localpeerd` mirror for them on rented bare-metal boxes from Hetzner or OVHcloud—NOT expensive AWS. We never touch their private signing key. Because our Rust daemon uses ~100 MB RAM per channel and does zero cloud transcoding, just two rented servers—one US, one EU, costing ~\$240/month total—can serve 25–30 paying customers bringing in ~\$2,475/month. That's pay-as-you-grow OpEx with zero upfront CapEx and ~80–87% gross margin."*
  - **#2 Enterprise On-Prem SLAs (\$3.5k–\$10k/yr):** *"Companies already own Linux/Kubernetes/NAS servers. They pay us for a 2–4 hour white-glove setup, verified domain onboarding, and an annual vendor support contract—because IT teams aren't allowed to rely on unsupported freeware. It runs 100% on their own hardware: \$0 CapEx, \$0 server cost to us, ~90–95% margin, while saving them 70–90% compared to Vimeo or Wistia."*
  - Mention the only tiny optional hardware purchase is **~\$1,500–\$2,500 one-time** for a desk test lab (Mac Mini + Mini AI PC + NAS) so our engineers can test releases.
- **Slide 11 (3-Year Financial Forecast — 40s):** Emphasize how achievable the bottoms-up customer counts are: just 200 Vaults + 20 SLAs = \$513K in Year 2; 800 Vaults + 60 SLAs = \$1.70M Base (or \$5.00M Breakout) in Year 3—with core infra staying under 5% of revenue.
- **Slide 12 (Cost Structure — 30s):** Anchor on the visual shock: **\$55,000/mo** (cloud video) vs **~\$450/mo** (LocalPeer) at 50,000 active users. Investor capital funds product & distribution, never AWS burn.
- **Slide 13 (Scaling to 100k+ Nodes — 35s):** Preempt technical diligence: multi-peer Bao swarming + passive R2/Blossom fallback, `iroh-live` (MoQ) for 10k+ live viewers, cheap regional `iroh-relay` pool, and sharded `#topic` gossip/DHT.
- **Slide 14 (Traction & Roadmap — 30s):** Show velocity: 8 crates shipped already; clear 6-month (`v0.5.0`) and 18-month (`v1.0` + break-even) milestones.
- **Slide 15 (Capital Ask & Partnership Invite — 35s):** Close clearly on the **\$400K Pre-Seed (18-mo runway)** alongside the **\$50k–\$150k 0%-Equity Grant Track** and Hardware/B2B design partner invites.

---

## 4. Plain-English Business Model, Zero-CapEx Server Specs & Financial Forecast

> *Note: All forward projections below are illustrative bottoms-up scenario estimates designed for investor & partner planning, not guaranteed financial results.*

### 4.1 Zero Hardware CapEx: Plain-English Breakdown of Engine #1 & Engine #2

| Question | #1 Managed "Business Vaults" (\$49–\$199/mo) | #2 Enterprise On-Prem SLAs (\$3.5k–\$10k/yr) |
| :--- | :--- | :--- |
| **Plain-English Explanation** | A "1-click Always-Online Seedbox" for creators, agencies & SMBs who don't want to leave a PC awake 24/7 or manage Linux. | White-glove setup (2–4 hrs) + annual vendor support contract for companies running LocalPeer **inside their own private network**. |
| **Do we buy hardware (CapEx)?** | **NO (\$0 CapEx).** We rent monthly bare-metal servers from **Hetzner / OVHcloud / Netcup** ONLY as paying customers sign up. | **NO (\$0 CapEx AND \$0 Server OpEx).** Runs 100% on the customer's existing Linux, Kubernetes, Mac Mini, NAS, or private VPC. |
| **Exact Server Specs & Cost** | 1× Hetzner Dedicated Box: AMD Ryzen/Xeon, 64 GB RAM, 2×20 TB RAID-1 (20 TB usable), 1–10 Gbps unmetered = **~\$75–\$120/mo**. Two boxes (US + EU) = **~\$180–\$240/mo total**. | **\$0 server cost** to LocalPeer (customer owns and pays for their own infrastructure). |
| **How Many Customers per Box?** | **25–40 paying channels per rented box** (`localpeerd` is pure Rust, uses ~100 MB RAM/channel, zero cloud transcoding). | Unlimited seats on customer's own hardware. |
| **Unit Economics Math** | **25 clients × \$99/mo = \$2,475/mo revenue** minus **~\$240/mo server rent** & Stripe fees → **~\$2,160/mo gross profit (~80–87% margin)**. | **\$5,000/yr contract** vs. a few hours of onboarding + priority support → **~90–95% gross margin** (saves buyer 70–90% vs. \$12k–\$60k/yr Vimeo/Wistia). |
| **Custody / Security Model** | **Non-custodial:** LocalPeer NEVER holds the customer's `LP1-...` private signing key—the Vault is strictly a high-speed 24/7 co-seeding mirror. | **100% air-gapped / sovereign:** Customer retains full control of keys, videos, encrypted team passes, and offline Whisper AI inside their firewall. |

*Only optional physical hardware spend:* **~\$1,500–\$2,500 one-time** for a small founder **desk test lab** (1× Apple Mac Mini M4 \$599 + 1× AMD Mini AI PC \$500 + 1× UGREEN NAS \$500) solely to test macOS, Linux, AMD AMF, and NAS releases before shipping.

---

### 4.2 Three Flexible Capital Tracks

| Track | Target Capital | Dilution | Runway & Primary Goal | Best Funding Sources |
| :--- | :---: | :---: | :--- | :--- |
| **Track A: Lean Grant + Bootstrap** | **\$50K – \$150K** | **0%** | **12–18 months:** Ship `v0.5.0` (multi-peer swarming, macOS/Linux/Docker, Umbrel/CasaOS stores, security audit). | NLnet / NGI Zero, Sovereign Tech Fund, Protocol Labs, GitHub Sponsors, Hardware Affiliates |
| **Track B: Strategic Pre-Seed *(Recommended)*** | **\$350K – \$500K** *(Target: \$400K)* | **~10–15% SAFE** | **18 months (~\$22.2K/mo avg burn):** Ship `v0.5.0` → `v1.0`, launch Managed Business Vaults, reach **break-even (~Month 16–20)**. | Technical Angels, Open-Source / Dev-Tool Pre-Seed Funds, Hardware/Privacy Strategic Investors |
| **Track C: Institutional Seed *(Post-Traction)*** | **\$1.5M – \$2.5M** | **~15–20%** | **24 months** *(raise only after hitting 50k+ nodes & \$15k+ MRR)*: Scale Enterprise sales, global managed Vault/Relay network, OEM pre-installs. | Open-Core Infrastructure VCs (e.g., OSS Capital, Heavybit, Amplify, Boldstart) |

### 4.3 Detailed Use of Funds — \$400K Pre-Seed (18 Months)

| Category | Allocation | Amount | Monthly Avg | Concrete Deliverables |
| :--- | :---: | ---: | ---: | :--- |
| **Core Engineering & Product** | 60% | \$240,000 | \$13,333 | Founder + 1 Sr. Rust/P2P Engineer: multi-peer swarming, `iroh-live` MoQ, macOS/Linux/iOS/Android, Managed Vault control plane, enterprise sub-keys. |
| **Creator, B2B & Hardware GTM** | 15% | \$60,000 | \$3,333 | Umbrel/CasaOS/NAS store launches, Mini AI PC creator co-marketing, demo production, B2B design partner onboarding. |
| **Security Audit, Legal & Signing** | 12% | \$48,000 | \$2,667 | Independent P2P/crypto audit (unlocks Fortune 500 trust), Apple/Windows code signing certs, trademark & dual-use safe-harbor counsel. |
| **Infra, Relays & Hardware Test Desk** | 8% | \$32,000 | \$1,778 | Regional rented `iroh-relay` nodes (US/EU/APAC), starter rented Vault boxes, ~\$2K one-time Mac Mini M4 + Mini AI PC + NAS test bench. |
| **Working Capital Reserve** | 5% | \$20,000 | \$1,111 | Contingency buffer. |
| **TOTAL** | **100%** | **\$400,000** | **\$22,222** | **Operational break-even target by Month 18 (~180 Vaults + 15 SLAs)** |

### 4.4 Operating Cost Structure (LocalPeer vs. Cloud Video at 50,000 Active Users)

| Cost Line Item | Traditional Cloud Video Startup | LocalPeer (`iroh 1.5` P2P) |
| :--- | ---: | ---: |
| **Video Transcoding (4K / AV1 / Multi-Bitrate)** | \$12,000 / mo | **\$0 / mo** *(Creator local GPU)* |
| **Video Egress / CDN Bandwidth** | \$38,000 / mo | **\$0 / mo** *(~85–90% direct QUIC P2P)* |
| **AI Captions & Transcript Indexing** | \$3,500 / mo | **\$0 / mo** *(100% on-device Whisper + tantivy)* |
| **Strict-NAT Fallback Relays (~10–15% traffic)** | Included in CDN | **\$80 – \$200 / mo** *(3–4 stateless rented Hetzner/OVH `iroh-relay` boxes)* |
| **Code Signing, Domains, CI & Telemetry-Free Hosting** | \$1,500 / mo | **\$150 – \$250 / mo** |
| **TOTAL CORE MONTHLY INFRASTRUCTURE** | **~\$55,000 / mo** | **~\$250 – \$450 / mo (~99% savings)** |

### 4.5 3-Year Illustrative Bottoms-Up Revenue Projections

| Revenue Stream | Avg Unit Price | Year 1 (Base) | Year 2 (Base) | Year 3 (Base) | Year 3 (Breakout) |
| :--- | :---: | ---: | ---: | ---: | ---: |
| **Managed Business Vaults (SaaS)** | \$99/mo avg | \$24,000 *(20 accts)* | \$238,000 *(200 accts)* | \$950,000 *(800 accts)* | \$2,850,000 *(2,400 accts)* |
| **Enterprise On-Prem SLAs & Setup** | \$4.5k–\$6k/yr | \$18,000 *(4 deals)* | \$100,000 *(20 deals)* | \$360,000 *(60 deals)* | \$1,080,000 *(180 deals)* |
| **Hardware Affiliates & OEM Bundles** | 8–12% / \$25–\$60/unit | \$12,000 | \$85,000 | \$240,000 | \$750,000 |
| **Corporate Sponsors & OSS Grants** | \$250–\$2.5k/mo + grants | \$56,000 | \$90,000 | \$150,000 | \$320,000 |
| **TOTAL PROJECTED REVENUE** | **~80–85% Gross Margin** | **\$110,000** | **\$513,000** | **\$1,700,000** | **\$5,000,000** |
| **Est. Core Infra + Rented Vault COGS** | Relays + Rented Boxes | \$6,000 | \$24,000 | \$75,000 | \$220,000 |

---

## 5. Investor & Partner Q&A Cheat Sheet (Tough Questions Answered Cleanly)

1. **"Do we need to buy server racks or invest in hardware CapEx to sell Managed Business Vaults or Enterprise SLAs?"**
   - *Answer:* **No — \$0 hardware CapEx.** Managed Business Vaults run on cheap rented Hetzner/OVH bare-metal boxes (~\$180–\$240/month total for US+EU redundancy, hosting 25–30 paying clients at ~80–87% gross margin) that we rent *only* as customers sign up. Enterprise On-Prem SLAs run **100% on the customer's own existing servers** (\$0 CapEx and \$0 server cost to us, ~90–95% margin).
2. **"If the code is `MIT OR Apache-2.0`, what stops someone from forking it and stealing your business?"**
   - *Answer:* The same moat that built **Tailscale, Supabase, PostHog, and Red Hat** into billion-dollar open-core companies. Enterprises don't pay for hidden source code—they pay for **99.99% Managed Business Vault uptime, multi-region relay reliability, signed official installers, legal SLAs, security audits, and trusted ecosystem integrations (Umbrel, CasaOS, NAS OEMs)**. Meanwhile, `MIT OR Apache-2.0` eliminates procurement friction and turns developers into a free sales channel.
3. **"Why won't YouTube just crush you?"**
   - *Answer:* We aren't asking creators to leave YouTube—we're selling **Channel Insurance** alongside YouTube. YouTube's non-exclusive ToS permits parallel archiving and simulcasting, and YouTube will never offer zero-server P2P, 0% monetization cuts, or on-prem air-gapped corporate video vaults because doing so cannibalizes Google Ads and Google Cloud.
4. **"Can `iroh 1.5` handle a viral 100,000-viewer spike?"**
   - *Answer:* Yes, with our `v0.5.0`–`v0.6.0` scale milestones already mapped to exact files: multi-peer Bao chunk swarming + passive Cloudflare R2/Blossom fallback (`gateway.rs`), `iroh-live` Media-over-QUIC peer-tree fan-out (`live.rs`), regional self-hosted `iroh-relay` boxes, and `#topic`-sharded gossip/DHT (`discovery.rs`).
5. **"What about DMCA / copyright liability?"**
   - *Answer:* LocalPeer is pure open-source dual-use publishing software—legally identical to **OBS Studio, Blender, qBittorrent, and Git**. We operate zero central video servers, store zero user media on project servers, include built-in cryptographic **pHash provenance** and a **Human-to-Human Copyright Dispute Inbox** directly inside Creator Studio, and never market piracy or YouTube scraping.
