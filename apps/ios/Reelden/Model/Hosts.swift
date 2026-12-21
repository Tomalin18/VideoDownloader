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

@Observable
final class HostStore {
    private(set) var hosts: [Host] = []
    private(set) var current: Host?

    init() {
        let saved = SharedStore.defaults.array(forKey: "hosts") as? [[String: String]] ?? []
        hosts = saved.compactMap { entry in
            guard let origin = entry["origin"], let token = entry["token"] else { return nil }
            return Host(origin: origin, token: token)
        }
        let last = SharedStore.defaults.string(forKey: "lastHost")
        current = hosts.first { $0.origin == last } ?? hosts.first
    }

    /// Adds or replaces a host after pairing and makes it current.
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
        if current?.origin == host.origin { current = hosts.first }
        persist()
    }

    private func persist() {
        let defaults = SharedStore.defaults
        defaults.set(hosts.map { ["origin": $0.origin, "token": $0.token] }, forKey: "hosts")
        defaults.set(hosts.map(\.origin), forKey: "origins")
        defaults.set(current?.origin, forKey: "lastHost")
    }
}
