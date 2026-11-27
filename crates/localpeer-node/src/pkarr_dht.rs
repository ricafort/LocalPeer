//! Pkarr 1,000-byte BEP-44 DHT pointer codec and subscriber republishing (`SPEC.md` §8.3).
//!
//! Why strict 1,000-byte enforcement:
//! BitTorrent Mainline DHT (`BEP-44`) rejects mutable payloads larger than 1,000 bytes and
//! expires unrefreshed records after a few hours. Keeping the Pkarr DNS packet compact
//! (single 32-byte `ChannelRootManifest` BLAKE3 hash + optional vanity domain + optional
//! custom relay URL) allows subscriber auto-pinners to republish the creator's already-signed
//! `SignedPacket` bytes verbatim while the creator's origin PC is offline.

use localpeer_proto::{BlobHash, ChannelId, SigningIdentity};
use pkarr::dns::rdata::{RData, TXT};
use pkarr::dns::Name;
use pkarr::{Keypair, SignedPacket};

use crate::NodeError;

/// Hard BitTorrent Mainline DHT (`BEP-44`) mutable value payload ceiling in bytes.
pub const MAX_PKARR_BEP44_BYTES: usize = 1000;

/// Compact discovery pointer stored inside a creator's signed Pkarr DNS packet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PkarrChannelPointer {
    /// Permanent creator Ed25519 identity.
    pub channel_id: ChannelId,
    /// Single 32-byte BLAKE3 hash of the creator's latest `ChannelRootManifest` snapshot.
    pub root_manifest_blob: BlobHash,
    /// Optional Layer-2 verified vanity domain (`ricafort.github.io`).
    pub vanity_domain: Option<String>,
    /// Optional creator-preferred sovereign relay URL.
    pub relay_url: Option<String>,
}

/// Signs a compact `pkarr::SignedPacket` enforcing the 1,000-byte BEP-44 DHT ceiling.
pub fn build_signed_pkarr_packet(
    identity: &SigningIdentity,
    root_manifest_blob: BlobHash,
    vanity_domain: Option<&str>,
    relay_url: Option<&str>,
) -> Result<SignedPacket, NodeError> {
    let keypair = Keypair::from_secret_key(&identity.to_seed_bytes());
    let mut parts = vec![
        "v=lp1".to_string(),
        format!("root={}", root_manifest_blob.to_hex()),
    ];
    if let Some(domain) = vanity_domain {
        parts.push(format!("vanity={domain}"));
    }
    if let Some(relay) = relay_url {
        parts.push(format!("relay={relay}"));
    }
    let payload_str = parts.join(";");

    let mut txt = TXT::new();
    // Chunk into <=250-byte DNS TXT strings if needed; single ';'-delimited string avoids
    // concatenation ambiguity across TXT character-strings.
    for chunk in payload_str.as_bytes().chunks(250) {
        let s = std::str::from_utf8(chunk)
            .map_err(|e| NodeError::Storage(format!("utf8 chunk: {e}")))?;
        txt.add_string(s)
            .map_err(|e| NodeError::Storage(format!("encode pkarr txt: {e}")))?;
    }

    let name = Name::new("_localpeer")
        .map_err(|e| NodeError::Storage(format!("pkarr dns name: {e}")))?;
    let packet = SignedPacket::builder()
        .txt(name, txt, 300)
        .sign(&keypair)
        .map_err(|e| NodeError::Storage(format!("sign pkarr packet: {e}")))?;

    let encoded_dns_len = packet.encoded_packet().len();
    if encoded_dns_len > MAX_PKARR_BEP44_BYTES {
        return Err(NodeError::Storage(format!(
            "pkarr DNS payload exceeds 1000-byte BEP-44 limit ({encoded_dns_len} bytes)"
        )));
    }
    Ok(packet)
}

/// Strictly verifies a serialized `SignedPacket` (Ed25519 signature + <= 1000-byte BEP-44 cap)
/// and extracts its `PkarrChannelPointer`.
///
/// Subscriber republishing:
/// Any subscriber holding the raw bytes returned by `SignedPacket::serialize()` can verify
/// them here and re-broadcast the exact same signed packet to the Mainline DHT to keep
/// discovery alive while the creator's origin node is offline — without needing the creator's
/// private key.
pub fn verify_and_parse_pkarr_packet(raw_bytes: &[u8]) -> Result<PkarrChannelPointer, NodeError> {
    let packet = SignedPacket::deserialize(raw_bytes)
        .map_err(|e| NodeError::Storage(format!("invalid pkarr SignedPacket: {e}")))?;
    if packet.encoded_packet().len() > MAX_PKARR_BEP44_BYTES {
        return Err(NodeError::Storage(format!(
            "pkarr packet exceeds BEP-44 1000-byte limit ({} bytes)",
            packet.encoded_packet().len()
        )));
    }

    let channel_id = ChannelId::from_bytes(packet.public_key().to_bytes());
    let mut root_manifest_blob: Option<BlobHash> = None;
    let mut vanity_domain: Option<String> = None;
    let mut relay_url: Option<String> = None;

    for rr in packet.all_resource_records() {
        if let RData::TXT(txt) = &rr.rdata {
            let joined: String = txt.clone().try_into().unwrap_or_default();
            parse_txt_fields(
                &joined,
                &mut root_manifest_blob,
                &mut vanity_domain,
                &mut relay_url,
            )?;
        }
    }

    let root = root_manifest_blob
        .ok_or_else(|| NodeError::NotFound("pkarr packet missing 'root=<blake3>' TXT".to_string()))?;

    Ok(PkarrChannelPointer {
        channel_id,
        root_manifest_blob: root,
        vanity_domain,
        relay_url,
    })
}

/// Verifies a cached `SignedPacket` before a subscriber republishes it verbatim to the DHT.
pub fn validate_for_subscriber_republish(
    raw_bytes: &[u8],
    expected_creator: &ChannelId,
) -> Result<SignedPacket, NodeError> {
    let parsed = verify_and_parse_pkarr_packet(raw_bytes)?;
    if &parsed.channel_id != expected_creator {
        return Err(NodeError::Storage(
            "pkarr packet signer does not match subscribed channel".to_string(),
        ));
    }
    SignedPacket::deserialize(raw_bytes)
        .map_err(|e| NodeError::Storage(format!("re-parse verified pkarr packet: {e}")))
}

fn parse_txt_fields(
    joined: &str,
    root: &mut Option<BlobHash>,
    vanity: &mut Option<String>,
    relay: &mut Option<String>,
) -> Result<(), NodeError> {
    for part in joined.split(';') {
        let Some((k, v)) = part.trim().split_once('=') else {
            continue;
        };
        match k.trim() {
            "root" => *root = Some(BlobHash::from_hex(v.trim())?),
            "vanity" if !v.trim().is_empty() => *vanity = Some(v.trim().to_string()),
            "relay" if !v.trim().is_empty() => *relay = Some(v.trim().to_string()),
            _ => {}
        }
    }
    Ok(())
}
