//! Channel profiles, VOD/article publishing, renditions, memberships, domain proofs & disputes.

#![allow(unused_imports)]
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::future::join_all;
use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMap, RelayMode, RelayUrl, SecretKey};
use iroh_blobs::api::Store;
use iroh_blobs::protocol::GetRequest;
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::{BlobsProtocol, HashAndFormat};
use iroh_gossip::{Event as GossipEvent, Gossip, GossipSender};
use iroh_mainline_address_lookup::DhtAddressLookup;
use iroh_mdns_address_lookup::{DiscoveryEvent as MdnsDiscoveryEvent, MdnsAddressLookup};
use localpeer_proto::{
    BlobHash, CaptionTrack, ChannelId, ChannelProfile, ChapterSegment, CommentEntry,
    CreationManifest, CreationRef, DisputeNotice, LicenseKind, LiveSegmentAnnouncement, MediaKind,
    MediaRendition, MembershipPass, PaymentMethod, PerceptualHash, ReactionEntry, SignedBoost,
    SignedEnvelope, SigningIdentity, SponsorSlotManifest, SubscribeEntry, ThreadModerationList,
    VanityDomainProof,
    canonical_cbor_bytes, compute_pow, format_dns_txt_record, format_handle, normalize_slug,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, broadcast};
use tracing::{debug, info, warn};

use crate::dht_directory::{DhtDirectory, extract_search_keywords, sharded_topic_slot};
use crate::discovery::{
    DiscoveredPeer, DiscoveredPeerSummary, DiscoveryGossipMessage, DiscoveryNotification,
    LiveStreamSnapshot, MAX_DISCOVERY_GOSSIP_BYTES, NetworkDiscoveryState,
    global_directory_topic_id, normalize_topic_tag, tag_topic_id,
};
use crate::gateway::{HttpRangeGateway, RemoteBlobHint};
use crate::live::ChunkedBlobLive;
use crate::store::{SqliteReplicaStore, StoredDisputeNotice};
use crate::sync::{LocalPeerSyncHandler, SyncRecord, fetch_records_since, push_records};
use crate::{
    LOCALPEER_SYNC_ALPN, LiveTransport, NodeConfig, NodeError, RelaySetting, ReplicaStore,
};

use super::{
    ActiveLiveSession, LocalPeerNode, SubscribeSyncSummary, broadcast_catalog_from_store,
    derive_slug_from_title, fetch_all_records_paginated, flush_pending_outbox_inner, guess_mime,
    parse_peer_target, pull_peer_metadata_into_discovery, run_discovery_gossip_loop, unix_now,
};

/// Summary returned by `LocalPeerNode::inspect_member_blob` for O(1)-RAM HTTP `206` streaming.
#[derive(Clone, Debug)]
pub struct MemberStreamInfo {
    /// Total decrypted plaintext length in bytes.
    pub total_len: u64,
    /// Up to the first 4 KiB of decrypted plaintext (sufficient for MIME sniffing).
    pub probe_prefix: Vec<u8>,
    /// `true` when backed by random-access chunked `LPENC1` framing.
    pub is_chunked: bool,
}

