//! Honest 3-tier view analytics, transfer accounting, and log compaction on `SqliteReplicaStore`.

#![allow(unused_imports)]
use localpeer_proto::{
    BlobHash, ChannelId, ChannelProfile, CommentEntry, CreationManifest, DisputeNotice,
    MembershipPass, ReactionEntry, SignedBoost, SignedEnvelope, SponsorSlotManifest,
    SubscribeEntry, ThreadModerationList, ViewReceipt, canonical_cbor_bytes, verify_pow,
};
use rusqlite::{OptionalExtension, params};

use super::{
    ChannelAnalyticsSummary, MAX_RECORD_PAYLOAD_BYTES, PlaylistRecord, SqliteReplicaStore,
    StoredDisputeNotice, VideoViewStats, u64_to_sql_i64,
};
use crate::sync::SyncRecord;
use crate::NodeError;

impl SqliteReplicaStore {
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

    /// Prune unbounded historical rows from `sync_log` and expired dedup entries from
    /// `direct_p2p_views` while preserving primary catalog tables and lifetime view counts.
    ///
    /// Why retention compaction exists (`W6-P3-4`):
    /// Long-running 24/7 seedboxes accumulate thousands of incremental `sync_log` mutations and
    /// per-transfer dedup rows. Bounding `sync_log` per channel and pruning aged raw view dedup
    /// entries keeps SQLite footprint predictable without losing any live channel data.
    pub fn compact_retention_logs(
        &self,
        max_sync_log_rows_per_channel: usize,
        max_view_age_secs: u64,
        now_unix: u64,
    ) -> Result<usize, NodeError> {
        let keep_per_channel = i64::try_from(max_sync_log_rows_per_channel.max(1))
            .map_err(|_| NodeError::Storage("max_sync_log_rows_per_channel overflow".to_string()))?;
        let cutoff_day_i64 =
            u64_to_sql_i64(now_unix.saturating_sub(max_view_age_secs) / 86_400, "view_cutoff_day")?;

        let conn = self.lock_conn()?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| NodeError::Storage(format!("begin compact_retention_logs tx: {e}")))?;

        // Retain the newest `keep_per_channel` rows per channel in `sync_log`.
        let pruned_sync = tx
            .execute(
                "DELETE FROM sync_log
                 WHERE local_seq NOT IN (
                     SELECT local_seq FROM (
                         SELECT local_seq,
                                ROW_NUMBER() OVER (PARTITION BY channel_id ORDER BY local_seq DESC) AS rn
                         FROM sync_log
                     )
                     WHERE rn <= ?1
                 )",
                params![keep_per_channel],
            )
            .map_err(|e| NodeError::Storage(format!("compact sync_log: {e}")))?;

        // Prune aged non-qualified (`qualified = 0`) ephemeral partial transfer rows older than
        // the retention window while preserving all qualified lifetime view rows intact.
        let pruned_views = tx
            .execute(
                "DELETE FROM direct_p2p_streams WHERE qualified = 0 AND utc_day < ?1",
                params![cutoff_day_i64],
            )
            .map_err(|e| NodeError::Storage(format!("compact direct_p2p_streams: {e}")))?;

        tx.commit()
            .map_err(|e| NodeError::Storage(format!("commit compact_retention_logs tx: {e}")))?;
        Ok(pruned_sync + pruned_views)
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ReplicaStore;
    use localpeer_proto::{ChannelProfile, SigningIdentity};

    #[tokio::test]
    async fn compact_retention_logs_bounds_sync_log_without_losing_primary_state() {
        let store = SqliteReplicaStore::open_in_memory().expect("in-memory store");
        let id = SigningIdentity::from_seed([0x42u8; 32]);
        for seq in 1..=6u64 {
            let prof = ChannelProfile {
                slug: "creator".to_string(),
                display_name: format!("Creator v{seq}"),
                bio: String::new(),
                avatar_blob: None,
                avatar_phash: None,
                banner_blob: None,
                payment_links: Vec::new(),
                vanity_domain: None,
                topics: Vec::new(),
                blossom_mirrors: Vec::new(),
                seq,
            };
            let env = SignedEnvelope::sign(&id, 1_750_000_000 + seq, prof).expect("sign profile");
            store.put_channel_profile(env).await.expect("put profile");
        }

        // All 6 mutations are in sync_log before compaction.
        let before = store
            .list_sync_records_since(&id.channel_id(), 0, 100)
            .expect("before");
        assert_eq!(before.0.len(), 6);

        let pruned = store
            .compact_retention_logs(2, 30 * 86_400, 1_750_000_000)
            .expect("compact");
        assert_eq!(pruned, 4);

        let after = store
            .list_sync_records_since(&id.channel_id(), 0, 100)
            .expect("after");
        assert_eq!(after.0.len(), 2);

        // Primary table still holds the latest profile intact.
        let latest = store
            .get_channel_profile(&id.channel_id())
            .await
            .expect("get profile")
            .expect("profile exists");
        assert_eq!(latest.payload.seq, 6);
    }
}

