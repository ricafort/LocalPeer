//! Social, catalog, playlist, history, dispute, and outbox queries on `SqliteReplicaStore`.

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
use crate::{NodeError, ReplicaStore};

impl SqliteReplicaStore {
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

    /// Purge `blob` from `auto_pin_ledger` and scrub any synced creation manifests (and local
    /// history/watch-later/playlist pointers) referencing `blob` from SQLite.
    ///
    /// Why this exists (`VULN-5` physical purge on refusal):
    /// When a user blocks/reports illegal content or imports a `RefusedContent` Safety Labeler,
    /// their device must immediately forget both the cached blob ledger row and any foreign
    /// metadata pointing at that hash so it can never be re-indexed, re-pinned, or re-gossiped.
    pub fn purge_refused_blob_records(
        &self,
        local_owner: &ChannelId,
        blob: &BlobHash,
    ) -> Result<Vec<(ChannelId, String)>, NodeError> {
        let targets: Vec<(ChannelId, String)> = {
            let conn = self.lock_conn()?;
            let _ = conn.execute(
                "DELETE FROM auto_pin_ledger WHERE blob_hash = ?1",
                params![blob.as_bytes().as_slice()],
            );
            let mut stmt = conn
                .prepare("SELECT envelope_cbor FROM creations")
                .map_err(|e| NodeError::Storage(format!("prepare purge creation scan: {e}")))?;
            let rows: Vec<Vec<u8>> = stmt
                .query_map([], |r| r.get::<_, Vec<u8>>(0))
                .map_err(|e| NodeError::Storage(format!("query purge creation scan: {e}")))?
                .flatten()
                .collect();
            drop(stmt);

            let mut matched = Vec::new();
            for raw in rows {
                if let Ok(env) =
                    ciborium::from_reader::<SignedEnvelope<CreationManifest>, _>(raw.as_slice())
                {
                    let m = &env.payload;
                    let refs_blob = m.thumbnail_blob.as_ref() == Some(blob)
                        || m.renditions.iter().any(|r| &r.blob == blob)
                        || m.captions.iter().any(|c| &c.vtt_blob == blob);
                    // Scrub foreign creations referencing a refused blob (and even local ones if
                    // explicitly refused on this node).
                    let _ = local_owner;
                    if refs_blob {
                        matched.push((env.author, m.slug.clone()));
                    }
                }
            }
            matched
        };

        for (author, slug) in &targets {
            let _ = self.delete_creation(author, slug);
            if let Ok(conn) = self.lock_conn() {
                let _ = conn.execute(
                    "DELETE FROM watch_history WHERE creator_id = ?1 AND slug = ?2",
                    params![author.as_bytes().as_slice(), slug.as_str()],
                );
                let _ = conn.execute(
                    "DELETE FROM watch_later WHERE creator_id = ?1 AND slug = ?2",
                    params![author.as_bytes().as_slice(), slug.as_str()],
                );
                let _ = conn.execute(
                    "DELETE FROM playlist_items WHERE creator_id = ?1 AND slug = ?2",
                    params![author.as_bytes().as_slice(), slug.as_str()],
                );
            }
        }
        Ok(targets)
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

    /// Verify and store a signed peer-to-peer `DisputeNotice` for `target_creator` with
    /// local convenience (`min_pow_bits = 0`).
    pub fn put_dispute_notice(
        &self,
        target_creator: &ChannelId,
        env: SignedEnvelope<DisputeNotice>,
    ) -> Result<BlobHash, NodeError> {
        self.put_dispute_notice_with_pow(target_creator, env, 0)
    }

    /// Verify and store a signed peer-to-peer `DisputeNotice` for `target_creator`, enforcing
    /// field bounds, `target_creator` match, rate limiting, and BLAKE3 micro-PoW for unknown
    /// remote claimants (never appended to public `sync_log` or gossip).
    pub fn put_dispute_notice_with_pow(
        &self,
        target_creator: &ChannelId,
        env: SignedEnvelope<DisputeNotice>,
        min_pow_bits: u8,
    ) -> Result<BlobHash, NodeError> {
        env.verify()?;
        if env
            .payload
            .target_creator
            .is_some_and(|tc| tc != *target_creator)
        {
            return Err(NodeError::Storage(
                "dispute target_creator mismatch".to_string(),
            ));
        }
        if env.payload.claimant_name.trim().is_empty()
            || env.payload.claimant_name.chars().count() > 120
            || env.payload.claimant_contact.trim().is_empty()
            || env.payload.claimant_contact.chars().count() > 160
            || env.payload.claim_summary.trim().is_empty()
            || env.payload.claim_summary.chars().count() > 2000
            || env.payload.target_slug.chars().count() > 128
        {
            return Err(NodeError::Storage(
                "dispute notice fields empty or exceed maximum length".to_string(),
            ));
        }
        if let Some(ref url) = env.payload.evidence_url
            && (url.len() > 512 || !(url.starts_with("https://") || url.starts_with("http://")))
        {
            return Err(NodeError::Storage(
                "dispute evidence_url must be http(s) and <= 512 bytes".to_string(),
            ));
        }
        let cbor = canonical_cbor_bytes(&env)?;
        if cbor.len() > MAX_RECORD_PAYLOAD_BYTES {
            return Err(NodeError::Storage(
                "dispute notice exceeds max payload size".to_string(),
            ));
        }
        if env.author != *target_creator {
            self.check_rate_limit(&env.author)?;
            if min_pow_bits > 0 {
                let stamp = env.payload.pow.as_ref().ok_or(NodeError::InsufficientPow)?;
                let binding = env.payload.pow_binding_bytes(&env.author)?;
                if verify_pow(&binding, stamp, min_pow_bits).is_err() {
                    return Err(NodeError::InsufficientPow);
                }
            }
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
            SyncRecord::DisputeNotice(env) => {
                let target = env.payload.target_creator.ok_or_else(|| {
                    NodeError::Storage("P2P DisputeNotice missing target_creator".to_string())
                })?;
                let req_bits = if env.author == target || self.is_subscribed_sync(&env.author)? {
                    0
                } else {
                    unknown_key_pow_bits
                };
                self.put_dispute_notice_with_pow(&target, env, req_bits)
                    .map(|_| ())
            }
        }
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
}
