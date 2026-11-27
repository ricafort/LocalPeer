//! Anti-freebooter first-seen perceptual provenance and 3-tier Lifeboat verification (`SPEC.md` §2.6).

use localpeer_proto::{
    ChannelId, LifeboatClaim, LifeboatVerificationTier, PerceptualHash, SignedEnvelope,
};

/// Maximum 128-bit Hamming distance considered a perceptual match to an earlier original.
pub const PROVENANCE_RIP_HAMMING_THRESHOLD: u32 = 12;

/// Stored first-seen provenance anchor for an original creation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvenanceRecord {
    /// Original creator's permanent `ChannelId`.
    pub creator: ChannelId,
    /// Original creation slug.
    pub slug: String,
    /// First-seen publish timestamp (Unix seconds).
    pub first_seen_at: u64,
    /// 16-byte perceptual digest signed in the original `CreationManifest`.
    pub phash: PerceptualHash,
}

/// Client-side evaluation of a creation's perceptual provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProvenanceVerdict {
    /// Earliest known publication or same creator republishing their own work.
    Original,
    /// Later publication by a different key matching an earlier original's perceptual hash.
    LikelyFreebooterRip {
        original_creator: ChannelId,
        original_slug: String,
        hamming_distance: u32,
    },
}

/// Client-side anti-freebooter provenance evaluator (collapses rips to original without central bans).
#[derive(Clone, Debug, Default)]
pub struct ProvenanceRegistry {
    records: Vec<ProvenanceRecord>,
}

impl ProvenanceRegistry {
    /// Create an empty local provenance registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a verified creation's perceptual fingerprint.
    pub fn register(&mut self, rec: ProvenanceRecord) {
        self.records.push(rec);
    }

    /// Evaluate whether `(candidate_creator, candidate_phash, published_at)` is original or a later rip.
    pub fn evaluate(
        &self,
        candidate_creator: &ChannelId,
        candidate_phash: &PerceptualHash,
        published_at: u64,
    ) -> ProvenanceVerdict {
        let mut earliest_match: Option<(&ProvenanceRecord, u32)> = None;
        for rec in &self.records {
            if &rec.creator == candidate_creator {
                continue;
            }
            if rec.first_seen_at >= published_at {
                continue;
            }
            let dist = rec.phash.hamming_distance(candidate_phash);
            if dist <= PROVENANCE_RIP_HAMMING_THRESHOLD {
                match earliest_match {
                    None => earliest_match = Some((rec, dist)),
                    Some((prev, _)) if rec.first_seen_at < prev.first_seen_at => {
                        earliest_match = Some((rec, dist));
                    }
                    _ => {}
                }
            }
        }

        match earliest_match {
            Some((orig, hamming_distance)) => ProvenanceVerdict::LikelyFreebooterRip {
                original_creator: orig.creator,
                original_slug: orig.slug.clone(),
                hamming_distance,
            },
            None => ProvenanceVerdict::Original,
        }
    }
}

/// Evidence supplied by the client to verify a DHT-discovered `LifeboatClaim` against hijackers.
#[derive(Clone, Debug)]
pub struct LifeboatEvidence {
    /// True if peers cached a pre-ban bio witness linking this `UC...` ID to `claim.author`.
    pub has_pre_ban_bio_witness: bool,
    /// True if `claim.payload.verified_vanity_domain` was cryptographically verified via Layer 2
    /// AND matches the external domain/GitHub previously associated with the YouTube channel.
    pub vanity_domain_matches_legacy_channel: bool,
    /// True if the creator's LocalPeer vault holds original master videos matching known `pHash`es.
    pub archive_phash_verified: bool,
}

/// Evaluates the 3-tier anti-hijack verification level for a signed `LifeboatClaim`.
pub fn evaluate_lifeboat_claim(
    claim: &SignedEnvelope<LifeboatClaim>,
    evidence: &LifeboatEvidence,
) -> Result<LifeboatVerificationTier, localpeer_proto::ProtoError> {
    claim.verify()?;
    if evidence.has_pre_ban_bio_witness {
        return Ok(LifeboatVerificationTier::Tier1PreBanWitness);
    }
    if claim.payload.verified_vanity_domain.is_some()
        && evidence.vanity_domain_matches_legacy_channel
        && evidence.archive_phash_verified
    {
        return Ok(LifeboatVerificationTier::Tier2PostBanDomainAndArchiveProof);
    }
    Ok(LifeboatVerificationTier::Tier3Unverified)
}