impl LocalPeerNode {
    /// Encrypt a local media file with the creator's `XChaCha20-Poly1305` `tier_id` key, store
    /// the ciphertext blob in `iroh-blobs`, and publish a members-only `CreationManifest`.
    ///
    /// Anyone on the P2P network can co-seed the ciphertext, but ONLY holders of a valid
    /// `SignedEnvelope<MembershipPass>` (or the creator) can decrypt and watch it (0% platform cut).
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_member_only_media(
        &self,
        file_path: &Path,
        thumbnail_path: Option<&Path>,
        caption_vtt_path: Option<&Path>,
        title: String,
        description_md: String,
        kind: MediaKind,
        tags: Vec<String>,
        duration_ms: Option<u64>,
        chapters: Vec<ChapterSegment>,
        tier_id: String,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let clean_tier = normalize_slug(&tier_id)?;
        let now = unix_now();
        let tier_key = self.store.get_or_create_tier_key(
            &self.identity.channel_id(),
            &clean_tier,
            crate::iroh_secret_key_random,
            now,
        )?;

        let abs_media = std::path::absolute(file_path)
            .map_err(|e| NodeError::Storage(format!("resolve member media path: {e}")))?;
        let rand32 = crate::iroh_secret_key_random();
        let mut base_nonce = [0u8; 16];
        base_nonce.copy_from_slice(&rand32[..16]);

        // Stream-encrypt into a temporary `LPENC1` chunked AEAD container in O(1) RAM so
        // multi-GB 4K supporter videos never buffer into heap memory during publish or seeking.
        let uploads_dir = self.config.data_dir.join("uploads");
        tokio::fs::create_dir_all(&uploads_dir)
            .await
            .map_err(|e| NodeError::Storage(format!("create uploads dir: {e}")))?;
        let tmp_seq = {
            let mut r = [0u8; 8];
            r.copy_from_slice(&rand32[16..24]);
            u64::from_le_bytes(r)
        };
        let tmp_sealed = uploads_dir.join(format!(".lpenc1-{}-{tmp_seq:016x}.bin", std::process::id()));
        let encrypt_res = crate::encrypt_file_to_lpenc1(
            &abs_media,
            &tmp_sealed,
            &tier_key,
            base_nonce,
            crate::LPENC1_DEFAULT_CHUNK_SIZE,
        )
        .await;
        if let Err(err) = encrypt_res {
            let _ = tokio::fs::remove_file(&tmp_sealed).await;
            return Err(err);
        }

        let import_res = async {
            let abs_sealed = std::path::absolute(&tmp_sealed)
                .map_err(|e| NodeError::Storage(format!("resolve sealed member path: {e}")))?;
            let meta = tokio::fs::metadata(&abs_sealed)
                .await
                .map_err(|e| NodeError::Storage(format!("stat sealed member file: {e}")))?;
            let tag_info = self
                .blobs
                .blobs()
                .add_path(&abs_sealed)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("store encrypted member blob: {e:#}")))?;
            Ok::<(BlobHash, u64), NodeError>((
                BlobHash::from_bytes(*tag_info.hash.as_bytes()),
                meta.len(),
            ))
        }
        .await;
        // Always delete the temporary encrypted staging file regardless of import outcome.
        let _ = tokio::fs::remove_file(&tmp_sealed).await;
        let (blob_hash, byte_len) = import_res?;

        let thumbnail_blob = if let Some(tp) = thumbnail_path {
            let abs_tp = std::path::absolute(tp)
                .map_err(|e| NodeError::Storage(format!("resolve thumbnail path: {e}")))?;
            let t_info = self
                .blobs
                .blobs()
                .add_path(&abs_tp)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import thumbnail: {e:#}")))?;
            Some(BlobHash::from_bytes(*t_info.hash.as_bytes()))
        } else {
            None
        };

        let captions = if let Some(vp) = caption_vtt_path {
            let abs_vp = std::path::absolute(vp)
                .map_err(|e| NodeError::Storage(format!("resolve captions path: {e}")))?;
            let v_info = self
                .blobs
                .blobs()
                .add_path(&abs_vp)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import captions: {e:#}")))?;
            vec![CaptionTrack {
                lang: "en".to_string(),
                label: "English".to_string(),
                vtt_blob: BlobHash::from_bytes(*v_info.hash.as_bytes()),
            }]
        } else {
            vec![]
        };

        let slug = derive_slug_from_title(&title, &blob_hash);
        let mime_type = guess_mime(file_path, &kind);
        let manifest = CreationManifest {
            slug,
            kind,
            title,
            description_md,
            published_at: now,
            updated_at: now,
            duration_ms,
            renditions: vec![MediaRendition {
                label: format!("member-{clean_tier}"),
                mime_type,
                blob: blob_hash,
                byte_len,
                width: None,
                height: None,
                bitrate_bps: None,
                sha256_mirror: None,
            }],
            thumbnail_blob,
            captions,
            chapters,
            tags,
            license: LicenseKind::AllRightsReserved,
            provenance_phash: None,
            frame_phashes: vec![],
            remixed_from: vec![],
            member_tier_key_id: Some(clean_tier),
            youtube_mirror_video_id: None,
        };

        let env = SignedEnvelope::sign(&self.identity, now, manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Issue a signed, X25519-sealed `MembershipPass` token (`LP_PASS1:<hex>`) granting `member`
    /// decryption access to `tier_id` for `valid_days` days (0% platform cut).
    pub fn issue_member_pass_token(
        &self,
        member: ChannelId,
        tier_id: &str,
        valid_days: u64,
    ) -> Result<(SignedEnvelope<MembershipPass>, String), NodeError> {
        let clean_tier = normalize_slug(tier_id)?;
        let now = unix_now();
        let tier_key = self.store.get_or_create_tier_key(
            &self.identity.channel_id(),
            &clean_tier,
            crate::iroh_secret_key_random,
            now,
        )?;
        let valid_until = now.saturating_add(valid_days.clamp(1, 3650) * 86_400);
        let rand32 = crate::iroh_secret_key_random();
        let mut nonce = [0u8; 24];
        nonce.copy_from_slice(&rand32[..24]);

        let env = crate::issue_membership_pass(
            &self.identity,
            member,
            clean_tier,
            valid_until,
            &tier_key,
            nonce,
            now,
        )?;
        self.store.put_membership_pass(env.clone())?;
        let cbor = canonical_cbor_bytes(&env)?;
        let token = format!("LP_PASS1:{}", crate::hex_encode(&cbor));
        Ok((env, token))
    }

    /// Verify, unseal (proving this pass was issued to this node and is unexpired), and store
    /// a portable `LP_PASS1:<hex>` membership pass token from a creator.
    pub fn import_member_pass_token(
        &self,
        token: &str,
    ) -> Result<SignedEnvelope<MembershipPass>, NodeError> {
        let hex_body = token
            .trim()
            .strip_prefix("LP_PASS1:")
            .ok_or_else(|| NodeError::Storage("pass token must start with LP_PASS1:".to_string()))?;
        let raw = crate::hex_decode(hex_body).ok()
            .ok_or_else(|| NodeError::Storage("invalid hex in LP_PASS1 token".to_string()))?;
        let env: SignedEnvelope<MembershipPass> = ciborium::from_reader(raw.as_slice())
            .map_err(|e| NodeError::Storage(format!("decode LP_PASS1 token: {e}")))?;

        // Cryptographically unseal right now so invalid, forged, wrong-recipient, or expired passes fail fast.
        let _ = crate::unseal_membership_pass(&self.identity, &env, unix_now())?;
        self.store.put_membership_pass(env.clone())?;
        Ok(env)
    }

    /// Returns `true` if this node can decrypt members-only content for `(creator, tier_id)`.
    pub fn has_member_access(&self, creator: &ChannelId, tier_id: &str) -> bool {
        if *creator == self.identity.channel_id() {
            return true;
        }
        let Ok(Some(pass)) =
            self.store
                .get_membership_pass(creator, tier_id, &self.identity.channel_id())
        else {
            return false;
        };
        crate::unseal_membership_pass(&self.identity, &pass, unix_now()).is_ok()
    }

    /// Resolve the 32-byte `XChaCha20-Poly1305` tier key for `(creator, tier_id)` using either
    /// the creator's own local store or this viewer's verified, unexpired `MembershipPass`.
    pub fn resolve_member_tier_key(
        &self,
        creator: ChannelId,
        tier_id: &str,
    ) -> Result<[u8; 32], NodeError> {
        if creator == self.identity.channel_id() {
            self.store
                .get_tier_key(&creator, tier_id)?
                .ok_or_else(|| NodeError::NotFound(format!("tier key '{tier_id}' not found")))
        } else {
            let pass = self
                .store
                .get_membership_pass(&creator, tier_id, &self.identity.channel_id())?
                .ok_or_else(|| {
                    NodeError::NotFound("membership pass required to unlock this video".to_string())
                })?;
            crate::unseal_membership_pass(&self.identity, &pass, unix_now())
        }
    }

    /// Inspect an encrypted members-only blob in O(1) RAM (decrypting only chunk 0's first
    /// 4 KiB for MIME sniffing when encoded as `LPENC1`; falling back cleanly for legacy blobs).
    pub async fn inspect_member_blob(
        &self,
        creator: ChannelId,
        blob: BlobHash,
        tier_id: &str,
    ) -> Result<MemberStreamInfo, NodeError> {
        let tier_key = self.resolve_member_tier_key(creator, tier_id)?;
        self.ensure_blob_available(creator, blob).await?;
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());

        let mut reader = self.blobs.blobs().reader(iroh_hash);
        let mut hdr_buf = [0u8; crate::LPENC1_HEADER_LEN];
        let is_lpenc1_header = {
            use tokio::io::AsyncReadExt;
            match reader.read_exact(&mut hdr_buf).await {
                Ok(_) if &hdr_buf[0..6] == crate::LPENC1_MAGIC => {
                    crate::Lpenc1Header::parse(&hdr_buf).ok()
                }
                _ => None,
            }
        };

        if let Some(header) = is_lpenc1_header {
            use tokio::io::{AsyncReadExt, AsyncSeekExt};
            let expected_sealed = header
                .expected_sealed_len()
                .ok_or_else(|| NodeError::Storage("LPENC1 sealed length overflow".to_string()))?;
            let actual_sealed = match self.blobs.blobs().status(iroh_hash).await {
                Ok(iroh_blobs::api::blobs::BlobStatus::Complete { size }) => size,
                Ok(_) => {
                    return Err(NodeError::Storage(
                        "encrypted member blob is not complete locally".to_string(),
                    ));
                }
                Err(e) => {
                    return Err(NodeError::Storage(format!(
                        "stat encrypted member blob: {e}"
                    )));
                }
            };
            if actual_sealed != expected_sealed {
                return Err(NodeError::Storage(format!(
                    "LPENC1 container length mismatch: expected {expected_sealed}, got {actual_sealed}"
                )));
            }
            let chunk0_offset = header
                .chunk_sealed_offset(0)
                .ok_or_else(|| NodeError::Storage("LPENC1 missing chunk 0".to_string()))?;
            let chunk0_pt = header
                .chunk_plaintext_len(0)
                .ok_or_else(|| NodeError::Storage("LPENC1 missing chunk 0 length".to_string()))?;
            let chunk0_ct = chunk0_pt.saturating_add(crate::LPENC1_TAG_LEN);
            reader
                .seek(std::io::SeekFrom::Start(chunk0_offset))
                .await
                .map_err(|e| NodeError::Storage(format!("seek LPENC1 chunk 0: {e}")))?;
            let mut sealed_chunk0 = vec![0u8; chunk0_ct];
            reader
                .read_exact(&mut sealed_chunk0)
                .await
                .map_err(|e| NodeError::Storage(format!("read LPENC1 chunk 0: {e}")))?;
            let is_final = header.chunk_count() == 1;
            let dec0 = crate::decrypt_lpenc1_chunk(&tier_key, &header, 0, is_final, &sealed_chunk0)?;
            let probe_len = dec0.len().min(4096);
            return Ok(MemberStreamInfo {
                total_len: header.plaintext_len,
                probe_prefix: dec0[..probe_len].to_vec(),
                is_chunked: true,
            });
        }

        // Legacy single-shot blob fallback.
        let sealed = self
            .blobs
            .blobs()
            .get_bytes(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("read encrypted member blob: {e}")))?;
        let plaintext = crate::decrypt_member_blob(&tier_key, &sealed)?;
        let probe_len = plaintext.len().min(4096);
        Ok(MemberStreamInfo {
            total_len: plaintext.len() as u64,
            probe_prefix: plaintext[..probe_len].to_vec(),
            is_chunked: false,
        })
    }

    /// Stream decrypted plaintext bytes for inclusive byte range `[start..=end_inclusive]` over
    /// a bounded `mpsc` channel (capacity 4 -> max ~1 MiB in-flight RAM for `LPENC1` blobs).
    pub async fn stream_decrypted_member_range(
        &self,
        creator: ChannelId,
        blob: BlobHash,
        tier_id: &str,
        start: u64,
        end_inclusive: u64,
    ) -> Result<tokio::sync::mpsc::Receiver<Result<Bytes, NodeError>>, NodeError> {
        let tier_key = self.resolve_member_tier_key(creator, tier_id)?;
        if end_inclusive < start {
            return Err(NodeError::Storage("invalid decrypted byte range".to_string()));
        }
        self.ensure_blob_available(creator, blob).await?;
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());
        let blobs = self.blobs.clone();

        let (tx, rx) = tokio::sync::mpsc::channel(4);
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncSeekExt};
            let mut reader = blobs.blobs().reader(iroh_hash);
            let mut hdr_buf = [0u8; crate::LPENC1_HEADER_LEN];
            let lpenc1 = match reader.read_exact(&mut hdr_buf).await {
                Ok(_) if &hdr_buf[0..6] == crate::LPENC1_MAGIC => {
                    crate::Lpenc1Header::parse(&hdr_buf).ok()
                }
                _ => None,
            };

            if let Some(header) = lpenc1 {
                if header.plaintext_len == 0 || end_inclusive >= header.plaintext_len {
                    let _ = tx
                        .send(Err(NodeError::Storage(
                            "requested LPENC1 byte range exceeds plaintext length".to_string(),
                        )))
                        .await;
                    return;
                }
                let chunk_sz = u64::from(header.chunk_size);
                let first_chunk = start / chunk_sz;
                let last_chunk = end_inclusive / chunk_sz;
                let total_chunks = header.chunk_count();
                let Some(seek_pos) = header.chunk_sealed_offset(first_chunk) else {
                    let _ = tx
                        .send(Err(NodeError::Storage("LPENC1 chunk offset overflow".to_string())))
                        .await;
                    return;
                };
                if let Err(e) = reader.seek(std::io::SeekFrom::Start(seek_pos)).await {
                    let _ = tx
                        .send(Err(NodeError::Storage(format!("seek LPENC1 chunk: {e}"))))
                        .await;
                    return;
                }
                for chunk_idx in first_chunk..=last_chunk {
                    let Some(pt_len) = header.chunk_plaintext_len(chunk_idx) else {
                        let _ = tx
                            .send(Err(NodeError::Storage("LPENC1 chunk index overflow".to_string())))
                            .await;
                        return;
                    };
                    let ct_len = pt_len.saturating_add(crate::LPENC1_TAG_LEN);
                    let mut sealed_chunk = vec![0u8; ct_len];
                    if let Err(e) = reader.read_exact(&mut sealed_chunk).await {
                        let _ = tx
                            .send(Err(NodeError::Storage(format!("read LPENC1 chunk: {e}"))))
                            .await;
                        return;
                    }
                    let is_final = chunk_idx + 1 == total_chunks;
                    let dec = match crate::decrypt_lpenc1_chunk(
                        &tier_key,
                        &header,
                        chunk_idx,
                        is_final,
                        &sealed_chunk,
                    ) {
                        Ok(d) => d,
                        Err(e) => {
                            let _ = tx.send(Err(e)).await;
                            return;
                        }
                    };
                    let chunk_pt_start = chunk_idx * chunk_sz;
                    let slice_start = if chunk_idx == first_chunk {
                        (start - chunk_pt_start) as usize
                    } else {
                        0
                    };
                    let slice_end_excl = if chunk_idx == last_chunk {
                        ((end_inclusive - chunk_pt_start) + 1) as usize
                    } else {
                        dec.len()
                    };
                    if tx
                        .send(Ok(Bytes::copy_from_slice(&dec[slice_start..slice_end_excl])))
                        .await
                        .is_err()
                    {
                        // HTTP client disconnected mid-stream; stop reading & decrypting immediately.
                        return;
                    }
                }
                return;
            }

            // Legacy single-shot blob fallback: stream the requested slice in 256 KiB chunks.
            let sealed = match blobs.blobs().get_bytes(iroh_hash).await {
                Ok(b) => b,
                Err(e) => {
                    let _ = tx
                        .send(Err(NodeError::Storage(format!(
                            "read encrypted member blob: {e}"
                        ))))
                        .await;
                    return;
                }
            };
            let plaintext = match crate::decrypt_member_blob(&tier_key, &sealed) {
                Ok(p) => p,
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    return;
                }
            };
            if end_inclusive as usize >= plaintext.len() {
                let _ = tx
                    .send(Err(NodeError::Storage(
                        "requested legacy member byte range out of bounds".to_string(),
                    )))
                    .await;
                return;
            }
            let slice = &plaintext[start as usize..=end_inclusive as usize];
            for part in slice.chunks(crate::LPENC1_DEFAULT_CHUNK_SIZE as usize) {
                if tx.send(Ok(Bytes::copy_from_slice(part))).await.is_err() {
                    return;
                }
            }
        });

        Ok(rx)
    }

    /// Fetch an encrypted member-only blob over P2P (if remote) and decrypt it using either the
    /// creator's own local tier key or this viewer's verified `MembershipPass`.
    pub async fn read_decrypted_member_blob(
        &self,
        creator: ChannelId,
        blob: BlobHash,
        tier_id: &str,
    ) -> Result<Vec<u8>, NodeError> {
        let tier_key = self.resolve_member_tier_key(creator, tier_id)?;

        self.ensure_blob_available(creator, blob).await?;
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());
        let sealed = self
            .blobs
            .blobs()
            .get_bytes(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("read encrypted member blob: {e}")))?;
        crate::decrypt_member_blob(&tier_key, &sealed)
    }

    /// Sign, store, and (if public discovery is enabled) broadcast this node's `ChannelProfile`.
    /// Preserves existing avatar, banner, and payment links if already configured.
    pub async fn publish_channel_profile(
        &self,
        display_name: String,
        preferred_slug: String,
        bio_md: String,
    ) -> Result<SignedEnvelope<ChannelProfile>, NodeError> {
        let existing = self
            .store
            .get_channel_profile(&self.identity.channel_id())
            .await
            .ok()
            .flatten()
            .map(|e| e.payload);
        let payment_links = existing
            .as_ref()
            .map(|p| p.payment_links.clone())
            .unwrap_or_default();
        self.publish_channel_profile_full(
            display_name,
            preferred_slug,
            bio_md,
            None,
            None,
            payment_links,
        )
        .await
    }

    /// Sign, store, and broadcast a full `ChannelProfile` including optional avatar/banner image
    /// uploads and non-custodial viewer-to-creator payment/tip links.
    pub async fn publish_channel_profile_full(
        &self,
        display_name: String,
        preferred_slug: String,
        bio_md: String,
        avatar_path: Option<&Path>,
        banner_path: Option<&Path>,
        payment_links: Vec<PaymentMethod>,
    ) -> Result<SignedEnvelope<ChannelProfile>, NodeError> {
        let existing = self
            .store
            .get_channel_profile(&self.identity.channel_id())
            .await
            .ok()
            .flatten()
            .map(|e| e.payload);

        let avatar_blob = if let Some(ap) = avatar_path {
            let abs = std::path::absolute(ap)
                .map_err(|e| NodeError::Storage(format!("resolve avatar path: {e}")))?;
            let info = self
                .blobs
                .blobs()
                .add_path(&abs)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import avatar into iroh-blobs: {e:#}")))?;
            Some(BlobHash::from_bytes(*info.hash.as_bytes()))
        } else {
            existing.as_ref().and_then(|p| p.avatar_blob)
        };

        let banner_blob = if let Some(bp) = banner_path {
            let abs = std::path::absolute(bp)
                .map_err(|e| NodeError::Storage(format!("resolve banner path: {e}")))?;
            let info = self
                .blobs
                .blobs()
                .add_path(&abs)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import banner into iroh-blobs: {e:#}")))?;
            Some(BlobHash::from_bytes(*info.hash.as_bytes()))
        } else {
            existing.as_ref().and_then(|p| p.banner_blob)
        };

        let now = unix_now();
        let next_seq = existing
            .as_ref()
            .map(|p| p.seq.saturating_add(1).max(now))
            .unwrap_or(now);
        let slug = normalize_slug(&preferred_slug)?;
        let profile = ChannelProfile {
            display_name,
            slug,
            vanity_domain: existing.as_ref().and_then(|p| p.vanity_domain.clone()),
            bio: bio_md,
            avatar_blob,
            avatar_phash: existing.as_ref().and_then(|p| p.avatar_phash),
            banner_blob,
            topics: existing
                .as_ref()
                .map(|p| p.topics.clone())
                .unwrap_or_default(),
            blossom_mirrors: existing
                .as_ref()
                .map(|p| p.blossom_mirrors.clone())
                .unwrap_or_default(),
            payment_links,
            seq: next_seq,
        };
        let env = SignedEnvelope::sign(&self.identity, now, profile)?;
        self.store.put_channel_profile(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Profile(env.clone()))
                .await;
            if let Some(ref dir) = self.dht_dir {
                let dir_c = dir.clone();
                let ch = self.identity.channel_id();
                let slug_slot = format!("handle:{}", env.payload.slug);
                tokio::spawn(async move {
                    dir_c
                        .announce_slots(vec!["global".to_string(), slug_slot], ch)
                        .await;
                });
            }
        }
        Ok(env)
    }

    /// Dual-rail verified software update staging (`VISION_AND_PRD.md` §4.2):
    /// accepts a `SignedEnvelope<ReleaseManifest>` and either a local file path (GitHub Releases
    /// HTTPS rail) OR a peer-seeded `iroh-blobs` source (P2P swarm rail), enforces BOTH the pinned
    /// `trusted_release_key` Ed25519 signature AND exact BLAKE3 binary hash via
    /// `verify_release_artifact`, stores the verified manifest locally, and stages the verified
    /// update file cleanly under `<data_dir>/updates/v<version>/<target_triple>.bin`.
    pub async fn verify_and_stage_release_update(
        &self,
        manifest_env: SignedEnvelope<localpeer_proto::ReleaseManifest>,
        trusted_release_key: ChannelId,
        target_triple: &str,
        local_artifact_path: Option<&Path>,
        peer_source: Option<ChannelId>,
    ) -> Result<(std::path::PathBuf, BlobHash, u64), NodeError> {
        // First validate signature + trusted author + matching platform artifact entry.
        manifest_env.verify()?;
        if manifest_env.author != trusted_release_key {
            return Err(NodeError::Storage(
                "release manifest was not signed by the pinned trusted release key".to_string(),
            ));
        }
        let target_artifact = manifest_env
            .payload
            .artifacts
            .iter()
            .find(|a| a.target_triple == target_triple)
            .ok_or_else(|| {
                NodeError::NotFound(format!(
                    "no release artifact for target '{target_triple}' in v{}",
                    manifest_env.payload.version
                ))
            })?
            .clone();

        // Cap staged update bytes to 512 MiB to prevent unbounded memory allocation.
        const MAX_UPDATE_BYTES: usize = 512 * 1024 * 1024;
        let bytes = if let Some(path) = local_artifact_path {
            let meta = tokio::fs::metadata(path)
                .await
                .map_err(|e| NodeError::Storage(format!("stat local release artifact: {e}")))?;
            if meta.len() as usize > MAX_UPDATE_BYTES {
                return Err(NodeError::Storage(
                    "release artifact exceeds 512 MiB safety limit".to_string(),
                ));
            }
            tokio::fs::read(path)
                .await
                .map_err(|e| NodeError::Storage(format!("read local release artifact: {e}")))?
        } else {
            let source_peer = peer_source.unwrap_or(trusted_release_key);
            self.read_blob_bytes(source_peer, target_artifact.blob_hash, MAX_UPDATE_BYTES)
                .await?
        };

        // Run the canonical Ed25519 + exact length + exact BLAKE3 cryptographic verification gate.
        let verified = crate::verify_release_artifact(
            &manifest_env,
            &trusted_release_key,
            target_triple,
            &bytes,
        )?;
        let verified_hash = verified.blob_hash;
        let verified_len = verified.byte_len;

        // Persist verified manifest into SQLite so this node can co-seed the update manifest.
        let _ = self.store.put_release_manifest(manifest_env.clone());

        // Stage the verified binary cleanly inside `<data_dir>/updates/v<safe_ver>/`.
        let safe_ver: String = manifest_env
            .payload
            .version
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .take(32)
            .collect();
        let safe_target: String = target_triple
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(48)
            .collect();
        let stage_dir = self
            .data_dir()
            .join("updates")
            .join(format!("v{safe_ver}"));
        tokio::fs::create_dir_all(&stage_dir)
            .await
            .map_err(|e| NodeError::Storage(format!("create updates stage dir: {e}")))?;
        let stage_path = stage_dir.join(format!("{safe_target}.bin"));
        tokio::fs::write(&stage_path, &bytes)
            .await
            .map_err(|e| NodeError::Storage(format!("write staged update: {e}")))?;

        Ok((stage_path, verified_hash, verified_len))
    }

    /// Update or clear this channel's Layer-2 claimed `vanity_domain` (e.g. `"ricafort.github.io"`),
    /// re-sign `ChannelProfile`, and broadcast over `iroh-gossip`.
    pub async fn set_channel_vanity_domain(
        &self,
        vanity_domain: Option<String>,
    ) -> Result<SignedEnvelope<ChannelProfile>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_channel_profile(&local_ch)
            .await
            .ok()
            .flatten()
            .map(|e| e.payload);
        let now = unix_now();
        let mut profile = existing.unwrap_or_else(|| ChannelProfile {
            display_name: "LocalPeer Creator".to_string(),
            slug: "creator".to_string(),
            vanity_domain: None,
            bio: String::new(),
            avatar_blob: None,
            avatar_phash: None,
            banner_blob: None,
            topics: vec![],
            blossom_mirrors: vec![],
            payment_links: vec![],
            seq: 0,
        });
        profile.vanity_domain = vanity_domain;
        profile.seq = profile.seq.saturating_add(1).max(now);

        let env = SignedEnvelope::sign(&self.identity, now, profile)?;
        self.store.put_channel_profile(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Profile(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Generate a signed Layer-2 `.well-known/localpeer.json` verification payload and DNS TXT record
    /// binding `domain` to this channel's permanent Ed25519 `ChannelId`.
    pub fn generate_domain_verification_proof(
        &self,
        domain: &str,
    ) -> Result<(String, String, String), NodeError> {
        let now = unix_now();
        let proof = VanityDomainProof {
            domain: domain.to_string(),
            seq: now,
        };
        let env = SignedEnvelope::sign(&self.identity, now, proof)?;
        let cbor = canonical_cbor_bytes(&env)?;
        let proof_cbor_hex = crate::hex_encode(&cbor);
        let dns_txt = format_dns_txt_record(&self.identity.channel_id());
        let well_known_json = serde_json::to_string_pretty(&serde_json::json!({
            "version": 1,
            "domain": domain,
            "channel_id": self.identity.channel_id().to_hex(),
            "dns_txt": dns_txt,
            "proof_cbor_hex": proof_cbor_hex,
        }))
        .map_err(|e| NodeError::Storage(format!("serialize well-known proof: {e}")))?;
        Ok((dns_txt, proof_cbor_hex, well_known_json))
    }

    /// Cryptographically verify a hex-encoded CBOR `SignedEnvelope<VanityDomainProof>` against
    /// `expected_channel` and `expected_domain`.
    pub fn verify_domain_proof_cbor_hex(
        proof_cbor_hex: &str,
        expected_channel: &ChannelId,
        expected_domain: &str,
    ) -> bool {
        let Some(bytes) = crate::hex_decode(proof_cbor_hex).ok() else {
            return false;
        };
        let Ok(env) =
            ciborium::from_reader::<SignedEnvelope<VanityDomainProof>, _>(bytes.as_slice())
        else {
            return false;
        };
        env.verify().is_ok()
            && env.author == *expected_channel
            && env.payload.domain.eq_ignore_ascii_case(expected_domain)
    }

    /// Import a local file into `iroh-blobs`, sign a `CreationManifest`, and persist it locally.
    pub async fn publish_file(
        &self,
        file_path: &Path,
        title: String,
        description_md: String,
        kind: MediaKind,
        slug_override: Option<String>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        self.publish_file_with_tags(file_path, title, description_md, kind, slug_override, vec![])
            .await
    }

    /// Import a local file with normalized discovery topic `tags`, sign `CreationManifest`, and persist.
    pub async fn publish_file_with_tags(
        &self,
        file_path: &Path,
        title: String,
        description_md: String,
        kind: MediaKind,
        slug_override: Option<String>,
        tags: Vec<String>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        self.publish_media_with_thumbnail(
            file_path,
            None,
            title,
            description_md,
            kind,
            slug_override,
            tags,
            None,
        )
        .await
    }

    /// Import a local media file plus optional 16:9 thumbnail image & duration, sign `CreationManifest`,
    /// broadcast over `iroh-gossip`, and announce searchable handle/topic/keyword slots on Mainline DHT.
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_media_with_thumbnail(
        &self,
        file_path: &Path,
        thumbnail_path: Option<&Path>,
        title: String,
        description_md: String,
        kind: MediaKind,
        slug_override: Option<String>,
        tags: Vec<String>,
        duration_ms: Option<u64>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        self.publish_media_full(
            file_path,
            thumbnail_path,
            None,
            title,
            description_md,
            kind,
            slug_override,
            tags,
            duration_ms,
            vec![],
        )
        .await
    }

    /// Full Studio publish pipeline: media file + optional 16:9 thumbnail + optional `.vtt`
    /// captions + interactive timeline chapters, signed and broadcast to gossip & Mainline DHT.
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_media_full(
        &self,
        file_path: &Path,
        thumbnail_path: Option<&Path>,
        caption_vtt_path: Option<&Path>,
        title: String,
        description_md: String,
        kind: MediaKind,
        slug_override: Option<String>,
        tags: Vec<String>,
        duration_ms: Option<u64>,
        chapters: Vec<ChapterSegment>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        // `iroh-blobs::add_path` requires an absolute path; normalize relative paths (e.g. `.localpeer/uploads/...`)
        // using `std::path::absolute` (avoids Windows `\\?\` verbatim prefix quirks from `canonicalize`).
        let abs_media_path = std::path::absolute(file_path)
            .map_err(|e| NodeError::Storage(format!("resolve media path: {e}")))?;
        let meta = tokio::fs::metadata(&abs_media_path)
            .await
            .map_err(|e| NodeError::Storage(format!("stat publish file: {e}")))?;
        let byte_len = meta.len();

        let tag_info = self
            .blobs
            .blobs()
            .add_path(&abs_media_path)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("import file into iroh-blobs: {e:#}")))?;
        let blob_hash = BlobHash::from_bytes(*tag_info.hash.as_bytes());
        if self.is_blob_locally_refused(&blob_hash) {
            let _ = self.blobs.tags().delete(tag_info.name).await;
            return Err(NodeError::Storage(format!(
                "refused to publish blob {} matching local safety refusal policy",
                blob_hash.to_hex()
            )));
        }

        let thumbnail_blob = if let Some(tp) = thumbnail_path {
            let abs_thumb_path = std::path::absolute(tp)
                .map_err(|e| NodeError::Storage(format!("resolve thumbnail path: {e}")))?;
            let t_info = self
                .blobs
                .blobs()
                .add_path(&abs_thumb_path)
                .with_tag()
                .await
                .map_err(|e| {
                    NodeError::Storage(format!("import thumbnail into iroh-blobs: {e:#}"))
                })?;
            Some(BlobHash::from_bytes(*t_info.hash.as_bytes()))
        } else {
            None
        };

        let captions = if let Some(vp) = caption_vtt_path {
            let abs_vtt = std::path::absolute(vp)
                .map_err(|e| NodeError::Storage(format!("resolve captions path: {e}")))?;
            let v_info = self
                .blobs
                .blobs()
                .add_path(&abs_vtt)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import captions into iroh-blobs: {e:#}")))?;
            vec![CaptionTrack {
                lang: "en".to_string(),
                label: "English".to_string(),
                vtt_blob: BlobHash::from_bytes(*v_info.hash.as_bytes()),
            }]
        } else {
            vec![]
        };

        let now = unix_now();
        let slug = match slug_override {
            Some(s) => normalize_slug(&s)?,
            None => derive_slug_from_title(&title, &blob_hash),
        };
        let mime_type = guess_mime(file_path, &kind);
        let manifest = CreationManifest {
            slug,
            kind,
            title,
            description_md,
            published_at: now,
            updated_at: now,
            duration_ms,
            renditions: vec![MediaRendition {
                label: "original".to_string(),
                mime_type,
                blob: blob_hash,
                byte_len,
                width: None,
                height: None,
                bitrate_bps: None,
                sha256_mirror: None,
            }],
            thumbnail_blob,
            captions,
            chapters,
            tags,
            license: LicenseKind::AllRightsReserved,
            provenance_phash: None,
            frame_phashes: vec![],
            remixed_from: vec![],
            member_tier_key_id: None,
            youtube_mirror_video_id: None,
        };

        let env = SignedEnvelope::sign(&self.identity, now, manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
            if let Some(ref dir) = self.dht_dir {
                let dir_c = dir.clone();
                let ch = self.identity.channel_id();
                let mut slots = vec!["global".to_string()];
                if let Ok(Some(prof)) = self.store.get_channel_profile(&ch).await {
                    slots.push(format!("handle:{}", prof.payload.slug));
                }
                for tag in &env.payload.tags {
                    slots.push(sharded_topic_slot(tag, unix_now()));
                                slots.push(format!("topic:{tag}"));
                }
                for kw in extract_search_keywords(&env.payload.title) {
                    slots.push(format!("word:{kw}"));
                }
                tokio::spawn(async move {
                    dir_c.announce_slots(slots, ch).await;
                });
            }
        }
        Ok(env)
    }

    /// Publish a text/Markdown Community Post or Devlog (`MediaKind::Article`) directly into
    /// `iroh-blobs` without requiring a video file, signed and broadcast to gossip & DHT.
    pub async fn publish_article_post(
        &self,
        title: String,
        body_md: String,
        tags: Vec<String>,
        thumbnail_path: Option<&Path>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let md_bytes = body_md.as_bytes();
        let byte_len = md_bytes.len() as u64;
        let tag_info = self
            .blobs
            .blobs()
            .add_slice(md_bytes)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("store markdown article blob: {e}")))?;
        let blob_hash = BlobHash::from_bytes(*tag_info.hash.as_bytes());

        let thumbnail_blob = if let Some(tp) = thumbnail_path {
            let abs_tp = std::path::absolute(tp)
                .map_err(|e| NodeError::Storage(format!("resolve post thumbnail path: {e}")))?;
            let t_info = self
                .blobs
                .blobs()
                .add_path(&abs_tp)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import post thumbnail: {e:#}")))?;
            Some(BlobHash::from_bytes(*t_info.hash.as_bytes()))
        } else {
            None
        };

        let now = unix_now();
        let slug = derive_slug_from_title(&title, &blob_hash);
        // Keep a concise excerpt in `description_md` for feed previews while full Markdown lives in the blob.
        let excerpt: String = body_md.chars().take(400).collect();
        let manifest = CreationManifest {
            slug,
            kind: MediaKind::Article,
            title,
            description_md: excerpt,
            published_at: now,
            updated_at: now,
            duration_ms: None,
            renditions: vec![MediaRendition {
                label: "markdown".to_string(),
                mime_type: "text/markdown".to_string(),
                blob: blob_hash,
                byte_len,
                width: None,
                height: None,
                bitrate_bps: None,
                sha256_mirror: None,
            }],
            thumbnail_blob,
            captions: vec![],
            chapters: vec![],
            tags,
            license: LicenseKind::AllRightsReserved,
            provenance_phash: None,
            frame_phashes: vec![],
            remixed_from: vec![],
            member_tier_key_id: None,
            youtube_mirror_video_id: None,
        };

        let env = SignedEnvelope::sign(&self.identity, now, manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
            if let Some(ref dir) = self.dht_dir {
                let dir_c = dir.clone();
                let ch = self.identity.channel_id();
                let mut slots = vec!["global".to_string()];
                for tag in &env.payload.tags {
                    slots.push(sharded_topic_slot(tag, unix_now()));
                                slots.push(format!("topic:{tag}"));
                }
                for kw in extract_search_keywords(&env.payload.title) {
                    slots.push(format!("word:{kw}"));
                }
                tokio::spawn(async move {
                    dir_c.announce_slots(slots, ch).await;
                });
            }
        }
        Ok(env)
    }

    /// Attach an additional encoded quality rendition (e.g. `"720p"`, `"1080p-av1"`) to an owned
    /// creation so viewers can switch qualities cleanly inside the Watch Page player.
    pub async fn add_creation_rendition(
        &self,
        slug: &str,
        label: String,
        file_path: &Path,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_creation(&local_ch, slug)?
            .ok_or_else(|| NodeError::NotFound(format!("creation '{slug}' not found")))?;

        let abs_path = std::path::absolute(file_path)
            .map_err(|e| NodeError::Storage(format!("resolve rendition path: {e}")))?;
        let meta = tokio::fs::metadata(&abs_path)
            .await
            .map_err(|e| NodeError::Storage(format!("stat rendition file: {e}")))?;
        let tag_info = self
            .blobs
            .blobs()
            .add_path(&abs_path)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("import rendition blob: {e:#}")))?;
        let blob_hash = BlobHash::from_bytes(*tag_info.hash.as_bytes());

        let mut manifest = existing.payload;
        let mime_type = guess_mime(&abs_path, &manifest.kind);
        // Replace an existing rendition with the same label, or append a new quality rung.
        manifest.renditions.retain(|r| !r.label.eq_ignore_ascii_case(&label));
        manifest.renditions.push(MediaRendition {
            label,
            mime_type,
            blob: blob_hash,
            byte_len: meta.len(),
            width,
            height,
            bitrate_bps: None,
            sha256_mirror: None,
        });
        manifest.updated_at = unix_now().max(manifest.updated_at.saturating_add(1));

        let env = SignedEnvelope::sign(&self.identity, unix_now(), manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Sign, mine micro-PoW (for remote creators), store locally, and push a human-to-human
    /// `DisputeNotice` directly to `target_creator`'s Studio Inbox over `LOCALPEER_SYNC_ALPN`
    /// (queued in the offline outbox if `target_creator` is currently unreachable).
    #[allow(clippy::too_many_arguments)]
    pub async fn submit_dispute_notice(
        &self,
        target_creator: ChannelId,
        target_blob: BlobHash,
        target_slug: String,
        claimant_name: String,
        claimant_contact: String,
        claim_summary: String,
        evidence_url: Option<String>,
    ) -> Result<(BlobHash, SignedEnvelope<DisputeNotice>, bool), NodeError> {
        let is_local = target_creator == self.identity.channel_id();
        let pow_bits = if is_local {
            0
        } else {
            self.config.unknown_key_pow_bits
        };
        let mut notice = DisputeNotice {
            target_blob,
            target_slug,
            claimant_name,
            claimant_contact,
            claim_summary,
            evidence_url,
            target_creator: Some(target_creator),
            pow: None,
        };
        if pow_bits > 0 {
            let binding = notice.pow_binding_bytes(&self.channel_id())?;
            let stamp = tokio::task::spawn_blocking(move || compute_pow(&binding, pow_bits))
                .await
                .map_err(|e| NodeError::Storage(format!("dispute pow task join: {e}")))??;
            notice.pow = Some(stamp);
        }
        let env = SignedEnvelope::sign(&self.identity, unix_now(), notice)?;
        let id = self.store.put_dispute_notice(&target_creator, env.clone())?;
        if is_local {
            return Ok((id, env, true));
        }
        let delivered = self
            .push_social_record_or_queue(target_creator, SyncRecord::DisputeNotice(env.clone()))
            .await;
        Ok((id, env, delivered))
    }

    /// List all verified `DisputeNotice` entries addressed to this channel.
    pub fn list_dispute_notices(&self) -> Result<Vec<StoredDisputeNotice>, NodeError> {
        self.store.list_dispute_notices(&self.identity.channel_id())
    }

    /// Mark a stored `DisputeNotice` in this channel's inbox as resolved or reopened.
    pub fn resolve_dispute_notice(
        &self,
        dispute_id: &BlobHash,
        resolved: bool,
    ) -> Result<bool, NodeError> {
        self.store.mark_dispute_resolved(dispute_id, resolved)
    }

    /// Sign and store a hot-swappable `SponsorSlotManifest` across targeted creations.
    pub async fn publish_sponsor_slot(
        &self,
        manifest: SponsorSlotManifest,
    ) -> Result<SignedEnvelope<SponsorSlotManifest>, NodeError> {
        let env = SignedEnvelope::sign(&self.identity, unix_now(), manifest)?;
        self.store.put_sponsor_slot(env.clone()).await?;
        Ok(env)
    }

    /// Update an owned creation's title, description, tags, and optional thumbnail, re-sign,
    /// and re-broadcast over `iroh-gossip` and Mainline DHT.
    pub async fn update_creation_metadata(
        &self,
        slug: &str,
        title: String,
        description_md: String,
        tags: Vec<String>,
        thumbnail_path: Option<&Path>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_creation(&local_ch, slug)?
            .ok_or_else(|| NodeError::NotFound(format!("creation '{slug}' not found")))?;

        let mut manifest = existing.payload;
        manifest.title = title;
        manifest.description_md = description_md;
        manifest.tags = tags;
        manifest.updated_at = unix_now().max(manifest.updated_at.saturating_add(1));

        if let Some(tp) = thumbnail_path {
            let abs_tp = std::path::absolute(tp)
                .map_err(|e| NodeError::Storage(format!("resolve thumbnail path: {e}")))?;
            let t_info = self
                .blobs
                .blobs()
                .add_path(&abs_tp)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import updated thumbnail: {e:#}")))?;
            manifest.thumbnail_blob = Some(BlobHash::from_bytes(*t_info.hash.as_bytes()));
        }

        let env = SignedEnvelope::sign(&self.identity, unix_now(), manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
            if let Some(ref dir) = self.dht_dir {
                let dir_c = dir.clone();
                let mut slots = vec!["global".to_string()];
                for tag in &env.payload.tags {
                    slots.push(sharded_topic_slot(tag, unix_now()));
                                slots.push(format!("topic:{tag}"));
                }
                for kw in extract_search_keywords(&env.payload.title) {
                    slots.push(format!("word:{kw}"));
                }
                tokio::spawn(async move {
                    dir_c.announce_slots(slots, local_ch).await;
                });
            }
        }
        Ok(env)
    }

    /// Replace the primary video/audio media file of an existing owned creation in-place while
    /// keeping its permanent `slug`, comments, likes/dislikes, share links, and `SponsorSlotManifest`
    /// targets 100% intact.
    ///
    /// Why this exists (Pre-YouTube Early-Cut QA workflow):
    /// Lets creators publish an early cut to LocalPeer subscribers, fix a render glitch, typo, or
    /// factual error by swapping in a v2 file without losing community engagement or breaking URLs,
    /// and then push the battle-tested final file to YouTube or other platforms.
    pub async fn replace_creation_media(
        &self,
        slug: &str,
        file_path: &Path,
        duration_ms: Option<u64>,
        provenance_phash: Option<PerceptualHash>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_creation(&local_ch, slug)?
            .ok_or_else(|| NodeError::NotFound(format!("creation '{slug}' not found")))?;

        let abs_media = std::path::absolute(file_path)
            .map_err(|e| NodeError::Storage(format!("resolve replacement media path: {e}")))?;
        let now = unix_now();
        let mut manifest = existing.payload;

        let (blob_hash, byte_len) = if let Some(ref tier_id) = manifest.member_tier_key_id {
            // Preserve end-to-end XChaCha20-Poly1305 encryption for members-only creations.
            let tier_key = self.store.get_or_create_tier_key(
                &local_ch,
                tier_id,
                crate::iroh_secret_key_random,
                now,
            )?;
            let plaintext = tokio::fs::read(&abs_media)
                .await
                .map_err(|e| NodeError::Storage(format!("read replacement member media: {e}")))?;
            let rand32 = crate::iroh_secret_key_random();
            let mut nonce = [0u8; 24];
            nonce.copy_from_slice(&rand32[..24]);
            let sealed = crate::encrypt_member_blob(&tier_key, nonce, &plaintext)?;
            let len = sealed.len() as u64;
            let tag_info = self
                .blobs
                .blobs()
                .add_slice(&sealed)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("store replacement member blob: {e}")))?;
            (BlobHash::from_bytes(*tag_info.hash.as_bytes()), len)
        } else {
            let meta = tokio::fs::metadata(&abs_media)
                .await
                .map_err(|e| NodeError::Storage(format!("stat replacement media: {e}")))?;
            let tag_info = self
                .blobs
                .blobs()
                .add_path(&abs_media)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import replacement media: {e:#}")))?;
            (BlobHash::from_bytes(*tag_info.hash.as_bytes()), meta.len())
        };

        let inferred_mime = guess_mime(&abs_media, &manifest.kind);
        let new_primary = MediaRendition {
            label: manifest
                .renditions
                .first()
                .map(|r| r.label.clone())
                .unwrap_or_else(|| "original".to_string()),
            mime_type: inferred_mime,
            blob: blob_hash,
            byte_len,
            width: None,
            height: None,
            bitrate_bps: None,
            sha256_mirror: None,
        };
        // Replace all renditions with the new canonical master so stale v1 qualities are never served.
        manifest.renditions = vec![new_primary];
        if duration_ms.is_some() {
            manifest.duration_ms = duration_ms;
        }
        if provenance_phash.is_some() {
            manifest.provenance_phash = provenance_phash;
        }
        manifest.updated_at = now.max(manifest.updated_at.saturating_add(1));

        let env = SignedEnvelope::sign(&self.identity, now, manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Attach a 16-byte perceptual fingerprint (`pHash`) and optional remix/collab credits
    /// (`remixed_from`) to an owned creation, re-sign, and re-broadcast over `iroh-gossip`.
    pub async fn set_creation_provenance_and_remixes(
        &self,
        slug: &str,
        provenance_phash: Option<PerceptualHash>,
        remixed_from: Vec<CreationRef>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_creation(&local_ch, slug)?
            .ok_or_else(|| NodeError::NotFound(format!("creation '{slug}' not found")))?;

        let mut manifest = existing.payload;
        if provenance_phash.is_some() {
            manifest.provenance_phash = provenance_phash;
        }
        if !remixed_from.is_empty() {
            manifest.remixed_from = remixed_from;
        }
        manifest.updated_at = unix_now().max(manifest.updated_at.saturating_add(1));

        let env = SignedEnvelope::sign(&self.identity, unix_now(), manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Attach multi-frame decoded visual `dHash` fingerprints (`frame_phashes`) and optional
    /// primary `provenance_phash` to an owned creation, enforcing local perceptual-hash refusal
    /// BEFORE re-signing or broadcasting (`VULN-2`).
    pub async fn set_creation_visual_phashes(
        &self,
        slug: &str,
        provenance_phash: Option<PerceptualHash>,
        frame_phashes: Vec<PerceptualHash>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let policy = self.load_safety_policy();
        if policy.is_any_phash_refused(provenance_phash.as_ref(), &frame_phashes) {
            return Err(NodeError::Storage(
                "media frames match a refused perceptual hash in your local safety policy".into(),
            ));
        }

        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_creation(&local_ch, slug)?
            .ok_or_else(|| NodeError::NotFound(format!("creation '{slug}' not found")))?;

        let mut manifest = existing.payload;
        if provenance_phash.is_some() {
            manifest.provenance_phash = provenance_phash;
        }
        if !frame_phashes.is_empty() {
            manifest.frame_phashes = frame_phashes;
        }
        manifest.updated_at = unix_now().max(manifest.updated_at.saturating_add(1));

        let env = SignedEnvelope::sign(&self.identity, unix_now(), manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Attach or clear an optional mirrored YouTube video ID on an owned creation so the
    /// LocalPeer Companion extension can auto-match active or terminated YouTube URLs offline.
    pub async fn set_creation_youtube_mirror_id(
        &self,
        slug: &str,
        youtube_video_id: Option<String>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_creation(&local_ch, slug)?
            .ok_or_else(|| NodeError::NotFound(format!("creation '{slug}' not found")))?;

        let mut manifest = existing.payload;
        manifest.youtube_mirror_video_id = youtube_video_id;
        manifest.updated_at = unix_now().max(manifest.updated_at.saturating_add(1));

        let env = SignedEnvelope::sign(&self.identity, unix_now(), manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Delete an owned creation from this node's local catalog.
    pub fn delete_creation(&self, slug: &str) -> Result<bool, NodeError> {
        self.store.delete_creation(&self.identity.channel_id(), slug)
    }
}
