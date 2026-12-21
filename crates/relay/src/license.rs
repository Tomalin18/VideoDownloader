//! Pro licenses: signed by the connection service, checked when a host connects.
//!
//! A license is `VDL1.<payload>.<signature>` (base64url). The payload carries
//! the plan, monthly relay quota and expiry; Ed25519 keeps it tamper-proof so
//! the relay needs no lookup for each connection. Renewals issue a new token.

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};

const PREFIX: &str = "VDL1";
/// Default monthly relay traffic for Pro.
pub const PRO_QUOTA_GB: u64 = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct License {
    /// Stable account id (survives renewals and new computers).
    pub id: String,
    pub plan: String,
    /// Monthly relay traffic in GB.
    pub quota_gb: u64,
    /// Unix seconds.
    pub expires: i64,
}

pub struct Signer {
    pair: Ed25519KeyPair,
}

impl Signer {
    /// From a base64 PKCS#8 private key (`video-relay license keygen`).
    pub fn from_base64(key: &str) -> Option<Self> {
        let der = base64::engine::general_purpose::STANDARD.decode(key.trim()).ok()?;
        Ed25519KeyPair::from_pkcs8(&der).ok().map(|pair| Self { pair })
    }

    pub fn generate() -> (String, Self) {
        let der = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).expect("system random");
        let encoded = base64::engine::general_purpose::STANDARD.encode(der.as_ref());
        let signer = Self::from_base64(&encoded).expect("fresh key");
        (encoded, signer)
    }

    pub fn public_key(&self) -> Vec<u8> {
        self.pair.public_key().as_ref().to_vec()
    }

    pub fn sign(&self, license: &License) -> String {
        let payload = B64.encode(serde_json::to_vec(license).unwrap_or_default());
        let signed = format!("{PREFIX}.{payload}");
        let signature = B64.encode(self.pair.sign(signed.as_bytes()).as_ref());
        format!("{signed}.{signature}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    Malformed,
    Signature,
    Expired,
}

impl Invalid {
    pub fn code(self) -> &'static str {
        match self {
            Self::Malformed | Self::Signature => "license_invalid",
            Self::Expired => "license_expired",
        }
    }
}

/// Reads a token without checking it (host side, for display).
pub fn peek(token: &str) -> Option<License> {
    let mut parts = token.trim().split('.');
    if parts.next()? != PREFIX {
        return None;
    }
    serde_json::from_slice(&B64.decode(parts.next()?).ok()?).ok()
}

pub fn verify(public_key: &[u8], token: &str, now: i64) -> Result<License, Invalid> {
    let token = token.trim();
    let (signed, signature) = token.rsplit_once('.').ok_or(Invalid::Malformed)?;
    let signature = B64.decode(signature).map_err(|_| Invalid::Malformed)?;
    UnparsedPublicKey::new(&ED25519, public_key).verify(signed.as_bytes(), &signature)
        .map_err(|_| Invalid::Signature)?;
    let license = peek(token).ok_or(Invalid::Malformed)?;
    if license.expires <= now {
        return Err(Invalid::Expired);
    }
    Ok(license)
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_verify_tamper_expire() {
        let (_, signer) = Signer::generate();
        let license = License { id: "acct".into(), plan: "pro".into(), quota_gb: 200, expires: 2_000 };
        let token = signer.sign(&license);
        assert_eq!(verify(&signer.public_key(), &token, 1_000), Ok(license.clone()));
        assert_eq!(verify(&signer.public_key(), &token, 2_000), Err(Invalid::Expired));
        let forged = Signer::generate().1.sign(&License { quota_gb: 9_999, ..license.clone() });
        assert_eq!(verify(&signer.public_key(), &forged, 1_000), Err(Invalid::Signature));
        let (head, sig) = token.rsplit_once('.').unwrap();
        let swapped = format!("{}.{sig}", head.replacen(&head[5..], &B64.encode(br#"{"id":"acct","plan":"pro","quota_gb":9999,"expires":2000}"#), 1));
        assert_eq!(verify(&signer.public_key(), &swapped, 1_000), Err(Invalid::Signature));
        assert_eq!(peek(&token), Some(license));
    }
}
