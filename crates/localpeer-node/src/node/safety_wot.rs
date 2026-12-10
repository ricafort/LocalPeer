//! Local safety policy, encrypted multi-device sync, ephemeral pairing, sub-keys & WoT search packs.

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

impl LocalPeerNode {
    /// Load this node's persisted local safety policy (Safe Mode, Family PIN Mode,
    /// muted channels, refused BLAKE3/`pHash` lists, and opt-in signed Safety Labelers),
    /// using an mtime-validated in-memory cache so hot watch/streaming paths avoid repeated
    /// disk reads and Ed25519 signature checks on every chunk.
    pub fn load_safety_policy(&self) -> crate::LocalSafetyPolicy {
        let path = self.config.data_dir.join(crate::SAFETY_POLICY_FILENAME);
        let current_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if let Ok(guard) = self.safety_cache.read()
            && let Some((cached_mtime, ref policy)) = *guard
            && cached_mtime == current_mtime
        {
            return policy.clone();
        }
        let fresh = crate::LocalSafetyPolicy::load_from_dir(&self.config.data_dir);
        self.refused_filter.sync_from_policy(&fresh);
        if let Ok(mut guard) = self.safety_cache.write() {
            *guard = Some((current_mtime, fresh.clone()));
        }
        fresh
    }

    /// Persist updated local safety preferences into `<data_dir>/safety_policy.json` and refresh
    /// both the in-memory policy cache and the fast gateway/QUIC refusal filter immediately.
    pub fn save_safety_policy(
        &self,
        policy: &crate::LocalSafetyPolicy,
    ) -> Result<(), NodeError> {
        policy.save_to_dir(&self.config.data_dir)?;
        self.refused_filter.sync_from_policy(policy);
        let path = self.config.data_dir.join(crate::SAFETY_POLICY_FILENAME);
        let new_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if let Ok(mut guard) = self.safety_cache.write() {
            *guard = Some((new_mtime, policy.clone()));
        }
        Ok(())
    }

    /// Returns `true` if `blob` is blocked by the user's local BLAKE3 / BadBits refusal list or an
    /// opt-in subscribed Safety Labeler's `RefusedContent` entry.
    pub fn is_blob_locally_refused(&self, blob: &BlobHash) -> bool {
        self.refused_filter.is_refused(blob) || self.load_safety_policy().is_blob_refused(blob)
    }

    /// Physically unpin, scrub from SQLite + in-memory discovery + HTTP range gateway, block at
    /// the QUIC provider boundary, and await `FsStore` garbage collection for a refused `blob`
    /// (`VULN-5` zero-possession purge).
    ///
    /// Returns `(purged_from_disk, scrubbed_creations)` where `purged_from_disk` is `true` once
    /// `FsStore` confirms zero complete bytes remain for `blob`.
    pub async fn purge_refused_blob(
        &self,
        blob: BlobHash,
    ) -> Result<(bool, Vec<(ChannelId, String)>), NodeError> {
        // 1. Immediately block `/blob/{hash}` HTTP range requests and inbound QUIC `GetRequest`s.
        self.refused_filter.insert_blob(blob);
        self.gateway.purge_blob_state(&blob).await;

        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());
        let hex = blob.to_hex();

        // 2. Delete known pin tags (`autopin-*`, `live-mesh-*`) and any named/auto-generated tag
        //    in `FsStore` pointing to `iroh_hash` so GC sees zero live roots.
        let autopin_tag = format!("autopin-{hex}");
        let live_tag = format!("live-mesh-{hex}");
        let _ = self.blobs.tags().delete(&autopin_tag).await;
        let _ = self.blobs.tags().delete(&live_tag).await;
        if let Ok(mut ring) = self.live_mesh_tags.lock() {
            ring.retain(|t| t != &live_tag);
        }
        if let Ok(mut tag_stream) = self.blobs.tags().list().await {
            let mut matching_tags = Vec::new();
            while let Some(Ok(info)) = tag_stream.next().await {
                if info.hash == iroh_hash {
                    matching_tags.push(info.name);
                }
            }
            for tag_name in matching_tags {
                let _ = self.blobs.tags().delete(tag_name).await;
            }
        }

        // 3. Scrub SQLite `auto_pin_ledger`, creation manifests, history/playlist rows, and
        //    in-memory `NetworkDiscoveryState`.
        let scrubbed_creations = self
            .store
            .purge_refused_blob_records(&self.identity.channel_id(), &blob)
            .unwrap_or_default();
        let _ = self.discovery.purge_creations_referencing_blob(&blob);

