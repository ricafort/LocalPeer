//! Persistent SQLite implementation of `ReplicaStore` with pre-storage security gates.
//!
//! Why SQLite + pre-storage validation instead of `iroh-docs 0.101`:
//! 1. Unifies the workspace on `iroh 1.5.0` / `iroh-blobs 0.105.0` / `irpc 1.0.0`.
//! 2. Rejects oversized payloads, invalid Ed25519 signatures, insufficient BLAKE3 micro-PoW
//!    stamps, rate-limit floods, and spoofed `SignedBoost`s BEFORE touching disk.
//! 3. Maintains a monotonic `sync_log` cursor so offline peers catch up deterministically via
//!    `LOCALPEER_SYNC_ALPN` (`RecordsSince`), while upholding the zero-ban invariant.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use localpeer_proto::{
    BlobHash, ChannelId, ChannelProfile, CommentEntry, CreationManifest, DisputeNotice,
    MembershipPass, ReactionEntry, SignedBoost, SignedEnvelope, SponsorSlotManifest,
    SubscribeEntry, ThreadModerationList, ViewReceipt, canonical_cbor_bytes, verify_pow,
};
use rusqlite::{Connection, OptionalExtension, params};

use crate::sync::SyncRecord;
use crate::{NodeError, ReplicaStore};

/// Hard ceiling (256 KiB) for any single serialized protocol record accepted into SQLite.
pub const MAX_RECORD_PAYLOAD_BYTES: usize = 256 * 1024;

/// Maximum untrusted records accepted from a single unknown author within `RATE_WINDOW`.
const RATE_LIMIT_MAX_RECORDS: usize = 60;

/// Hard upper bound on distinct unknown-author buckets tracked in the in-memory rate limiter
/// so a Sybil flood of random ephemeral keys cannot grow memory unboundedly.
const MAX_RATE_LIMITER_KEYS: usize = 4_096;

/// Sliding window for per-author inbound anti-flood rate limiting.
const RATE_WINDOW: Duration = Duration::from_secs(60);

/// Converts a protocol `u64` counter or timestamp into SQLite's signed `i64` without silent
/// two's-complement wraparound (which would make `u64::MAX` compare as `-1` and break LWW ordering).
fn u64_to_sql_i64(value: u64, field: &str) -> Result<i64, NodeError> {
    i64::try_from(value).map_err(|_| {
        NodeError::Storage(format!(
            "protocol field '{field}' ({value}) exceeds SQLite i64::MAX"
        ))
    })
}

/// Honest 3-tier per-video view and outbound-seeding breakdown (`v0.6.1`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VideoViewStats {
    /// Unique remote peer streams served directly by this node (`>= min(2 MiB, 20%)` per 24h).
    pub direct_p2p_streams: u64,
    /// Exact payload bytes seeded outbound to remote peers for this video.
    pub outbound_bytes_seeded: u64,
    /// Unlinkable 30-second PoW-verified swarm view receipts (captures co-seeder & R2 views).
    pub swarm_views: u64,
    /// Anonymized browser plays served via `--public-web` (daily rotating salted hash, zero raw IPs).
    pub web_portal_views: u64,
    /// Combined view reach across direct P2P streams, swarm receipts, and web portal plays.
    ///
    /// Note: Because a peer who streamed directly from your PC may also emit a 30s unlinkable
    /// Swarm View receipt, `total_views` takes `max(direct_p2p_streams, swarm_views) + web_portal_views`
    /// so creators see a conservative, non-double-counted headline while inspecting all 3 exact buckets!
    pub total_views: u64,
}

/// Aggregate verified vault and engagement statistics for a creator channel.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ChannelAnalyticsSummary {
    /// Total published creations owned by this channel.
    pub total_creations: u64,
    /// Sum of original rendition byte sizes across this channel's creations.
    pub vault_bytes: u64,
    /// Total verified unique Like (`+1`) signatures across this channel's creations.
    pub total_likes: u64,
    /// Total verified unique Dislike (`-1`) signatures across this channel's creations.
    pub total_dislikes: u64,
    /// Total verified comments across this channel's creations.
    pub total_comments: u64,
    /// Total active cryptographically verified public subscribers to this channel.
    pub total_subscribers: u64,
    /// Total bytes currently auto-pinned for subscribed channels.
    pub auto_pinned_bytes: u64,
    /// Number of blobs currently auto-pinned.
    pub auto_pinned_blobs: u64,
    /// Total direct P2P streams served by this node across all creations (`v0.6.1`).
    #[serde(default)]
    pub total_direct_p2p_streams: u64,
    /// Total outbound payload bytes seeded to remote peers across all creations (`v0.6.1`).
    #[serde(default)]
    pub total_outbound_bytes_seeded: u64,
    /// Total PoW-verified unlinkable 30-second swarm view receipts (`v0.6.1`).
    #[serde(default)]
    pub total_swarm_views: u64,
    /// Total anonymized `--public-web` browser plays (`v0.6.1`).
    #[serde(default)]
    pub total_web_portal_views: u64,
    /// Combined conservative channel views (`v0.6.1`).
    #[serde(default)]
    pub total_views: u64,
}

/// Persistent human-to-human copyright/provenance dispute notice stored in a creator's inbox.
///
/// Zero-ban invariant: disputes are strictly informational records for direct human resolution
/// and can never suspend an account or automatically delete another peer's blobs.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct StoredDisputeNotice {
    pub dispute_id: BlobHash,
    pub target_creator: ChannelId,
    pub resolved: bool,
    pub envelope: SignedEnvelope<DisputeNotice>,
}

/// Persistent playlist metadata and ordered `(creator, slug)` video references.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PlaylistRecord {
    pub playlist_id: String,
    pub owner_id: ChannelId,
    pub title: String,
    pub description: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub items: Vec<(ChannelId, String)>,
}

/// Thread-safe, WAL-mode SQLite implementation of `ReplicaStore`.
#[derive(Clone)]
pub struct SqliteReplicaStore {
    conn: Arc<Mutex<Connection>>,
    rate_limiter: Arc<Mutex<HashMap<ChannelId, VecDeque<Instant>>>>,
}

