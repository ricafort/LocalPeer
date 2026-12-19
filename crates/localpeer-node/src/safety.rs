//! Local-only Zero-Server Safety Policy, Family / Kids PIN Mode, Composable Safety Labelers,
//! and BLAKE3/`pHash` client-side refusal lists (`VISION_AND_PRD.md` Zero-Server Safety Suite).
//!
//! Why this is 100% client-side with zero central authority:
//! LocalPeer has no central server or global ban switch. Every viewer's machine independently
//! controls:
//! 1. **Safe Mode Default:** Blurs/hides `nsfw`, `scam_phishing`, and `impersonator` items from
//!    unsubscribed channels unless the viewer explicitly reveals them.
//! 2. **Family / Kids PIN Mode:** Salted, iterated-BLAKE3 PIN lock restricting Discover & Watch
//!    strictly to parent-allowlisted channels while hiding comments and disabling global search.
//! 3. **Composable Safety Labelers:** Opt-in, Ed25519-signed `SafetyLabelList` packs published by
//!    any community steward, parent organization, or security researcher.
//! 4. **Local Mute & BLAKE3/`pHash` Refusal Lists:** Refused hashes are blocked from playback AND
//!    skipped by subscriber auto-pinning so a user's machine never co-seeds refused files.
//!
//! Non-ban invariant (`AGENTS.md` §1.2):
//! Direct subscriptions (`is_subscribed || is_self`) ALWAYS bypass advisory spam/NSFW blurs.

use std::path::Path;

use localpeer_proto::{
    BlobHash, ChannelId, PerceptualHash, SafetyLabelKind, SafetyLabelList, SafetyLabelTarget,
    SignedEnvelope, hash_family_pin, opaque_deny_hash_blob, opaque_deny_hash_channel,
    opaque_deny_hash_phash, verify_family_pin,
};
use serde::{Deserialize, Serialize};

use crate::{NodeError, hex_decode, hex_encode, iroh_secret_key_random};

/// Filename inside `<data_dir>` storing the local user's safety preferences and opt-in labelers.
pub const SAFETY_POLICY_FILENAME: &str = "safety_policy.json";

/// Maximum Hamming distance (out of 128 bits, ~89% structural match) considered a perceptual
/// match when checking visual `dHash` frames against `RefusedContent` perceptual hashes.
/// Catches H.264/AV1 re-encodes, resolution changes, and light crops without colliding on
/// unrelated clips (random 128-bit hashes average 64 bits apart).
pub const VISUAL_PHASH_MAX_HAMMING_BITS: u32 = 14;

