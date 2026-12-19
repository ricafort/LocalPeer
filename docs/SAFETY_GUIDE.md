# LocalPeer — Viewer, Creator & Family Safety Guide

> **Plain-English Guidelines & Practical Tips to Avoid Scammers, Impersonators, Groomers & Unwanted Content**
>
> **Watch the Safety & How-To Videos Inside LocalPeer (`@localpeerdemos`):**
> - [Ep 9 — Staying Safe on LocalPeer (Scammers, Family, Workplace & Copyright)](https://ricafort.github.io/LocalPeer/#watch/d7d9f918c53603d278bf0582d5fa3281eace1e8dad467ccd963d6905b6ad428a/416e20b612968816f0b83e98979d05423a063f677b18bfc41356d15687a6b406)
> - **Ep 10** (*Legal Compliance & 7-Layer Architecture*) & **Ep 11** (*How & When to Use Safety Shields, Trusted Discovery & 1-Click Reporting*) — see [`USER_MANUAL.md` §1 & §12](./USER_MANUAL.md#12-trust-safety-anti-scam--protecting-your-family-friends--colleagues) and [`LEGAL_COMPLIANCE_AND_SAFETY.md`](./LEGAL_COMPLIANCE_AND_SAFETY.md).
>
> LocalPeer is 100% zero-server, open-source (`MIT OR Apache-2.0`) software. Because no corporation controls a central kill-switch, **your safety is protected by cryptographic identity, architectural safeguards (zero unsolicited DMs, zero user profiling), and simple client-side controls you own completely.**

---

## 1. Quick Golden Rules (Read in 30 Seconds)

1. **Never share your `LP1-...` Recovery Key with anyone.** No LocalPeer developer, sponsor, or "support agent" will EVER ask for your recovery key or 12-word passphrase.
2. **Check the `#TAG` and `✓ Verified @domain` before tipping or buying.** Display names can look similar; cryptographic `@handle#TAG` and `✓ Verified @domain` badges cannot be faked.
3. **Never trust giveaway comments asking you to message WhatsApp, Telegram, or Discord.** Real creators do not ask winners to pay "shipping fees" or send crypto/seed phrases.
4. **You ONLY co-seed channels you explicitly Subscribe to.** LocalPeer never secretly stores or relays random strangers' videos from the internet.
5. **Zero unsolicited private DMs.** Strangers cannot secretly slide into your (or your child's) private inbox on LocalPeer.

---

## 2. How to Spot & Avoid Scammers, Phishers & Impersonators

Scammers rely on copying a popular creator's name and profile photo. LocalPeer includes a **3-Layer Anti-Impersonation Shield** — here is how to use it every time:

### Tip A — Always Check the Cryptographic Identity
- **Layer 1 (`@handle#TAG`):** Every channel has a permanent 4-character suffix derived from its Ed25519 key (for example, `@localpeerdemos#tzcz`). Even if a scammer copies the name `localpeerdemos`, their `#TAG` and 64-character `ChannelId` will be different.
- **Layer 2 (`✓ Verified @domain`):** Legitimate creators, newsrooms, and brands link their channel to their real website via `.well-known/localpeer.json` or DNS TXT. Always look for the green **`✓ Verified @domain`** badge before sending tips, buying memberships, or trusting a sponsor link.
- **Layer 3 (`⚠ Unverified Lookalike` & `⚠ Earlier Original Detected`):**
  - If LocalPeer shows **`⚠ Unverified Lookalike`**, a newer channel is mimicking an established creator — do **not** send them money!
  - If LocalPeer shows **`⚠ Earlier Original Detected (pHash)`**, the video is a re-upload of an older creator's video (often used by freebooters to overlay fake crypto QR codes). Click through to the **original creator** instead.

### Tip B — Common Scam Red Flags (Instant Walk-Away List)
- **Fake Giveaway Replies:** *"Congrats! Text me on Telegram/WhatsApp to claim your prize!"* → **100% scam.**
- **Double-Your-Crypto / QR Code Overlays:** Any livestream or re-uploaded interview promising to double Bitcoin/ETH/SOL → **100% scam.**
- **Fake "Support" Asking for `LP1-...` Key or Remote Desktop Access:** LocalPeer has no central account support and will never ask for your key or remote access.
- **Suspicious Links in Comments:** Only click sponsor/tip buttons from the creator's signed **Sponsor Card** or **Support / Tip Drawer**, never random shortened links pasted by strangers in comments.

---

## 3. Keeping Kids & Families Safe (Stopping Groomers & Unwanted Content)

LocalPeer is **architecturally safer for families** than algorithm-driven social networks:
- **No Unsolicited Private DMs:** Predators cannot secretly isolate children in private DMs — there is no global stranger inbox.
- **Zero User Profiling or Tracking:** LocalPeer collects **zero ages, zero real names, zero locations, zero friend lists, and zero watch histories** on any server. Predators cannot search for or browse minor accounts.
- **Zero Free Algorithmic Rabbit Holes:** LocalPeer does not run engagement-bait recommendation engines that push kids toward extreme or unsafe channels.

### Practical Checklist: How to Protect Yourself & Your Children Every Day

#### For Parents Protecting Children & Teens
1. **Curate Subscriptions Together:** Only subscribe to known, **`✓ Verified @domain`** educational and family-friendly channels. Review the **Subscriptions** list periodically.
2. **Teach the "Never Move Off-Platform" Rule (Key Groomer Red Flag):** Predators almost always try to move a child out of public comments/live chat into private apps (*"Add me on Discord / Snapchat / WhatsApp / Telegram — I'll send you free skins or a gift!"*). Make it a strict house rule: **never add strangers from video comments on private chat apps.**
3. **Zero Personal Info in Comments or Live Chat:** Teach children never to share their real full name, age, school name, neighborhood/city, phone number, daily schedule, or photos in any public comment or livestream chat.
4. **Watch for Grooming Warning Signs:** Secrecy (*"Don't tell your parents"*), excessive flattery, offers of free money/gift cards/in-game items, or adults asking for private photos/video calls are immediate red flags. Talk openly with your child so they never feel afraid to show you something weird.
5. **Keep Shared Devices in Common Areas & Keep Safe Shields On:** Leave LocalPeer's 100% on-device **Advisory Spam & NSFW Shield** enabled, and keep **Auto-Pinning** limited to your approved Subscriptions list.
6. **Enable PIN-Protected Family / Kids Mode (`Studio → 6. Customization → Zero-Server Safety Suite`):** Enter a 4–16 character parent PIN and comma-separated allowlisted `ChannelId`s, then click **Lock Family Mode**. This locks viewing strictly to parent-approved channels, hides comments and external links, and disables global search 100% locally on the device (stored only as a salted 65,536-round `BLAKE3` hash).

#### For Loved Ones, Older Family Members, Friends & Colleagues
1. **Protecting Parents, Grandparents & Less-Technical Loved Ones:**
   - **Watch Out for AI Deepfake & "Urgent Support / Giveaway" Scams:** Scammers re-upload clips of famous people or news anchors promising "investment returns" or "tech support." Show loved ones how to check for the green **`✓ Verified @domain`** badge and warn them to **close any video asking for gift cards, crypto transfers, bank logins, or remote desktop apps (AnyDesk/TeamViewer)**.
   - **Pre-Subscribe Trusted Channels for Them:** Set up their LocalPeer Subscriptions list with verified family, news, hobby, and educational channels so their Home feed stays clean and familiar.
   - **Share Private Family Videos Safely:** Use **`XChaCha20-Poly1305` Passes** (`LP_PASS1`) to share birthdays, graduations, and home videos strictly with invited family members — zero public cloud exposure!
2. **Protecting Friends:**
   - **Verify Before Forwarding Links:** Before sending a `#watch/...` link or sponsor deal to friends, check the creator's **`@handle#TAG`** and make sure no **`⚠ Unverified Lookalike`** or **`⚠ Earlier Original Detected`** warning appears.
   - **Never Share Sensitive Keys in Group Chats:** Remind friends that `LP1-...` is a private key (never share it!), while a 64-character `ChannelId` is safe to share publicly so friends can subscribe.
3. **Protecting Colleagues & Workplace Teams:**
   - **Verify `@company.com` Before Accessing Internal Training:** Confirm your organization's green **`✓ Verified @company.com`** badge before opening confidential videos or downloading internal Asset Drops.
   - **Never Run Unverified Executables:** Treat `.exe`, `.msi`, `.dmg`, or script downloads from strangers just like unknown email attachments — only download Asset Drops from cryptographically verified colleagues/publishers.
   - **Keep Sensitive Meetings Off Cloud AI:** Use LocalPeer's **100% offline local Whisper + `tantivy`** search and encrypted `XChaCha20` team passes so proprietary company talks never leave your office network.

#### For Adults Protecting Themselves (Privacy, Finances & Devices)
1. **Guard Your Identity & Wallet:** Never paste your `LP1-...` recovery key, crypto seed phrase, or bank login anywhere. Only send tips or buy memberships through a **`✓ Verified @domain`** creator's signed **Support / Tip Drawer**.
2. **Verify Before Clicking External Links:** Hover over URLs to inspect the real domain before clicking. Never download executable `.exe` / `.dmg` / `.sh` files from unverified strangers — stick to trusted, verified creators and inspect SHA-256 / BLAKE3 hashes.
3. **Separate Personal & Creator Vaults:** Keep your personal watching vault separate from any public business/creator channel (via `--data-dir`), and never reveal sensitive local paths or keys while screen-sharing or livestreaming.
4. **Control Your Disk & Network:** Remember that direct P2P QUIC connects peers directly (it is **not** a Tor anonymity network). Subscribe only to channels you actually want to co-seed, and use **Storage Vault Manager** to cap or clear cached blobs anytime.

---

## 4. Avoiding Unwanted, Mature (`18+`) or Harmful Content — How & When to Use Each Control

- **Keep `Trusted Only ✓` Enabled in Discover (Default in `v0.7.2+`):** By default, Discover shows only your own videos, subscriptions, **`✓ Verified @domain`** channels, 2-hop Web-of-Trust peers, and LAN peers. Unverified anonymous burner keys are quarantined unless you explicitly toggle **All Public (Unverified)**.
- **0-Trust Click-to-Preview Thumbnails:** When browsing unverified channels, LocalPeer **never** auto-downloads remote thumbnails onto your disk. You see a local placeholder until you explicitly click **Preview Thumbnail** (fetched ephemerally via `TempTag`, never pinned, with `Cache-Control: private, no-store`).
- **On-Device Visual NSFW Bait-and-Switch Guard (`v0.7.3+`):** Even if an unverified uploader hides explicit imagery behind a clean title (like `"gts6"`) and a clean opening frame, LocalPeer's 100% local `64×64` frame guard inspects sampled playback frames on your device (zero cloud calls), auto-pausing and blurring behind **Reveal & Continue Watching** or **Block, Purge & Report Illegal** — while **never** touching channels you subscribed to. Studio also runs an 8-frame offline check on publish (`localpeerd safety scan-visual` / MCP `localpeer_safety_scan_visual`) to auto-tag unlabeled explicit uploads with `#nsfw`.
- **Composable Opt-In Safety Labelers & Safe Mode (`Studio → 6. Customization → Zero-Server Safety Suite`):** Keep **Safe Mode Default** checked to blur NSFW/scam items from unknown channels, and paste any trusted community steward's Ed25519-signed `SafetyLabelList` JSON (including IPFS `BadBits`-style double-hashed `--opaque` refusal lists) to block unwanted or illegal hashes automatically across playback, HTTP gateway (`451`), QUIC transport, and Auto-Pinning.
- **Clear Cached Blobs Anytime:** Open **Studio → 6. Customization → Storage Vault Manager** to adjust your Auto-Pin budget (`0 GiB – 500 GiB`), disable Auto-Pinning, or click **Clear Cached Fan Blobs** (always keeps your own uploaded videos untouched).
- **Mute vs. Block & Purge:** Use **Mute** for channels you simply dislike. For serious illegal material, always use **1-Click "Block, Purge & Report"** (Section 7 below) so any cached bytes are physically erased from `FsStore`, SQLite, and `tantivy` within 2 seconds.

---

## 5. Creator Safety Checklist (Protecting Your Community & Reputation)

1. **Back Up Your `LP1-...` Key Offline Immediately:** Use **Studio → 1. Dashboard → Download Backup (.txt)** or **Print Paper Card** (never expose the key on a livestream!).
2. **Claim Your Free `✓ Verified @domain` Badge:** Takes 2 minutes using your website or free GitHub Pages (`username.github.io`) — immediately protects your fans from impersonators.
3. **Use Thread-Scoped Living-Room Moderation:** In **Studio → 4. Community** (or directly under any video / inside Live Chat), click **Hide** on scam bots, harassers, or phishing links, and **Pin / Heart** helpful community replies.
4. **Never Pay or Trust Unverified "Agency" Middlemen Asking for Keys:** Genuine sponsors and ad agencies ONLY need your public media kit, a normal destination URL (with UTM tag), and a promo code — never your LocalPeer vault or signing key.
5. **Keep Managed Seedboxes Keyless:** If you run a 24/7 seedbox (`localpeerd --mirror <YOUR_CHANNEL_ID>`) on a VPS or home NAS, **never** copy your private `identity.key` or `LP1-...` recovery key onto it.

---

## 6. Copyright, Original Content & Legal Responsibility

**Zero central servers does NOT make illegal uploads or copyright piracy legal.**

### What You May & May Not Publish
- **Allowed:** Original videos, tutorials, livestreams, journalism, music you created or properly licensed (e.g., Creative Commons / royalty-free), and lawful Fair Use commentary/criticism under applicable law.
- **Not Allowed / Unlawful:** Uploading full copyrighted Hollywood movies, TV shows, paid live sports broadcasts, commercial music albums, or any illegal material without authorization violates copyright and criminal laws in your country.
- **Uploaders Are Solely Responsible (Direct P2P Is NOT Tor):** LocalPeer connects peers directly over QUIC for fast 4K playback — it is **not** an anonymity network. Anyone seeding pirated or illegal files exposes their own IP/server directly to rights holders, ISP DMCA notices, and law enforcement.
- **Respecting Real Creators & Rights Holders:**
  - LocalPeer computes a **first-seen perceptual hash (`pHash`)** to detect stolen re-uploads (`⚠ Earlier Original Detected`) and redirect viewers back to the genuine original creator.
  - Rights holders can send cryptographically signed **`DisputeNotice`** takedown/attribution requests directly to a creator's **Studio → 4. Community → Dispute Inbox**.
  - Normal viewers **never** accidentally co-seed pirated movies from strangers because Auto-Pinning ONLY caches channels you explicitly subscribed to.

### Neutral Software & Limitation of Liability
LocalPeer is **100% free, open-source (`MIT OR Apache-2.0`), zero-server software** — just like a web browser, VLC, OBS Studio, Git, or qBittorrent:
- **Zero Central Hosting or Search Index:** LocalPeer developers do **not** host, store, index, moderate, or transmit third-party user videos on central servers.
- **0% Platform Cut:** LocalPeer developers earn **\$0** from any user's uploads, sponsors, tips, or memberships.
- **No Liability for Independent Third-Party Use:** Every user and publisher is solely responsible for ensuring their own broadcasts and files comply with applicable copyright and local laws. LocalPeer and its contributors are not responsible or liable for content created, stored, or shared by independent users.

---

## 7. Reporting Illegal Content & Emergency Resources (Zero-Custody 1-Click Flow)

Because LocalPeer is **direct P2P software (NOT Tor anonymity)** and has **zero central hosting servers**:
- **LocalPeer developers do not host, store, or control third-party videos** and never receive copies of user media.
- **If you ever encounter CSAM (Child Sexual Abuse Material), child exploitation/grooming, violent extremism/terrorism, or credible physical threats:**
  1. **Click `Report Illegal` on the Watch Page** (or run `localpeerd safety block-and-report --blob <HASH> --channel <CHANNEL_ID> --reason "..." --emit-opaque-list` on a headless seedbox):
     - LocalPeer immediately refuses the `BLAKE3` hash, multi-frame visual `dHash`, and `ChannelId` locally (blocking playback, QUIC serving, HTTP `451`, and Auto-Pinning).
     - LocalPeer **physically purges** any cached bytes from `iroh-blobs` `FsStore`, SQLite, and `tantivy` within 2 seconds so your device retains zero bytes.
     - LocalPeer generates a **metadata-only** `ZeroCustodyEvidenceReceipt` (`ChannelId`, `BlobHash`, `pHash`, timestamp — **never media bytes**) and optional **BadBits opaque** refusal list for your trusted followers.
  2. **Submit the metadata receipt directly to law enforcement and specialized authorities:**
     - **Australia:** [eSafety Commissioner](https://www.esafety.gov.au/report) & [AFP / ACCCE](https://www.accce.gov.au/report)
     - **United States / Global (CSAM & Child Exploitation):** [NCMEC CyberTipline](https://report.cybertip.org/)
     - **United Kingdom:** [Internet Watch Foundation (IWF)](https://report.iwf.org.uk/)
     - **European Union / International:** [INHOPE Member Hotlines](https://inhope.org/) or your local police / national cybercrime unit.
     - **Help & Deterrence Resources (Class 1A):** [Stop It Now!](https://www.stopitnow.org.au/) (Australia) / [Stop It Now! US/UK](https://www.stopitnow.org/).
  3. **Public Relay / Directory Abuse:** Any operator running a public `iroh-relay`, starter directory, or Managed Seedbox enforces a strict zero-tolerance Acceptable Use Policy against illegal content on their own servers.
