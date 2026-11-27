//! Fixed-size cryptographic byte newtypes with compact CBOR byte-string serialization.
//!
//! Why custom newtypes instead of bare `[u8; 32]` / `[u8; 64]` aliases:
//! 1. Prevents accidentally swapping a `ChannelId` for a `BlobHash` at compile time.
//! 2. `serde` does not derive `[u8; 64]` out of the box and encodes fixed arrays as
//!    verbose CBOR integer arrays unless serialized via `serialize_bytes`. Encoding
//!    these types as CBOR byte strings keeps wire payloads compact and canonical.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::ProtoError;

/// Encodes a byte slice as lowercase hexadecimal without external crate dependencies.
pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Decodes an exact-length hexadecimal string into a fixed-size array.
pub fn decode_hex_exact<const N: usize>(input: &str) -> Result<[u8; N], ProtoError> {
    let s = input.trim();
    if s.len() != N * 2 {
        return Err(ProtoError::InvalidHex(format!(
            "expected {} hex chars, got {}",
            N * 2,
            s.len()
        )));
    }
    let mut out = [0u8; N];
    let raw = s.as_bytes();
    for i in 0..N {
        let hi = hex_nibble(raw[i * 2])?;
        let lo = hex_nibble(raw[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, ProtoError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        other => Err(ProtoError::InvalidHex(format!(
            "unexpected byte 0x{other:02x}"
        ))),
    }
}

/// Helper implementing compact byte-string `Serialize`/`Deserialize` for `[u8; N]` newtypes.
macro_rules! impl_fixed_bytes_newtype {
    ($name:ident, $len:expr) => {
        impl $name {
            /// Construct from raw fixed-size bytes.
            pub const fn from_bytes(bytes: [u8; $len]) -> Self {
                Self(bytes)
            }

            /// Borrow the underlying byte array.
            pub const fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }

            /// Encode as lowercase hexadecimal string.
            pub fn to_hex(&self) -> String {
                encode_hex(&self.0)
            }

            /// Decode from lowercase or uppercase hexadecimal string.
            pub fn from_hex(s: &str) -> Result<Self, ProtoError> {
                Ok(Self(decode_hex_exact::<$len>(s)?))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.to_hex())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                // Serialize as a CBOR byte string (major type 2) rather than a sequence of ints.
                serializer.serialize_bytes(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct FixedVisitor;

                impl<'de> de::Visitor<'de> for FixedVisitor {
                    type Value = $name;

                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        write!(f, "a {}-byte buffer", $len)
                    }

                    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
                        let arr: [u8; $len] = v
                            .try_into()
                            .map_err(|_| E::invalid_length(v.len(), &self))?;
                        Ok($name(arr))
                    }

                    fn visit_seq<A: de::SeqAccess<'de>>(
                        self,
                        mut seq: A,
                    ) -> Result<Self::Value, A::Error> {
                        // Also accept JSON/sequence arrays when deserializing from human-readable formats.
                        let mut arr = [0u8; $len];
                        for (idx, slot) in arr.iter_mut().enumerate() {
                            *slot = seq
                                .next_element()?
                                .ok_or_else(|| de::Error::invalid_length(idx, &self))?;
                        }
                        if seq.next_element::<u8>()?.is_some() {
                            return Err(de::Error::invalid_length($len + 1, &self));
                        }
                        Ok($name(arr))
                    }
                }

                deserializer.deserialize_bytes(FixedVisitor)
            }
        }
    };
}

/// 32-byte Ed25519 verifying key permanently identifying a creator or viewer channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelId(pub [u8; 32]);

/// 32-byte BLAKE3 content hash corresponding to an `iroh-blobs` Merkle root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlobHash(pub [u8; 32]);

/// 16-byte perceptual fingerprint (audio/keyframe digest) used for anti-freebooter provenance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PerceptualHash(pub [u8; 16]);

/// 64-byte Ed25519 cryptographic signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SignatureBytes(pub [u8; 64]);

impl_fixed_bytes_newtype!(ChannelId, 32);
impl_fixed_bytes_newtype!(BlobHash, 32);
impl_fixed_bytes_newtype!(PerceptualHash, 16);
impl_fixed_bytes_newtype!(SignatureBytes, 64);

impl BlobHash {
    /// Compute the BLAKE3 content hash of an in-memory byte slice.
    pub fn of_bytes(data: &[u8]) -> Self {
        Self(*blake3::hash(data).as_bytes())
    }
}

impl PerceptualHash {
    /// Returns the bit-level Hamming distance (`0..=128`) between two 16-byte perceptual hashes.
    ///
    /// Why Hamming distance:
    /// Re-encoded freebooter video rips or recompressed avatar copies flip a handful of bits
    /// even when their exact BLAKE3 hashes diverge completely.
    pub fn hamming_distance(&self, other: &Self) -> u32 {
        self.0
            .iter()
            .zip(other.0.iter())
            .map(|(a, b)| (a ^ b).count_ones())
            .sum()
    }
}