/// Persisted local safety configuration for a viewer or creator node.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocalSafetyPolicy {
    /// Hide/blur advisory `nsfw`, `scam_phishing`, and `impersonator` items from unsubscribed
    /// channels by default (`true` out of the box).
    #[serde(default = "default_true")]
    pub safe_mode_default: bool,
    /// Rank Discover by client-side Web-of-Trust score (subscriptions, verified `@domain`, peers)
    /// ahead of unverified zero-seeder noise (`true` out of the box).
    #[serde(default = "default_true")]
    pub wot_ranking_enabled: bool,
    /// Quarantine unsolicited 0-trust anonymous global-gossip/DHT keys out of the default
    /// Discover feed unless the viewer opts into unverified results (`true` out of the box).
    /// Own videos, direct subscriptions, 2-hop Web-of-Trust peers, verified `@domain` channels,
    /// LAN mDNS peers, and explicit 64-hex `ChannelId` lookups always remain visible.
    #[serde(default = "default_true")]
    pub discover_trusted_only_default: bool,
    /// When `true`, this device NEVER emits unlinkable 30-second `ViewReceipt`s when watching
    /// videos (100% invisible viewing; also honored automatically when Family Mode is active).
    #[serde(default)]
    pub watch_privately: bool,
    /// When `true`, restricts Discover & Watch strictly to `family_allowlist` (+ own channel).
    #[serde(default)]
    pub family_mode_enabled: bool,
    /// 64-hex `ChannelId`s explicitly allowed while Family / Kids Mode is active.
    #[serde(default)]
    pub family_allowlist: Vec<String>,
    /// Hide comments and external sponsor/tip links while Family Mode is active.
    #[serde(default = "default_true")]
    pub family_hide_comments: bool,
    /// Disable global DHT/internet search while Family Mode is active.
    #[serde(default = "default_true")]
    pub family_disable_global_search: bool,
    /// 16-byte random salt (32 hex chars) paired with `family_pin_hash_hex`.
    #[serde(default)]
    pub family_pin_salt_hex: Option<String>,
    /// Iterated BLAKE3 digest (64 hex chars) of the Family Mode PIN. Plaintext PIN is never stored.
    #[serde(default)]
    pub family_pin_hash_hex: Option<String>,
    /// Viewer's local mute list (`64-hex ChannelId`s) — strictly client-side, never bans globally.
    #[serde(default)]
    pub muted_channels: Vec<String>,
    /// Viewer's local BLAKE3 refusal list (`64-hex BlobHash`es) — blocked from playback & co-seeding.
    #[serde(default)]
    pub refused_blobs: Vec<String>,
    /// Viewer's local BadBits double-hashed opaque refusal list (`64-hex` `opaque_deny_hash_blob` digests)
    /// so community illegal-content deny lists never expose raw content hashes in cleartext.
    #[serde(default)]
    pub refused_opaque_blobs: Vec<String>,
    /// Viewer's local perceptual hash refusal list (`hex PerceptualHash`es).
    #[serde(default)]
    pub refused_phashes: Vec<String>,
    /// Local advisory cache of `64-hex BlobHash`es flagged by the 100% on-device visual NSFW
    /// frame guard (`VULN-7`, e.g. catching `"gts6"` bait-and-switch explicit frames). Never
    /// deletes or refuses files and NEVER affects direct subscriptions or own uploads.
    #[serde(default)]
    pub visual_nsfw_blobs: Vec<String>,
    /// Opt-in, Ed25519-verified community `SafetyLabelList` envelopes trusted by this viewer.
    #[serde(default)]
    pub subscribed_labelers: Vec<SignedEnvelope<SafetyLabelList>>,
}

fn default_true() -> bool {
    true
}

impl Default for LocalSafetyPolicy {
    fn default() -> Self {
        Self {
            safe_mode_default: true,
            wot_ranking_enabled: true,
            discover_trusted_only_default: true,
            watch_privately: false,
            family_mode_enabled: false,
            family_allowlist: Vec::new(),
            family_hide_comments: true,
            family_disable_global_search: true,
            family_pin_salt_hex: None,
            family_pin_hash_hex: None,
            muted_channels: Vec::new(),
            refused_blobs: Vec::new(),
            refused_opaque_blobs: Vec::new(),
            refused_phashes: Vec::new(),
            visual_nsfw_blobs: Vec::new(),
            subscribed_labelers: Vec::new(),
        }
    }
}

/// Result of evaluating a creation against the local user's `LocalSafetyPolicy`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafetyEvaluation {
    /// True when the item may be shown in Discover/Watch (even if blurred behind Safe Mode).
    pub allowed: bool,
    /// True when matched by a local or subscribed-labeler `RefusedContent` BLAKE3/`pHash` entry.
    pub refused: bool,
    /// True when Safe Mode should blur the thumbnail/title until the viewer clicks to reveal.
    pub blurred: bool,
    /// Deduplicated advisory labels attached to this item (e.g. `"nsfw"`, `"scam_phishing"`).
    pub labels: Vec<String>,
    /// Human-readable transparency reasons explaining why labels were attached.
    pub reasons: Vec<String>,
}

