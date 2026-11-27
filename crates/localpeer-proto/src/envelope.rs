//! Domain-separated canonical CBOR signing envelope (`SignedEnvelope<T>`).
//!
//! Why `SignedEnvelope<T>` instead of embedding `signature` inside every struct:
//! 1. Eliminates accidental signing over unzeroed signature fields.
//! 2. Enforces strict domain separation (`b"localpeer/v1/<type>\0"`) so a valid signature
//!    over one struct type can NEVER be replayed as another struct type.
//! 3. Canonicalizes all CBOR map keys per RFC 8949 §4.2.1 (byte-length first, then
//!    lexicographic) so signatures match identically across languages and architectures.

use ciborium::Value;
use serde::{Deserialize, Serialize};

use crate::{BlobHash, ChannelId, PROTOCOL_VERSION, ProtoError, SignatureBytes, SigningIdentity, verify_raw};

/// Trait implemented by every signable protocol payload to bind a unique domain tag.
pub trait SignablePayload: Serialize {
    /// Unique lowercase ASCII domain separator (e.g., `"creation_manifest"`).
    const TYPE_TAG: &'static str;
}

/// Domain-separated signed wrapper for all LocalPeer wire objects.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedEnvelope<T> {
    /// Wire protocol version (currently `PROTOCOL_VERSION = 1`).
    pub version: u16,
    /// Signer's permanent Ed25519 `ChannelId`.
    pub author: ChannelId,
    /// Author-asserted Unix timestamp in seconds.
    pub created_at: u64,
    /// Canonical typed payload.
    pub payload: T,
    /// Ed25519 signature over `domain_prefix || canonical_cbor((version, author, created_at, payload))`.
    pub signature: SignatureBytes,
}

/// Internal signing tuple serialized into canonical CBOR before signing/verifying.
#[derive(Serialize)]
struct SigningBody<'a, T> {
    version: u16,
    author: &'a ChannelId,
    created_at: u64,
    payload: &'a T,
}

impl<T: SignablePayload> SignedEnvelope<T> {
    /// Construct and Ed25519-sign a `SignedEnvelope<T>` using `identity`.
    pub fn sign(
        identity: &SigningIdentity,
        created_at: u64,
        payload: T,
    ) -> Result<Self, ProtoError> {
        let author = identity.channel_id();
        let signing_input = build_signing_input(PROTOCOL_VERSION, &author, created_at, &payload)?;
        let signature = identity.sign_raw(&signing_input);
        Ok(Self {
            version: PROTOCOL_VERSION,
            author,
            created_at,
            payload,
            signature,
        })
    }

    /// Strictly verify protocol version and Ed25519 signature over canonical bytes.
    pub fn verify(&self) -> Result<(), ProtoError> {
        if self.version != PROTOCOL_VERSION {
            return Err(ProtoError::UnsupportedVersion(self.version));
        }
        let signing_input =
            build_signing_input(self.version, &self.author, self.created_at, &self.payload)?;
        verify_raw(&self.author, &signing_input, &self.signature)
    }

    /// Compute the deterministic BLAKE3 digest of this entire signed envelope.
    pub fn content_hash(&self) -> Result<BlobHash, ProtoError> {
        let bytes = canonical_cbor_bytes(self)?;
        Ok(BlobHash::of_bytes(&bytes))
    }
}

/// Builds the domain-separated message passed to Ed25519 sign/verify.
fn build_signing_input<T: SignablePayload>(
    version: u16,
    author: &ChannelId,
    created_at: u64,
    payload: &T,
) -> Result<Vec<u8>, ProtoError> {
    let body = SigningBody {
        version,
        author,
        created_at,
        payload,
    };
    let cbor = canonical_cbor_bytes(&body)?;
    let prefix = b"localpeer/v1/";
    let tag = T::TYPE_TAG.as_bytes();
    let mut out = Vec::with_capacity(prefix.len() + tag.len() + 1 + cbor.len());
    out.extend_from_slice(prefix);
    out.extend_from_slice(tag);
    // Null terminator prevents prefix ambiguity if one type tag is a prefix of another.
    out.push(0u8);
    out.extend_from_slice(&cbor);
    Ok(out)
}

/// Serializes any `Serialize` value into RFC 8949 §4.2 deterministic CBOR bytes.
///
/// Tricky logic:
/// Converts through `ciborium::Value` and recursively sorts every `Value::Map` by the
/// canonical CBOR encoding of its keys (shorter encoded byte length first, then bytewise
/// lexicographic order per RFC 8949 §4.2.1). This guarantees identical bytes regardless
/// of Rust field ordering or `HashMap` iteration randomness.
pub fn canonical_cbor_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>, ProtoError> {
    let mut cbor_val = Value::serialized(value).map_err(|e| ProtoError::CborCodec(e.to_string()))?;
    canonicalize_value(&mut cbor_val)?;
    let mut buf = Vec::new();
    ciborium::into_writer(&cbor_val, &mut buf).map_err(|e| ProtoError::CborCodec(e.to_string()))?;
    Ok(buf)
}

/// Recursively canonicalizes nested CBOR arrays, tags, and map key order.
fn canonicalize_value(val: &mut Value) -> Result<(), ProtoError> {
    match val {
        Value::Array(items) => {
            for item in items {
                canonicalize_value(item)?;
            }
        }
        Value::Tag(_, inner) => {
            canonicalize_value(inner)?;
        }
        Value::Map(entries) => {
            let mut keyed: Vec<(Vec<u8>, Value, Value)> = Vec::with_capacity(entries.len());
            for (mut k, mut v) in std::mem::take(entries) {
                canonicalize_value(&mut k)?;
                canonicalize_value(&mut v)?;
                let mut key_bytes = Vec::new();
                ciborium::into_writer(&k, &mut key_bytes)
                    .map_err(|e| ProtoError::CborCodec(e.to_string()))?;
                keyed.push((key_bytes, k, v));
            }
            // RFC 8949 §4.2.1 length-first canonical sorting of CBOR map keys.
            keyed.sort_by(|(a, _, _), (b, _, _)| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
            *entries = keyed.into_iter().map(|(_, k, v)| (k, v)).collect();
        }
        _ => {}
    }
    Ok(())
}