impl SqliteReplicaStore {
    /// Open or initialize a persistent SQLite replica store at `db_path`.
    pub fn open(db_path: &Path) -> Result<Self, NodeError> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| NodeError::Storage(format!("create db parent dir: {e}")))?;
        }
        let conn = Connection::open(db_path)
            .map_err(|e| NodeError::Storage(format!("open sqlite db: {e}")))?;
        Self::init_connection(conn)
    }

    /// Open an in-memory SQLite replica store (useful for fast unit tests).
    pub fn open_in_memory() -> Result<Self, NodeError> {
        let conn = Connection::open_in_memory()
            .map_err(|e| NodeError::Storage(format!("open in-memory sqlite db: {e}")))?;
        Self::init_connection(conn)
    }

    fn init_connection(conn: Connection) -> Result<Self, NodeError> {
        // Reliability: wait up to 5s on concurrent P2P sync / HTTP reads instead of failing with SQLITE_BUSY.
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(|e| NodeError::Storage(format!("set busy_timeout: {e}")))?;
        // WAL mode prevents reader/writer stalls between P2P sync tasks and the HTTP gateway.
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| NodeError::Storage(format!("enable WAL: {e}")))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| NodeError::Storage(format!("set synchronous: {e}")))?;

        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS channel_profiles (
                channel_id BLOB PRIMARY KEY,
                seq INTEGER NOT NULL,
                envelope_cbor BLOB NOT NULL
            );

            CREATE TABLE IF NOT EXISTS creations (
                author_id BLOB NOT NULL,
                slug TEXT NOT NULL,
                published_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                envelope_cbor BLOB NOT NULL,
                PRIMARY KEY (author_id, slug)
            );
            CREATE INDEX IF NOT EXISTS idx_creations_author_pub
                ON creations (author_id, published_at DESC);

            CREATE TABLE IF NOT EXISTS comments (
                creation_author BLOB NOT NULL,
                creation_slug TEXT NOT NULL,
                comment_id BLOB NOT NULL,
                author_id BLOB NOT NULL,
                seq INTEGER NOT NULL,
                created_at INTEGER NOT NULL,
                envelope_cbor BLOB NOT NULL,
                PRIMARY KEY (creation_author, creation_slug, comment_id)
            );

            CREATE TABLE IF NOT EXISTS reactions (
                creation_author BLOB NOT NULL,
                creation_slug TEXT NOT NULL,
                voter_id BLOB NOT NULL,
                vote INTEGER NOT NULL,
                seq INTEGER NOT NULL,
                envelope_cbor BLOB NOT NULL,
                PRIMARY KEY (creation_author, creation_slug, voter_id)
            );

            CREATE TABLE IF NOT EXISTS thread_moderation (
                creation_author BLOB NOT NULL,
                creation_slug TEXT NOT NULL,
                seq INTEGER NOT NULL,
                envelope_cbor BLOB NOT NULL,
                PRIMARY KEY (creation_author, creation_slug)
            );

            CREATE TABLE IF NOT EXISTS sponsor_slots (
                creator_id BLOB NOT NULL,
                campaign_id TEXT NOT NULL,
                seq INTEGER NOT NULL,
                active_from INTEGER NOT NULL,
                expires_at INTEGER NOT NULL,
                envelope_cbor BLOB NOT NULL,
                PRIMARY KEY (creator_id, campaign_id)
            );

            CREATE TABLE IF NOT EXISTS signed_boosts (
                receipt_hash BLOB PRIMARY KEY,
                creation_author BLOB NOT NULL,
                creation_slug TEXT NOT NULL,
                verified_at INTEGER NOT NULL,
                boost_cbor BLOB NOT NULL
            );

            CREATE TABLE IF NOT EXISTS subscriptions (
                channel_id BLOB PRIMARY KEY,
                auto_pin INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS channel_subscribers (
                creator_id BLOB NOT NULL,
                subscriber_id BLOB NOT NULL,
                active INTEGER NOT NULL,
                seq INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                envelope_cbor BLOB NOT NULL,
                PRIMARY KEY (creator_id, subscriber_id)
            );
            CREATE INDEX IF NOT EXISTS idx_channel_subscribers_active
                ON channel_subscribers (creator_id, active, updated_at DESC);

            CREATE TABLE IF NOT EXISTS sync_log (
                local_seq INTEGER PRIMARY KEY AUTOINCREMENT,
                channel_id BLOB NOT NULL,
                record_hash BLOB NOT NULL UNIQUE,
                created_at INTEGER NOT NULL,
                record_cbor BLOB NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_sync_log_channel_seq
                ON sync_log (channel_id, local_seq ASC);

            CREATE TABLE IF NOT EXISTS auto_pin_ledger (
                blob_hash BLOB PRIMARY KEY,
                channel_id BLOB NOT NULL,
                size_bytes INTEGER NOT NULL,
                last_used_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS watch_history (
                creator_id BLOB NOT NULL,
                slug TEXT NOT NULL,
                last_position_sec INTEGER NOT NULL,
                watched_at INTEGER NOT NULL,
                PRIMARY KEY (creator_id, slug)
            );
            CREATE INDEX IF NOT EXISTS idx_watch_history_recent
                ON watch_history (watched_at DESC);

            CREATE TABLE IF NOT EXISTS watch_later (
                creator_id BLOB NOT NULL,
                slug TEXT NOT NULL,
                added_at INTEGER NOT NULL,
                PRIMARY KEY (creator_id, slug)
            );
            CREATE INDEX IF NOT EXISTS idx_watch_later_recent
                ON watch_later (added_at DESC);

            CREATE TABLE IF NOT EXISTS playlists (
                playlist_id TEXT PRIMARY KEY,
                owner_id BLOB NOT NULL,
                title TEXT NOT NULL,
                description TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS playlist_items (
                playlist_id TEXT NOT NULL,
                position INTEGER NOT NULL,
                creator_id BLOB NOT NULL,
                slug TEXT NOT NULL,
                PRIMARY KEY (playlist_id, position)
            );

            CREATE TABLE IF NOT EXISTS membership_tiers (
                creator_id BLOB NOT NULL,
                tier_id TEXT NOT NULL,
                tier_key BLOB NOT NULL,
                created_at INTEGER NOT NULL,
                PRIMARY KEY (creator_id, tier_id)
            );

            CREATE TABLE IF NOT EXISTS direct_p2p_streams (
                creation_author BLOB NOT NULL,
                creation_slug TEXT NOT NULL,
                peer_hex TEXT NOT NULL,
                utc_day INTEGER NOT NULL,
                bytes_sent INTEGER NOT NULL DEFAULT 0,
                qualified INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (creation_author, creation_slug, peer_hex, utc_day)
            );
            CREATE INDEX IF NOT EXISTS idx_direct_p2p_creation
                ON direct_p2p_streams (creation_author, creation_slug);

            CREATE TABLE IF NOT EXISTS web_portal_views (
                creation_author BLOB NOT NULL,
                creation_slug TEXT NOT NULL,
                daily_visitor_hash TEXT NOT NULL,
                utc_day INTEGER NOT NULL,
                PRIMARY KEY (creation_author, creation_slug, daily_visitor_hash, utc_day)
            );
            CREATE INDEX IF NOT EXISTS idx_web_portal_creation
                ON web_portal_views (creation_author, creation_slug);

            CREATE TABLE IF NOT EXISTS swarm_view_receipts (
                creation_author BLOB NOT NULL,
                creation_slug TEXT NOT NULL,
                view_key BLOB NOT NULL,
                epoch_bucket INTEGER NOT NULL,
                watch_secs INTEGER NOT NULL,
                envelope_cbor BLOB NOT NULL,
                PRIMARY KEY (creation_author, creation_slug, view_key, epoch_bucket)
            );
            CREATE INDEX IF NOT EXISTS idx_swarm_views_creation
                ON swarm_view_receipts (creation_author, creation_slug);

            CREATE TABLE IF NOT EXISTS membership_passes (
                creator_id BLOB NOT NULL,
                tier_id TEXT NOT NULL,
                member_id BLOB NOT NULL,
                valid_until INTEGER NOT NULL,
                envelope_cbor BLOB NOT NULL,
                PRIMARY KEY (creator_id, tier_id, member_id)
            );

            CREATE TABLE IF NOT EXISTS node_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS release_manifests (
                author BLOB NOT NULL,
                version TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                envelope_cbor BLOB NOT NULL,
                PRIMARY KEY (author, version)
            );

            CREATE TABLE IF NOT EXISTS pending_social_outbox (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                target_channel BLOB NOT NULL,
                record_cbor BLOB NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_pending_outbox_target
                ON pending_social_outbox (target_channel, id);

            CREATE TABLE IF NOT EXISTS dispute_notices (
                dispute_id BLOB PRIMARY KEY,
                target_creator BLOB NOT NULL,
                target_slug TEXT NOT NULL,
                resolved INTEGER NOT NULL,
                created_at INTEGER NOT NULL,
                envelope_cbor BLOB NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_disputes_creator
                ON dispute_notices (target_creator, created_at DESC);

            CREATE TABLE IF NOT EXISTS blob_creation_index (
                blob_hash BLOB PRIMARY KEY,
                creation_author BLOB NOT NULL,
                creation_slug TEXT NOT NULL,
                byte_len INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_blob_creation_owner
                ON blob_creation_index (creation_author, creation_slug);

            CREATE INDEX IF NOT EXISTS idx_comments_author_created
                ON comments (creation_author, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_reactions_voter_vote
                ON reactions (voter_id, vote, seq DESC);
            CREATE INDEX IF NOT EXISTS idx_signed_boosts_creation
                ON signed_boosts (creation_author, creation_slug, verified_at DESC);
            CREATE INDEX IF NOT EXISTS idx_auto_pin_last_used
                ON auto_pin_ledger (last_used_at ASC);
            CREATE INDEX IF NOT EXISTS idx_playlist_items_lookup
                ON playlist_items (playlist_id, creator_id, slug);
            ",
        )
        .map_err(|e| NodeError::Storage(format!("init sqlite schema: {e}")))?;

        // Backfill `blob_creation_index` once for pre-v0.6.6 databases so `find_creation_by_blob`
        // runs in O(1) indexed lookup instead of decoding every creation CBOR on every P2P chunk.
        let index_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM blob_creation_index", [], |r| r.get(0))
            .unwrap_or(0);
        if index_count == 0 {
            let mut stmt = conn
                .prepare("SELECT envelope_cbor FROM creations")
                .map_err(|e| NodeError::Storage(format!("prepare backfill blob index: {e}")))?;
            let rows: Vec<Vec<u8>> = stmt
                .query_map([], |r| r.get::<_, Vec<u8>>(0))
                .map_err(|e| NodeError::Storage(format!("query backfill blob index: {e}")))?
                .flatten()
                .collect();
            drop(stmt);
            for raw in rows {
                if let Ok(env) =
                    ciborium::from_reader::<SignedEnvelope<CreationManifest>, _>(raw.as_slice())
                {
                    let _ = Self::index_creation_blobs(&conn, &env);
                }
            }
        }

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            rate_limiter: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Returns `true` if `channel` is directly subscribed (bypasses unknown-key PoW & filters).
    pub fn is_subscribed_sync(&self, channel: &ChannelId) -> Result<bool, NodeError> {
        let conn = self.lock_conn()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM subscriptions WHERE channel_id = ?1",
                params![channel.as_bytes().as_slice()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query subscription: {e}")))?;
        Ok(exists.is_some())
    }

    /// Enforce per-author sliding-window rate cap for untrusted inbound keys.
    fn check_rate_limit(&self, author: &ChannelId) -> Result<(), NodeError> {
        if self.is_subscribed_sync(author)? {
            // Direct subscriptions always bypass heuristic rate caps.
            return Ok(());
        }
        let now = Instant::now();
        let mut map = self
            .rate_limiter
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Periodically prune expired keys so Sybil sprays of one-shot Ed25519 keys cannot leak RAM.
        if map.len() > MAX_RATE_LIMITER_KEYS / 2 {
            map.retain(|_, q| {
                while let Some(&front) = q.front() {
                    if now.duration_since(front) > RATE_WINDOW {
                        q.pop_front();
                    } else {
                        break;
                    }
                }
                !q.is_empty()
            });
            // If still over the hard cap during a sustained flood, evict the stalest bucket.
            while map.len() >= MAX_RATE_LIMITER_KEYS {
                let Some(oldest_key) = map
                    .iter()
                    .min_by_key(|(_, q)| q.back().copied())
                    .map(|(k, _)| *k)
                else {
                    break;
                };
                map.remove(&oldest_key);
            }
        }
        let window = map.entry(*author).or_default();
        while let Some(&front) = window.front() {
            if now.duration_since(front) > RATE_WINDOW {
                window.pop_front();
            } else {
                break;
            }
        }
        if window.len() >= RATE_LIMIT_MAX_RECORDS {
            return Err(NodeError::Storage(
                "rate limit exceeded for unknown author".to_string(),
            ));
        }
        window.push_back(now);
        Ok(())
    }

    /// Returns verified `(likes, dislikes)` tally for a creation.
    pub fn reaction_tally(
        &self,
        creation_author: &ChannelId,
        creation_slug: &str,
    ) -> Result<(u64, u64), NodeError> {
        let conn = self.lock_conn()?;
        let likes: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM reactions WHERE creation_author = ?1 AND creation_slug = ?2 AND vote = 1",
                params![creation_author.as_bytes().as_slice(), creation_slug],
                |r| r.get(0),
            )
            .map_err(|e| NodeError::Storage(format!("count likes: {e}")))?;
        let dislikes: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM reactions WHERE creation_author = ?1 AND creation_slug = ?2 AND vote = -1",
                params![creation_author.as_bytes().as_slice(), creation_slug],
                |r| r.get(0),
            )
            .map_err(|e| NodeError::Storage(format!("count dislikes: {e}")))?;
        Ok((likes as u64, dislikes as u64))
    }

    /// Fetch a single verified `CreationManifest` by `(author, slug)`.
    pub fn get_creation(
        &self,
        author: &ChannelId,
        slug: &str,
    ) -> Result<Option<SignedEnvelope<CreationManifest>>, NodeError> {
        let conn = self.lock_conn()?;
        let raw: Option<Vec<u8>> = conn
            .query_row(
                "SELECT envelope_cbor FROM creations WHERE author_id = ?1 AND slug = ?2",
                params![author.as_bytes().as_slice(), slug],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("get creation: {e}")))?;
        match raw {
            Some(bytes) => {
                let env: SignedEnvelope<CreationManifest> = ciborium::from_reader(bytes.as_slice())
                    .map_err(|e| NodeError::Storage(format!("decode creation: {e}")))?;
                Ok(Some(env))
            }
            None => Ok(None),
        }
    }

    /// Updates the O(1) `blob_creation_index` mapping for all renditions of `env`.
    fn index_creation_blobs(
        conn: &Connection,
        env: &SignedEnvelope<CreationManifest>,
    ) -> Result<(), NodeError> {
        conn.execute(
            "DELETE FROM blob_creation_index WHERE creation_author = ?1 AND creation_slug = ?2",
            params![env.author.as_bytes().as_slice(), &env.payload.slug],
        )
        .map_err(|e| NodeError::Storage(format!("clear blob_creation_index: {e}")))?;
        for r in &env.payload.renditions {
            let byte_len = u64_to_sql_i64(r.byte_len, "rendition.byte_len")?;
            conn.execute(
                "INSERT OR REPLACE INTO blob_creation_index
                    (blob_hash, creation_author, creation_slug, byte_len)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    r.blob.as_bytes().as_slice(),
                    env.author.as_bytes().as_slice(),
                    &env.payload.slug,
                    byte_len
                ],
            )
            .map_err(|e| NodeError::Storage(format!("upsert blob_creation_index: {e}")))?;
        }
        Ok(())
    }

    /// Remove a creation owned by `author` from the local SQLite catalog, its O(1) blob index,
    /// and any stale `CreationManifest` rows in `sync_log` so deleted videos are not re-served
    /// during `RecordsSince` catch-up sync.
    pub fn delete_creation(&self, author: &ChannelId, slug: &str) -> Result<bool, NodeError> {
        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin delete_creation tx: {e}")))?;
        let affected = tx
            .execute(
                "DELETE FROM creations WHERE author_id = ?1 AND slug = ?2",
                params![author.as_bytes().as_slice(), slug],
            )
            .map_err(|e| NodeError::Storage(format!("delete creation: {e}")))?;
        let _ = tx.execute(
            "DELETE FROM blob_creation_index WHERE creation_author = ?1 AND creation_slug = ?2",
            params![author.as_bytes().as_slice(), slug],
        );
        // Prune matching CreationManifest entries from sync_log so new peers don't re-import deleted items.
        if affected > 0 {
            let mut stmt = tx
                .prepare("SELECT local_seq, record_cbor FROM sync_log WHERE channel_id = ?1")
                .map_err(|e| NodeError::Storage(format!("prepare sync_log prune: {e}")))?;
            let to_delete: Vec<i64> = stmt
                .query_map(params![author.as_bytes().as_slice()], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
                })
                .map_err(|e| NodeError::Storage(format!("query sync_log prune: {e}")))?
                .flatten()
                .filter_map(|(seq, cbor)| {
                    match ciborium::from_reader::<SyncRecord, _>(cbor.as_slice()) {
                        Ok(SyncRecord::CreationManifest(env))
                            if env.author == *author && env.payload.slug == slug =>
                        {
                            Some(seq)
                        }
                        _ => None,
                    }
                })
                .collect();
            drop(stmt);
            for seq in to_delete {
                let _ = tx.execute("DELETE FROM sync_log WHERE local_seq = ?1", params![seq]);
            }
        }
        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit delete_creation tx: {e}")))?;
        Ok(affected > 0)
    }

    /// Fetch the author-signed `ThreadModerationList` for `(creation_author, creation_slug)`.
    pub fn get_thread_moderation(
        &self,
        creation_author: &ChannelId,
        creation_slug: &str,
    ) -> Result<Option<SignedEnvelope<ThreadModerationList>>, NodeError> {
        let conn = self.lock_conn()?;
        let raw: Option<Vec<u8>> = conn
            .query_row(
                "SELECT envelope_cbor FROM thread_moderation
                 WHERE creation_author = ?1 AND creation_slug = ?2",
                params![creation_author.as_bytes().as_slice(), creation_slug],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("get thread_moderation: {e}")))?;
        match raw {
            Some(bytes) => {
                let env: SignedEnvelope<ThreadModerationList> =
                    ciborium::from_reader(bytes.as_slice())
                        .map_err(|e| NodeError::Storage(format!("decode thread_mod: {e}")))?;
                Ok(Some(env))
            }
            None => Ok(None),
        }
    }

    /// List newest comments across ALL creations belonging to `creation_author` (powers Community Inbox).
    pub fn list_all_comments_for_channel(
        &self,
        creation_author: &ChannelId,
        limit: usize,
    ) -> Result<Vec<SignedEnvelope<CommentEntry>>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT envelope_cbor FROM comments
                 WHERE creation_author = ?1
                 ORDER BY created_at DESC LIMIT ?2",
            )
            .map_err(|e| NodeError::Storage(format!("prepare inbox query: {e}")))?;
        let rows = stmt
            .query_map(
                params![creation_author.as_bytes().as_slice(), limit.clamp(1, 500) as i64],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .map_err(|e| NodeError::Storage(format!("query inbox comments: {e}")))?;
        let mut out = Vec::new();
        for raw in rows {
            let raw = raw.map_err(|e| NodeError::Storage(format!("read inbox row: {e}")))?;
            let env: SignedEnvelope<CommentEntry> = ciborium::from_reader(raw.as_slice())
                .map_err(|e| NodeError::Storage(format!("decode inbox comment: {e}")))?;
            out.push(env);
        }
        Ok(out)
    }

    /// Compute verified vault and engagement aggregates for `channel` (powers Swarm Analytics).
    pub fn channel_analytics_summary(
        &self,
        channel: &ChannelId,
    ) -> Result<ChannelAnalyticsSummary, NodeError> {
        let conn = self.lock_conn()?;
        let ch_bytes = channel.as_bytes().as_slice();

        let mut stmt = conn
            .prepare("SELECT envelope_cbor FROM creations WHERE author_id = ?1")
            .map_err(|e| NodeError::Storage(format!("prepare analytics creations: {e}")))?;
        let rows = stmt
            .query_map(params![ch_bytes], |r| r.get::<_, Vec<u8>>(0))
            .map_err(|e| NodeError::Storage(format!("query analytics creations: {e}")))?;
        let mut total_creations = 0u64;
        let mut vault_bytes = 0u64;
        for raw in rows {
            let raw = raw.map_err(|e| NodeError::Storage(format!("read analytics creation: {e}")))?;
            if let Ok(env) = ciborium::from_reader::<SignedEnvelope<CreationManifest>, _>(raw.as_slice()) {
                total_creations = total_creations.saturating_add(1);
                let item_bytes = env
                    .payload
                    .renditions
                    .iter()
                    .fold(0u64, |acc, r| acc.saturating_add(r.byte_len));
                vault_bytes = vault_bytes.saturating_add(item_bytes);
            }
        }
        drop(stmt);

        let total_likes: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM reactions WHERE creation_author = ?1 AND vote = 1",
                params![ch_bytes],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let total_dislikes: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM reactions WHERE creation_author = ?1 AND vote = -1",
                params![ch_bytes],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let total_comments: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM comments WHERE creation_author = ?1",
                params![ch_bytes],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let total_subscribers: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM channel_subscribers WHERE creator_id = ?1 AND active = 1",
                params![ch_bytes],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let (auto_pinned_blobs, auto_pinned_bytes): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM auto_pin_ledger",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));

        let (total_direct_p2p_streams, total_outbound_bytes_seeded): (i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM(qualified), 0), COALESCE(SUM(bytes_sent), 0)
                 FROM direct_p2p_streams WHERE creation_author = ?1",
                params![ch_bytes],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let total_swarm_views: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM swarm_view_receipts WHERE creation_author = ?1",
                params![ch_bytes],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let total_web_portal_views: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM web_portal_views WHERE creation_author = ?1",
                params![ch_bytes],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let direct_u = total_direct_p2p_streams.max(0) as u64;
        let swarm_u = total_swarm_views.max(0) as u64;
        let web_u = total_web_portal_views.max(0) as u64;
        let total_views = direct_u.max(swarm_u).saturating_add(web_u);

        Ok(ChannelAnalyticsSummary {
            total_creations,
            vault_bytes,
            total_likes: total_likes as u64,
            total_dislikes: total_dislikes as u64,
            total_comments: total_comments as u64,
            total_subscribers: total_subscribers as u64,
            auto_pinned_bytes: auto_pinned_bytes as u64,
            auto_pinned_blobs: auto_pinned_blobs as u64,
            total_direct_p2p_streams: direct_u,
            total_outbound_bytes_seeded: total_outbound_bytes_seeded.max(0) as u64,
            total_swarm_views: swarm_u,
            total_web_portal_views: web_u,
            total_views,
        })
    }

    /// Maps an `iroh-blobs` `BlobHash` (from any rendition) back to `(creation_author, slug, byte_len)`
    /// via the O(1) `blob_creation_index` table.
    pub fn find_creation_by_blob(
        &self,
        target_blob: &BlobHash,
    ) -> Result<Option<(ChannelId, String, u64)>, NodeError> {
        let conn = self.lock_conn()?;
        let row: Option<(Vec<u8>, String, i64)> = conn
            .query_row(
                "SELECT creation_author, creation_slug, byte_len
                 FROM blob_creation_index
                 WHERE blob_hash = ?1",
                params![target_blob.as_bytes().as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query blob_creation_index: {e}")))?;
        if let Some((raw_author, slug, byte_len)) = row
            && let Ok(arr) = <[u8; 32]>::try_from(raw_author.as_slice())
        {
            return Ok(Some((
                ChannelId::from_bytes(arr),
                slug,
                byte_len.max(0) as u64,
            )));
        }
        Ok(None)
    }

    /// Records outbound `iroh-blobs` payload bytes served to `peer_hex` on `utc_day`, marking the
    /// stream as a qualified Direct P2P Stream once cumulative daily bytes reach `threshold_bytes`.
    pub fn record_direct_p2p_transfer(
        &self,
        creation_author: &ChannelId,
        creation_slug: &str,
        peer_hex: &str,
        utc_day: u64,
        delta_bytes: u64,
        threshold_bytes: u64,
    ) -> Result<bool, NodeError> {
        if delta_bytes == 0 {
            return Ok(false);
        }
        let conn = self.lock_conn()?;
        let prev: Option<(i64, i64)> = conn
            .query_row(
                "SELECT bytes_sent, qualified FROM direct_p2p_streams
                 WHERE creation_author = ?1 AND creation_slug = ?2 AND peer_hex = ?3 AND utc_day = ?4",
                params![
                    creation_author.as_bytes().as_slice(),
                    creation_slug,
                    peer_hex,
                    utc_day as i64
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query direct_p2p_streams: {e}")))?;
        let (prev_bytes, prev_qual) = prev.unwrap_or((0, 0));
        let new_bytes = (prev_bytes.max(0) as u64).saturating_add(delta_bytes);
        let new_qual = if prev_qual != 0 || new_bytes >= threshold_bytes.max(1) {
            1i64
        } else {
            0i64
        };
        conn.execute(
            "INSERT INTO direct_p2p_streams (creation_author, creation_slug, peer_hex, utc_day, bytes_sent, qualified)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(creation_author, creation_slug, peer_hex, utc_day) DO UPDATE SET
                bytes_sent = excluded.bytes_sent,
                qualified = excluded.qualified",
            params![
                creation_author.as_bytes().as_slice(),
                creation_slug,
                peer_hex,
                utc_day as i64,
                new_bytes as i64,
                new_qual,
            ],
        )
        .map_err(|e| NodeError::Storage(format!("upsert direct_p2p_streams: {e}")))?;
        Ok(prev_qual == 0 && new_qual == 1)
    }

    /// Records an anonymized `--public-web` browser play deduplicated by a daily rotating salted hash
    /// (zero raw visitor IP addresses are ever stored on disk).
    pub fn record_web_portal_play(
        &self,
        creation_author: &ChannelId,
        creation_slug: &str,
        daily_visitor_hash: &str,
        utc_day: u64,
    ) -> Result<bool, NodeError> {
        let conn = self.lock_conn()?;
        let inserted = conn
            .execute(
                "INSERT OR IGNORE INTO web_portal_views (creation_author, creation_slug, daily_visitor_hash, utc_day)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    creation_author.as_bytes().as_slice(),
                    creation_slug,
                    daily_visitor_hash,
                    utc_day as i64
                ],
            )
            .map_err(|e| NodeError::Storage(format!("insert web_portal_views: {e}")))?;
        Ok(inserted > 0)
    }

    /// Verifies and stores an unlinkable 30-second `ViewReceipt` (enforcing Ed25519 signature +
    /// pre-storage BLAKE3 micro-PoW verification before touching SQLite).
    pub fn put_view_receipt(
        &self,
        envelope: SignedEnvelope<ViewReceipt>,
        min_pow_bits: u8,
    ) -> Result<bool, NodeError> {
        envelope.verify()?;
        if envelope.payload.watch_secs < 3 {
            return Err(NodeError::Storage(
                "view receipt watch_secs below minimum threshold".into(),
            ));
        }
        if min_pow_bits > 0 {
            let binding = envelope.payload.pow_binding_bytes(&envelope.author)?;
            let stamp = envelope.payload.pow.as_ref().ok_or_else(|| {
                NodeError::Storage(format!(
                    "view receipt missing required {min_pow_bits}-bit BLAKE3 micro-PoW"
                ))
            })?;
            verify_pow(&binding, stamp, min_pow_bits)?;
        }
        let cbor = canonical_cbor_bytes(&envelope)?;
        let epoch_i64 = i64::from(envelope.payload.epoch_bucket);
        let watch_i64 = i64::from(envelope.payload.watch_secs);
        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin put_view_receipt tx: {e}")))?;
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO swarm_view_receipts
                    (creation_author, creation_slug, view_key, epoch_bucket, watch_secs, envelope_cbor)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    envelope.payload.creation_author.as_bytes().as_slice(),
                    &envelope.payload.creation_slug,
                    envelope.author.as_bytes().as_slice(),
                    epoch_i64,
                    watch_i64,
                    cbor,
                ],
            )
            .map_err(|e| NodeError::Storage(format!("insert swarm_view_receipts: {e}")))?;
        if inserted > 0 {
            let ch = envelope.payload.creation_author;
            let created_at = envelope.created_at;
            Self::append_sync_log(&tx, &ch, created_at, &SyncRecord::ViewReceipt(envelope))?;
        }
        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit put_view_receipt tx: {e}")))?;
        Ok(inserted > 0)
    }

    /// Enqueue a signed social record (view receipt, like/dislike, comment, subscription) for
    /// automatic background retry when a creator's node is temporarily unreachable or slow to
    /// resolve over DHT/relay (e.g., in Privacy Mode). Bounded to 500 newest rows.
    pub fn enqueue_pending_social_push(
        &self,
        target: &ChannelId,
        record: &SyncRecord,
        created_at: u64,
    ) -> Result<(), NodeError> {
        let cbor = canonical_cbor_bytes(record)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage("outbox record exceeds max size".to_string()));
        }
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO pending_social_outbox (target_channel, record_cbor, created_at)
             VALUES (?1, ?2, ?3)",
            params![target.as_bytes().as_slice(), cbor.as_slice(), created_at as i64],
        )
        .map_err(|e| NodeError::Storage(format!("insert pending_social_outbox: {e}")))?;
        // Keep the outbox strictly bounded so unreachable channels never bloat SQLite.
        let _ = conn.execute(
            "DELETE FROM pending_social_outbox
             WHERE id NOT IN (SELECT id FROM pending_social_outbox ORDER BY id DESC LIMIT 500)",
            [],
        );
        Ok(())
    }

    /// Return up to `limit` pending outbound social records waiting to be pushed to their creators.
    pub fn list_pending_social_pushes(
        &self,
        limit: usize,
    ) -> Result<Vec<(i64, ChannelId, SyncRecord)>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, target_channel, record_cbor FROM pending_social_outbox
                 ORDER BY id ASC LIMIT ?1",
            )
            .map_err(|e| NodeError::Storage(format!("prepare list_pending_social_pushes: {e}")))?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })
            .map_err(|e| NodeError::Storage(format!("query list_pending_social_pushes: {e}")))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok((id, ch_bytes, rec_bytes)) = row
                && let Ok(arr) = <[u8; 32]>::try_from(ch_bytes.as_slice())
                && let Ok(rec) = ciborium::from_reader::<SyncRecord, _>(rec_bytes.as_slice())
            {
                out.push((id, ChannelId::from_bytes(arr), rec));
            }
        }
        Ok(out)
    }

    /// Remove successfully delivered social outbox rows by primary key ID.
    pub fn delete_pending_social_pushes(&self, ids: &[i64]) -> Result<(), NodeError> {
        if ids.is_empty() {
            return Ok(());
        }
        let conn = self.lock_conn()?;
        for &id in ids {
            let _ = conn.execute("DELETE FROM pending_social_outbox WHERE id = ?1", params![id]);
        }
        Ok(())
    }

    /// Store an Ed25519-verified dual-rail `ReleaseManifest` (peer-seeded software update metadata),
    /// enforcing monotonic `created_at` per `(author, version)` so stale manifests never overwrite
    /// newer ones.
    pub fn put_release_manifest(
        &self,
        envelope: SignedEnvelope<localpeer_proto::ReleaseManifest>,
    ) -> Result<(), NodeError> {
        envelope.verify()?;
        let cbor = canonical_cbor_bytes(&envelope)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage(
                "release manifest exceeds max payload".to_string(),
            ));
        }
        let created_at_i64 = u64_to_sql_i64(envelope.created_at, "release_manifest.created_at")?;
        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin put_release_manifest tx: {e}")))?;
        let existing_ts: Option<i64> = tx
            .query_row(
                "SELECT created_at FROM release_manifests WHERE author = ?1 AND version = ?2",
                params![
                    envelope.author.as_bytes().as_slice(),
                    &envelope.payload.version
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query release_manifests: {e}")))?;
        if existing_ts.is_some_and(|ts| ts >= created_at_i64) {
            return Ok(());
        }
        tx.execute(
            "INSERT INTO release_manifests (author, version, created_at, envelope_cbor)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(author, version) DO UPDATE SET
                created_at = excluded.created_at,
                envelope_cbor = excluded.envelope_cbor",
            params![
                envelope.author.as_bytes().as_slice(),
                &envelope.payload.version,
                created_at_i64,
                cbor,
            ],
        )
        .map_err(|e| NodeError::Storage(format!("insert release_manifests: {e}")))?;
        let author = envelope.author;
        let created_at = envelope.created_at;
        Self::append_sync_log(&tx, &author, created_at, &SyncRecord::ReleaseManifest(envelope))?;
        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit put_release_manifest tx: {e}")))?;
        Ok(())
    }

    /// List locally known verified `ReleaseManifest`s, newest first.
    pub fn list_release_manifests(
        &self,
    ) -> Result<Vec<SignedEnvelope<localpeer_proto::ReleaseManifest>>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT envelope_cbor FROM release_manifests ORDER BY created_at DESC LIMIT 32")
            .map_err(|e| NodeError::Storage(format!("prepare list_release_manifests: {e}")))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, Vec<u8>>(0))
            .map_err(|e| NodeError::Storage(format!("query list_release_manifests: {e}")))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(raw) = row
                && let Ok(env) =
                    ciborium::from_reader::<SignedEnvelope<localpeer_proto::ReleaseManifest>, _>(
                        raw.as_slice(),
                    )
                && env.verify().is_ok()
            {
                out.push(env);
            }
        }
        Ok(out)
    }

    /// Returns the Honest 3-Tier view & outbound seeding breakdown for a single creation.
    pub fn video_view_stats(
        &self,
        creation_author: &ChannelId,
        creation_slug: &str,
    ) -> Result<VideoViewStats, NodeError> {
        let conn = self.lock_conn()?;
        let ch = creation_author.as_bytes().as_slice();
        let (direct, bytes): (i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM(qualified), 0), COALESCE(SUM(bytes_sent), 0)
                 FROM direct_p2p_streams WHERE creation_author = ?1 AND creation_slug = ?2",
                params![ch, creation_slug],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let swarm: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM swarm_view_receipts
                 WHERE creation_author = ?1 AND creation_slug = ?2",
                params![ch, creation_slug],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let web: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM web_portal_views
                 WHERE creation_author = ?1 AND creation_slug = ?2",
                params![ch, creation_slug],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let direct_u = direct.max(0) as u64;
        let swarm_u = swarm.max(0) as u64;
        let web_u = web.max(0) as u64;
        Ok(VideoViewStats {
            direct_p2p_streams: direct_u,
            outbound_bytes_seeded: bytes.max(0) as u64,
            swarm_views: swarm_u,
            web_portal_views: web_u,
            total_views: direct_u.max(swarm_u).saturating_add(web_u),
        })
    }

    /// Record or update a viewer's local Watch History entry with resume timestamp (strictly local).
    pub fn record_watch_history(
        &self,
        creator: &ChannelId,
        slug: &str,
        last_position_sec: u64,
        watched_at: u64,
    ) -> Result<(), NodeError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO watch_history (creator_id, slug, last_position_sec, watched_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(creator_id, slug) DO UPDATE SET
                last_position_sec = excluded.last_position_sec,
                watched_at = excluded.watched_at",
            params![
                creator.as_bytes().as_slice(),
                slug,
                last_position_sec as i64,
                watched_at as i64
            ],
        )
        .map_err(|e| NodeError::Storage(format!("upsert watch_history: {e}")))?;
        Ok(())
    }

    /// List recent local Watch History entries `(creator, slug, last_position_sec, watched_at)`.
    pub fn list_watch_history(
        &self,
        limit: usize,
    ) -> Result<Vec<(ChannelId, String, u64, u64)>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT creator_id, slug, last_position_sec, watched_at
                 FROM watch_history ORDER BY watched_at DESC LIMIT ?1",
            )
            .map_err(|e| NodeError::Storage(format!("prepare watch_history: {e}")))?;
        let rows = stmt
            .query_map(params![limit.clamp(1, 200) as i64], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)? as u64,
                    r.get::<_, i64>(3)? as u64,
                ))
            })
            .map_err(|e| NodeError::Storage(format!("query watch_history: {e}")))?;
        let mut out = Vec::new();
        for row in rows {
            let (raw_id, slug, pos, ts) =
                row.map_err(|e| NodeError::Storage(format!("read watch_history row: {e}")))?;
            if let Ok(arr) = <[u8; 32]>::try_from(raw_id.as_slice()) {
                out.push((ChannelId::from_bytes(arr), slug, pos, ts));
            }
        }
        Ok(out)
    }

    /// Toggle a creation in the viewer's local Watch Later queue. Returns `true` if saved, `false` if removed.
    pub fn toggle_watch_later(
        &self,
        creator: &ChannelId,
        slug: &str,
        added_at: u64,
    ) -> Result<bool, NodeError> {
        let conn = self.lock_conn()?;
        let existed: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM watch_later WHERE creator_id = ?1 AND slug = ?2",
                params![creator.as_bytes().as_slice(), slug],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("check watch_later: {e}")))?;
        if existed.is_some() {
            conn.execute(
                "DELETE FROM watch_later WHERE creator_id = ?1 AND slug = ?2",
                params![creator.as_bytes().as_slice(), slug],
            )
            .map_err(|e| NodeError::Storage(format!("delete watch_later: {e}")))?;
            Ok(false)
        } else {
            conn.execute(
                "INSERT INTO watch_later (creator_id, slug, added_at) VALUES (?1, ?2, ?3)",
                params![creator.as_bytes().as_slice(), slug, added_at as i64],
            )
            .map_err(|e| NodeError::Storage(format!("insert watch_later: {e}")))?;
            Ok(true)
        }
    }

    /// List all creations saved in the viewer's Watch Later queue, newest first.
    pub fn list_watch_later(&self) -> Result<Vec<(ChannelId, String, u64)>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT creator_id, slug, added_at FROM watch_later ORDER BY added_at DESC")
            .map_err(|e| NodeError::Storage(format!("prepare watch_later: {e}")))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)? as u64,
                ))
            })
            .map_err(|e| NodeError::Storage(format!("query watch_later: {e}")))?;
        let mut out = Vec::new();
        for row in rows {
            let (raw_id, slug, ts) =
                row.map_err(|e| NodeError::Storage(format!("read watch_later row: {e}")))?;
            if let Ok(arr) = <[u8; 32]>::try_from(raw_id.as_slice()) {
                out.push((ChannelId::from_bytes(arr), slug, ts));
            }
        }
        Ok(out)
    }

    /// List all `(creation_author, creation_slug)` items that `voter` has Liked (`vote == 1`).
    pub fn list_liked_creations(
        &self,
        voter: &ChannelId,
    ) -> Result<Vec<(ChannelId, String)>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT creation_author, creation_slug FROM reactions
                 WHERE voter_id = ?1 AND vote = 1 ORDER BY seq DESC",
            )
            .map_err(|e| NodeError::Storage(format!("prepare liked creations: {e}")))?;
        let rows = stmt
            .query_map(params![voter.as_bytes().as_slice()], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| NodeError::Storage(format!("query liked creations: {e}")))?;
        let mut out = Vec::new();
        for row in rows {
            let (raw_id, slug) =
                row.map_err(|e| NodeError::Storage(format!("read liked row: {e}")))?;
            if let Ok(arr) = <[u8; 32]>::try_from(raw_id.as_slice()) {
                out.push((ChannelId::from_bytes(arr), slug));
            }
        }
        Ok(out)
    }

    /// Fetch historical `SyncRecord`s for `channel` strictly after `since_seq` for catch-up sync.
    pub fn list_sync_records_since(
        &self,
        channel: &ChannelId,
        since_seq: u64,
        limit: usize,
    ) -> Result<(Vec<SyncRecord>, u64), NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT local_seq, record_cbor FROM sync_log
                 WHERE channel_id = ?1 AND local_seq > ?2
                 ORDER BY local_seq ASC LIMIT ?3",
            )
            .map_err(|e| NodeError::Storage(format!("prepare sync_log query: {e}")))?;

        let rows = stmt
            .query_map(
                params![
                    channel.as_bytes().as_slice(),
                    since_seq as i64,
                    limit as i64
                ],
                |row| Ok((row.get::<_, i64>(0)? as u64, row.get::<_, Vec<u8>>(1)?)),
            )
            .map_err(|e| NodeError::Storage(format!("query sync_log: {e}")))?;

        let mut records = Vec::new();
        let mut max_seq = since_seq;
        for row in rows {
            let (seq, cbor) = row.map_err(|e| NodeError::Storage(format!("read sync row: {e}")))?;
            let record: SyncRecord = ciborium::from_reader(cbor.as_slice())
                .map_err(|e| NodeError::Storage(format!("decode sync_log record: {e}")))?;
            max_seq = max_seq.max(seq);
            records.push(record);
        }
        Ok((records, max_seq))
    }

    /// Record an auto-pinned blob in the LRU ledger and return hashes to evict if over budget.
    pub fn record_auto_pin_and_compute_evictions(
        &self,
        blob: &BlobHash,
        channel: &ChannelId,
        size_bytes: u64,
        now_unix: u64,
        budget_bytes: u64,
    ) -> Result<Vec<BlobHash>, NodeError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO auto_pin_ledger (blob_hash, channel_id, size_bytes, last_used_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(blob_hash) DO UPDATE SET
                size_bytes = excluded.size_bytes,
                last_used_at = excluded.last_used_at",
            params![
                blob.as_bytes().as_slice(),
                channel.as_bytes().as_slice(),
                size_bytes as i64,
                now_unix as i64
            ],
        )
        .map_err(|e| NodeError::Storage(format!("upsert auto_pin_ledger: {e}")))?;

        let mut total_bytes: u64 = conn
            .query_row(
                "SELECT COALESCE(SUM(size_bytes), 0) FROM auto_pin_ledger",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| NodeError::Storage(format!("sum auto_pin_ledger: {e}")))?
            as u64;

        let mut evicted = Vec::new();
        if total_bytes <= budget_bytes {
            return Ok(evicted);
        }

        // Evict oldest-used pinned blobs (never evicting the blob just pinned) until within budget.
        let mut stmt = conn
            .prepare(
                "SELECT blob_hash, size_bytes FROM auto_pin_ledger
                 WHERE blob_hash != ?1
                 ORDER BY last_used_at ASC",
            )
            .map_err(|e| NodeError::Storage(format!("prepare lru query: {e}")))?;

        let candidates: Vec<(Vec<u8>, u64)> = stmt
            .query_map(params![blob.as_bytes().as_slice()], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)? as u64))
            })
            .map_err(|e| NodeError::Storage(format!("query lru: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| NodeError::Storage(format!("collect lru: {e}")))?;

        drop(stmt);

        for (raw_hash, sz) in candidates {
            if total_bytes <= budget_bytes {
                break;
            }
            if let Ok(arr) = <[u8; 32]>::try_from(raw_hash.as_slice()) {
                conn.execute(
                    "DELETE FROM auto_pin_ledger WHERE blob_hash = ?1",
                    params![raw_hash.as_slice()],
                )
                .map_err(|e| NodeError::Storage(format!("delete lru row: {e}")))?;
                total_bytes = total_bytes.saturating_sub(sz);
                evicted.push(BlobHash::from_bytes(arr));
            }
        }

        Ok(evicted)
    }

    /// Return verified creator-countersigned `SignedBoost` SuperChats for a creation or live stream,
    /// ordered newest-first.
    pub fn list_boosts(
        &self,
        creation_author: &ChannelId,
        creation_slug: &str,
        limit: usize,
    ) -> Result<Vec<SignedBoost>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT boost_cbor FROM signed_boosts
                 WHERE creation_author = ?1 AND creation_slug = ?2
                 ORDER BY verified_at DESC
                 LIMIT ?3",
            )
            .map_err(|e| NodeError::Storage(format!("prepare list_boosts: {e}")))?;

        let rows = stmt
            .query_map(
                params![
                    creation_author.as_bytes().as_slice(),
                    creation_slug,
                    limit.clamp(1, 200) as i64
                ],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .map_err(|e| NodeError::Storage(format!("query list_boosts: {e}")))?;

        let mut out = Vec::new();
        for raw in rows {
            let bytes = raw.map_err(|e| NodeError::Storage(format!("read boost row: {e}")))?;
            if let Ok(boost) = ciborium::from_reader::<SignedBoost, _>(bytes.as_slice())
                && boost.verify_countersig().is_ok()
            {
                out.push(boost);
            }
        }
        Ok(out)
    }

    /// Create a new playlist/series owned by `owner`.
    pub fn create_playlist(
        &self,
        playlist_id: &str,
        owner: &ChannelId,
        title: &str,
        description: &str,
        now_unix: u64,
    ) -> Result<PlaylistRecord, NodeError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO playlists (playlist_id, owner_id, title, description, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                playlist_id,
                owner.as_bytes().as_slice(),
                title,
                description,
                now_unix as i64,
                now_unix as i64
            ],
        )
        .map_err(|e| NodeError::Storage(format!("insert playlist: {e}")))?;
        Ok(PlaylistRecord {
            playlist_id: playlist_id.to_string(),
            owner_id: *owner,
            title: title.to_string(),
            description: description.to_string(),
            created_at: now_unix,
            updated_at: now_unix,
            items: vec![],
        })
    }

    /// List all locally stored playlists with their ordered `(creator, slug)` items.
    pub fn list_playlists(&self) -> Result<Vec<PlaylistRecord>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT playlist_id, owner_id, title, description, created_at, updated_at
                 FROM playlists
                 ORDER BY updated_at DESC",
            )
            .map_err(|e| NodeError::Storage(format!("prepare list_playlists: {e}")))?;
        let base_rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)? as u64,
                    row.get::<_, i64>(5)? as u64,
                ))
            })
            .map_err(|e| NodeError::Storage(format!("query list_playlists: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| NodeError::Storage(format!("collect playlists: {e}")))?;
        drop(stmt);

        let mut item_stmt = conn
            .prepare(
                "SELECT creator_id, slug FROM playlist_items
                 WHERE playlist_id = ?1
                 ORDER BY position ASC",
            )
            .map_err(|e| NodeError::Storage(format!("prepare playlist_items: {e}")))?;

        let mut out = Vec::with_capacity(base_rows.len());
        for (playlist_id, raw_owner, title, description, created_at, updated_at) in base_rows {
            let Ok(owner_arr) = <[u8; 32]>::try_from(raw_owner.as_slice()) else {
                continue;
            };
            let items: Vec<(ChannelId, String)> = item_stmt
                .query_map(params![&playlist_id], |row| {
                    Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|e| NodeError::Storage(format!("query playlist_items: {e}")))?
                .filter_map(|r| r.ok())
                .filter_map(|(raw_ch, slug)| {
                    <[u8; 32]>::try_from(raw_ch.as_slice())
                        .ok()
                        .map(|arr| (ChannelId::from_bytes(arr), slug))
                })
                .collect();
            out.push(PlaylistRecord {
                playlist_id,
                owner_id: ChannelId::from_bytes(owner_arr),
                title,
                description,
                created_at,
                updated_at,
                items,
            });
        }
        Ok(out)
    }

    /// Append `(creator, slug)` to `playlist_id` (no-op if already present).
    pub fn add_playlist_item(
        &self,
        playlist_id: &str,
        creator: &ChannelId,
        slug: &str,
        now_unix: u64,
    ) -> Result<(), NodeError> {
        let conn = self.lock_conn()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM playlist_items
                 WHERE playlist_id = ?1 AND creator_id = ?2 AND slug = ?3",
                params![playlist_id, creator.as_bytes().as_slice(), slug],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("check playlist item: {e}")))?;
        if exists.is_some() {
            return Ok(());
        }
        let next_pos: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(position) + 1, 0) FROM playlist_items WHERE playlist_id = ?1",
                params![playlist_id],
                |r| r.get(0),
            )
            .map_err(|e| NodeError::Storage(format!("next playlist position: {e}")))?;
        conn.execute(
            "INSERT INTO playlist_items (playlist_id, position, creator_id, slug)
             VALUES (?1, ?2, ?3, ?4)",
            params![playlist_id, next_pos, creator.as_bytes().as_slice(), slug],
        )
        .map_err(|e| NodeError::Storage(format!("insert playlist item: {e}")))?;
        conn.execute(
            "UPDATE playlists SET updated_at = ?1 WHERE playlist_id = ?2",
            params![now_unix as i64, playlist_id],
        )
        .map_err(|e| NodeError::Storage(format!("touch playlist: {e}")))?;
        Ok(())
    }

    /// Remove `(creator, slug)` from `playlist_id`.
    pub fn remove_playlist_item(
        &self,
        playlist_id: &str,
        creator: &ChannelId,
        slug: &str,
        now_unix: u64,
    ) -> Result<(), NodeError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM playlist_items WHERE playlist_id = ?1 AND creator_id = ?2 AND slug = ?3",
            params![playlist_id, creator.as_bytes().as_slice(), slug],
        )
        .map_err(|e| NodeError::Storage(format!("delete playlist item: {e}")))?;
        conn.execute(
            "UPDATE playlists SET updated_at = ?1 WHERE playlist_id = ?2",
            params![now_unix as i64, playlist_id],
        )
        .map_err(|e| NodeError::Storage(format!("touch playlist: {e}")))?;
        Ok(())
    }

    /// Delete a playlist and all of its item references.
    pub fn delete_playlist(&self, playlist_id: &str) -> Result<bool, NodeError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM playlist_items WHERE playlist_id = ?1",
            params![playlist_id],
        )
        .map_err(|e| NodeError::Storage(format!("delete playlist items: {e}")))?;
        let rows = conn
            .execute(
                "DELETE FROM playlists WHERE playlist_id = ?1",
                params![playlist_id],
            )
            .map_err(|e| NodeError::Storage(format!("delete playlist: {e}")))?;
        Ok(rows > 0)
    }

    /// Fetch or lazily generate a creator's local 32-byte `XChaCha20-Poly1305` tier content key.
    pub fn get_or_create_tier_key(
        &self,
        creator: &ChannelId,
        tier_id: &str,
        key_gen: impl FnOnce() -> [u8; 32],
        now_unix: u64,
    ) -> Result<[u8; 32], NodeError> {
        let conn = self.lock_conn()?;
        let existing: Option<Vec<u8>> = conn
            .query_row(
                "SELECT tier_key FROM membership_tiers WHERE creator_id = ?1 AND tier_id = ?2",
                params![creator.as_bytes().as_slice(), tier_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query tier key: {e}")))?;
        if let Some(raw) = existing
            && let Ok(arr) = <[u8; 32]>::try_from(raw.as_slice())
        {
            return Ok(arr);
        }
        let fresh = key_gen();
        conn.execute(
            "INSERT INTO membership_tiers (creator_id, tier_id, tier_key, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                creator.as_bytes().as_slice(),
                tier_id,
                fresh.as_slice(),
                now_unix as i64
            ],
        )
        .map_err(|e| NodeError::Storage(format!("insert tier key: {e}")))?;
        Ok(fresh)
    }

    /// Look up a creator's locally stored 32-byte tier content key without creating one.
    pub fn get_tier_key(
        &self,
        creator: &ChannelId,
        tier_id: &str,
    ) -> Result<Option<[u8; 32]>, NodeError> {
        let conn = self.lock_conn()?;
        let existing: Option<Vec<u8>> = conn
            .query_row(
                "SELECT tier_key FROM membership_tiers WHERE creator_id = ?1 AND tier_id = ?2",
                params![creator.as_bytes().as_slice(), tier_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("get tier key: {e}")))?;
        Ok(existing.and_then(|v| <[u8; 32]>::try_from(v.as_slice()).ok()))
    }

    /// List membership tiers configured by `creator`.
    pub fn list_membership_tiers(&self, creator: &ChannelId) -> Result<Vec<(String, u64)>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT tier_id, created_at FROM membership_tiers
                 WHERE creator_id = ?1
                 ORDER BY created_at DESC",
            )
            .map_err(|e| NodeError::Storage(format!("prepare list_membership_tiers: {e}")))?;
        let rows = stmt
            .query_map(params![creator.as_bytes().as_slice()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u64))
            })
            .map_err(|e| NodeError::Storage(format!("query list_membership_tiers: {e}")))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| NodeError::Storage(format!("read tier row: {e}")))?);
        }
        Ok(out)
    }

    /// Store a verified `SignedEnvelope<MembershipPass>` (either issued by creator or imported by fan),
    /// rejecting stale downgrades so an older expired pass cannot overwrite a renewed active pass.
    pub fn put_membership_pass(&self, env: SignedEnvelope<MembershipPass>) -> Result<(), NodeError> {
        env.verify()?;
        if env.author != env.payload.creator {
            return Err(NodeError::Storage(
                "membership pass signer does not match creator".to_string(),
            ));
        }
        let valid_until_i64 = u64_to_sql_i64(env.payload.valid_until, "membership_pass.valid_until")?;
        let cbor = canonical_cbor_bytes(&env)?;
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO membership_passes (creator_id, tier_id, member_id, valid_until, envelope_cbor)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(creator_id, tier_id, member_id) DO UPDATE SET
                valid_until = excluded.valid_until,
                envelope_cbor = excluded.envelope_cbor
             WHERE excluded.valid_until >= membership_passes.valid_until",
            params![
                env.payload.creator.as_bytes().as_slice(),
                &env.payload.tier_id,
                env.payload.member.as_bytes().as_slice(),
                valid_until_i64,
                cbor.as_slice()
            ],
        )
        .map_err(|e| NodeError::Storage(format!("upsert membership_pass: {e}")))?;
        Ok(())
    }

    /// Look up a stored `SignedEnvelope<MembershipPass>` for `(creator, tier_id, member)`.
    pub fn get_membership_pass(
        &self,
        creator: &ChannelId,
        tier_id: &str,
        member: &ChannelId,
    ) -> Result<Option<SignedEnvelope<MembershipPass>>, NodeError> {
        let conn = self.lock_conn()?;
        let raw: Option<Vec<u8>> = conn
            .query_row(
                "SELECT envelope_cbor FROM membership_passes
                 WHERE creator_id = ?1 AND tier_id = ?2 AND member_id = ?3",
                params![
                    creator.as_bytes().as_slice(),
                    tier_id,
                    member.as_bytes().as_slice()
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("get membership_pass: {e}")))?;
        match raw {
            Some(bytes) => {
                let env: SignedEnvelope<MembershipPass> =
                    ciborium::from_reader(bytes.as_slice())
                        .map_err(|e| NodeError::Storage(format!("decode membership_pass: {e}")))?;
                env.verify()?;
                Ok(Some(env))
            }
            None => Ok(None),
        }
    }

    /// List all stored `SignedEnvelope<MembershipPass>` records (issued and held).
    pub fn list_membership_passes(&self) -> Result<Vec<SignedEnvelope<MembershipPass>>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT envelope_cbor FROM membership_passes ORDER BY valid_until DESC")
            .map_err(|e| NodeError::Storage(format!("prepare list_membership_passes: {e}")))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, Vec<u8>>(0))
            .map_err(|e| NodeError::Storage(format!("query list_membership_passes: {e}")))?;
        let mut out = Vec::new();
        for raw in rows {
            let bytes = raw.map_err(|e| NodeError::Storage(format!("read pass row: {e}")))?;
            if let Ok(env) = ciborium::from_reader::<SignedEnvelope<MembershipPass>, _>(bytes.as_slice())
                && env.verify().is_ok()
            {
                out.push(env);
            }
        }
        Ok(out)
    }

    /// Persist a lightweight key/value runtime setting (e.g. `auto_pin_budget_bytes`, `remote_seedbox`).
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), NodeError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO node_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(|e| NodeError::Storage(format!("set_setting '{key}': {e}")))?;
        Ok(())
    }

    /// Read a previously saved runtime setting by `key`.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>, NodeError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT value FROM node_settings WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| NodeError::Storage(format!("get_setting '{key}': {e}")))
    }

    /// Evict oldest auto-pinned foreign blobs until total auto-pinned usage fits within `budget_bytes`.
    pub fn enforce_auto_pin_budget(&self, budget_bytes: u64) -> Result<Vec<BlobHash>, NodeError> {
        let conn = self.lock_conn()?;
        let mut total_bytes: u64 = conn
            .query_row(
                "SELECT COALESCE(SUM(size_bytes), 0) FROM auto_pin_ledger",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| NodeError::Storage(format!("sum auto_pin_ledger: {e}")))?
            as u64;

        let mut evicted = Vec::new();
        if total_bytes <= budget_bytes {
            return Ok(evicted);
        }

        let mut stmt = conn
            .prepare("SELECT blob_hash, size_bytes FROM auto_pin_ledger ORDER BY last_used_at ASC")
            .map_err(|e| NodeError::Storage(format!("prepare budget lru: {e}")))?;
        let rows: Vec<(Vec<u8>, u64)> = stmt
            .query_map([], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)? as u64))
            })
            .map_err(|e| NodeError::Storage(format!("query budget lru: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| NodeError::Storage(format!("collect budget lru: {e}")))?;
        drop(stmt);

        for (raw_hash, sz) in rows {
            if total_bytes <= budget_bytes {
                break;
            }
            if let Ok(arr) = <[u8; 32]>::try_from(raw_hash.as_slice()) {
                conn.execute(
                    "DELETE FROM auto_pin_ledger WHERE blob_hash = ?1",
                    params![raw_hash.as_slice()],
                )
                .map_err(|e| NodeError::Storage(format!("delete lru row: {e}")))?;
                total_bytes = total_bytes.saturating_sub(sz);
                evicted.push(BlobHash::from_bytes(arr));
            }
        }
        Ok(evicted)
    }

    /// Clear ALL auto-pinned foreign blobs from the LRU ledger (never affects the creator's own uploads).
    pub fn clear_auto_pin_ledger(&self) -> Result<Vec<BlobHash>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT blob_hash FROM auto_pin_ledger")
            .map_err(|e| NodeError::Storage(format!("prepare clear auto_pin: {e}")))?;
        let blobs: Vec<BlobHash> = stmt
            .query_map([], |row| row.get::<_, Vec<u8>>(0))
            .map_err(|e| NodeError::Storage(format!("query clear auto_pin: {e}")))?
            .filter_map(|r| r.ok())
            .filter_map(|raw| <[u8; 32]>::try_from(raw.as_slice()).ok().map(BlobHash::from_bytes))
            .collect();
        drop(stmt);
        conn.execute("DELETE FROM auto_pin_ledger", [])
            .map_err(|e| NodeError::Storage(format!("clear auto_pin_ledger: {e}")))?;
        Ok(blobs)
    }

    /// Verify and store a signed peer-to-peer `DisputeNotice` for `target_creator`.
    pub fn put_dispute_notice(
        &self,
        target_creator: &ChannelId,
        env: SignedEnvelope<DisputeNotice>,
    ) -> Result<BlobHash, NodeError> {
        env.verify()?;
        let cbor = canonical_cbor_bytes(&env)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage("dispute notice exceeds max payload size".to_string()));
        }
        let dispute_id = BlobHash::of_bytes(&cbor);
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT OR IGNORE INTO dispute_notices
                (dispute_id, target_creator, target_slug, resolved, created_at, envelope_cbor)
             VALUES (?1, ?2, ?3, 0, ?4, ?5)",
            params![
                dispute_id.as_bytes().as_slice(),
                target_creator.as_bytes().as_slice(),
                &env.payload.target_slug,
                env.created_at as i64,
                cbor.as_slice()
            ],
        )
        .map_err(|e| NodeError::Storage(format!("insert dispute_notice: {e}")))?;
        Ok(dispute_id)
    }

    /// List verified peer-to-peer copyright/provenance disputes addressed to `target_creator`.
    pub fn list_dispute_notices(
        &self,
        target_creator: &ChannelId,
    ) -> Result<Vec<StoredDisputeNotice>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT dispute_id, resolved, envelope_cbor FROM dispute_notices
                 WHERE target_creator = ?1
                 ORDER BY created_at DESC LIMIT 200",
            )
            .map_err(|e| NodeError::Storage(format!("prepare list_dispute_notices: {e}")))?;
        let rows = stmt
            .query_map(params![target_creator.as_bytes().as_slice()], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, i64>(1)? != 0,
                    row.get::<_, Vec<u8>>(2)?,
                ))
            })
            .map_err(|e| NodeError::Storage(format!("query list_dispute_notices: {e}")))?;
        let mut out = Vec::new();
        for row in rows {
            let (raw_id, resolved, cbor) =
                row.map_err(|e| NodeError::Storage(format!("read dispute row: {e}")))?;
            if let Ok(arr) = <[u8; 32]>::try_from(raw_id.as_slice())
                && let Ok(env) =
                    ciborium::from_reader::<SignedEnvelope<DisputeNotice>, _>(cbor.as_slice())
                && env.verify().is_ok()
            {
                out.push(StoredDisputeNotice {
                    dispute_id: BlobHash::from_bytes(arr),
                    target_creator: *target_creator,
                    resolved,
                    envelope: env,
                });
            }
        }
        Ok(out)
    }

    /// Mark a stored `DisputeNotice` as resolved or reopened by the channel owner.
    pub fn mark_dispute_resolved(
        &self,
        dispute_id: &BlobHash,
        resolved: bool,
    ) -> Result<bool, NodeError> {
        let conn = self.lock_conn()?;
        let updated = conn
            .execute(
                "UPDATE dispute_notices SET resolved = ?1 WHERE dispute_id = ?2",
                params![if resolved { 1i64 } else { 0i64 }, dispute_id.as_bytes().as_slice()],
            )
            .map_err(|e| NodeError::Storage(format!("update dispute_notice: {e}")))?;
        Ok(updated > 0)
    }

    /// Validate and ingest any `SyncRecord` (shared by gossip, `LOCALPEER_SYNC_ALPN`, and local ops).
    pub async fn ingest_sync_record(
        &self,
        record: SyncRecord,
        unknown_key_pow_bits: u8,
    ) -> Result<(), NodeError> {
        let encoded = canonical_cbor_bytes(&record)?;
        if encoded.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage(format!(
                "record exceeds max payload size ({} > {})",
                encoded.len(),
                MAX_RECORD_PAYLOAD_BYTES
            )));
        }

        match record {
            SyncRecord::ChannelProfile(env) => self.put_channel_profile(env).await,
            SyncRecord::CreationManifest(env) => self.put_creation(env).await,
            SyncRecord::Comment(env) => {
                let req_bits = if self.is_subscribed_sync(&env.author)? {
                    0
                } else {
                    unknown_key_pow_bits
                };
                self.put_comment(env, req_bits).await
            }
            SyncRecord::Reaction(env) => {
                let req_bits = if self.is_subscribed_sync(&env.author)? {
                    0
                } else {
                    unknown_key_pow_bits
                };
                self.put_reaction(env, req_bits).await
            }
            SyncRecord::ThreadModeration(env) => self.put_thread_moderation(env).await,
            SyncRecord::SponsorSlot(env) => self.put_sponsor_slot(env).await,
            SyncRecord::SignedBoost(boost) => self.put_signed_boost(boost).await,
            SyncRecord::Subscription(env) => {
                let req_bits = if self.is_subscribed_sync(&env.author)? {
                    0
                } else {
                    unknown_key_pow_bits
                };
                self.put_subscriber_receipt(env, req_bits).await
            }
            SyncRecord::ViewReceipt(env) => {
                let req_bits = unknown_key_pow_bits.min(localpeer_proto::DEFAULT_VIEW_POW_BITS);
                self.put_view_receipt(env, req_bits).map(|_| ())
            }
            SyncRecord::ReleaseManifest(env) => self.put_release_manifest(env),
        }
    }

    fn append_sync_log(
        conn: &Connection,
        channel: &ChannelId,
        created_at: u64,
        record: &SyncRecord,
    ) -> Result<(), NodeError> {
        let record_cbor = canonical_cbor_bytes(record)?;
        if record_cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage("sync record exceeds max size".to_string()));
        }
        let record_hash = BlobHash::of_bytes(&record_cbor);
        conn.execute(
            "INSERT OR IGNORE INTO sync_log (channel_id, record_hash, created_at, record_cbor)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                channel.as_bytes().as_slice(),
                record_hash.as_bytes().as_slice(),
                created_at as i64,
                record_cbor.as_slice()
            ],
        )
        .map_err(|e| NodeError::Storage(format!("append sync_log: {e}")))?;
        Ok(())
    }

    /// Lists all sponsor campaigns (active, scheduled, and ended) authored by `creator`.
    ///
    /// Why: `ReplicaStore::active_sponsor_slots` filters strictly to currently live slots matching
    /// a single video slug, whereas Studio's Earn manager needs full visibility into targeted
    /// (`Slugs`) and ended campaigns so creators can manage multiple concurrent brands.
    pub async fn list_all_sponsor_slots(
        &self,
        creator: &ChannelId,
    ) -> Result<Vec<SignedEnvelope<SponsorSlotManifest>>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT envelope_cbor FROM sponsor_slots
                 WHERE creator_id = ?1
                 ORDER BY seq DESC",
            )
            .map_err(|e| NodeError::Storage(format!("prepare list_all_sponsor_slots: {e}")))?;

        let rows = stmt
            .query_map(params![creator.as_bytes().as_slice()], |r| r.get::<_, Vec<u8>>(0))
            .map_err(|e| NodeError::Storage(format!("query list_all_sponsor_slots: {e}")))?;

        let mut all = Vec::new();
        for raw in rows {
            let raw = raw.map_err(|e| NodeError::Storage(format!("read sponsor row: {e}")))?;
            let env: SignedEnvelope<SponsorSlotManifest> = ciborium::from_reader(raw.as_slice())
                .map_err(|e| NodeError::Storage(format!("decode sponsor slot: {e}")))?;
            all.push(env);
        }
        Ok(all)
    }

    /// Persist a cryptographically verified per-channel public subscription receipt (`SubscribeEntry`).
    ///
    /// Security & Sybil defense:
    /// Always verifies the subscriber's Ed25519 signature, enforces monotonic `seq` per
    /// `(creator_id, subscriber_id)` so subscribe/unsubscribe toggles converge deterministically,
    /// and validates BLAKE3 Micro-PoW when `min_pow_bits > 0` to deter fake-follower bot farms.
    pub async fn put_subscriber_receipt(
        &self,
        envelope: SignedEnvelope<SubscribeEntry>,
        min_pow_bits: u8,
    ) -> Result<(), NodeError> {
        envelope.verify()?;
        if envelope.author == envelope.payload.creator {
            return Err(NodeError::Storage(
                "channel cannot subscribe to itself".to_string(),
            ));
        }
        if min_pow_bits > 0 {
            let binding = envelope.payload.pow_binding_bytes(&envelope.author)?;
            let stamp = envelope.payload.pow.ok_or(localpeer_proto::ProtoError::InvalidPow {
                required: min_pow_bits,
                actual: 0,
            })?;
            verify_pow(&binding, &stamp, min_pow_bits)?;
        }
        let cbor = canonical_cbor_bytes(&envelope)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage(
                "subscription receipt exceeds max payload".to_string(),
            ));
        }
        let seq_i64 = u64_to_sql_i64(envelope.payload.seq, "subscribe_entry.seq")?;
        let created_i64 = u64_to_sql_i64(envelope.created_at, "subscribe_entry.created_at")?;

        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin put_subscriber_receipt tx: {e}")))?;
        let existing_seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM channel_subscribers WHERE creator_id = ?1 AND subscriber_id = ?2",
                params![
                    envelope.payload.creator.as_bytes().as_slice(),
                    envelope.author.as_bytes().as_slice(),
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query subscriber seq: {e}")))?;

        if existing_seq.is_some_and(|s| s >= seq_i64) {
            return Ok(());
        }

        tx.execute(
            "INSERT INTO channel_subscribers (creator_id, subscriber_id, active, seq, updated_at, envelope_cbor)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(creator_id, subscriber_id) DO UPDATE SET
                active = excluded.active,
                seq = excluded.seq,
                updated_at = excluded.updated_at,
                envelope_cbor = excluded.envelope_cbor",
            params![
                envelope.payload.creator.as_bytes().as_slice(),
                envelope.author.as_bytes().as_slice(),
                i64::from(envelope.payload.active),
                seq_i64,
                created_i64,
                cbor.as_slice(),
            ],
        )
        .map_err(|e| NodeError::Storage(format!("upsert channel_subscribers: {e}")))?;

        let creator = envelope.payload.creator;
        let created_at = envelope.created_at;
        Self::append_sync_log(
            &tx,
            &creator,
            created_at,
            &SyncRecord::Subscription(envelope),
        )?;
        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit put_subscriber_receipt tx: {e}")))
    }

    /// Count active cryptographically verified public subscribers for `creator`.
    pub fn count_subscribers(&self, creator: &ChannelId) -> Result<u64, NodeError> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM channel_subscribers WHERE creator_id = ?1 AND active = 1",
                params![creator.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .map_err(|e| NodeError::Storage(format!("count_subscribers: {e}")))?;
        Ok(count.max(0) as u64)
    }

    /// List active verified public subscribers `(subscriber_channel_id, subscribed_at_unix)` newest-first.
    pub fn list_subscribers(
        &self,
        creator: &ChannelId,
        limit: usize,
    ) -> Result<Vec<(ChannelId, u64)>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT subscriber_id, updated_at FROM channel_subscribers
                 WHERE creator_id = ?1 AND active = 1
                 ORDER BY updated_at DESC
                 LIMIT ?2",
            )
            .map_err(|e| NodeError::Storage(format!("prepare list_subscribers: {e}")))?;

        let rows = stmt
            .query_map(
                params![creator.as_bytes().as_slice(), limit.max(1) as i64],
                |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)),
            )
            .map_err(|e| NodeError::Storage(format!("query list_subscribers: {e}")))?;

        let mut out = Vec::new();
        for row in rows {
            let (raw_id, ts) =
                row.map_err(|e| NodeError::Storage(format!("read subscriber row: {e}")))?;
            if let Ok(arr) = <[u8; 32]>::try_from(raw_id.as_slice()) {
                out.push((ChannelId::from_bytes(arr), ts.max(0) as u64));
            }
        }
        Ok(out)
    }

    /// Remove `channel` from this node's local `subscriptions` table.
    pub fn unsubscribe_local(&self, channel: &ChannelId) -> Result<(), NodeError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM subscriptions WHERE channel_id = ?1",
            params![channel.as_bytes().as_slice()],
        )
        .map_err(|e| NodeError::Storage(format!("delete subscription: {e}")))?;
        Ok(())
    }

    /// Verifies and stores a creator-countersigned `SignedBoost`, returning `Ok(true)` ONLY when
    /// this boost was newly inserted (and `Ok(false)` on duplicate replay) so OBS alerts never
    /// double-fire when peers re-push historical records.
    pub async fn put_signed_boost_dedup(&self, boost: SignedBoost) -> Result<bool, NodeError> {
        // Security invariant: never store or emit a SuperChat without a valid creator countersig.
        boost.verify_countersig()?;
        let cbor = canonical_cbor_bytes(&boost)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage("signed boost exceeds max payload".to_string()));
        }
        let verified_i64 = u64_to_sql_i64(boost.verified_at, "signed_boost.verified_at")?;

        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin put_signed_boost tx: {e}")))?;
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO signed_boosts (receipt_hash, creation_author, creation_slug, verified_at, boost_cbor)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    boost.receipt_hash.as_bytes().as_slice(),
                    boost.creation_author.as_bytes().as_slice(),
                    &boost.creation_slug,
                    verified_i64,
                    cbor.as_slice()
                ],
            )
            .map_err(|e| NodeError::Storage(format!("insert signed_boost: {e}")))?;

        if inserted > 0 {
            let channel = boost.creation_author;
            let verified_at = boost.verified_at;
            Self::append_sync_log(&tx, &channel, verified_at, &SyncRecord::SignedBoost(boost))?;
        }
        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit put_signed_boost tx: {e}")))?;
        Ok(inserted > 0)
    }

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, NodeError> {
        self.conn
            .lock()
            .map_err(|_| NodeError::Storage("sqlite mutex poisoned".to_string()))
    }
}