impl LocalSafetyPolicy {
    /// Load `safety_policy.json` from `data_dir`.
    ///
    /// Why backup + fail-closed recovery exists:
    /// If the primary `safety_policy.json` is absent (`NotFound`), return `Self::default()`.
    /// If it exists on disk but fails to parse (e.g., manual corruption or disk fault), attempt
    /// to recover from `safety_policy.json.bak` first; if BOTH are corrupt, fail closed with
    /// `family_mode_enabled = true` rather than silently unlocking parental controls.
    pub fn load_from_dir(data_dir: &Path) -> Self {
        let path = data_dir.join(SAFETY_POLICY_FILENAME);
        let bak_path = data_dir.join(format!("{SAFETY_POLICY_FILENAME}.bak"));

        let parse_and_filter = |raw: &str| -> Result<Self, serde_json::Error> {
            let mut policy: Self = serde_json::from_str(raw)?;
            // Always drop any corrupted/unverified labeler envelopes on load (defense-in-depth).
            policy
                .subscribed_labelers
                .retain(|env| env.verify().is_ok());
            Ok(policy)
        };

        match std::fs::read_to_string(&path) {
            Ok(raw) => match parse_and_filter(&raw) {
                Ok(policy) => policy,
                Err(primary_err) => {
                    tracing::error!(
                        path = %path.display(),
                        error = %primary_err,
                        "safety_policy.json is corrupt; attempting backup recovery"
                    );
                    if let Ok(bak_raw) = std::fs::read_to_string(&bak_path)
                        && let Ok(policy) = parse_and_filter(&bak_raw)
                    {
                        return policy;
                    }
                    // Fail closed so file corruption can never silently disable Family Mode.
                    Self {
                        family_mode_enabled: true,
                        ..Self::default()
                    }
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if let Ok(bak_raw) = std::fs::read_to_string(&bak_path)
                    && let Ok(policy) = parse_and_filter(&bak_raw)
                {
                    return policy;
                }
                Self::default()
            }
            Err(err) => {
                tracing::error!(
                    path = %path.display(),
                    error = %err,
                    "failed to read safety_policy.json; failing closed"
                );
                Self {
                    family_mode_enabled: true,
                    ..Self::default()
                }
            }
        }
    }

    /// Atomically persists `safety_policy.json` into `data_dir` with owner-only `0600` permissions
    /// on Unix, preserving a `.bak` copy of the prior valid file for crash recovery.
    pub fn save_to_dir(&self, data_dir: &Path) -> Result<(), NodeError> {
        let path = data_dir.join(SAFETY_POLICY_FILENAME);
        let bak_path = data_dir.join(format!("{SAFETY_POLICY_FILENAME}.bak"));
        if let Ok(prev_bytes) = std::fs::read(&path)
            && serde_json::from_slice::<Self>(&prev_bytes).is_ok()
        {
            let _ = crate::atomic_write_file(&bak_path, &prev_bytes, true);
        }
        let raw = serde_json::to_string_pretty(self)
            .map_err(|e| NodeError::Storage(format!("serialize safety_policy.json: {e}")))?;
        crate::atomic_write_file(&path, raw.as_bytes(), true)
    }

    /// Returns `true` if a Family Mode PIN has been configured.
    pub fn has_family_pin(&self) -> bool {
        self.family_pin_salt_hex.is_some() && self.family_pin_hash_hex.is_some()
    }

    /// Enables Family / Kids PIN Mode using a fresh 16-byte CSPRNG salt and iterated BLAKE3 digest.
    pub fn enable_family_mode(
        &mut self,
        pin: &str,
        allowlist: Vec<String>,
        hide_comments: bool,
        disable_global_search: bool,
    ) -> Result<(), NodeError> {
        let trimmed = pin.trim();
        if trimmed.len() < 4 || trimmed.len() > 16 {
            return Err(NodeError::Storage(
                "Family Mode PIN must be between 4 and 16 characters".into(),
            ));
        }
        let rand_bytes = iroh_secret_key_random();
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&rand_bytes[..16]);
        let digest = hash_family_pin(&salt, trimmed);

        self.family_pin_salt_hex = Some(hex_encode(&salt));
        self.family_pin_hash_hex = Some(hex_encode(&digest));
        self.family_allowlist = normalize_hex_list(allowlist);
        self.family_hide_comments = hide_comments;
        self.family_disable_global_search = disable_global_search;
        self.family_mode_enabled = true;
        Ok(())
    }

