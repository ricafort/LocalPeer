# `@localpeerdemos` — 8-Episode Narrated Demo Video Production Scripts

> **Purpose:** Complete step-by-step setup guide + word-for-word timed audio narration scripts & screen-click shot lists to record 8 crisp feature walkthroughs, publish them directly to your official **`@localpeerdemos`** channel inside LocalPeer, and link them in [`docs/USER_MANUAL.md`](../docs/USER_MANUAL.md) + social launch posts!

---

## 0. Creating & Verifying Your Dedicated `@localpeerdemos` Channel (5-Minute Setup)

1. **Launch a separate vault** (keeps `@localpeerdemos` isolated from your personal channel):
   ```powershell
   .\LocalPeer.exe --data-dir C:\LocalPeerDemos --handle localpeerdemos --port 4785
   ```
2. **Back up its `LP1-...` Recovery Key** immediately (**Studio → 6. Customization → 1-Click Download Backup (.txt)**) and save it offline.
3. **Customize Profile:**
   - Display Name: `LocalPeer Official Demos`
   - Bio: `Official narrated walkthroughs, tutorials, and feature demos for LocalPeer — streaming 100% peer-to-peer over iroh 1.5.`
   - Enable **Public P2P Network Discovery**.
4. **Verify `@ricafort.github.io`:** Generate your `localpeer.json` proof in **Studio → 6. Customization → Official Channel Verification**, save it into `docs/.well-known/localpeer.json` in this repo, push to GitHub, and click **Verify Live Now**!
5. **Recommended OBS Recording Settings:**
   - Canvas & Output: **1920×1080 @ 60 fps** (or 30 fps for ultra-small 10–25 MB P2P files!)
   - Encoder: **NVENC AV1 / H.264**, CQP `20` (crisp UI text!)
   - Audio: 48 kHz, -14 LUFS loudness, slight noise suppression (`RNNoise`)
   - Browser zoom: `110%` so buttons & labels read super clearly on phones too!

---

## Episode 1 — Welcome to LocalPeer: Zero-Server P2P Video in 90 Seconds
- **Target Length:** ~90 seconds | **Tags:** `localpeer, opensource, tutorial, p2p`

| Time | On-Screen Action | Spoken Audio Narration |
| :--- | :--- | :--- |
| **0:00–0:15** | Show LocalPeer **Home Feed** in Obsidian Cinema dark theme; hover over the custom peer-prism logo and switch themes (`Obsidian Cinema` → `Midnight Slate` → `Daylight Light` → back to `Obsidian Cinema`). | *"Welcome to LocalPeer — a 100% open-source, zero-server peer-to-peer video platform, Creator Studio, and live streaming app built in pure Rust on `iroh 1.5`. No central servers, no cloud hosting bills, and no automated AI bans."* |
| **0:15–0:40** | Click a video card → **Watch Page** opens → immediately scrub to 3 different timestamps on the timeline; switch quality in the **Quality Switcher**; toggle **Theater Mode (`T`)**. | *"Every video streams directly peer-to-peer over QUIC using BLAKE3-verified Bao byte ranges. Watch how scrubbing mid-file responds in about a second without waiting to download the whole file—and you can switch qualities without losing your timestamp."* |
| **0:40–1:05** | Click the **Creator Handle** → open the **Channel Page** showing underlined tabs (`Home | Videos | Shorts | Posts | Asset Drops`), transparent Likes/Dislikes, and threaded comments. | *"Everything a creator needs lives under one cryptographic channel: 4K videos, Shorts, Markdown devlogs, signed asset downloads, and live streaming—all with a zero-percent platform cut."* |
| **1:05–1:30** | Open **Subscriptions** showing FreeTube/NewPipe/Takeout import, then hover over the top-right `HW: av1_nvenc` & `Online` pills. | *"You don't even have to leave YouTube—LocalPeer runs alongside it as free Channel Insurance. Subscribe to `@localpeerdemos` right here inside LocalPeer for quick two-minute walkthroughs of every feature!"* |

---

## Episode 2 — 60-Second Channel Insurance: Recovery Key & YouTube Lifeboat Link
- **Target Length:** ~90 seconds | **Tags:** `tutorial, security, backup, youtube`

