# Fediverse / PeerTube Discovery Bridge & Web-of-Trust Search Architecture (`v0.5.x` – `v0.6.0`)

> Strictly preserves all LocalPeer invariants (`AGENTS.md`): **`MIT OR Apache-2.0`** clean-room Rust, **zero central LocalPeer servers**, **zero global ban lists**, **zero residential web crawling**, and **100% Ed25519 key sovereignty**.

---

## 1. Strategic Posture: "Bridge, Not Rival" (PeerTube, Mastodon & YouTube)

Just as LocalPeer runs **alongside YouTube** (offline Takeout import, unauthenticated Atom RSS, Lifeboat Link), LocalPeer treats **PeerTube and the entire Fediverse (`fediverse.party`) as friendly discovery funnels—not rivals**:

| Direction | How LocalPeer Bridges With PeerTube & the Fediverse | What LocalPeer Preserves |
| :--- | :--- | :--- |
| **Fediverse → LocalPeer (Creator Reach)** | `localpeerd --public-web` and 1-Click Static Channel Site Export emit standard **RFC 7033 WebFinger** (`/.well-known/webfinger`), **W3C ActivityPub Actor** (`/ap/actor.json`), **ActivityPub Outbox** (`/ap/outbox.json`), and **RSS 2.0** (`/rss.xml`). Mastodon & PeerTube users discover channels via `@slug@domain`, share/boost videos, and click into instant browser or `localpeer://watch/...` playback. | Zero PostgreSQL/Redis/Nginx stack; zero instance admin custody; Ed25519 `ChannelId` + `LP1-...` key sovereignty; 0%-cut monetization. |
| **PeerTube → LocalPeer (Viewer Day-1 Feed)** | PeerTube channels expose standard unauthenticated Atom/RSS feeds (`/feeds/videos.xml?videoChannelId=...`) and OPML exports—LocalPeer's `UnauthenticatedAtomPoller` + OPML importer follows them with zero login. PeerTube creators who add `localpeer:@handle#tag` in their channel bio automatically upgrade LocalPeer viewers to native `iroh 1.5` P2P playback. | Strictly unauthenticated RSS; direct subscriptions always bypass heuristic filters; zero AGPL code copied. |

### Implemented in This Prototype (`crates/localpeerd/src/activitypub.rs`)
- `GET /.well-known/webfinger` (`application/jrd+json`) + static `.well-known/webfinger`
- `GET /ap/actor.json` (`application/activity+json`) + static `ap/actor.json` (includes verified `LocalPeer Handle` & `Ed25519 ChannelId` profile fields)
- `GET /ap/outbox.json` (`application/activity+json`) + static `ap/outbox.json` (lists strictly public `member_tier_key_id.is_none()` creations with hashtags, watch URLs, thumbnail/media attachments, and `localpeer://` links)

---

## 2. High-Signal P2P Search Without Crawling the Web (`v0.6.0`)

### Why We Will NEVER Build a YaCy-Style Full-Web Residential Crawler
1. **Home IP Burn Risk:** Cloudflare WAF bot defenses, HTTP `402` crawl gates, and AI honeypot traps blacklist residential IPs running background web scrapers.
2. **Multi-Keyword DHT Latency:** Intersecting huge inverted-index posting lists across churning home peers takes seconds per query.
3. **Permissionless SEO Poisoning:** Open DHT keyword tables without a trust root are trivially flooded with phishing and AI slop.

### The 3 LocalPeer-Native Discovery Upgrades (Sub-10 ms Local `tantivy` + Ed25519 Trust)

#### Upgrade 1: Deep Spoken-Transcript & Cross-Media Creator Search (Live Foundation)
- Already backed by `localpeer-ai`'s local Whisper `.vtt` captioner and `TantivySearchIndex`.
- **v0.6.0 polish:** Timestamp-matched transcript search snippets that jump straight to the exact spoken second (`?t=142`) across subscribed creators and `#topic` shards.

#### Upgrade 2: Web-of-Trust Curated Links ("Signed Human Endorsements")
Replace blind bot scraping with human curation signed by keys you already trust:
- **Wire Schema (`crates/localpeer-proto`, `wasm32`-pure, domain `"localpeer/v1/curated-link"`):**
  ```rust
  pub struct CuratedLinkEntry {
      pub link_id: BlobHash,          // BLAKE3(canonical_url)
      pub url: String,                // strictly https:// or http://
      pub title: String,              // max 200 chars
      pub snippet: String,            // human note / excerpt (max 500 chars)
      pub tags: Vec<String>,          // e.g. ["rust", "local-ai", "docs"]
      pub endorsed: bool,             // false = soft retract
      pub seq: u64,
  }
  ```
- **Ranking Formula (100% Local, Zero Spam):**
  - `score = bm25_text_score * trust_weight(author)`
  - `trust_weight`: Direct subscription = `1.0`, 2-hop Web-of-Trust (followed by >= 2 of your subscriptions) = `0.45`, unknown key = `0.0` (hidden unless user explicitly toggles "Include unverified global gossip").
  - Because normal human reading never triggers WAF bot traps and spammers have zero follow edges from your graph, SEO slop farms cannot enter your search results.

#### Upgrade 3: Swarm-Seeded BLAKE3 Knowledge Packs (Offline `tantivy` Search Shards)
Package high-signal public corpora (`docs.rs`, Wikipedia subsets, Arch Wiki, StackExchange dumps, curated indie blogs) as ordinary signed LocalPeer `AssetBundle` / `SearchPackManifest` BLAKE3 blobs:
- **Wire Schema (`crates/localpeer-proto`, domain `"localpeer/v1/search-pack"`):**
  ```rust
  pub struct SearchPackManifest {
      pub pack_slug: String,          // e.g. "rust-docs-2026-12"
      pub title: String,
      pub topics: Vec<String>,        // e.g. ["rust", "programming"]
      pub doc_count: u64,
      pub archive_blob: BlobHash,     // zstd-compressed read-only tantivy segment dir
      pub byte_len: u64,
      pub published_at: u64,
      pub source_license: String,     // e.g. "CC-BY-SA-4.0" or "MIT OR Apache-2.0"
  }
  ```
- **Viewer UX:** Subscribe to a trusted maintainer's `#rust-docs` or `#indie-web` Search Pack, co-seed the verified 50–500 MB BLAKE3 shard over `iroh-blobs`, and query it in **< 10 ms completely offline** right inside LocalPeer's existing Search bar.

---

## 3. Execution Tracker
- [x] **Read-Only Fediverse / PeerTube Discovery Bridge:** RFC 7033 `/.well-known/webfinger`, W3C ActivityPub `/ap/actor.json` & `/ap/outbox.json` on both `localpeerd --public-web` and Static Channel Site Export + offline tests
- [x] **Phase 1 (`v0.6.0`):** `CuratedLinkEntry` in `localpeer-proto` + 1-hop/2-hop Web-of-Trust BM25 ranking in `localpeer-ai` + `localpeerd wot` CLI + Studio 1-click "Endorse Link" & top Search bar integration
- [x] **Phase 2 (`v0.6.0`):** `SearchPackManifest` + `localpeerd pack-index` / `pack-install` / `pack-search` CLI + read-only mounted BLAKE3 `tantivy` shards seeded over `iroh-blobs` & integrated into LocalPeer Search