    /// Verifies `candidate_pin` against the stored salted BLAKE3 digest.
    pub fn verify_pin(&self, candidate_pin: &str) -> bool {
        let (Some(salt_hex), Some(hash_hex)) = (
            self.family_pin_salt_hex.as_deref(),
            self.family_pin_hash_hex.as_deref(),
        ) else {
            return false;
        };
        let (Ok(salt_vec), Ok(hash_vec)) = (hex_decode(salt_hex), hex_decode(hash_hex)) else {
            return false;
        };
        if salt_vec.len() != 16 || hash_vec.len() != 32 {
            return false;
        }
        let mut salt = [0u8; 16];
        salt.copy_from_slice(&salt_vec);
        let mut expected = [0u8; 32];
        expected.copy_from_slice(&hash_vec);
        verify_family_pin(&salt, &expected, candidate_pin)
    }

    /// Disables Family / Kids PIN Mode strictly after verifying `pin`.
    pub fn disable_family_mode(&mut self, pin: &str) -> Result<(), NodeError> {
        if !self.family_mode_enabled {
            return Ok(());
        }
        if !self.verify_pin(pin) {
            return Err(NodeError::Storage("Invalid Family Mode PIN".into()));
        }
        self.family_mode_enabled = false;
        Ok(())
    }

    /// Verifies an Ed25519-signed `SafetyLabelList` envelope and adds/replaces it by signer + name,
    /// enforcing monotonic `seq` so older labeler snapshots can never roll back newer refusals.
    pub fn import_signed_labeler(
        &mut self,
        envelope: SignedEnvelope<SafetyLabelList>,
    ) -> Result<(), NodeError> {
        envelope.verify()?;
        if let Some(existing) = self.subscribed_labelers.iter().find(|existing| {
            existing.author == envelope.author
                && existing.payload.list_name == envelope.payload.list_name
        }) && envelope.payload.seq <= existing.payload.seq
        {
            return Err(NodeError::Storage(format!(
                "stale safety labeler '{}' (incoming seq {} <= existing seq {})",
                envelope.payload.list_name, envelope.payload.seq, existing.payload.seq
            )));
        }
        self.subscribed_labelers.retain(|existing| {
            !(existing.author == envelope.author
                && existing.payload.list_name == envelope.payload.list_name)
        });
        self.subscribed_labelers.push(envelope);
        Ok(())
    }

    /// Removes all subscribed labeler packs signed by `author_hex`.
    pub fn remove_labeler_by_author(&mut self, author_hex: &str) -> bool {
        let before = self.subscribed_labelers.len();
        let needle = author_hex.trim().to_ascii_lowercase();
        self.subscribed_labelers
            .retain(|env| env.author.to_hex() != needle);
        self.subscribed_labelers.len() != before
    }

    /// Returns `true` if `blob` is locally refused (directly by BLAKE3 hash, via an irreversible
    /// BadBits double-hashed `OpaqueBlob` digest, or via a subscribed labeler's `RefusedContent`
    /// entry). Used to block playback, gateway byte-range serving, thumbnail fetches, & co-seeding.
    pub fn is_blob_refused(&self, blob: &BlobHash) -> bool {
        let hex = blob.to_hex();
        if self
            .refused_blobs
            .iter()
            .any(|b| b.eq_ignore_ascii_case(&hex))
        {
            return true;
        }
        let opaque = opaque_deny_hash_blob(blob);
        let opaque_hex = opaque.to_hex();
        if self
            .refused_opaque_blobs
            .iter()
            .any(|b| b.eq_ignore_ascii_case(&opaque_hex))
        {
            return true;
        }
        self.subscribed_labelers.iter().any(|env| {
            env.payload.entries.iter().any(|entry| {
                entry.kind == SafetyLabelKind::RefusedContent
                    && match &entry.target {
                        SafetyLabelTarget::Blob(h) => h == blob,
                        SafetyLabelTarget::OpaqueBlob(oh) => oh == &opaque,
                        _ => false,
                    }
            })
        })
    }

