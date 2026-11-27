//! Ed25519 channel identity signing and strict signature verification.
//!
//! Why `SigningIdentity::from_seed` takes caller-supplied `[u8; 32]` entropy:
//! Keeping OS random-number generation out of `localpeer-proto` preserves strict
//! `wasm32-unknown-unknown` determinism and makes cryptographic tests 100% reproducible.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

use crate::{ChannelId, ProtoError, SignatureBytes};

/// Private signing identity bound to a permanent `ChannelId`.
///
/// Underlying `ed25519_dalek::SigningKey` automatically zeroizes secret key bytes on drop.
#[derive(Clone)]
pub struct SigningIdentity {
    signing_key: SigningKey,
}

impl SigningIdentity {
    /// Construct a signing identity from a 32-byte Ed25519 secret seed.
    ///
    /// Callers in `localpeerd` / `localpeer-app` MUST obtain this seed from a CSPRNG or
    /// BIP-39 recovery phrase stored in OS secure storage.
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self {
            signing_key: SigningKey::from_bytes(&seed),
        }
    }

    /// Export the 32-byte secret seed for encrypted storage or recovery phrase backup.
    pub fn to_seed_bytes(&self) -> [u8; 32] {
        self.signing_key.to_bytes()
    }

    /// Return the permanent 32-byte Ed25519 public key (`ChannelId`).
    pub fn channel_id(&self) -> ChannelId {
        ChannelId(self.signing_key.verifying_key().to_bytes())
    }

    /// Produce an Ed25519 signature over raw domain-separated bytes.
    pub fn sign_raw(&self, message: &[u8]) -> SignatureBytes {
        let sig = self.signing_key.sign(message);
        SignatureBytes(sig.to_bytes())
    }
}

/// Strictly verify an Ed25519 signature against `channel`.
///
/// Tricky security detail:
/// Uses `verify_strict` rather than `verify` to reject small-order public keys and
/// non-canonical/malleable signature encodings (`S >= L`).
pub fn verify_raw(
    channel: &ChannelId,
    message: &[u8],
    sig: &SignatureBytes,
) -> Result<(), ProtoError> {
    let verifying_key =
        VerifyingKey::from_bytes(channel.as_bytes()).map_err(|_| ProtoError::InvalidPublicKey)?;
    let signature = Signature::from_bytes(sig.as_bytes());
    verifying_key
        .verify_strict(message, &signature)
        .map_err(|_| ProtoError::InvalidSignature)
}
