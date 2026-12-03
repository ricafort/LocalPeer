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
    BlobHash, ChannelId, CreationManifest, DisputeNotice, SignedEnvelope, canonical_cbor_bytes,
};
use rusqlite::{Connection, OptionalExtension, params};

use crate::sync::SyncRecord;
use crate::NodeError;

mod analytics;
mod replica;
mod social;
mod vault;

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
pub(super) fn u64_to_sql_i64(value: u64, field: &str) -> Result<i64, NodeError> {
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
    pub(super) fn check_rate_limit(&self, author: &ChannelId) -> Result<(), NodeError> {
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

    /// Updates the O(1) `blob_creation_index` mapping for all renditions of `env`.
    pub(super) fn index_creation_blobs(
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

    pub(super) fn append_sync_log(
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

    pub(super) fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, NodeError> {
        self.conn
            .lock()
            .map_err(|_| NodeError::Storage("sqlite mutex poisoned".to_string()))
    }
}
