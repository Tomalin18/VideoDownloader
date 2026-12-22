// LAN-first direct access (PR-2c #49), phone side.
//
// When a paired host is reachable on the same home network, the app can talk to
// it directly over TLS instead of going out through the relay or Tailscale. The
// host serves a self-signed certificate; the app trusts it by pinning the
// certificate's SHA-256 fingerprint, which it learns over the already-trusted
// (remote) channel at GET /api/lan — so no re-pairing is needed (design point b),
// and pinning is layered on top of the device-token sign-in, never replacing it
// (design point a).
//
// This file holds only the pure trust and routing decisions plus a URLSession
// pinning delegate; wiring them into the API/streaming layer is done by the
// caller. Everything here is free of UI so it is unit-testable.

import CryptoKit
import Foundation
import Security

/// The host's LAN descriptor (crates/engine/src/lan.rs `descriptor`), fetched over
/// the authenticated remote channel at GET /api/lan.
struct LanDescriptor: Decodable, Equatable {
    /// Lowercase hex SHA-256 of the host's LAN certificate — the pinned value.
    let fingerprint: String
    /// Bonjour service type, `_reelden._tcp`.
    let service: String
    /// Stable `.local` name the certificate covers.
    let name: String
    /// Port the LAN HTTPS listener binds.
    let port: Int
    /// The host's current private addresses.
    let addresses: [String]
}

/// Pure LAN-first trust and routing decisions.
enum LanAccess {
    /// Lowercase hex SHA-256 of a certificate's DER bytes — the value the host
    /// publishes and the phone pins. Matches `video_core::lan::fingerprint`.
    static func fingerprint(ofCertificate der: Data) -> String {
        SHA256.hash(data: der).map { String(format: "%02x", $0) }.joined()
    }

    /// Whether a presented leaf certificate matches the pinned fingerprint.
    /// Case-insensitive; a blank pin never matches (fail closed).
    static func pinMatches(leafDER: Data, pinned: String) -> Bool {
        guard !pinned.isEmpty else { return false }
        return fingerprint(ofCertificate: leafDER).caseInsensitiveCompare(pinned) == .orderedSame
    }

    /// LAN base origins to try, most-specific first: the `.local` name, then each
    /// private address (IPv6 bracketed). Returns nothing when the descriptor has no
    /// usable port, so the caller stays on the remote route.
    static func candidates(_ descriptor: LanDescriptor) -> [String] {
        guard descriptor.port > 0 else { return [] }
        var origins: [String] = []
        if !descriptor.name.isEmpty {
            origins.append("https://\(descriptor.name):\(descriptor.port)")
        }
        for address in descriptor.addresses where !address.isEmpty {
            let authority = address.contains(":") ? "[\(address)]" : address // bracket IPv6
            origins.append("https://\(authority):\(descriptor.port)")
        }
        return origins
    }

    /// What to do after racing a LAN route against the remote one.
    enum Route: Equatable {
        /// Use this LAN origin (its certificate was pinned and matched).
        case lan(origin: String)
        /// Fall back to the host's remote origin.
        case remote
        /// The pin no longer matches (the host reissued its certificate): refresh
        /// the descriptor over the remote channel, then serve this request remotely.
        case refreshThenRemote
    }

    /// Chooses a route so the app is never left unreachable (design points c, d):
    /// - local-network permission denied → remote,
    /// - a LAN candidate connected and its pin matched → that LAN origin,
    /// - a LAN candidate connected but the pin did not match → refresh then remote,
    /// - no LAN candidate connected → remote.
    static func route(permitted: Bool, connectedOrigin: String?, pinMatched: Bool) -> Route {
        guard permitted, let origin = connectedOrigin else { return .remote }
        return pinMatched ? .lan(origin: origin) : .refreshThenRemote
    }
}

/// Pins the host's LAN certificate on a `URLSession`. Attach it only to the LAN
/// origin; the remote origin keeps the system's normal CA validation. The pin is
/// checked in addition to — never instead of — the device-token sign-in the
/// request still carries.
final class LanPinningDelegate: NSObject, URLSessionDelegate {
    private let pinned: String

    init(pinned: String) {
        self.pinned = pinned
    }

    func urlSession(
        _ session: URLSession,
        didReceive challenge: URLAuthenticationChallenge,
        completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void
    ) {
        guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust,
              let trust = challenge.protectionSpace.serverTrust,
              let chain = SecTrustCopyCertificateChain(trust) as? [SecCertificate],
              let leaf = chain.first
        else {
            completionHandler(.cancelAuthenticationChallenge, nil)
            return
        }
        let der = SecCertificateCopyData(leaf) as Data
        if LanAccess.pinMatches(leafDER: der, pinned: pinned) {
            completionHandler(.useCredential, URLCredential(trust: trust))
        } else {
            // A mismatch means the host reissued its certificate; refuse the LAN
            // connection so the caller falls back to remote and refreshes the pin.
            completionHandler(.cancelAuthenticationChallenge, nil)
        }
    }
}
