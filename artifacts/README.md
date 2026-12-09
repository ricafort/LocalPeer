# LocalPeer Engineering & Documentation Artifacts

Public architecture decision records, scaling plans, milestone implementation plans, and demo production scripts for `LocalPeer`.

## Contents

- **[scale_and_roadmap.md](./scale_and_roadmap.md)** — `iroh 1.5` viral traffic scalability blueprint (multi-peer Bao swarming, Blossom/R2 mirror fallback, `iroh-live` MoQ, self-hosted `iroh-relay` fleet, sharded `#topic` gossip/DHT discovery) + Master Engineering Roadmap (`v0.4.2` → `v1.0`).
- **[legal_compliance_and_safety_plan.md](./legal_compliance_and_safety_plan.md)** — Multi-jurisdiction legal alignment (AU, US, UK, EU), 8-platform safety benchmark (IPFS `BadBits` double-hashing, Nostr WoT media gating, PeerTube `Sepia Search`, Bluesky `Ozone`, YouTube *Christchurch Call* gates, Mastodon/Matrix cache purging), and 7-layer zero-server illegal content prevention roadmap (paired with [`docs/LEGAL_COMPLIANCE_AND_SAFETY.md`](../docs/LEGAL_COMPLIANCE_AND_SAFETY.md)).
- **[peertube_gap_closure_plan.md](./peertube_gap_closure_plan.md)** — Honest LocalPeer vs. PeerTube comparison and phased zero-central-server engineering plan closing all 5 gaps (Relay-Only IP Privacy, Instant Browser/iPhone Playback via `docs/index.html` & `localpeerd --public-web`, \$0 R2 Auto-Mirroring, Google SEO/OpenGraph Static Export, and Package Distribution).
- **[fediverse_and_wot_search_plan.md](./fediverse_and_wot_search_plan.md)** — "Bridge, Not Rival" Fediverse/PeerTube ActivityPub discovery bridge (`/.well-known/webfinger`, `/ap/actor.json`, `/ap/outbox.json`) + `v0.6.0` Web-of-Trust Curated Links & Swarm-Seeded BLAKE3 `tantivy` Search Packs architecture (zero residential web crawling).
- **[demo_video_scripts.md](./demo_video_scripts.md)** — Setup guide and timed narration scripts for all 8 feature walkthrough episodes on the official `@localpeerdemos` channel (paired with [`docs/USER_MANUAL.md`](../docs/USER_MANUAL.md)).
- **[implementation_plan.md](./implementation_plan.md)** — Original phased implementation plan (M1A – M4) with file-level architecture, security gates, and verification plan.
- **[research_and_validation.md](./research_and_validation.md)** — Competitive audit (13+ P2P/federated/creator alternatives), reuse-vs-build matrix, and live `crates.io` dependency alignment audit (`iroh 1.5` / `iroh-blobs 0.105` / `iroh-gossip 0.103` / `irpc 1.0`).