| Time | On-Screen Action | Spoken Audio Narration |
| :--- | :--- | :--- |
| **0:00–0:20** | Open **Studio → 1. Dashboard** showing the backup reminder banner. | *"Because LocalPeer has zero central servers, nobody can ban your channel—and nobody holds a 'Forgot Password' button if your hard drive dies. Let's insure your channel in sixty seconds."* |
| **0:20–0:50** | Click **1-Click Download Backup (.txt)** and click **Print Paper Recovery Card** (showing the livestream-safe flow without exposing secrets on stream). | *"Click '1-Click Download Backup' to save your checksummed `LP1` Recovery Key offline—or print a clean Paper Recovery Card. Notice you don't even have to reveal the key on screen, so it's completely safe while screen-sharing. Store it in your password manager or offline safe, and never share it."* |
| **0:50–1:15** | Navigate to **Studio → 6. Customization** → click **Copy Lifeboat Tag** (`localpeer:@yourhandle#tag`). | *"Step two: copy your one-line YouTube Lifeboat Link and paste it into your YouTube About bio while your channel is active. If an automated strike ever removes your YouTube page, viewers with LocalPeer or the Browser Companion are automatically routed right back to your live P2P channel."* |
| **1:15–1:30** | Show the **Restore Identity** box briefly. | *"Need to move to a new PC? Paste your `LP1` key into Restore Identity and restart—your exact handle, channel ID, and subscribers follow you forever."* |

---

## Episode 3 — Publishing 4K Video (Local GPU AV1), Multi-Quality & Takeout Import
- **Target Length:** ~2 minutes | **Tags:** `tutorial, studio, av1, hardware`

| Time | On-Screen Action | Spoken Audio Narration |
| :--- | :--- | :--- |
| **0:00–0:20** | Click **+ Create** in the top bar; highlight the `HW: av1_nvenc` / GPU encoder badge. | *"Publishing on LocalPeer costs zero cloud transcoding fees because encoding runs locally on your own GPU—NVIDIA NVENC, AMD AMF, Intel Quick Sync, or Apple VideoToolbox."* |
| **0:20–0:55** | Select a sample `.mp4`, add title, `#topic` tags (`local-ai`, `hardware`), thumbnail, and show the optimization dropdown (**Keep Original** / **Local GPU AV1** / **Multi-Rendition**). | *"Drop your video, pick a thumbnail, and add hashtag topics—those tags automatically broadcast your video into sharded `#topic` discovery rooms. Keep your original master file for instant zero-reencode publishing, or pick Multi-Rendition to generate selectable quality tiers automatically."* |
| **0:55–1:25** | Click **Publish**, show it appearing immediately in **Studio → 2. Content** with its verified `BLAKE3` hash, then open **Watch** and switch quality. | *"LocalPeer hashes every byte with BLAKE3, signs the manifest with your Ed25519 key, and starts seeding immediately—no twenty-minute YouTube processing queue and no surprise bitrate crushing."* |
| **1:25–2:00** | Show **Batch Import** (Google Takeout `.zip` & local Masters folder) and **Outbox Auto-Sync**. | *"Already have hundreds of YouTube videos? Export Google Takeout while your channel is active and drop the `.zip` into Batch Import—or point LocalPeer at your local Renders folder so every new edit publishes automatically."* |

---

## Episode 4 — Going Live Like YouTube Live: OBS RTMP, Live Chat & 0%-Cut Donations
- **Target Length:** ~2 minutes | **Tags:** `tutorial, livestream, obs, monetization`

