// Lets the share extension add downloads without opening the app.
//
// The app's web view holds each host's device cookie. This bridge copies the
// host addresses the app has visited, with their device cookie, into the App
// Group the extension can read. Nothing else leaves the web view.

import Foundation
import UIKit
import WebKit

enum ShareStore {
    static let group = "group.app.reelden.mobile"
    static let cookie = "__Host-video-device"
    static var defaults: UserDefaults? { UserDefaults(suiteName: group) }
}

final class ShareBridge: NSObject, WKHTTPCookieStoreObserver {
    static let shared = ShareBridge()
    private var started = false

    func start() {
        guard !started else { return }
        started = true
        WKWebsiteDataStore.default().httpCookieStore.add(self)
        let center = NotificationCenter.default
        center.addObserver(self, selector: #selector(sync), name: UIApplication.didBecomeActiveNotification, object: nil)
        center.addObserver(self, selector: #selector(sync), name: UIApplication.willResignActiveNotification, object: nil)
    }

    /// Most recent host first; a handful is plenty.
    func remember(_ origin: String) {
        var origins = ShareStore.defaults?.stringArray(forKey: "origins") ?? []
        origins.removeAll { $0 == origin }
        origins.insert(origin, at: 0)
        ShareStore.defaults?.set(Array(origins.prefix(5)), forKey: "origins")
        sync()
    }

    func cookiesDidChange(in cookieStore: WKHTTPCookieStore) {
        sync()
    }

    @objc func sync() {
        WKWebsiteDataStore.default().httpCookieStore.getAllCookies { cookies in
            guard let defaults = ShareStore.defaults else { return }
            let origins = defaults.stringArray(forKey: "origins") ?? []
            let hosts: [[String: String]] = origins.compactMap { origin in
                guard let host = URL(string: origin)?.host,
                      let cookie = cookies.first(where: { $0.name == ShareStore.cookie && $0.domain == host })
                else { return nil }
                return ["origin": origin, "token": cookie.value]
            }
            defaults.set(hosts, forKey: "hosts")
        }
    }
}

/// Called from main.mm at launch.
@_cdecl("reelden_share_start")
public func reeldenShareStart() {
    DispatchQueue.main.async { ShareBridge.shared.start() }
}

/// Called from Rust whenever the web view opens a host page.
@_cdecl("reelden_share_remember")
public func reeldenShareRemember(_ origin: UnsafePointer<CChar>) {
    let value = String(cString: origin)
    DispatchQueue.main.async {
        ShareBridge.shared.start()
        ShareBridge.shared.remember(value)
    }
}
