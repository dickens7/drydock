use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::rngs::OsRng;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::error::ManifestError;
use crate::{MAX_MANIFEST_BYTES, MAX_SIGNATURE_BYTES};

/// Ed25519 signing/verifying keypair encoded as Base64 for tooling and release automation.
#[derive(Debug, Clone)]
pub struct SignedKeypair {
    pub public_key_base64: String,
    pub secret_key_base64: String,
    pub public_key_bytes: [u8; 32],
}

impl SignedKeypair {
    pub fn generate() -> Self {
        let signing = SigningKey::generate(&mut OsRng);
        let verifying = signing.verifying_key();
        Self {
            public_key_base64: STANDARD.encode(verifying.to_bytes()),
            secret_key_base64: STANDARD.encode(signing.to_bytes()),
            public_key_bytes: verifying.to_bytes(),
        }
    }
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(sha256_bytes(data))
}

fn decode_verifying_key(public_key_bytes: &[u8; 32]) -> Result<VerifyingKey, ManifestError> {
    VerifyingKey::from_bytes(public_key_bytes)
        .map_err(|e| ManifestError::InvalidSignatureFormat(e.to_string()))
}

fn decode_signing_key_base64(secret_key_b64: &str) -> Result<SigningKey, ManifestError> {
    let raw = STANDARD
        .decode(secret_key_b64.trim())
        .map_err(|e| ManifestError::InvalidSignatureFormat(e.to_string()))?;
    let bytes: [u8; 32] = raw
        .try_into()
        .map_err(|_| ManifestError::InvalidSignatureFormat("secret key must be 32 bytes".into()))?;
    Ok(SigningKey::from_bytes(&bytes))
}

fn decode_signature_base64(sig_b64: &str) -> Result<Signature, ManifestError> {
    let trimmed = sig_b64.trim();
    if trimmed.len() > MAX_SIGNATURE_BYTES {
        return Err(ManifestError::InvalidSignatureFormat(
            "signature exceeds maximum length".into(),
        ));
    }
    let raw = STANDARD
        .decode(trimmed)
        .map_err(|e| ManifestError::InvalidSignatureFormat(e.to_string()))?;
    let bytes: [u8; 64] = raw
        .try_into()
        .map_err(|_| ManifestError::InvalidSignatureFormat("signature must be 64 bytes".into()))?;
    Ok(Signature::from_bytes(&bytes))
}

pub fn sign_bytes_base64(secret_key_b64: &str, payload: &[u8]) -> Result<String, ManifestError> {
    let signing = decode_signing_key_base64(secret_key_b64)?;
    let sig = signing.sign(payload);
    Ok(STANDARD.encode(sig.to_bytes()))
}

pub fn sign_sha256_hex_base64(secret_key_b64: &str, sha256_hex_str: &str) -> Result<String, ManifestError> {
    let digest = hex::decode(sha256_hex_str.trim())
        .map_err(|_| ManifestError::InvalidSha256(sha256_hex_str.to_owned()))?;
    if digest.len() != 32 {
        return Err(ManifestError::InvalidSha256(sha256_hex_str.to_owned()));
    }
    sign_bytes_base64(secret_key_b64, &digest)
}

/// Verifies a detached Base64 Ed25519 signature over raw payload bytes.
pub fn verify_bytes_signature(
    public_key_bytes: &[u8; 32],
    payload: &[u8],
    sig_b64: &str,
) -> Result<(), ManifestError> {
    let key = decode_verifying_key(public_key_bytes)?;
    let sig = decode_signature_base64(sig_b64)?;
    key.verify(payload, &sig)
        .map_err(|_| ManifestError::SignatureMismatch)
}

/// Verifies a Base64 Ed25519 signature over the raw 32 bytes of a SHA-256 hex digest.
pub fn verify_sha256_signature(
    public_key_bytes: &[u8; 32],
    sha256_hex_str: &str,
    sig_b64: &str,
) -> Result<(), ManifestError> {
    let digest = hex::decode(sha256_hex_str.trim())
        .map_err(|_| ManifestError::InvalidSha256(sha256_hex_str.to_owned()))?;
    if digest.len() != 32 {
        return Err(ManifestError::InvalidSha256(sha256_hex_str.to_owned()));
    }
    verify_bytes_signature(public_key_bytes, &digest, sig_b64)
}

/// Enforces size cap and Ed25519 signature verification BEFORE JSON deserialization.
pub fn verify_and_parse_json<T: DeserializeOwned>(
    payload: &[u8],
    sig_b64: &str,
    public_key_bytes: &[u8; 32],
) -> Result<T, ManifestError> {
    if payload.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::TooLarge {
            actual: payload.len(),
            max: MAX_MANIFEST_BYTES,
        });
    }
    verify_bytes_signature(public_key_bytes, payload, sig_b64)?;
    Ok(serde_json::from_slice(payload)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_before_parse_roundtrip_and_tamper_detection() {
        let kp = SignedKeypair::generate();
        let payload = br#"{"hello":"drydock"}"#;
        let sig = sign_bytes_base64(&kp.secret_key_base64, payload).unwrap();

        let parsed: serde_json::Value = verify_and_parse_json(payload, &sig, &kp.public_key_bytes).unwrap();
        assert_eq!(parsed["hello"], "drydock");

        let tampered = br#"{"hello":"evil"}"#;
        let err =
            verify_and_parse_json::<serde_json::Value>(tampered, &sig, &kp.public_key_bytes).unwrap_err();
        assert!(matches!(err, ManifestError::SignatureMismatch));
    }

    #[test]
    fn verify_sha256_signature_roundtrip() {
        let kp = SignedKeypair::generate();
        let hash = sha256_hex(b"binary-content");
        let sig = sign_sha256_hex_base64(&kp.secret_key_base64, &hash).unwrap();
        assert!(verify_sha256_signature(&kp.public_key_bytes, &hash, &sig).is_ok());
        assert!(verify_sha256_signature(&kp.public_key_bytes, &sha256_hex(b"other"), &sig).is_err());
    }
}