| Time | On-Screen Action | Spoken Audio Narration |
| :--- | :--- | :--- |
| **0:00–0:25** | Click **Go Live** → open **Studio → Go Live (OBS / Web)**; highlight `rtmp://127.0.0.1:19350/live`, Stream Key, and optional Simulcast RTMP field. | *"LocalPeer includes a full live streaming control room that works with OBS Studio or straight from your browser. Point OBS to your local RTMP ingest—and optionally add a second RTMP URL to simulcast to Twitch or YouTube using a single GPU encode."* |
| **0:25–0:55** | Show the **Live Watch Page**: live video player, viewer count pill, live chat messages (press `Enter` to send), and creator inline **Pin** / **Hide** buttons. | *"Viewers get real-time signed live chat with live viewer counts, and creators can pin or hide messages right inside the chat room without ever needing a central moderator server."* |
| **0:55–1:30** | Open the **$ SuperChat** tip drawer in chat, show **Studio → Go Live → Donation Webhooks** (Ko-fi & Stripe secret token), and trigger a test alert showing the color-coded SuperChat banner + `/obs-overlay`. | *"Best of all: zero-percent cut donations. Connect your own Ko-fi or Stripe webhook with a secret token—verified tips light up in color-coded SuperChat tiers inside chat and fire cryptographically verified alerts directly onto your transparent OBS Browser Source overlay."* |
| **1:30–2:00** | Click **End Broadcast** and show the finalized permanent VOD replay appearing automatically in Content. | *"And the second you click End Broadcast, LocalPeer stitches all two-second live segments straight on disk—using almost zero RAM even on a six-hour 4K stream—into a permanent VOD replay."* |

---

## Episode 5 — 0%-Cut Monetization: Sponsor Swaps, `XChaCha20` Passes & Asset Drops
- **Target Length:** ~90 seconds | **Tags:** `tutorial, monetization, sponsors, creator`

| Time | On-Screen Action | Spoken Audio Narration |
| :--- | :--- | :--- |
| **0:00–0:25** | Open **Studio → 5. Earn & Sponsors** → fill in **Hot-Swappable Sponsor Banner** and click **Activate Across Catalog**. | *"On traditional platforms, baked-in sponsor reads go stale forever and platforms take thirty to forty-five percent of memberships. In LocalPeer, enter your active sponsor once and click Activate Across Catalog—every video in your entire back catalog updates instantly with zero re-encoding."* |
| **0:25–0:60** | Scroll to **0%-Cut Encrypted Memberships (`XChaCha20-Poly1305`)**, enter a supporter's `ChannelId`, tier (`supporter`), `30` days, click **Issue Membership Pass**. | *"Want supporter-only videos or private corporate training? Publish under a member tier—LocalPeer encrypts the video locally with `XChaCha20-Poly1305`, and you issue an X25519-sealed pass token directly to paying fans or teammates. Only their key can decrypt it—zero platform fees."* |
| **1:00–1:30** | Click **Posts** (Markdown Devlog) and **Asset Drops** (`.zip` / `.blend` / game build with BLAKE3 badge). | *"You can also publish formatted Markdown devlogs and signed downloadable asset drops—like Blender files, sample packs, or game builds—replacing Patreon and Gumroad in one unbannable hub."* |

---

## Episode 6 — Anti-Impersonation: Free `✓ Verified @domain`, Lookalike Shield & `pHash`
- **Target Length:** ~90 seconds | **Tags:** `tutorial, security, verification, copyright`

| Time | On-Screen Action | Spoken Audio Narration |
| :--- | :--- | :--- |
| **0:00–0:25** | Open **Studio → 6. Customization → Official Channel Verification**; type a domain (`ricafort.github.io`) and click **1. Save & Generate Proof**. | *"How do viewers know you're the real creator with no central username registry? LocalPeer uses a three-layer shield. First, your handle has a cryptographic `#tag`. Second, you can verify your own domain—or a free GitHub Pages site—in sixty seconds."* |
| **0:25–0:55** | Show **Option A (`/.well-known/localpeer.json`)** and **Option B (DNS TXT `_localpeer.<domain>`)**, then click **2. Verify Live Now** showing the green `✓ Verified @domain` badge. | *"Download the signed `localpeer.json` file to your site or add one DNS TXT record, then click Verify Live Now. Every viewer immediately sees your cryptographic Verified Domain badge—impossible for an impersonator to forge."* |
| **0:55–1:30** | Show **Studio → 4. Community → Copyright Dispute Inbox** and mention Lookalike Shield + `pHash` originality badges. | *"And if someone tries to mimic your name or re-upload your video, LocalPeer's Lookalike Shield and perceptual hash (`pHash`) provenance flag the copy locally—while our Dispute Inbox lets real humans resolve copyright questions directly."* |