        // 4. If `FsStore` held cached bytes for `blob`, wait briefly for the 2-second `FsStore` GC
        //    sweep to physically erase the data & outboard entries from disk.
        let mut still_present = self.blobs.blobs().has(iroh_hash).await.unwrap_or(false);
        if still_present {
            for _ in 0..35 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                still_present = self.blobs.blobs().has(iroh_hash).await.unwrap_or(false);
                if !still_present {
                    break;
                }
            }
        }
        Ok((!still_present, scrubbed_creations))
    }

    /// Signs a community-curated `SafetyLabelList` using this node's Ed25519 identity so
    /// viewers who choose to trust this key can subscribe to the pack cleanly offline/P2P.
    pub fn sign_safety_label_list(
        &self,
        list: localpeer_proto::SafetyLabelList,
    ) -> Result<SignedEnvelope<localpeer_proto::SafetyLabelList>, NodeError> {
        Ok(SignedEnvelope::sign(&self.identity, unix_now(), list)?)
    }

    // === v0.5.2 Zero-Server Encrypted Multi-Device Sync ===

    /// Captures subscriptions, playlists, watch-later, watch history, verified supporter passes,
    /// safety policy, and revocable device grants into a portable snapshot (NEVER exports the
    /// user's root `identity.key` private seed).
    pub async fn build_sync_bundle_payload(&self) -> Result<crate::SyncBundlePayload, NodeError> {
        let now = unix_now();
        let subs: Vec<String> = self
            .store
            .list_subscriptions()
            .await?
            .into_iter()
            .map(|c| c.to_hex())
            .collect();
        let playlists: Vec<crate::SyncPlaylistEntry> = self
            .store
            .list_playlists()?
            .into_iter()
            .map(|p| crate::SyncPlaylistEntry {
                playlist_id: p.playlist_id,
                owner_hex: p.owner_id.to_hex(),
                title: p.title,
                description: p.description,
                created_at: p.created_at,
                updated_at: p.updated_at,
                items: p
                    .items
                    .into_iter()
                    .map(|(ch, slug)| (ch.to_hex(), slug))
                    .collect(),
            })
            .collect();
        let watch_later: Vec<(String, String, u64)> = self
            .store
            .list_watch_later()?
            .into_iter()
            .map(|(ch, slug, ts)| (ch.to_hex(), slug, ts))
            .collect();
        let watch_history: Vec<(String, String, u64, u64)> = self
            .store
            .list_watch_history(500)?
            .into_iter()
            .map(|(ch, slug, pos, ts)| (ch.to_hex(), slug, pos, ts))
            .collect();
        let membership_passes = self.store.list_membership_passes()?;
        let safety_policy = Some(self.load_safety_policy());
        let device_grants = self.list_device_subkeys();

        Ok(crate::SyncBundlePayload {
            version: 1,
            source_channel: self.identity.channel_id().to_hex(),
            exported_at: now,
            subscriptions: subs,
            playlists,
            watch_later,
            watch_history,
            membership_passes,
            safety_policy,
            device_grants,
        })
    }

    /// Exports an `XChaCha20-Poly1305` encrypted `.lpsync` bundle protected by `passphrase`.
    pub async fn export_encrypted_sync_bundle(
        &self,
        passphrase: &str,
    ) -> Result<crate::EncryptedSyncBundle, NodeError> {
        let payload = self.build_sync_bundle_payload().await?;
        crate::seal_sync_bundle(&payload, passphrase)
    }

    /// Idempotently merges a decrypted `SyncBundlePayload` into this node's local SQLite store,
    /// safety policy, and revocable device registry (never overwrites this device's identity).
    pub async fn apply_sync_bundle_payload(
        &self,
        payload: crate::SyncBundlePayload,
    ) -> Result<crate::SyncBundleImportReport, NodeError> {
        let mut report = crate::SyncBundleImportReport {
            source_channel: payload.source_channel,
            ..Default::default()
        };

        // 1. Merge subscriptions.
        let existing_subs: std::collections::HashSet<ChannelId> = self
            .store
            .list_subscriptions()
            .await?
            .into_iter()
            .collect();
        for ch_hex in payload.subscriptions {
            if let Ok(ch) = ChannelId::from_hex(&ch_hex)
                && !existing_subs.contains(&ch)
                && self.store.subscribe(ch, true).await.is_ok()
            {
                report.subscriptions_merged += 1;
            }
        }

        // 2. Merge playlists and ordered items.
        let existing_pl: std::collections::HashSet<String> = self
            .store
            .list_playlists()?
            .into_iter()
            .map(|p| p.playlist_id)
            .collect();
        for pl in payload.playlists {
            let Ok(owner) = ChannelId::from_hex(&pl.owner_hex) else {
                continue;
            };
            if !existing_pl.contains(&pl.playlist_id) {
                let _ = self.store.create_playlist(
                    &pl.playlist_id,
                    &owner,
                    &pl.title,
                    &pl.description,
                    pl.created_at,
                );
                report.playlists_merged += 1;
            }
            for (item_ch_hex, item_slug) in pl.items {
                if let Ok(item_ch) = ChannelId::from_hex(&item_ch_hex) {
                    let _ = self
                        .store
                        .add_playlist_item(&pl.playlist_id, &item_ch, &item_slug, pl.updated_at);
                }
            }
        }

        // 3. Merge Watch Later entries without toggling off already-saved items.
        let existing_wl: std::collections::HashSet<(ChannelId, String)> = self
            .store
            .list_watch_later()?
            .into_iter()
            .map(|(ch, slug, _)| (ch, slug))
            .collect();
        for (ch_hex, slug, added_at) in payload.watch_later {
            if let Ok(ch) = ChannelId::from_hex(&ch_hex)
                && !existing_wl.contains(&(ch, slug.clone()))
                && self.store.toggle_watch_later(&ch, &slug, added_at).is_ok()
            {
                report.watch_later_merged += 1;
            }
        }

        // 4. Merge Watch History resume positions.
        for (ch_hex, slug, pos, watched_at) in payload.watch_history {
            if let Ok(ch) = ChannelId::from_hex(&ch_hex)
                && self
                    .store
                    .record_watch_history(&ch, &slug, pos, watched_at)
                    .is_ok()
            {
                report.watch_history_merged += 1;
            }
        }

        // 5. Merge cryptographically verified MembershipPasses.
        for pass in payload.membership_passes {
            if pass.verify().is_ok() && self.store.put_membership_pass(pass).is_ok() {
                report.membership_passes_merged += 1;
            }
        }

        // 6. Merge safety policy (muted channels, refused hashes, and verified labelers).
        if let Some(incoming_safety) = payload.safety_policy {
            let mut local = self.load_safety_policy();
            for m in incoming_safety.muted_channels {
                if !local.muted_channels.contains(&m) {
                    local.muted_channels.push(m);
                }
            }
            for b in incoming_safety.refused_blobs {
                if !local.refused_blobs.contains(&b) {
                    local.refused_blobs.push(b);
                }
            }
            for ob in incoming_safety.refused_opaque_blobs {
                if !local.refused_opaque_blobs.contains(&ob) {
                    local.refused_opaque_blobs.push(ob);
                }
            }
            for p in incoming_safety.refused_phashes {
                if !local.refused_phashes.contains(&p) {
                    local.refused_phashes.push(p);
                }
            }
            for lab in incoming_safety.subscribed_labelers {
                let _ = local.import_signed_labeler(lab);
            }
            self.save_safety_policy(&local)?;
            report.safety_policy_merged = true;
        }

        // 7. Merge verified revocable DeviceSubKeyGrant entries (highest seq wins).
        if !payload.device_grants.is_empty() {
            let mut local_grants = self.list_device_subkeys();
            for grant in payload.device_grants {
                if crate::upsert_device_grant(&mut local_grants, grant).unwrap_or(false) {
                    report.device_grants_merged += 1;
                }
            }
            crate::save_device_grants(&self.config.data_dir, &local_grants)?;
        }

        Ok(report)
    }

    /// Decrypts and imports an `.lpsync` bundle using `passphrase`.
    pub async fn import_encrypted_sync_bundle(
        &self,
        bundle: &crate::EncryptedSyncBundle,
        passphrase: &str,
    ) -> Result<crate::SyncBundleImportReport, NodeError> {
        let payload = crate::open_sync_bundle(bundle, passphrase)?;
        self.apply_sync_bundle_payload(payload).await
    }

    /// Creates a 60-second ephemeral P2P device pairing offer: seals the current library into
    /// an `XChaCha20-Poly1305` blob pinned in `iroh-blobs` and returns the compact `LPPAIR1-...`
    /// code + deterministic 4-digit visual SAS code.
    pub async fn create_ephemeral_pairing_offer(
        &self,
        device_name: String,
        role: localpeer_proto::DeviceSubKeyRole,
    ) -> Result<crate::EphemeralPairingOffer, NodeError> {
        let now = unix_now();
        let expires_at = now.saturating_add(crate::EPHEMERAL_PAIRING_TTL_SECS);
        let secret_bytes = crate::iroh_secret_key_random();
        let mut pairing_secret_hex = String::with_capacity(64);
        for b in secret_bytes {
            use std::fmt::Write;
            let _ = write!(&mut pairing_secret_hex, "{b:02x}");
        }

        let bundle = self.export_encrypted_sync_bundle(&pairing_secret_hex).await?;
        let bundle_json = serde_json::to_vec(&bundle)
            .map_err(|e| NodeError::Storage(format!("serialize pairing bundle: {e}")))?;

        let add_out = self
            .blobs
            .blobs()
            .add_slice(&bundle_json)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("stage ephemeral pairing blob: {e}")))?;
        let bundle_blob = BlobHash::from_bytes(*add_out.hash.as_bytes());
        // Schedule automatic unpinning right after the 60-second pairing TTL expires so
        // encrypted pairing snapshots do not stay pinned in `FsStore` indefinitely (`W1-P1-10`).
        {
            let blobs_cleanup = self.blobs.clone();
            let temp_tag = add_out.name;
            let cleanup_handle = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(crate::EPHEMERAL_PAIRING_TTL_SECS + 5))
                    .await;
                let _ = blobs_cleanup.tags().delete(temp_tag).await;
            });
            if let Ok(mut tasks) = self.bg_tasks.lock() {
                tasks.push(cleanup_handle);
            }
        }
        let host_peer_ticket = serde_json::to_string(&self.endpoint_addr())
            .map_err(|e| NodeError::Storage(format!("serialize host peer ticket: {e}")))?;

        let pairing_payload = crate::EphemeralPairingPayload {
            host_channel: self.identity.channel_id().to_hex(),
            host_peer_ticket,
            bundle_blob: bundle_blob.to_hex(),
            pairing_secret_hex,
            device_name: if device_name.trim().is_empty() {
                "Paired Device".to_string()
            } else {
                device_name.trim().to_string()
            },
            role,
            expires_at,
        };
        let sas_code = crate::pairing_payload_sas(&pairing_payload)?;
        let pairing_code = crate::encode_pairing_code(&pairing_payload)?;

        Ok(crate::EphemeralPairingOffer {
            pairing_code,
            sas_code,
            expires_at,
            bundle_blob: bundle_blob.to_hex(),
        })
    }

    /// Redeems a 60-second `LPPAIR1-...` ephemeral pairing code directly over `iroh 1.5` QUIC:
    /// validates the strict 60-second expiry, checks the optional 4-digit visual SAS code, fetches
    /// the encrypted `.lpsync` blob from the host peer, decrypts, and merges all library state.
    pub async fn redeem_ephemeral_pairing_code(
        &self,
        code: &str,
        expected_sas: Option<&str>,
    ) -> Result<crate::PairingRedeemReport, NodeError> {
        let payload = crate::decode_pairing_code(code)?;
        let now = unix_now();
        if now > payload.expires_at {
            return Err(NodeError::Storage(
                "Ephemeral pairing code has expired (60-second window elapsed); generate a fresh code".into(),
            ));
        }

        let sas_code = crate::pairing_payload_sas(&payload)?;
        if let Some(expected) = expected_sas.map(str::trim).filter(|s| !s.is_empty())
            && expected != sas_code
        {
            return Err(NodeError::Storage(format!(
                "4-digit visual verification code mismatch (expected {expected}, computed {sas_code})"
            )));
        }

        let blob_hash = BlobHash::from_hex(&payload.bundle_blob)?;
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob_hash.as_bytes());
        let _temp_tag = self
            .blobs
            .tags()
            .temp_tag(HashAndFormat::raw(iroh_hash))
            .await
            .ok();

        // Fetch encrypted `.lpsync` blob directly from the host over `iroh-blobs` if not local.
        let already_have = self
            .blobs
            .blobs()
            .has(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("check pairing blob: {e}")))?;
        if !already_have {
            let (host_ch, raw_host_addr) = parse_peer_target(&payload.host_peer_ticket)?;
            // Security: verify the peer ticket's EndpointId matches the claimed `host_channel`
            // so a forged pairing ticket cannot redirect this device to dial an arbitrary host.
            if !host_ch.to_hex().eq_ignore_ascii_case(&payload.host_channel) {
                return Err(NodeError::Storage(
                    "pairing host_peer_ticket EndpointId does not match host_channel".into(),
                ));
            }
            let host_addr = self.sanitize_peer_addr(raw_host_addr);
            if !host_addr.addrs.is_empty() {
                self.memory_lookup.add_endpoint_info(host_addr.clone());
            }
            let dial_timeout = if self.config.relay_only {
                Duration::from_secs(15)
            } else {
                Duration::from_secs(10)
            };
            let blob_conn = tokio::time::timeout(
                dial_timeout,
                self.endpoint.connect(host_addr, iroh_blobs::ALPN),
            )
            .await
            .map_err(|_| NodeError::Transport("timeout dialing pairing host".into()))?
            .map_err(|e| NodeError::Transport(format!("dial pairing host: {e}")))?;
            tokio::time::timeout(
                Duration::from_secs(30),
                self.blobs
                    .remote()
                    .execute_get(blob_conn, GetRequest::blob(iroh_hash))
                    .complete(),
            )
            .await
            .map_err(|_| NodeError::Transport("timeout fetching pairing bundle blob".into()))?
            .map_err(|e| NodeError::Transport(format!("fetch pairing bundle blob: {e}")))?;
        }

        let bundle_bytes = self
            .blobs
            .blobs()
            .get_bytes(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("read pairing bundle bytes: {e}")))?;
        let encrypted: crate::EncryptedSyncBundle = serde_json::from_slice(&bundle_bytes)
            .map_err(|e| NodeError::Storage(format!("decode pairing bundle json: {e}")))?;

        let import_report = self
            .import_encrypted_sync_bundle(&encrypted, &payload.pairing_secret_hex)
            .await?;

        Ok(crate::PairingRedeemReport {
            host_channel: payload.host_channel,
            sas_code,
            import_report,
        })
    }

    /// Lists all verified revocable `DeviceSubKeyGrant` entries stored on this node.
    pub fn list_device_subkeys(&self) -> Vec<SignedEnvelope<localpeer_proto::DeviceSubKeyGrant>> {
        crate::load_device_grants(&self.config.data_dir)
    }

    /// Signs and persists a revocable `DeviceSubKeyGrant` delegating `role` to `device_key`
    /// without ever copying this node's root Ed25519 private seed.
    pub fn authorize_device_subkey(
        &self,
        device_key: ChannelId,
        device_name: String,
        role: localpeer_proto::DeviceSubKeyRole,
        valid_days: u64,
    ) -> Result<SignedEnvelope<localpeer_proto::DeviceSubKeyGrant>, NodeError> {
        let now = unix_now();
        let mut grants = self.list_device_subkeys();
        let next_seq = grants
            .iter()
            .find(|g| g.payload.device_key == device_key && g.payload.root_channel == self.identity.channel_id())
            .map(|g| g.payload.seq.saturating_add(1))
            .unwrap_or(1);

        let grant = localpeer_proto::DeviceSubKeyGrant {
            root_channel: self.identity.channel_id(),
            device_key,
            device_name: if device_name.trim().is_empty() {
                "Secondary Device".to_string()
            } else {
                device_name.trim().to_string()
            },
            role,
            issued_at: now,
            expires_at: now.saturating_add(valid_days.max(1) * 86_400),
            revoked: false,
            seq: next_seq,
        };
        let env = SignedEnvelope::sign(&self.identity, now, grant)?;
        crate::upsert_device_grant(&mut grants, env.clone())?;
        crate::save_device_grants(&self.config.data_dir, &grants)?;
        Ok(env)
    }

    /// Permanently revokes a secondary device sub-key by signing a higher-`seq` grant with `revoked: true`.
    pub fn revoke_device_subkey(
        &self,
        device_key: ChannelId,
    ) -> Result<SignedEnvelope<localpeer_proto::DeviceSubKeyGrant>, NodeError> {
        let now = unix_now();
        let mut grants = self.list_device_subkeys();
        let existing = grants
            .iter()
            .find(|g| g.payload.device_key == device_key && g.payload.root_channel == self.identity.channel_id())
            .cloned();
        let (device_name, role, next_seq) = match existing {
            Some(g) => (
                g.payload.device_name,
                g.payload.role,
                g.payload.seq.saturating_add(1),
            ),
            None => (
                "Revoked Device".to_string(),
                localpeer_proto::DeviceSubKeyRole::ViewerSync,
                1,
            ),
        };
        let grant = localpeer_proto::DeviceSubKeyGrant {
            root_channel: self.identity.channel_id(),
            device_key,
            device_name,
            role,
            issued_at: now,
            expires_at: now,
            revoked: true,
            seq: next_seq,
        };
        let env = SignedEnvelope::sign(&self.identity, now, grant)?;
        crate::upsert_device_grant(&mut grants, env.clone())?;
        crate::save_device_grants(&self.config.data_dir, &grants)?;
        Ok(env)
    }

    // === v0.6.0 Web-of-Trust Curated Links & Swarm-Seeded Offline Knowledge Packs ===

    /// Signs and stores a human-curated link endorsement (`CuratedLinkEntry`) locally.
    pub fn endorse_curated_link(
        &self,
        raw_url: &str,
        title: String,
        snippet: String,
        tags: Vec<String>,
    ) -> Result<SignedEnvelope<localpeer_proto::CuratedLinkEntry>, NodeError> {
        let canonical = localpeer_proto::canonicalize_curated_url(raw_url)?;
        let title_clean: String = title
            .trim()
            .chars()
            .take(localpeer_proto::MAX_CURATED_TITLE_CHARS)
            .collect();
        if title_clean.is_empty() {
            return Err(NodeError::Storage(
                "curated link title cannot be empty".into(),
            ));
        }
        let snippet_clean: String = snippet
            .trim()
            .chars()
            .take(localpeer_proto::MAX_CURATED_SNIPPET_CHARS)
            .collect();
        let link_id = localpeer_proto::curated_link_id(&canonical);
        let now = unix_now();
        let mut links = self.list_curated_links();
        let next_seq = links
            .iter()
            .find(|e| e.author == self.identity.channel_id() && e.payload.link_id == link_id)
            .map(|e| e.payload.seq.saturating_add(1))
            .unwrap_or(1);

        let entry = localpeer_proto::CuratedLinkEntry {
            link_id,
            url: canonical,
            title: title_clean,
            snippet: snippet_clean,
            tags: tags
                .into_iter()
                .map(|t| t.trim().trim_start_matches('#').to_ascii_lowercase())
                .filter(|t| !t.is_empty())
                .collect(),
            endorsed: true,
            seq: next_seq,
        };
        let env = SignedEnvelope::sign(&self.identity, now, entry)?;
        crate::upsert_curated_link(&mut links, env.clone())?;
        crate::save_curated_links(&self.config.data_dir, &links)?;
        Ok(env)
    }

    /// Soft-retracts an existing curated link endorsement signed by this channel (`endorsed = false`).
    pub fn retract_curated_link(
        &self,
        link_id: BlobHash,
    ) -> Result<SignedEnvelope<localpeer_proto::CuratedLinkEntry>, NodeError> {
        let mut links = self.list_curated_links();
        let existing = links
            .iter()
            .find(|e| e.author == self.identity.channel_id() && e.payload.link_id == link_id)
            .cloned()
            .ok_or_else(|| NodeError::NotFound(format!("curated link {} not found", link_id.to_hex())))?;
        let now = unix_now();
        let mut payload = existing.payload;
        payload.endorsed = false;
        payload.seq = payload.seq.saturating_add(1);
        let env = SignedEnvelope::sign(&self.identity, now, payload)?;
        crate::upsert_curated_link(&mut links, env.clone())?;
        crate::save_curated_links(&self.config.data_dir, &links)?;
        Ok(env)
    }

    /// Verifies and merges incoming signed `CuratedLinkEntry` endorsements from peers/curators.
    pub fn import_curated_links(
        &self,
        incoming: Vec<SignedEnvelope<localpeer_proto::CuratedLinkEntry>>,
    ) -> Result<usize, NodeError> {
        let mut links = self.list_curated_links();
        let mut merged = 0usize;
        for env in incoming {
            if crate::upsert_curated_link(&mut links, env)? {
                merged += 1;
            }
        }
        crate::save_curated_links(&self.config.data_dir, &links)?;
        Ok(merged)
    }

    /// Lists all signature-verified `CuratedLinkEntry` endorsements stored locally.
    pub fn list_curated_links(&self) -> Vec<SignedEnvelope<localpeer_proto::CuratedLinkEntry>> {
        crate::load_curated_links(&self.config.data_dir)
    }

    /// Computes a 2-hop Web-of-Trust snapshot `(direct_subs, two_hop_endorser_counts)` from
    /// this node's local subscription table and synced `SubscribeEntry` receipts.
    pub async fn wot_follow_graph(
        &self,
    ) -> (
        std::collections::HashSet<ChannelId>,
        std::collections::HashMap<ChannelId, u32>,
    ) {
        let direct_subs: std::collections::HashSet<ChannelId> = self
            .store
            .list_subscriptions()
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
        let mut two_hop_counts: std::collections::HashMap<ChannelId, u32> =
            std::collections::HashMap::new();
        for link in self.list_curated_links() {
            let candidate = link.author;
            if candidate == self.identity.channel_id()
                || direct_subs.contains(&candidate)
                || two_hop_counts.contains_key(&candidate)
            {
                continue;
            }
            if let Ok(sub_rows) = self.store.list_subscribers(&candidate, 500) {
                let count = sub_rows
                    .iter()
                    .filter(|(sub_id, _)| direct_subs.contains(sub_id))
                    .count() as u32;
                if count > 0 {
                    two_hop_counts.insert(candidate, count);
                }
            }
        }
        (direct_subs, two_hop_counts)
    }

    /// Imports a compiled `.zip` `tantivy` Knowledge Pack into `iroh-blobs` (BLAKE3-addressed),
    /// caches a local copy for instant mounting, signs `SearchPackManifest`, and persists it.
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_search_pack(
        &self,
        pack_slug: String,
        title: String,
        description: String,
        topics: Vec<String>,
        source_license: String,
        doc_count: u64,
        zip_path: &Path,
    ) -> Result<SignedEnvelope<localpeer_proto::SearchPackManifest>, NodeError> {
        let abs_zip = std::path::absolute(zip_path)
            .map_err(|e| NodeError::Storage(format!("resolve pack zip path: {e}")))?;
        let meta = tokio::fs::metadata(&abs_zip)
            .await
            .map_err(|e| NodeError::Storage(format!("stat pack zip: {e}")))?;
        let add_out = self
            .blobs
            .blobs()
            .add_path(&abs_zip)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("import search pack into iroh-blobs: {e:#}")))?;
        let archive_blob = BlobHash::from_bytes(*add_out.hash.as_bytes());
        let now = unix_now();

        let clean_slug = pack_slug
            .trim()
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        let manifest = localpeer_proto::SearchPackManifest {
            pack_slug: if clean_slug.is_empty() {
                format!("pack-{}", &archive_blob.to_hex()[..8])
            } else {
                clean_slug
            },
            title: title.trim().to_string(),
            description: description.trim().to_string(),
            topics: topics
                .into_iter()
                .map(|t| t.trim().trim_start_matches('#').to_ascii_lowercase())
                .filter(|t| !t.is_empty())
                .collect(),
            doc_count,
            archive_blob,
            byte_len: meta.len(),
            published_at: now,
            source_license: if source_license.trim().is_empty() {
                "MIT OR Apache-2.0".to_string()
            } else {
                source_license.trim().to_string()
            },
        };

        let cache_zip = crate::search_pack_zip_path(&self.config.data_dir, &manifest);
        if let Some(parent) = cache_zip.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        if abs_zip != cache_zip {
            let _ = tokio::fs::copy(&abs_zip, &cache_zip).await;
        }

        let env = SignedEnvelope::sign(&self.identity, now, manifest)?;
        let mut packs = self.list_search_packs();
        crate::upsert_search_pack(&mut packs, env.clone())?;
        crate::save_search_packs(&self.config.data_dir, &packs)?;
        Ok(env)
    }

    /// Verifies a signed `SearchPackManifest`, checks the local BLAKE3 refusal list, fetches the
    /// verified `.zip` shard over `iroh-blobs` from `peer_ticket` if not already local, caches it
    /// to `<data_dir>/search_packs/<blake3>.zip`, and registers the pack locally.
    pub async fn install_search_pack(
        &self,
        manifest_env: SignedEnvelope<localpeer_proto::SearchPackManifest>,
        peer_ticket: Option<&str>,
    ) -> Result<std::path::PathBuf, NodeError> {
        manifest_env.verify()?;
        let pack = &manifest_env.payload;
        if self.is_blob_locally_refused(&pack.archive_blob) {
            return Err(NodeError::Storage(format!(
                "SearchPack archive {} is blocked by your local BLAKE3 refusal list",
                pack.archive_blob.to_hex()
            )));
        }

        let iroh_hash = iroh_blobs::Hash::from_bytes(*pack.archive_blob.as_bytes());
        let _temp_tag = self
            .blobs
            .tags()
            .temp_tag(HashAndFormat::raw(iroh_hash))
            .await
            .ok();
        let already_have = self
            .blobs
            .blobs()
            .has(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("check pack blob: {e}")))?;

        if !already_have {
            let target = peer_ticket
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    NodeError::NotFound(
                        "SearchPack blob not in local vault; provide a peer_ticket or ChannelId to fetch over P2P"
                            .into(),
                    )
                })?;
            let (_peer_ch, raw_peer_addr) = parse_peer_target(target)?;
            let peer_addr = self.sanitize_peer_addr(raw_peer_addr);
            if !peer_addr.addrs.is_empty() {
                self.memory_lookup.add_endpoint_info(peer_addr.clone());
            }
            let dial_timeout = if self.config.relay_only {
                Duration::from_secs(15)
            } else {
                Duration::from_secs(10)
            };
            let blob_conn = tokio::time::timeout(
                dial_timeout,
                self.endpoint.connect(peer_addr, iroh_blobs::ALPN),
            )
            .await
            .map_err(|_| NodeError::Transport("timeout dialing search pack peer".into()))?
            .map_err(|e| NodeError::Transport(format!("dial search pack peer: {e}")))?;
            self.blobs
                .remote()
                .execute_get(blob_conn, GetRequest::blob(iroh_hash))
                .complete()
                .await
                .map_err(|e| NodeError::Transport(format!("fetch search pack blob: {e}")))?;
        }

        let zip_dest = crate::search_pack_zip_path(&self.config.data_dir, pack);
        if let Some(parent) = zip_dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| NodeError::Storage(format!("create search_packs dir: {e}")))?;
        }
        if !zip_dest.exists() {
            // Stream the verified blob directly to a sibling temp file while incrementally hashing
            // BLAKE3 so multi-hundred-MB Knowledge Packs never OOM viewer RAM (`W1-P0-9`).
            let tmp_dest = zip_dest.with_extension("zip.part");
            let stream_res = async {
                let mut reader = self.blobs.blobs().reader(iroh_hash);
                let mut file = tokio::fs::File::create(&tmp_dest)
                    .await
                    .map_err(|e| NodeError::Storage(format!("create pack temp zip: {e}")))?;
                let mut hasher = blake3::Hasher::new();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let n = tokio::io::AsyncReadExt::read(&mut reader, &mut buf)
                        .await
                        .map_err(|e| NodeError::Storage(format!("stream pack blob: {e}")))?;
                    if n == 0 {
                        break;
                    }
                    hasher.update(&buf[..n]);
                    tokio::io::AsyncWriteExt::write_all(&mut file, &buf[..n])
                        .await
                        .map_err(|e| NodeError::Storage(format!("write pack temp zip: {e}")))?;
                }
                tokio::io::AsyncWriteExt::flush(&mut file)
                    .await
                    .map_err(|e| NodeError::Storage(format!("flush pack temp zip: {e}")))?;
                drop(file);

                let digest = hasher.finalize();
                if digest.as_bytes() != pack.archive_blob.as_bytes() {
                    return Err(NodeError::Storage(
                        "fetched SearchPack blob failed BLAKE3 integrity verification".into(),
                    ));
                }
                tokio::fs::rename(&tmp_dest, &zip_dest)
                    .await
                    .map_err(|e| NodeError::Storage(format!("commit pack zip cache: {e}")))?;
                Ok::<(), NodeError>(())
            }
            .await;
            if let Err(err) = stream_res {
                let _ = tokio::fs::remove_file(&tmp_dest).await;
                return Err(err);
            }
        }

        let mut packs = self.list_search_packs();
        crate::upsert_search_pack(&mut packs, manifest_env)?;
        crate::save_search_packs(&self.config.data_dir, &packs)?;
        Ok(zip_dest)
    }

    /// Lists all signature-verified `SearchPackManifest` packs installed or published on this node.
    pub fn list_search_packs(&self) -> Vec<SignedEnvelope<localpeer_proto::SearchPackManifest>> {
        crate::load_search_packs(&self.config.data_dir)
    }
}
