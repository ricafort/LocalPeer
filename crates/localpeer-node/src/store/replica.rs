//! `ReplicaStore` trait implementation and monotonic `sync_log` cursor queries for `SqliteReplicaStore`.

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
use crate::ReplicaStore;

impl SqliteReplicaStore {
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