    /// Returns `true` if `channel` is marked `RefusedContent` by any subscribed Safety Labeler
    /// (matching either raw `ChannelId` or irreversible BadBits `OpaqueChannel` digest).
    pub fn is_channel_refused(&self, channel: &ChannelId) -> bool {
        let opaque = opaque_deny_hash_channel(channel);
        self.subscribed_labelers.iter().any(|env| {
            env.payload.entries.iter().any(|entry| {
                entry.kind == SafetyLabelKind::RefusedContent
                    && match &entry.target {
                        SafetyLabelTarget::Channel(ch) => ch == channel,
                        SafetyLabelTarget::OpaqueChannel(oh) => oh == &opaque,
                        _ => false,
                    }
            })
        })
    }

    /// Returns `true` if `phash` matches a local or subscribed-labeler `RefusedContent` entry
    /// (via exact match, Hamming distance `<= VISUAL_PHASH_MAX_HAMMING_BITS`, or BadBits
    /// `OpaquePerceptualHash` exact digest).
    pub fn is_phash_refused(&self, phash: &PerceptualHash) -> bool {
        let hex = phash.to_hex();
        if self.refused_phashes.iter().any(|p| {
            p.eq_ignore_ascii_case(&hex)
                || PerceptualHash::from_hex(p)
                    .is_ok_and(|parsed| phash_matches_within_hamming(&parsed, phash))
        }) {
            return true;
        }
        let opaque = opaque_deny_hash_phash(phash);
        self.subscribed_labelers.iter().any(|env| {
            env.payload.entries.iter().any(|entry| {
                entry.kind == SafetyLabelKind::RefusedContent
                    && match &entry.target {
                        SafetyLabelTarget::PerceptualHash(p) => {
                            phash_matches_within_hamming(p, phash)
                        }
                        SafetyLabelTarget::OpaquePerceptualHash(oh) => oh == &opaque,
                        _ => false,
                    }
            })
        })
    }

    /// Returns `true` if either `primary` (`provenance_phash`) OR any sampled timeline frame in
    /// `frame_phashes` matches a refused perceptual hash (defeating `"5s of GTA 6 prepended"`
    /// splice and re-encode evasion).
    pub fn is_any_phash_refused(
        &self,
        primary: Option<&PerceptualHash>,
        frame_phashes: &[PerceptualHash],
    ) -> bool {
        primary.is_some_and(|p| self.is_phash_refused(p))
            || frame_phashes.iter().any(|f| self.is_phash_refused(f))
    }

