// How the phone is reaching the current host, for showing the connection and
// dropping to the 720p copy on the slow paths.
//
// The host reports how a request arrived (GET /api/connection → {"via": ...}),
// but it can't see whether a tailnet request is a direct link or a relayed one
// for this flow, so the phone decides that from the round-trip time it measures.
// All the decision logic here is pure so it is unit-testable without a network.

import Foundation

/// The connection quality bucket shown to the user and used to pick playback
/// quality. Deliberately plain: no product or platform names appear anywhere.
enum ConnectionKind: Equatable {
    /// Same network as the computer — fastest.
    case lan
    /// A remote link that is fast enough (direct, not through a middle server).
    case direct
    /// A slower path through a middle server; default to the 720p copy.
    case relayed
    /// Not measured yet, or an older host without the endpoint — show nothing.
    case unknown

    /// Round-trip time (ms) above which a remote link is treated as relayed
    /// rather than direct. A heuristic: direct tailnet links are typically well
    /// under this, while a relayed hop adds enough latency to cross it. Tunable.
    static let slowRttMs = 100.0

    /// Maps the host's `via` and the measured round-trip time to a bucket.
    /// `relay` is always slow; a remote/tailnet link is slow only when its RTT is
    /// high (the direct-vs-relayed signal the host can't give us); `lan` is always
    /// fast; anything unrecognised stays `unknown` (no downgrade).
    static func classify(via: String, rttMs: Double) -> ConnectionKind {
        switch via {
        case "lan": return .lan
        case "relay": return .relayed
        case "tailscale", "direct": return rttMs > slowRttMs ? .relayed : .direct
        default: return .unknown
        }
    }

    /// Slow enough that playback should default to the smaller 720p copy.
    var isSlow: Bool { self == .relayed }

    /// Localised one-line label, or nil when there is nothing worth showing.
    var displayKey: String? {
        switch self {
        case .lan: return "connection.kind.lan"
        case .direct: return "connection.kind.direct"
        case .relayed: return "connection.kind.relayed"
        case .unknown: return nil
        }
    }
}

/// Playback-quality decision, kept pure so the "when to use the 720p copy" rule
/// is unit-testable. The 720p copy is used on cellular (when that setting is on)
/// or on a slow connection (when auto-downgrade is on); the user turns either
/// off in Settings to always stream the original.
enum PlaybackPolicy {
    static func shouldUseCompact(cellular: Bool, compactOnCellular: Bool,
                                 connectionSlow: Bool, autoOnSlow: Bool) -> Bool {
        (cellular && compactOnCellular) || (connectionSlow && autoOnSlow)
    }
}

extension API {
    /// Asks the host how this phone reached it and times the request for the
    /// round-trip estimate. Returns nil for the demo host, an older host without
    /// the endpoint, or any failure — the caller then leaves the kind `unknown`.
    func connectionProbe() async -> (via: String, rttMs: Double)? {
        if host.isDemo { return ("lan", 0) }
        let start = Date()
        guard let data = try? await send(request("/api/connection", timeout: 8)) else { return nil }
        let rttMs = Date().timeIntervalSince(start) * 1000
        guard let via = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["via"] as? String else {
            return nil
        }
        return (via, rttMs)
    }
}
