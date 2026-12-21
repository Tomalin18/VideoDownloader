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

    init() {
        let saved = SharedStore.defaults.array(forKey: "hosts") as? [[String: String]] ?? []
        hosts = saved.compactMap { entry in
            guard let origin = entry["origin"], let token = entry["token"] else { return nil }
            return Host(origin: origin, token: token)
        }
        let last = SharedStore.defaults.string(forKey: "lastHost")
        current = hosts.first { $0.origin == last } ?? hosts.first
        if let rawStatuses = SharedStore.defaults.dictionary(forKey: "hostStatus") as? [String: String] {
            statuses = rawStatuses.compactMapValues(HostStatus.init(rawValue:))
        }
        if let seen = SharedStore.defaults.dictionary(forKey: "hostLastSeen") as? [String: Double] {
            lastSeen = seen.mapValues { Date(timeIntervalSince1970: $0) }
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
        let defaults = SharedStore.defaults
        defaults.set(hosts.map { ["origin": $0.origin, "token": $0.token] }, forKey: "hosts")
        defaults.set(hosts.map(\.origin), forKey: "origins")
        defaults.set(current?.origin, forKey: "lastHost")
        defaults.set(statuses.mapValues(\.rawValue), forKey: "hostStatus")
        defaults.set(lastSeen.mapValues { $0.timeIntervalSince1970 }, forKey: "hostLastSeen")
    }
}
