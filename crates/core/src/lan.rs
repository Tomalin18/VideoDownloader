//! LAN-first direct access (PR-2c): a host-local, self-signed TLS identity for
//! serving the library directly on the home network, plus the rule for which
//! interfaces are safe to bind.
//!
//! The certificate is *specific to LAN access* and unrelated to any release or
//! signing key; its private key is generated on the host and never leaves it
//! (never logged, never committed). A phone pins the certificate's fingerprint,
//! which it learns over the already-trusted pairing channel, so LAN TLS is
//! trusted without a public CA. Pinning is layered on top of the device-token
//! authentication the engine already enforces — it does not replace it.

use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// A freshly generated LAN identity: PEM certificate and key, and the
/// certificate fingerprint a phone pins.
pub struct Identity {
    pub cert_pem: String,
    pub key_pem: String,
    pub fingerprint: String,
}

/// SHA-256 of a DER certificate as lowercase hex (no separators) — the exact
/// value a phone pins. Stable for a given certificate.
pub fn fingerprint(cert_der: &[u8]) -> String {
    hex::encode(Sha256::digest(cert_der))
}

/// Generates a self-signed leaf certificate whose subject-alternative-names
/// cover the given LAN addresses and a stable `.local` name, for direct HTTPS on
/// the home network. The key is fresh and host-only.
pub fn generate(addresses: &[IpAddr], local_name: &str) -> Result<Identity, String> {
    let mut sans: Vec<String> = addresses.iter().map(|ip| ip.to_string()).collect();
    if !local_name.is_empty() {
        sans.push(local_name.to_string());
    }
    let params = rcgen::CertificateParams::new(sans).map_err(|e| e.to_string())?;
    let key = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
    let cert = params.self_signed(&key).map_err(|e| e.to_string())?;
    let fingerprint = fingerprint(cert.der());
    Ok(Identity { cert_pem: cert.pem(), key_pem: key.serialize_pem(), fingerprint })
}

fn private_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_loopback()
        || ip.is_private() // 10/8, 172.16/12, 192.168/16
        || ip.is_link_local() // 169.254/16
        || (a == 100 && (64..128).contains(&b)) // 100.64/10 CGNAT / tailnet
}

fn private_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    ip.is_loopback()
        || (s[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
        || (s[0] & 0xffc0) == 0xfe80 // fe80::/10 link local
}

/// Whether an address belongs to a private / local network. The LAN listener
/// binds only such addresses, so it is never reachable from the public internet
/// (design point e).
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => private_v4(v4),
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(private_v4).unwrap_or_else(|| private_v6(v6)),
    }
}

/// Private interface addresses to bind the LAN listener to. Public interfaces
/// are excluded, so enabling LAN access never opens a public port.
pub fn private_interfaces() -> Vec<IpAddr> {
    if_addrs::get_if_addrs()
        .map(|ifs| ifs.into_iter().map(|i| i.ip()).filter(|ip| is_private(*ip)).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_is_stable_sha256_hex() {
        assert_eq!(fingerprint(b""), format!("{:x}", Sha256::digest(b"")));
        assert_eq!(fingerprint(b"abc").len(), 64);
        assert_ne!(fingerprint(b"abc"), fingerprint(b"abd"));
    }

    #[test]
    fn only_private_addresses_are_bindable() {
        for p in ["10.0.0.4", "192.168.1.9", "172.16.3.3", "169.254.1.1", "100.100.5.5", "127.0.0.1",
                  "fd00::1", "fe80::1", "::1"] {
            assert!(is_private(p.parse().unwrap()), "{p} should be private");
        }
        for pub_ in ["8.8.8.8", "93.184.216.34", "1.1.1.1", "2606:4700::1111"] {
            assert!(!is_private(pub_.parse().unwrap()), "{pub_} should be public");
        }
        // IPv4-mapped public address is still public; mapped private is private.
        assert!(!is_private("::ffff:8.8.8.8".parse().unwrap()));
        assert!(is_private("::ffff:192.168.0.1".parse().unwrap()));
    }

    #[test]
    fn generated_cert_has_a_fingerprint_and_pem() {
        let id = generate(&["192.168.1.50".parse().unwrap()], "reelden-abc.local").unwrap();
        assert_eq!(id.fingerprint.len(), 64);
        assert!(id.cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(id.key_pem.contains("PRIVATE KEY"));
        // A second generation yields a different key and therefore a different
        // fingerprint (so a reissue is detectable as a pin mismatch).
        let other = generate(&["192.168.1.50".parse().unwrap()], "reelden-abc.local").unwrap();
        assert_ne!(id.fingerprint, other.fingerprint);
    }
}
