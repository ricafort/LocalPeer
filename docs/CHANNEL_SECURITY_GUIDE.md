# LocalPeer Channel Security, Recovery & Verification Guide

> **Plain-English Guide for Every Creator & Viewer**
> LocalPeer has **zero central servers, zero passwords, and zero AI account bans**.
> This 2-minute guide shows you how to protect your channel forever and stop impersonators with zero cost.

---

## Part 1 — Protect Your Channel Key (Do This First · 30 Seconds)

When you launch LocalPeer for the first time, it generates a private **Ed25519 cryptographic key** stored strictly on your computer (`%LOCALAPPDATA%\LocalPeer\identity.key` on Windows).

Because there is **no central company**, nobody can suspend your channel—**and nobody has a "Forgot Password" button if your hard drive dies.**

### How to Back Up Your `LP1-...` Recovery Key in 1 Click
1. Open LocalPeer → **Studio → 1. Dashboard** (or **6. Customization**).
2. Click **1-Click Download Backup (.txt)** *(safe while screen-sharing—never displays your secret key on screen!)* **OR** click **Print Paper Recovery Card**.
3. Store your backup in at least one safe offline location:
   - **Best:** A password manager (**1Password**, **Bitwarden**, **KeePassXC**)
   - **Great:** An encrypted USB drive or a printed paper card stored in a safe drawer
4. Delete the temporary `.txt` file from your `Downloads` folder once saved.

> **NEVER share your `LP1-...` key, show it on a livestream, or commit it to GitHub.** Anyone with your `LP1-...` key owns your channel.

### How to Restore Your Channel on a New PC
1. Install and open LocalPeer on your new computer.
2. Go to **Studio → 6. Customization → Channel Identity Recovery Key → Restore Identity**.
3. Paste your `LP1-...` Recovery Key (or 12+ word passphrase) and click **Restore Identity**.
4. Restart LocalPeer. Your exact `@handle#tag` and permanent `ChannelId` are immediately restored! *(Any previous key on that machine is safely backed up to `identity.key.bak.*`, and any stale `identity.keyring` marker is cleared automatically.)*

### Optional: OS Keychain Seed Protection (`v0.9.0+`)
On desktop computers, you can move your private 32-byte Ed25519 seed out of plaintext `identity.key` into your OS's native credential store (**Windows Credential Manager**, **macOS Keychain**, or **Linux keyutils**):
- **Studio UI:** Go to **Studio → 6. Customization → Recovery** and click **Move to OS Keychain**. Your disk folder keeps only a non-secret `identity.keyring` pointer, and the plaintext `identity.key` is overwritten with zeros and deleted.
- **Headless CLI:**
  ```bash
  localpeerd --vault <path> identity-status   # Check active storage backend
  localpeerd --vault <path> protect-key       # Move identity.key into OS keyring
  localpeerd --vault <path> unprotect-key     # Export back to 0600 identity.key (Docker/NAS portability)
  ```
- **Environment Controls:** Set `LOCALPEER_USE_KEYRING=1` to prefer the OS keyring for new vaults (with automatic fallback to `0600` `identity.key` when unavailable). Set `LOCALPEER_DISABLE_KEYRING=1` on headless Docker/NAS seedboxes or CI.

> **Important:** OS Keychain protection defends against copied/stolen vault folders, **not** a dead hard drive. Always keep an offline `LP1-...` backup too!

---

## Part 2 — Stop Impersonators & Verify Your Official Channel Name (60 Seconds · Free)

Because LocalPeer has no central username registry, anyone on their own PC could type your channel name as a display name. **LocalPeer protects you automatically with 3 Cryptographic Layers:**

### Layer 1 — Automatic Unique `#tag` (Built-In · Zero Setup)
- Every handle automatically gets a unique 4-character cryptographic tag derived from your Ed25519 key (example: **`@localpeer#4k9p`**).
- Even if a copycat names their channel `localpeer`, their tag will be completely different (e.g., `@localpeer#7z2q`).
- **Subscribers follow your permanent 64-hex `ChannelId`**, never the plain text name—so an impersonator can **never** hijack your subscribers or feed.

### Layer 2 — Official Verified Domain Badge (`✓ Verified @yourdomain.com` · Free!)
Proving you own a website or free GitHub Pages URL is the strongest proof on the internet—no impersonator can fake it.

#### Option A: Free GitHub Pages / Any Static Website (Easiest · $0/mo)
1. Go to **Studio → 6. Customization → Official Channel Verification**.
2. Enter your domain (for example, `ricafort.github.io` or `mychannel.com`) and click **1. Save & Generate Proof**.
3. Click **Download `localpeer.json`**.
4. Upload that file so it is reachable at:
   ```text
   https://<your-domain>/.well-known/localpeer.json
   ```
   *(If you use GitHub Pages from a `docs/` folder, place it at `docs/.well-known/localpeer.json` and commit/push!)*
5. Click **2. Verify Live Now** inside LocalPeer Studio. Your channel now displays a green **`✓ Verified @<your-domain>`** badge!

#### Option B: Custom Domain DNS TXT Record
1. Go to **Studio → 6. Customization → Official Channel Verification**, enter your domain, and click **1. Save & Generate Proof**.
2. Copy the generated **Host** and **TXT Value** into your DNS registrar (Cloudflare, Namecheap, Porkbun, etc.):
   - **Type:** `TXT`
   - **Host / Name:** `_localpeer.<your-domain>` (e.g., `_localpeer.mychannel.com`)
   - **Value:** `v=lp1; id=<your-64-hex-channel-id>`

#### Option C: Pin Your Official Identity in Your Bio / GitHub README
1. Click **Copy Markdown Snippet** inside the Verification card.
2. Paste your exact `@handle#tag` and `ChannelId` into your GitHub `README.md`, X/Bluesky/Mastodon bio, or YouTube About section (`localpeer:@yourhandle#tag`).

### Layer 3 — Lookalike Shield & Anti-Freebooter `pHash` (Automatic)
- **Lookalike Shield:** If an unverified, unfollowed channel uses the same name as a channel you follow (or your own channel) with a different `ChannelId`, LocalPeer shows a clear **`⚠ Unverified Lookalike`** banner on that channel page.
- **First-Seen `pHash` Provenance:** Every video you publish embeds a signed perceptual fingerprint (`pHash`) with your publish timestamp. If a freebooter steals and re-uploads your video, viewers automatically see **`⚠ Earlier Original Detected (pHash)`** with a 1-click button back to your original channel.

---

## Quick Security Checklist for New Creators
- [ ] Named your channel in **Studio → 6. Customization**
- [ ] Downloaded or printed your private **`LP1-...` Recovery Key** offline
- [ ] Added **`/.well-known/localpeer.json`** (or DNS TXT `_localpeer.<domain>`) and verified your domain
- [ ] Pasted your **`localpeer:@yourhandle#tag`** snippet into your website / GitHub / social bios