    /// Evaluates a creation strictly on the viewer's device according to `self`.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_creation(
        &self,
        creator: &ChannelId,
        primary_blob: Option<&BlobHash>,
        provenance_phash: Option<&PerceptualHash>,
        tags: &[String],
        is_subscribed: bool,
        is_self: bool,
    ) -> SafetyEvaluation {
        self.evaluate_creation_with_frames(
            creator,
            primary_blob,
            provenance_phash,
            &[],
            tags,
            is_subscribed,
            is_self,
        )
    }

    /// Evaluates a creation (including multi-frame visual `frame_phashes` and opaque BadBits
    /// targets) strictly on the viewer's device according to `self`.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_creation_with_frames(
        &self,
        creator: &ChannelId,
        primary_blob: Option<&BlobHash>,
        provenance_phash: Option<&PerceptualHash>,
        frame_phashes: &[PerceptualHash],
        tags: &[String],
        is_subscribed: bool,
        is_self: bool,
    ) -> SafetyEvaluation {
        let creator_hex = creator.to_hex();

        // 1. Client-side BLAKE3 / BadBits / multi-frame pHash refusal lists ALWAYS win locally
        //    (even over subscriptions).
        if self.is_channel_refused(creator)
            || primary_blob.is_some_and(|b| self.is_blob_refused(b))
            || self.is_any_phash_refused(provenance_phash, frame_phashes)
        {
            return SafetyEvaluation {
                allowed: false,
                refused: true,
                blurred: true,
                labels: vec![SafetyLabelKind::RefusedContent.as_str().to_string()],
                reasons: vec!["Blocked by local BLAKE3/BadBits/pHash refusal list".to_string()],
            };
        }

        // 2. Family / Kids PIN Mode strictly enforces allowlist-only viewing (own channel always ok).
        if self.family_mode_enabled
            && !is_self
            && !self
                .family_allowlist
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(&creator_hex))
        {
            return SafetyEvaluation {
                allowed: false,
                refused: false,
                blurred: false,
                labels: vec!["family_mode_filtered".to_string()],
                reasons: vec!["Channel is not in your Family Mode allowlist".to_string()],
            };
        }

        // 3. Viewer's personal local mute list (never affects anyone else on the network).
        if !is_self
            && self
                .muted_channels
                .iter()
                .any(|m| m.eq_ignore_ascii_case(&creator_hex))
        {
            return SafetyEvaluation {
                allowed: false,
                refused: false,
                blurred: false,
                labels: vec!["muted_locally".to_string()],
                reasons: vec!["Channel muted on this device".to_string()],
            };
        }

        // 4. Non-ban invariant (`AGENTS.md` §1.2): direct subscriptions & own uploads ALWAYS
        //    bypass heuristic and advisory safety-labeler blurs/filters.
        if is_self || is_subscribed {
            return SafetyEvaluation {
                allowed: true,
                refused: false,
                blurred: false,
                labels: Vec::new(),
                reasons: Vec::new(),
            };
        }

        // 5. Collect advisory labels from opt-in signed Safety Labelers and explicit creator tags.
        let mut labels: Vec<String> = Vec::new();
        let mut reasons: Vec<String> = Vec::new();

        for tag in tags {
            let clean = tag.trim().trim_start_matches('#').to_ascii_lowercase();
            if matches!(clean.as_str(), "nsfw" | "adult" | "18+" | "explicit") {
                push_unique(&mut labels, SafetyLabelKind::Nsfw.as_str());
                push_unique(&mut reasons, "Self-tagged NSFW/18+ by creator");
            }
        }

        if let Some(pb) = primary_blob {
            let pb_hex = pb.to_hex();
            if self
                .visual_nsfw_blobs
                .iter()
                .any(|h| h.eq_ignore_ascii_case(&pb_hex))
            {
                push_unique(&mut labels, "visual-nsfw");
                push_unique(
                    &mut reasons,
                    "On-device visual frame guard detected possible unlabeled explicit content",
                );
            }
        }

        let opaque_creator = opaque_deny_hash_channel(creator);
        let opaque_blob = primary_blob.map(opaque_deny_hash_blob);

        for env in &self.subscribed_labelers {
            for entry in &env.payload.entries {
                let matches = match &entry.target {
                    SafetyLabelTarget::Channel(ch) => ch == creator,
                    SafetyLabelTarget::Blob(b) => primary_blob.is_some_and(|pb| pb == b),
                    SafetyLabelTarget::PerceptualHash(p) => {
                        provenance_phash.is_some_and(|pp| phash_matches_within_hamming(p, pp))
                            || frame_phashes
                                .iter()
                                .any(|fp| phash_matches_within_hamming(p, fp))
                    }
                    SafetyLabelTarget::OpaqueChannel(oh) => oh == &opaque_creator,
                    SafetyLabelTarget::OpaqueBlob(oh) => {
                        opaque_blob.as_ref().is_some_and(|ob| ob == oh)
                    }
                    SafetyLabelTarget::OpaquePerceptualHash(oh) => {
                        provenance_phash.is_some_and(|pp| opaque_deny_hash_phash(pp) == *oh)
                            || frame_phashes
                                .iter()
                                .any(|fp| opaque_deny_hash_phash(fp) == *oh)
                    }
                };
                if matches {
                    push_unique(&mut labels, entry.kind.as_str());
                    if !entry.reason.trim().is_empty() {
                        push_unique(
                            &mut reasons,
                            &format!("{}: {}", env.payload.list_name, entry.reason.trim()),
                        );
                    }
                }
            }
        }

        let blurred = self.safe_mode_default && !labels.is_empty();
        SafetyEvaluation {
            allowed: true,
            refused: false,
            blurred,
            labels,
            reasons,
        }
    }

    /// Record a `BlobHash` in the local advisory `"visual-nsfw"` cache (`VULN-7`), bounded to
    /// 4,096 entries so `safety_policy.json` remains compact. Returns `true` if newly added.
    pub fn mark_blob_visual_nsfw(&mut self, blob: &BlobHash) -> bool {
        let hex = blob.to_hex();
        if self
            .visual_nsfw_blobs
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&hex))
        {
            return false;
        }
        if self.visual_nsfw_blobs.len() >= 4_096 {
            self.visual_nsfw_blobs.remove(0);
        }
        self.visual_nsfw_blobs.push(hex);
        true
    }
}

