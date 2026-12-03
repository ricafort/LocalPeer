//! Auto-pinning LRU budget ledger, membership tier keys/passes, and persistent settings on `SqliteReplicaStore`.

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
}
