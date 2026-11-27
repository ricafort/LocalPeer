---
trigger: glob
globs:
  - "crates/localpeer-bridge/**"
  - "crates/mock-youtube/**"
  - "apps/**"
description: "Guardrails enforcing strict offline YouTube/Google quarantine during development/CI and strict clean-room UI originality."
---

# Clean-Room UI & Offline YouTube Quarantine Guardrails

When modifying `crates/localpeer-bridge/**`, `crates/mock-youtube/**`, or `apps/**`, enforce every rule below without exception:

1. **NON-NEGOTIABLE Offline Google / YouTube Quarantine:**
   - NEVER require a live Google/YouTube account login, browser cookie extraction, or authenticated API token during development, testing, or CI.
   - NEVER commit or embed Google Cloud OAuth client IDs/secrets or make authenticated requests to `googleapis.com` or `youtube.com`.
   - All YouTube upload syndication (`SyndicationTarget`), Atom XML RSS polling, and RTMP simulcast paths MUST be tested 100% offline against `crates/mock-youtube` and localhost (`127.0.0.1`) endpoints.
   - Public Atom XML RSS polling in production viewer mode MUST remain strictly unauthenticated (no cookies, no Google session tokens).
2. **Strict Clean-Room UI Originality (`apps/**`):**
   - Provide familiar creator/viewer ergonomics (dark cinema mode, `J/K/L`, `F`, `T`, `M`, `0–9`, `,`/`.`, 6-tab Studio sidebar), but NEVER copy YouTube CSS, HTML templates, SVG icons, or `#FF0000` red play-button trade dress.
   - Use exclusively MIT/ISC icon packs (`Lucide`) and LocalPeer's obsidian/slate surfaces with cyan/emerald swarm status accents.
3. **Zero Protocol Jargon in Default UX:**
   - Never ask everyday users on onboarding to choose a server, enter relay URLs, manage raw hex keys, or buy crypto tokens.
   - Generate `ChannelId` silently on first Subscribe/Publish; keep cryptographic keys, relays, and Blossom mirror configs tucked inside `Channel & Vault Settings -> Advanced`.
4. **Non-Custodial Monetization Safety:**
   - Payment UI must link directly to creator-owned endpoints (Stripe Payment Links, Ko-fi, PayPal, static `BOLT 12`, static `XMR`). Never introduce platform fee splits, custodial wallets, or payment escrow.
   - Render `SignedBoost` SuperChat cards and OBS alerts as verified **only** after verifying the creator's `Ed25519` `creator_countersig`.
