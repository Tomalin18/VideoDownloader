//! Web Push notifications ("download finished") for browsers and home-screen
//! web apps, with no account or third-party service: VAPID (RFC 8292) identifies
//! this host, payloads are encrypted for each device (RFC 8291, aes128gcm).
//! Delivery uses the system `curl`, like tool downloads.

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use ring::{aead, agreement, hkdf};
use std::path::Path;
use std::process::{Command, Stdio};

/// Push services operated by browser vendors; nothing else is contacted.
const PUSH_HOSTS: &[&str] = &[
    ".push.apple.com", "fcm.googleapis.com", "updates.push.services.mozilla.com",
    "push.services.mozilla.com", ".notify.windows.com",
];

pub struct Vapid {
    pair: EcdsaKeyPair,
}

impl Vapid {
    /// Loads `<state>/vapid.key` or creates it (kept private, 0600).
    pub fn open(state: &Path) -> Option<Self> {
        let path = state.join("vapid.key");
        let rng = SystemRandom::new();
        let der = match std::fs::read(&path) {
            Ok(der) => der,
            Err(_) => {
                let der = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).ok()?.as_ref().to_vec();
                std::fs::write(&path, &der).ok()?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
                }
                der
            }
        };
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &rng).ok().map(|pair| Self { pair })
    }

    /// Application server key for `pushManager.subscribe` (base64url, uncompressed point).
    pub fn public_key(&self) -> String {
        B64.encode(self.pair.public_key().as_ref())
    }

    fn authorization(&self, endpoint: &str, subject: &str, now: i64) -> Option<String> {
        let url = url::Url::parse(endpoint).ok()?;
        let audience = format!("{}://{}", url.scheme(), url.host_str()?);
        let header = B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = B64.encode(serde_json::json!({ "aud": audience, "exp": now + 12 * 3600, "sub": subject }).to_string());
        let signed = format!("{header}.{claims}");
        let signature = self.pair.sign(&SystemRandom::new(), signed.as_bytes()).ok()?;
        Some(format!("vapid t={signed}.{}, k={}", B64.encode(signature.as_ref()), self.public_key()))
    }
}

/// Only HTTPS endpoints at known push services are accepted.
pub fn valid_endpoint(endpoint: &str) -> bool {
    let Ok(url) = url::Url::parse(endpoint) else { return false };
    let host = url.host_str().unwrap_or("");
    url.scheme() == "https" && url.port().is_none()
        && PUSH_HOSTS.iter().any(|allowed| if allowed.starts_with('.') { host.ends_with(allowed) } else { host == *allowed })
}

struct Len(usize);

impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn expand(prk: &hkdf::Prk, info: &[&[u8]], length: usize) -> Option<Vec<u8>> {
    let mut out = vec![0; length];
    prk.expand(info, Len(length)).ok()?.fill(&mut out).ok()?;
    Some(out)
}

/// Encrypts one message for a subscription (RFC 8291, single aes128gcm record).
pub fn encrypt(p256dh: &[u8], auth: &[u8], payload: &[u8]) -> Option<Vec<u8>> {
    let rng = SystemRandom::new();
    let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).ok()?;
    let local = private.compute_public_key().ok()?.as_ref().to_vec();
    let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, p256dh);
    let shared = agreement::agree_ephemeral(private, &peer, |secret| secret.to_vec()).ok()?;

    let prk_key = hkdf::Salt::new(hkdf::HKDF_SHA256, auth).extract(&shared);
    let ikm = expand(&prk_key, &[b"WebPush: info\0", p256dh, &local], 32)?;
    let mut salt = [0u8; 16];
    rng.fill(&mut salt).ok()?;
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &salt).extract(&ikm);
    let cek = expand(&prk, &[b"Content-Encoding: aes128gcm\0"], 16)?;
    let nonce = expand(&prk, &[b"Content-Encoding: nonce\0"], 12)?;

    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &cek).ok()?);
    let mut record = payload.to_vec();
    record.push(2); // last-record delimiter
    key.seal_in_place_append_tag(aead::Nonce::try_assume_unique_for_key(&nonce).ok()?, aead::Aad::empty(), &mut record).ok()?;

    let mut body = Vec::with_capacity(86 + record.len());
    body.extend_from_slice(&salt);
    body.extend_from_slice(&4096u32.to_be_bytes());
    body.push(local.len() as u8);
    body.extend_from_slice(&local);
    body.extend_from_slice(&record);
    Some(body)
}

/// Result of one delivery attempt.
pub enum Sent {
    Delivered,
    /// The browser dropped the subscription (404/410): forget it.
    Gone,
    Failed,
}