---

## Episode 7 — 100% Offline AI Studio & 9 Built-In MCP Agent Tools
- **Target Length:** ~2 minutes | **Tags:** `tutorial, local-ai, whisper, mcp`

| Time | On-Screen Action | Spoken Audio Narration |
| :--- | :--- | :--- |
| **0:00–0:30** | Show a video playing with `.vtt` subtitles toggled ON and clickable chapter markers on the timeline. | *"Every AI feature in LocalPeer runs one hundred percent locally on your own hardware—zero cloud API bills and zero leaking private videos to third-party AI servers."* |
| **0:30–1:05** | Type a specific spoken phrase from the video into the **Top Search Bar** and show `tantivy` instantly returning the matching video. | *"Drop a local Whisper model into your data folder to generate `.vtt` captions and auto-chapters offline. Our embedded `tantivy` engine indexes every word of spoken dialogue so viewers and teams can search inside hundreds of hours of video instantaneously."* |
| **1:05–1:35** | Show the **Advisory Local Spam Shield** toggle (noting direct subscriptions always bypass heuristic filters). | *"Our Local Spam Shield runs strictly client-side—flagging spam locally without ever globally banning any account or hiding creators you chose to follow."* |
| **1:35–2:00** | Briefly show a terminal/IDE listing `localpeerd`'s 9 MCP tools (`localpeer_status`, `localpeer_analytics`, `localpeer_vault_stats`, `localpeer_live_status`, `localpeer_publish_post`, etc.). | *"And for developers and studios, `localpeerd` exposes nine native MCP tools so your local AI agents can inspect swarm health, check vault budgets, swap sponsors, or publish devlogs automatically."* |

---

## Episode 8 — 24/7 Seedboxes & Scaling: Mac Mini, Mini PC, Custom `iroh-relay` & Blossom Mirrors
- **Target Length:** ~2 minutes | **Tags:** `tutorial, selfhosted, homelab, scaling`

| Time | On-Screen Action | Spoken Audio Narration |
| :--- | :--- | :--- |
| **0:00–0:30** | Show `deploy/umbrel/localpeer`, `deploy/casaos/localpeer`, and `docker-compose.yml` (or a terminal running `localpeerd --mirror`). | *"Want your channel streaming 24/7 while your laptop sleeps? Run headless `localpeerd` on a five-watt Apple Mac Mini, an Intel N100 Mini PC, a NAS, Umbrel, CasaOS, or a five-dollar VPS—it uses tiny RAM and keeps your entire BLAKE3 catalog pinned online."* |
| **0:30–1:10** | Open **Studio → 6. Customization → Network Scale**; highlight **Relay Mode (Custom Self-Hosted `iroh-relay`)**, **Passive Blossom/R2 Mirrors**, and **Join `#topic` Shard**. | *"Need to handle viral spikes or strict corporate firewalls? First, fans who subscribe automatically co-seed chunks using our multi-peer Bao swarming—keeping videos playable even if the creator goes offline. Second, you can paste a passive Cloudflare R2 or Blossom HTTP mirror URL—every viewer still verifies every byte with BLAKE3."* |
| **1:10–1:40** | Show `deploy/iroh-relay/docker-compose.yml` briefly. | *"Third, communities and companies can deploy their own stateless TLS `iroh-relay` in one Docker command and point LocalPeer straight to it—never depending on public relays."* |
| **1:40–2:00** | Return to **Home** showing `@localpeerdemos` and the `ricafort.github.io/LocalPeer` URL. | *"Everything is dual-licensed MIT and Apache-2.0. Download the latest release at `github.com/ricafort/LocalPeer`, subscribe to `@localpeerdemos`, and take back ownership of your videos!"* |

---

## Episode 9 — Staying Safe on LocalPeer: Spotting Scammers, Family & Workplace Guide
- **Target Length:** ~2m 35s | **Tags:** `localpeer, safety, family, anti-scam, privacy, tutorial`
- **Rendered File:** `E:\LocalPeerDemos\rendered_episodes\ep09_safety_and_family_guide.mp4`
- **Topics Covered:** Built-in safety shields & Recovery Key rule, spotting scammers/impersonators in 3 seconds (`@handle#TAG`, `✓ Verified @domain`, Lookalike & `pHash` alerts), protecting children & teens from groomers (zero unsolicited DMs, zero profiling), protecting older loved ones, friends & colleagues, copyright responsibility, and emergency resources.

