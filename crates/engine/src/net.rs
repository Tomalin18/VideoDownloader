//! Address checks: allowed peers, Host names and safe download URLs.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use url::Url;

#[derive(Debug, Clone, Copy)]
pub struct Network {
    address: IpAddr,
    prefix: u8,
}

impl Network {
    /// Parses `10.0.0.0/8`, `100.64.0.0/10`, `::1` or a single address.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address.parse().ok()?, Some(prefix.parse().ok()?)),
            None => (text.parse().ok()?, None),
        };
        let max = if matches!(address, IpAddr::V4(_)) { 32 } else { 128 };
        let prefix = prefix.unwrap_or(max);
        (prefix <= max).then_some(Self { address, prefix })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
            other => other,
        };
        match (self.address, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = if self.prefix == 0 { 0 } else { u32::MAX << (32 - self.prefix) };
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = if self.prefix == 0 { 0 } else { u128::MAX << (128 - self.prefix) };
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

/// Host name without port; brackets removed from IPv6 literals.
pub fn host_name(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("");
    }
    authority.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(authority, |(host, _)| host)
}

/// Accepts plain public web pages only: http(s), default ports, no credentials,
/// a dotted host name that is not a local-network name.
pub fn parse_url(text: &str) -> Result<Url, ()> {
    if text.chars().count() > 2048 || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(());
    }
    let url = Url::parse(text).map_err(|_| ())?;
    let host = url.host_str().ok_or(())?.to_lowercase();
    let valid = matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.port(), None | Some(80) | Some(443))
        && host.contains('.')
        && !host.ends_with(".local")
        && !host.ends_with(".home.arpa");
    if valid { Ok(url) } else { Err(()) }
}

/// The page title shown until the download finishes: last path segment or host.
pub fn provisional_title(url: &Url) -> String {
    let segment = url.path().trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let decoded = percent_encoding::percent_decode_str(segment).decode_utf8_lossy().to_string();
    let title = if decoded.is_empty() { url.host_str().unwrap_or("").to_string() } else { decoded };
    title.chars().take(140).collect()
}

fn global_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (18..20).contains(&b)))
}

fn global_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return global_v4(v4);
    }
    let segments = ip.segments();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || (segments[0] & 0xfe00) == 0xfc00 // unique local
        || (segments[0] & 0xffc0) == 0xfe80 // link local
        || (segments[0] == 0x2001 && segments[1] == 0x0db8) // documentation
        || (segments[0] == 0x0064 && segments[1] == 0xff9b) // NAT64
        || (segments[0] == 0x0100 && segments[1..4] == [0, 0, 0]) // discard
        || (segments[0] == 0x2001 && segments[1] < 0x0200) // IETF protocol assignments
        || segments[0] == 0x2002) // 6to4 embeds IPv4 that may be private
}

pub fn is_global(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => global_v4(v4),
        IpAddr::V6(v6) => global_v6(v6),
    }
}

/// Re-validates a URL discovered *after* the initial check — the browser
/// detector's media URL, or any address the engine is about to hand back to
/// yt-dlp. It must be an acceptable public web URL ([`parse_url`]) **and** every
/// address it resolves to must be public ([`public_host`]). Returns the parsed
/// URL only when both hold, so a detector that is steered toward loopback,
/// link-local/metadata, private or CGNAT space cannot cause an internal fetch.
///
/// This does not close yt-dlp's *own* redirect following (yt-dlp resolves and
/// follows redirects internally, out of the engine's reach); that, and the
/// DNS-rebinding window between this check and the fetch, need a filtering
/// egress proxy and are tracked separately.
pub fn safe_media_url(text: &str) -> Option<Url> {
    let url = parse_url(text).ok()?;
    public_host(&url).then_some(url)
}

/// Every resolved address must be public, so downloads cannot reach the home network.
pub fn public_host(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = url.port_or_known_default().unwrap_or(443);
    match (host, port).to_socket_addrs() {
        Ok(addresses) => {
            let addresses: Vec<_> = addresses.collect();
            !addresses.is_empty() && addresses.iter().all(|a| is_global(a.ip()))
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn networks_and_hosts() {
        let tailnet = Network::parse("100.64.0.0/10").unwrap();
        assert!(tailnet.contains("100.100.1.2".parse().unwrap()));
        assert!(!tailnet.contains("100.128.0.1".parse().unwrap()));
        assert!(Network::parse("127.0.0.1").unwrap().contains("::ffff:127.0.0.1".parse().unwrap()));
        assert_eq!(host_name("h.ts.net:8443"), "h.ts.net");
        assert_eq!(host_name("[::1]:80"), "::1");
    }

    #[test]
    fn urls_and_addresses() {
        assert!(parse_url("https://www.example.com/v/%E5%BD%B1%E7%89%87").is_ok());
        for bad in ["ftp://example.com/x", "https://user:pw@example.com/", "https://example.com:8080/",
                    "https://intranet/", "https://nas.local/", "https://example.com/a b"] {
            assert!(parse_url(bad).is_err(), "{bad}");
        }
        let url = parse_url("https://www.example.com/v/%E5%BD%B1%E7%89%87/").unwrap();
        assert_eq!(provisional_title(&url), "影片");
        assert!(!is_global("192.168.1.2".parse().unwrap()));
        assert!(!is_global("100.100.1.1".parse().unwrap()));
        assert!(!is_global("fd00::1".parse().unwrap()));
        assert!(is_global("93.184.216.34".parse().unwrap()));
    }

    /// SSRF re-check for a URL discovered after the first pass (the browser
    /// detector's media URL, a redirect target we get to re-inspect). Every
    /// internal destination must be refused; a plain public one must pass.
    /// All cases use IP literals, so the check resolves without any network.
    #[test]
    fn safe_media_url_refuses_internal_destinations() {
        // loopback, link-local + the cloud metadata address, private, CGNAT —
        // the exact hops a redirect or a steered detector would try to reach.
        let internal = [
            "http://127.0.0.1/x",
            "https://127.0.0.1/latest/meta-data/",
            "http://169.254.169.254/latest/meta-data/iam/security-credentials/",
            "http://169.254.169.254/",
            "http://10.0.0.1/x",
            "https://192.168.1.1/admin",
            "http://172.16.0.1/x",
            "http://100.64.0.1/x",
            "http://0.0.0.0/x",
        ];
        for url in internal {
            assert!(safe_media_url(url).is_none(), "internal destination must be refused: {url}");
        }
        // A public web URL passes the re-check unchanged.
        assert!(safe_media_url("https://93.184.216.34/video.m3u8").is_some());
        // The ordinary parse_url rules still apply after the first pass: no odd
        // ports, no credentials, no .local names.
        for bad in ["https://93.184.216.34:8080/x", "https://user:pw@93.184.216.34/x", "http://nas.local/x"] {
            assert!(safe_media_url(bad).is_none(), "{bad}");
        }
    }
}