pub fn send(vapid: &Vapid, subject: &str, endpoint: &str, p256dh: &str, auth: &str, payload: &[u8], now: i64) -> Sent {
    if !valid_endpoint(endpoint) {
        return Sent::Gone;
    }
    let (Ok(p256dh), Ok(auth)) = (B64.decode(p256dh.trim_end_matches('=')), B64.decode(auth.trim_end_matches('='))) else {
        return Sent::Gone;
    };
    let (Some(body), Some(authorization)) = (encrypt(&p256dh, &auth, payload), vapid.authorization(endpoint, subject, now)) else {
        return Sent::Failed;
    };
    let child = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" })
        .args(["--silent", "--proto", "=https", "--max-time", "20", "--output", if cfg!(windows) { "NUL" } else { "/dev/null" }, "--write-out", "%{http_code}",
            "--request", "POST", "--data-binary", "@-",
            "--header", "TTL: 86400", "--header", "Urgency: normal",
            "--header", "Content-Encoding: aes128gcm", "--header", "Content-Type: application/octet-stream"])
        .arg("--header").arg(format!("Authorization: {authorization}"))
        .arg(endpoint)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return Sent::Failed };
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(&body);
    }
    let Ok(output) = child.wait_with_output() else { return Sent::Failed };
    match String::from_utf8_lossy(&output.stdout).trim() {
        code if code.starts_with('2') => Sent::Delivered,
        "404" | "410" => Sent::Gone,
        _ => Sent::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_FIXED};

    /// Decrypts like a browser would, to check the encryption end to end.
    fn decrypt(private: agreement::EphemeralPrivateKey, ua_public: &[u8], auth: &[u8], body: &[u8]) -> Vec<u8> {
        let (salt, rest) = body.split_at(16);
        let id_len = rest[4] as usize;
        let (sender, record) = rest[5..].split_at(id_len);
        let shared = agreement::agree_ephemeral(private, &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, sender),
            |s| s.to_vec()).unwrap();
        let prk_key = hkdf::Salt::new(hkdf::HKDF_SHA256, auth).extract(&shared);
        let ikm = expand(&prk_key, &[b"WebPush: info\0", ua_public, sender], 32).unwrap();
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(&ikm);
        let cek = expand(&prk, &[b"Content-Encoding: aes128gcm\0"], 16).unwrap();
        let nonce = expand(&prk, &[b"Content-Encoding: nonce\0"], 12).unwrap();
        let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &cek).unwrap());
        let mut data = record.to_vec();
        let plain = key.open_in_place(aead::Nonce::try_assume_unique_for_key(&nonce).unwrap(), aead::Aad::empty(), &mut data).unwrap();
        assert_eq!(plain.last(), Some(&2));
        plain[..plain.len() - 1].to_vec()
    }

    #[test]
    fn encrypts_for_subscription_and_signs_vapid() {
        let rng = SystemRandom::new();
        let browser = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let browser_public = browser.compute_public_key().unwrap().as_ref().to_vec();
        let auth = [7u8; 16];
        let body = encrypt(&browser_public, &auth, br#"{"title":"done"}"#).unwrap();
        assert_eq!(decrypt(browser, &browser_public, &auth, &body), br#"{"title":"done"}"#);

        let dir = std::env::temp_dir().join(format!("vapid-{}", video_core::devices::token(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let vapid = Vapid::open(&dir).unwrap();
        assert_eq!(Vapid::open(&dir).unwrap().public_key(), vapid.public_key());
        let header = vapid.authorization("https://web.push.apple.com/abc", "https://host.example", 1_000).unwrap();
        let token = header.strip_prefix("vapid t=").unwrap().split(',').next().unwrap();
        let (signed, signature) = token.rsplit_once('.').unwrap();
        let key = B64.decode(vapid.public_key()).unwrap();
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key).verify(signed.as_bytes(), &B64.decode(signature).unwrap()).unwrap();
        let claims: serde_json::Value = serde_json::from_slice(&B64.decode(signed.split('.').nth(1).unwrap()).unwrap()).unwrap();
        assert_eq!(claims["aud"], "https://web.push.apple.com");
        let _ = std::fs::remove_dir_all(dir);

        assert!(valid_endpoint("https://web.push.apple.com/x") && valid_endpoint("https://fcm.googleapis.com/fcm/send/x"));
        assert!(!valid_endpoint("http://fcm.googleapis.com/x") && !valid_endpoint("https://127.0.0.1/x")
            && !valid_endpoint("https://evilpush.apple.com.example/x") && !valid_endpoint("https://fcm.googleapis.com:8443/x"));
    }
}