---

## Episode 10 — Legal Compliance & 7-Layer Illegal Content Prevention (AU/US/UK/EU)
- **Target Length:** ~2m 20s | **Tags:** `localpeer, compliance, safety, architecture, legal`
- **Rendered File:** `E:\LocalPeerDemos\rendered_episodes\ep10_legal_compliance_and_safety.mp4`
- **Topics Covered:** Neutral open-source tool posture (`MIT OR Apache-2.0`, zero central servers, 0% cut, 100% on-device AI), multi-jurisdiction legal alignment (Australia eSafety/Class 1A/Digital Duty of Care Act 2026, US `18 U.S.C. § 2258A` & DMCA, UK Online Safety Act 2023, EU DSA & TCO), 8-platform safety benchmark, and LocalPeer's 7 defense layers.

---

## Episode 11 — How & When to Use Safety Shields, Trusted Discovery & 1-Click Reporting (`v0.7.2`)
- **Target Length:** ~2 minutes | **Tags:** `localpeer, tutorial, safety, reporting, family, privacy`
- **Rendered File:** `E:\LocalPeerDemos\rendered_episodes\ep11_how_to_use_safety_and_reporting.mp4`

| Time | On-Screen Action | Spoken Audio Narration |
| :--- | :--- | :--- |
| **0:00–0:20** | Show **Discover** header with the green **`Trusted Only ✓`** pill enabled by default. | *"LocalPeer protects your device out of the box with zero central servers. Here is a quick two-minute guide on how and when to use every safety control shipped in version zero-point-seven-two."* |
| **0:20–0:45** | Toggle **`Trusted Only ✓`** → **`All Public (Unverified)`** and point to a **0-Trust Click-to-Preview** thumbnail placeholder. | *"First: Trusted Discovery. By default, Discover shows only your own videos, subscriptions, verified domain channels, two-hop Web-of-Trust peers, and LAN peers. If you switch to All Public to explore brand-new unverified creators, LocalPeer still never auto-downloads a stranger's thumbnail onto your disk until you explicitly click to preview—and even then, it is fetched ephemerally and never pinned."* |
| **0:45–1:15** | Show the **Watch Page → `Report Illegal`** button and open the **Block, Purge & Report** modal; highlight the 3-way decision guide (**Mute** vs **Safe Mode Blur** vs **Report Illegal**). | *"Second: knowing which button to click. Use Mute or Safe Mode Blur for annoying spam or unlabeled adult content. If you ever encounter serious illegal material—like child exploitation or extreme violence—click Report Illegal on the Watch Page. LocalPeer immediately refuses the BLAKE3 hash, multi-frame visual hash, and channel ID, physically wipes any cached bytes from your disk within two seconds, and creates a metadata-only forensic receipt—never sending media bytes to developers—with direct links to eSafety, ACCCE, NCMEC, IWF, and INHOPE."* |
| **1:15–1:40** | Show **Studio → 6. Customization → Zero-Server Safety Suite**: **Family / Kids PIN Mode**, **Safe Mode Default**, and **Safety Labelers** (`--opaque` BadBits lists). | *"Third: protecting shared or kids' devices. Open Studio, Customization, Zero-Server Safety Suite to turn on Family PIN Mode—locking the app strictly to parent-allowlisted channels with search, comments, and external links disabled. Community stewards can also sign double-hashed BadBits opaque refusal lists via `localpeerd safety sign-label-list --opaque` so subscribers stay protected without raw illegal hashes ever appearing on the wire."* |
| **1:40–2:00** | Show summary card pointing to `docs/USER_MANUAL.md` §12, `docs/SAFETY_GUIDE.md`, and `localpeerd safety block-and-report`. | *"Every control works in the desktop app, the headless seedbox CLI, and MCP agent tools. Check the User Manual and Safety Guide in the LocalPeer repo anytime for step-by-step checklists."* |
