// Paired hosts (the user's Macs) and their device sign-in.
//
// Stored in the App Group so the share extension can send to the same hosts.
// The layout of `hosts` ([{origin, token}]) is what the share extension reads.

import Foundation
import Observation

enum SharedStore {
    static let group = "group.app.reelden.mobile"
    static let cookie = "__Host-video-device"
    #if os(macOS)
    // The Mac app has no share extension, and a "group." suite would need an App Group.
    static var defaults: UserDefaults { .standard }
    #else
    static var defaults: UserDefaults { UserDefaults(suiteName: group) ?? .standard }
    #endif
}

struct Host: Codable, Hashable, Identifiable {
    /// `https://name.example.ts.net:8443`
    var origin: String
    /// Device sign-in (the value of the `__Host-video-device` cookie).
    var token: String
    var id: String { origin }
    var name: String { URL(string: origin)?.host?.components(separatedBy: ".").first ?? origin }
    var url: URL { URL(string: origin)! }
}

/// Whether a host was reachable the last time we talked to it. Kept per host so
/// the home host menu can show a subtitle only for the ones that need attention,
/// and (from 0.7.0) the library can draw per-host status. `ok` is the quiet
/// default and shows nothing.
enum HostStatus: String, Codable {
    case ok
    case offline
    case needsPairing
}

/// VoiceOver / status wording for a host, kept here (not in the view) so it is
/// pure and unit-testable. The home menu shows the status as a leading glyph
/// that a screen reader would otherwise read as a bare icon name, so the row's
/// accessibility label spells the status out in words.
enum HostAccessibility {
    /// The localisation key for a status that needs the user's attention, or
    /// `nil` for `ok` (which says nothing).
    static func statusKey(_ status: HostStatus) -> String? {
        switch status {
        case .ok: nil
        case .offline: "home.host.offline"
        case .needsPairing: "home.host.needs_pairing"
        }
    }

    /// The spoken label for a host row: the name, plus the status in words when it
    /// needs attention (e.g. "office-mac-studio-m4-max，目前連不上"), so the glyph is
    /// never read as just "wifi.slash". Name and status are joined through a
    /// localised format string (`home.host.accessibility`, "%1$@，%2$@") rather than
    /// a hard-coded 、full-width comma, so another language can choose its own
    /// separator and word order.
    static func label(name: String, status: HostStatus) -> String {
        guard let key = statusKey(status) else { return name }
        let status = NSLocalizedString(key, comment: "")
        return String(format: NSLocalizedString("home.host.accessibility", comment: ""), name, status)
    }
}

@Observable
final class HostStore {
    private(set) var hosts: [Host] = []
    private(set) var current: Host?
    /// Reachability per host origin. Absent means never contacted yet (treated as
    /// `ok`: no subtitle until a real failure is seen).
    private(set) var statuses: [String: HostStatus] = [:]
    /// When each host was last reached, for "上次連線…" copy (0.7.0).
    private(set) var lastSeen: [String: Date] = [:]

    private let defaults: UserDefaults
    /// Where device sign-in tokens live (the Keychain in the app; a fake in tests).
    private let tokens: TokenStoring

    /// `defaults` and `tokens` are injectable so the migration is unit-testable;
    /// the app uses the App Group defaults and the Keychain.
    init(defaults: UserDefaults = SharedStore.defaults, tokens: TokenStoring = KeychainTokenStore()) {
        self.defaults = defaults
        self.tokens = tokens
        let saved = defaults.array(forKey: "hosts") as? [[String: String]] ?? []
        // Tokens now live in the Keychain. Older builds stored them inline in the
        // App Group defaults; move any such token into the Keychain on first load,
        // then rewrite the list without it so no plaintext token remains on disk.
        var changed = false
        hosts = saved.compactMap { entry in
            guard let origin = entry["origin"] else { return nil }
            if origin == Demo.origin {
                // The demo host's token is a non-secret sentinel, derived not stored.
                return Host(origin: origin, token: Demo.token)
            }
            if let legacy = entry["token"], !legacy.isEmpty {
                tokens.setToken(legacy, forOrigin: origin)
                changed = true
            }
            guard let token = tokens.token(forOrigin: origin), !token.isEmpty else {
                // No recoverable token (never migrated, or the Keychain was cleared):
                // drop the host so it is re-paired rather than kept half-signed-in.
                changed = true
                return nil
            }
            return Host(origin: origin, token: token)
        }
        let last = defaults.string(forKey: "lastHost")
        current = hosts.first { $0.origin == last } ?? hosts.first
        if let rawStatuses = defaults.dictionary(forKey: "hostStatus") as? [String: String] {
            statuses = rawStatuses.compactMapValues(HostStatus.init(rawValue:))
        }
        if let seen = defaults.dictionary(forKey: "hostLastSeen") as? [String: Double] {
            lastSeen = seen.mapValues { Date(timeIntervalSince1970: $0) }
        }
        if changed {
            persist()
        }
    }

    /// Adds or replaces a host after pairing and makes it current. Pairing is the
    /// only time the order changes (newest first); switching never reorders.
    func save(_ host: Host) {
        hosts.removeAll { $0.origin == host.origin }
        hosts.insert(host, at: 0)
        select(host)
    }

    func select(_ host: Host) {
        current = host
        persist()
    }

    func remove(_ host: Host) {
        hosts.removeAll { $0.origin == host.origin }
        statuses[host.origin] = nil
        lastSeen[host.origin] = nil
        if host.origin != Demo.origin { tokens.removeToken(forOrigin: host.origin) }
        if current?.origin == host.origin { current = hosts.first }
        persist()
    }

    /// The reachability of a host (defaults to `ok` until a failure is recorded).
    func status(of host: Host) -> HostStatus { statuses[host.origin] ?? .ok }

    /// Records a host's reachability. `ok` also stamps `lastSeen` with now.
    func mark(_ origin: String, _ status: HostStatus) {
        statuses[origin] = status
        if status == .ok { lastSeen[origin] = Date() }
        persist()
    }

    private func persist() {
        // Tokens go to the Keychain; UserDefaults keeps only non-secret fields.
        for host in hosts where host.origin != Demo.origin {
            tokens.setToken(host.token, forOrigin: host.origin)
        }
        defaults.set(hosts.map { ["origin": $0.origin] }, forKey: "hosts")
        defaults.set(hosts.map(\.origin), forKey: "origins")
        defaults.set(current?.origin, forKey: "lastHost")
        defaults.set(statuses.mapValues(\.rawValue), forKey: "hostStatus")
        defaults.set(lastSeen.mapValues { $0.timeIntervalSince1970 }, forKey: "hostLastSeen")
    }
}