fn phash_matches_within_hamming(a: &PerceptualHash, b: &PerceptualHash) -> bool {
    a == b || a.hamming_distance(b) <= VISUAL_PHASH_MAX_HAMMING_BITS
}

fn push_unique(vec: &mut Vec<String>, item: &str) {
    if !vec.iter().any(|existing| existing == item) {
        vec.push(item.to_string());
    }
}

/// Normalizes a list of 64-hex identifiers (lowercased, deduplicated, trimmed).
pub fn normalize_hex_list(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in items {
        let clean = raw.trim().to_ascii_lowercase();
        if !clean.is_empty() && !out.contains(&clean) {
            out.push(clean);
        }
    }
    out
}

/// Lock-light in-memory refusal filter shared across `LocalPeerNode`, `HttpRangeGateway`,
/// `BlobsProtocol` QUIC provider interceptor, and `FsStore` GC protection callbacks.
///
/// Why an in-memory `HashSet` pair instead of reading `safety_policy.json` on every chunk:
/// Byte-range streaming and QUIC `GetRequest` interception run on hot media paths. Caching the
/// exact `BlobHash` set + BadBits double-hashed `OpaqueBlob` set lets both local HTTP `/blob/{hash}`
/// and remote P2P QUIC connections reject refused content in ~50 nanoseconds with zero disk I/O.
#[derive(Clone, Default)]
pub struct RefusedBlobFastFilter {
    inner: std::sync::Arc<
        std::sync::RwLock<(
            std::collections::HashSet<BlobHash>,
            std::collections::HashSet<BlobHash>,
        )>,
    >,
}

impl RefusedBlobFastFilter {
    pub fn from_policy(policy: &LocalSafetyPolicy) -> Self {
        let filter = Self::default();
        filter.sync_from_policy(policy);
        filter
    }

    pub fn sync_from_policy(&self, policy: &LocalSafetyPolicy) {
        let mut exact = std::collections::HashSet::new();
        let mut opaque = std::collections::HashSet::new();

        for hex in &policy.refused_blobs {
            if let Ok(b) = BlobHash::from_hex(hex.trim()) {
                exact.insert(b);
            }
        }
        for hex in &policy.refused_opaque_blobs {
            if let Ok(ob) = BlobHash::from_hex(hex.trim()) {
                opaque.insert(ob);
            }
        }
        for env in &policy.subscribed_labelers {
            for entry in &env.payload.entries {
                if entry.kind == SafetyLabelKind::RefusedContent {
                    match &entry.target {
                        SafetyLabelTarget::Blob(b) => {
                            exact.insert(*b);
                        }
                        SafetyLabelTarget::OpaqueBlob(ob) => {
                            opaque.insert(*ob);
                        }
                        _ => {}
                    }
                }
            }
        }

        if let Ok(mut guard) = self.inner.write() {
            *guard = (exact, opaque);
        }
    }

    /// Immediately mark `blob` (and its opaque BadBits digest) refused in memory.
    pub fn insert_blob(&self, blob: BlobHash) {
        if let Ok(mut guard) = self.inner.write() {
            guard.0.insert(blob);
            guard.1.insert(opaque_deny_hash_blob(&blob));
        }
    }

    /// Returns `true` if `blob` matches either an exact refused `BlobHash` or an opaque BadBits digest.
    pub fn is_refused(&self, blob: &BlobHash) -> bool {
        let Ok(guard) = self.inner.read() else {
            return false;
        };
        if guard.0.contains(blob) {
            return true;
        }
        !guard.1.is_empty() && guard.1.contains(&opaque_deny_hash_blob(blob))
    }
}