impl ReplicaStore for SqliteReplicaStore {
    async fn put_channel_profile(
        &self,
        envelope: SignedEnvelope<ChannelProfile>,
    ) -> Result<(), NodeError> {
        envelope.verify()?;
        self.check_rate_limit(&envelope.author)?;
        let cbor = canonical_cbor_bytes(&envelope)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage("profile exceeds max payload".to_string()));
        }
        let seq_i64 = u64_to_sql_i64(envelope.payload.seq, "channel_profile.seq")?;

        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin put_channel_profile tx: {e}")))?;
        let existing_seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM channel_profiles WHERE channel_id = ?1",
                params![envelope.author.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query profile seq: {e}")))?;

        if existing_seq.is_some_and(|s| s >= seq_i64) {
            return Ok(());
        }

        tx.execute(
            "INSERT INTO channel_profiles (channel_id, seq, envelope_cbor)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(channel_id) DO UPDATE SET seq = excluded.seq, envelope_cbor = excluded.envelope_cbor",
            params![
                envelope.author.as_bytes().as_slice(),
                seq_i64,
                cbor.as_slice()
            ],
        )
        .map_err(|e| NodeError::Storage(format!("upsert profile: {e}")))?;

        let author = envelope.author;
        let created_at = envelope.created_at;
        Self::append_sync_log(&tx, &author, created_at, &SyncRecord::ChannelProfile(envelope))?;
        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit put_channel_profile tx: {e}")))
    }

    async fn get_channel_profile(
        &self,
        channel: &ChannelId,
    ) -> Result<Option<SignedEnvelope<ChannelProfile>>, NodeError> {
        let conn = self.lock_conn()?;
        let bytes: Option<Vec<u8>> = conn
            .query_row(
                "SELECT envelope_cbor FROM channel_profiles WHERE channel_id = ?1",
                params![channel.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("get profile: {e}")))?;
        match bytes {
            Some(raw) => {
                let env: SignedEnvelope<ChannelProfile> = ciborium::from_reader(raw.as_slice())
                    .map_err(|e| NodeError::Storage(format!("decode profile: {e}")))?;
                Ok(Some(env))
            }
            None => Ok(None),
        }
    }

    async fn put_creation(
        &self,
        envelope: SignedEnvelope<CreationManifest>,
    ) -> Result<(), NodeError> {
        envelope.verify()?;
        self.check_rate_limit(&envelope.author)?;
        let cbor = canonical_cbor_bytes(&envelope)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage("creation manifest exceeds max payload".to_string()));
        }
        let published_i64 = u64_to_sql_i64(envelope.payload.published_at, "creation.published_at")?;
        let updated_i64 = u64_to_sql_i64(envelope.payload.updated_at, "creation.updated_at")?;

        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin put_creation tx: {e}")))?;
        let existing_upd: Option<i64> = tx
            .query_row(
                "SELECT updated_at FROM creations WHERE author_id = ?1 AND slug = ?2",
                params![envelope.author.as_bytes().as_slice(), &envelope.payload.slug],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query creation updated_at: {e}")))?;

        // Use `>=` so identical-timestamp replays don't churn SQLite or append duplicate sync rows.
        if existing_upd.is_some_and(|u| u >= updated_i64) {
            return Ok(());
        }

        tx.execute(
            "INSERT INTO creations (author_id, slug, published_at, updated_at, envelope_cbor)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(author_id, slug) DO UPDATE SET
                published_at = excluded.published_at,
                updated_at = excluded.updated_at,
                envelope_cbor = excluded.envelope_cbor",
            params![
                envelope.author.as_bytes().as_slice(),
                &envelope.payload.slug,
                published_i64,
                updated_i64,
                cbor.as_slice()
            ],
        )
        .map_err(|e| NodeError::Storage(format!("upsert creation: {e}")))?;

        Self::index_creation_blobs(&tx, &envelope)?;

        let author = envelope.author;
        let created_at = envelope.created_at;
        Self::append_sync_log(
            &tx,
            &author,
            created_at,
            &SyncRecord::CreationManifest(envelope),
        )?;
        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit put_creation tx: {e}")))
    }

    async fn list_creations(
        &self,
        channel: &ChannelId,
    ) -> Result<Vec<SignedEnvelope<CreationManifest>>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT envelope_cbor FROM creations
                 WHERE author_id = ?1
                 ORDER BY published_at DESC",
            )
            .map_err(|e| NodeError::Storage(format!("prepare list_creations: {e}")))?;

        let rows = stmt
            .query_map(params![channel.as_bytes().as_slice()], |r| {
                r.get::<_, Vec<u8>>(0)
            })
            .map_err(|e| NodeError::Storage(format!("query list_creations: {e}")))?;

        let mut out = Vec::new();
        for raw in rows {
            let raw = raw.map_err(|e| NodeError::Storage(format!("read creation row: {e}")))?;
            let env: SignedEnvelope<CreationManifest> = ciborium::from_reader(raw.as_slice())
                .map_err(|e| NodeError::Storage(format!("decode creation: {e}")))?;
            out.push(env);
        }
        Ok(out)
    }

    async fn put_comment(
        &self,
        envelope: SignedEnvelope<CommentEntry>,
        min_pow_bits: u8,
    ) -> Result<(), NodeError> {
        envelope.verify()?;
        self.check_rate_limit(&envelope.author)?;

        // Pre-storage micro-PoW verification gate for unknown keys (bound to envelope.author).
        if min_pow_bits > 0 {
            let stamp = envelope.payload.pow.ok_or(NodeError::InsufficientPow)?;
            let binding = envelope.payload.pow_binding_bytes(&envelope.author)?;
            verify_pow(&binding, &stamp, min_pow_bits).map_err(|_| NodeError::InsufficientPow)?;
        }

        let cbor = canonical_cbor_bytes(&envelope)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage("comment exceeds max payload".to_string()));
        }
        let seq_i64 = u64_to_sql_i64(envelope.payload.seq, "comment.seq")?;
        let created_i64 = u64_to_sql_i64(envelope.created_at, "comment.created_at")?;

        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin put_comment tx: {e}")))?;
        let existing_seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM comments
                 WHERE creation_author = ?1 AND creation_slug = ?2 AND comment_id = ?3",
                params![
                    envelope.payload.creation_author.as_bytes().as_slice(),
                    &envelope.payload.creation_slug,
                    envelope.payload.comment_id.as_bytes().as_slice()
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query comment seq: {e}")))?;

        if existing_seq.is_some_and(|s| s >= seq_i64) {
            return Ok(());
        }

        let affected = tx
            .execute(
                "INSERT INTO comments (creation_author, creation_slug, comment_id, author_id, seq, created_at, envelope_cbor)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(creation_author, creation_slug, comment_id) DO UPDATE SET
                    seq = excluded.seq,
                    envelope_cbor = excluded.envelope_cbor
                 WHERE comments.author_id = excluded.author_id",
                params![
                    envelope.payload.creation_author.as_bytes().as_slice(),
                    &envelope.payload.creation_slug,
                    envelope.payload.comment_id.as_bytes().as_slice(),
                    envelope.author.as_bytes().as_slice(),
                    seq_i64,
                    created_i64,
                    cbor.as_slice()
                ],
            )
            .map_err(|e| NodeError::Storage(format!("upsert comment: {e}")))?;

        // Only append to `sync_log` if the row was actually inserted/updated; a forged edit from
        // a different author fails the `WHERE comments.author_id = excluded.author_id` guard and
        // returns `affected == 0`, so it must NOT pollute `sync_log`.
        if affected > 0 {
            let channel = envelope.payload.creation_author;
            let created_at = envelope.created_at;
            Self::append_sync_log(&tx, &channel, created_at, &SyncRecord::Comment(envelope))?;
        }
        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit put_comment tx: {e}")))
    }

    async fn list_comments(
        &self,
        creation_author: &ChannelId,
        creation_slug: &str,
    ) -> Result<Vec<SignedEnvelope<CommentEntry>>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT envelope_cbor FROM comments
                 WHERE creation_author = ?1 AND creation_slug = ?2
                 ORDER BY created_at ASC",
            )
            .map_err(|e| NodeError::Storage(format!("prepare list_comments: {e}")))?;

        let rows = stmt
            .query_map(
                params![creation_author.as_bytes().as_slice(), creation_slug],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .map_err(|e| NodeError::Storage(format!("query list_comments: {e}")))?;

        let mut out = Vec::new();
        for raw in rows {
            let raw = raw.map_err(|e| NodeError::Storage(format!("read comment row: {e}")))?;
            let env: SignedEnvelope<CommentEntry> = ciborium::from_reader(raw.as_slice())
                .map_err(|e| NodeError::Storage(format!("decode comment: {e}")))?;
            out.push(env);
        }
        Ok(out)
    }

    async fn put_reaction(
        &self,
        envelope: SignedEnvelope<ReactionEntry>,
        min_pow_bits: u8,
    ) -> Result<(), NodeError> {
        envelope.verify()?;
        envelope.payload.validate_vote()?;
        self.check_rate_limit(&envelope.author)?;

        if min_pow_bits > 0 {
            let stamp = envelope.payload.pow.ok_or(NodeError::InsufficientPow)?;
            let binding = envelope.payload.pow_binding_bytes(&envelope.author)?;
            verify_pow(&binding, &stamp, min_pow_bits).map_err(|_| NodeError::InsufficientPow)?;
        }

        let cbor = canonical_cbor_bytes(&envelope)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage("reaction exceeds max payload".to_string()));
        }
        let seq_i64 = u64_to_sql_i64(envelope.payload.seq, "reaction.seq")?;

        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin put_reaction tx: {e}")))?;
        let existing_seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM reactions
                 WHERE creation_author = ?1 AND creation_slug = ?2 AND voter_id = ?3",
                params![
                    envelope.payload.creation_author.as_bytes().as_slice(),
                    &envelope.payload.creation_slug,
                    envelope.author.as_bytes().as_slice()
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query reaction seq: {e}")))?;

        if existing_seq.is_some_and(|s| s >= seq_i64) {
            return Ok(());
        }

        tx.execute(
            "INSERT INTO reactions (creation_author, creation_slug, voter_id, vote, seq, envelope_cbor)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(creation_author, creation_slug, voter_id) DO UPDATE SET
                vote = excluded.vote,
                seq = excluded.seq,
                envelope_cbor = excluded.envelope_cbor",
            params![
                envelope.payload.creation_author.as_bytes().as_slice(),
                &envelope.payload.creation_slug,
                envelope.author.as_bytes().as_slice(),
                envelope.payload.vote as i64,
                seq_i64,
                cbor.as_slice()
            ],
        )
        .map_err(|e| NodeError::Storage(format!("upsert reaction: {e}")))?;

        let channel = envelope.payload.creation_author;
        let created_at = envelope.created_at;
        Self::append_sync_log(&tx, &channel, created_at, &SyncRecord::Reaction(envelope))?;
        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit put_reaction tx: {e}")))
    }

    async fn put_thread_moderation(
        &self,
        envelope: SignedEnvelope<ThreadModerationList>,
    ) -> Result<(), NodeError> {
        envelope.verify()?;
        let cbor = canonical_cbor_bytes(&envelope)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage("thread moderation exceeds max payload".to_string()));
        }
        let seq_i64 = u64_to_sql_i64(envelope.payload.seq, "thread_moderation.seq")?;

        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin put_thread_moderation tx: {e}")))?;
        let existing_seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM thread_moderation
                 WHERE creation_author = ?1 AND creation_slug = ?2",
                params![
                    envelope.author.as_bytes().as_slice(),
                    &envelope.payload.creation_slug
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query thread_mod seq: {e}")))?;

        if existing_seq.is_some_and(|s| s >= seq_i64) {
            return Ok(());
        }

        tx.execute(
            "INSERT INTO thread_moderation (creation_author, creation_slug, seq, envelope_cbor)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(creation_author, creation_slug) DO UPDATE SET
                seq = excluded.seq,
                envelope_cbor = excluded.envelope_cbor",
            params![
                envelope.author.as_bytes().as_slice(),
                &envelope.payload.creation_slug,
                seq_i64,
                cbor.as_slice()
            ],
        )
        .map_err(|e| NodeError::Storage(format!("upsert thread_mod: {e}")))?;

        let author = envelope.author;
        let created_at = envelope.created_at;
        Self::append_sync_log(
            &tx,
            &author,
            created_at,
            &SyncRecord::ThreadModeration(envelope),
        )?;
        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit put_thread_moderation tx: {e}")))
    }

    async fn put_sponsor_slot(
        &self,
        envelope: SignedEnvelope<SponsorSlotManifest>,
    ) -> Result<(), NodeError> {
        envelope.verify()?;
        let cbor = canonical_cbor_bytes(&envelope)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage("sponsor slot exceeds max payload".to_string()));
        }
        let seq_i64 = u64_to_sql_i64(envelope.payload.seq, "sponsor_slot.seq")?;
        let active_from_i64 = u64_to_sql_i64(envelope.payload.active_from, "sponsor_slot.active_from")?;
        let expires_at_i64 = u64_to_sql_i64(envelope.payload.expires_at, "sponsor_slot.expires_at")?;

        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin put_sponsor_slot tx: {e}")))?;
        let existing_seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM sponsor_slots WHERE creator_id = ?1 AND campaign_id = ?2",
                params![
                    envelope.author.as_bytes().as_slice(),
                    &envelope.payload.campaign_id
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| NodeError::Storage(format!("query sponsor seq: {e}")))?;

        if existing_seq.is_some_and(|s| s >= seq_i64) {
            return Ok(());
        }

        tx.execute(
            "INSERT INTO sponsor_slots (creator_id, campaign_id, seq, active_from, expires_at, envelope_cbor)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(creator_id, campaign_id) DO UPDATE SET
                seq = excluded.seq,
                active_from = excluded.active_from,
                expires_at = excluded.expires_at,
                envelope_cbor = excluded.envelope_cbor",
            params![
                envelope.author.as_bytes().as_slice(),
                &envelope.payload.campaign_id,
                seq_i64,
                active_from_i64,
                expires_at_i64,
                cbor.as_slice()
            ],
        )
        .map_err(|e| NodeError::Storage(format!("upsert sponsor_slot: {e}")))?;

        let author = envelope.author;
        let created_at = envelope.created_at;
        Self::append_sync_log(&tx, &author, created_at, &SyncRecord::SponsorSlot(envelope))?;
        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit put_sponsor_slot tx: {e}")))
    }

    async fn active_sponsor_slots(
        &self,
        creator: &ChannelId,
        creation_slug: &str,
        now_unix: u64,
    ) -> Result<Vec<SignedEnvelope<SponsorSlotManifest>>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT envelope_cbor FROM sponsor_slots
                 WHERE creator_id = ?1 AND active_from <= ?2 AND expires_at > ?2",
            )
            .map_err(|e| NodeError::Storage(format!("prepare active_sponsor_slots: {e}")))?;

        let rows = stmt
            .query_map(
                params![creator.as_bytes().as_slice(), now_unix as i64],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .map_err(|e| NodeError::Storage(format!("query active_sponsor_slots: {e}")))?;

        let mut matched = Vec::new();
        for raw in rows {
            let raw = raw.map_err(|e| NodeError::Storage(format!("read sponsor row: {e}")))?;
            let env: SignedEnvelope<SponsorSlotManifest> = ciborium::from_reader(raw.as_slice())
                .map_err(|e| NodeError::Storage(format!("decode sponsor slot: {e}")))?;
            if env.payload.matches_creation(creation_slug, now_unix) {
                matched.push(env);
            }
        }
        Ok(matched)
    }

    async fn put_signed_boost(&self, boost: SignedBoost) -> Result<(), NodeError> {
        let _ = self.put_signed_boost_dedup(boost).await?;
        Ok(())
    }

    async fn subscribe(&self, channel: ChannelId, auto_pin: bool) -> Result<(), NodeError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO subscriptions (channel_id, auto_pin) VALUES (?1, ?2)
             ON CONFLICT(channel_id) DO UPDATE SET auto_pin = excluded.auto_pin",
            params![channel.as_bytes().as_slice(), i64::from(auto_pin)],
        )
        .map_err(|e| NodeError::Storage(format!("upsert subscription: {e}")))?;
        Ok(())
    }

    async fn list_subscriptions(&self) -> Result<Vec<ChannelId>, NodeError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT channel_id FROM subscriptions")
            .map_err(|e| NodeError::Storage(format!("prepare list_subscriptions: {e}")))?;

        let rows = stmt
            .query_map([], |r| r.get::<_, Vec<u8>>(0))
            .map_err(|e| NodeError::Storage(format!("query list_subscriptions: {e}")))?;

        let mut out = Vec::new();
        for raw in rows {
            let raw = raw.map_err(|e| NodeError::Storage(format!("read subscription: {e}")))?;
            if let Ok(arr) = <[u8; 32]>::try_from(raw.as_slice()) {
                out.push(ChannelId::from_bytes(arr));
            }
        }
        Ok(out)
    }
}
