// Host switching from the home title menu: the store keeps a fixed order,
// records reachability per host, and a switch advances the refresh generation so
// a late response from the previous host can't repaint the new one.

import XCTest
@testable import Reelden

final class HostSwitcherTests: XCTestCase {
    private func cleanDefaults() {
        let d = SharedStore.defaults
        for key in ["hosts", "origins", "lastHost", "hostStatus", "hostLastSeen"] { d.removeObject(forKey: key) }
    }

    override func setUp() { super.setUp(); cleanDefaults() }
    override func tearDown() { cleanDefaults(); super.tearDown() }

    private func host(_ name: String) -> Host { Host(origin: "https://\(name).example.ts.net:8443", token: "t-\(name)") }

    func testSelectDoesNotReorderHosts() {
        let store = HostStore()
        store.save(host("a")) // [a]
        store.save(host("b")) // [b, a] — pairing is the only time order changes
        XCTAssertEqual(store.hosts.map(\.name), ["b", "a"])
        store.select(host("a"))
        XCTAssertEqual(store.current?.name, "a")
        XCTAssertEqual(store.hosts.map(\.name), ["b", "a"], "switching must not move the chosen host")
    }

    func testStatusDefaultsToOkAndRecordsReachability() {
        let store = HostStore()
        let a = host("a")
        store.save(a)
        XCTAssertEqual(store.status(of: a), .ok, "a host defaults to ok until a failure is seen")
        store.mark(a.origin, .offline)
        XCTAssertEqual(store.status(of: a), .offline)
        XCTAssertNil(store.lastSeen[a.origin], "a failure does not stamp lastSeen")
        store.mark(a.origin, .ok)
        XCTAssertEqual(store.status(of: a), .ok)
        XCTAssertNotNil(store.lastSeen[a.origin], "reaching a host stamps lastSeen")
    }

    func testRemoveClearsStatus() {
        let store = HostStore()
        let a = host("a")
        store.save(a)
        store.mark(a.origin, .needsPairing)
        store.remove(a)
        XCTAssertNil(store.statuses[a.origin], "a forgotten host leaves no status behind")
        XCTAssertEqual(store.status(of: a), .ok)
    }

    func testStatusPersistsAcrossInstances() {
        let a = host("a")
        do {
            let store = HostStore()
            store.save(a)
            store.mark(a.origin, .offline)
        }
        let reloaded = HostStore()
        XCTAssertEqual(reloaded.status(of: a), .offline, "reachability survives a relaunch for the menu subtitle")
    }

    @MainActor
    func testSwitchAdvancesGenerationSoStaleResponsesDrop() async {
        let model = AppModel()
        await model.paired(Demo.host)
        XCTAssertEqual(model.connection, .ready)
        let before = model.refreshToken
        await model.switchTo(Demo.host)
        XCTAssertGreaterThan(model.refreshToken, before, "switching advances the generation that guards stale responses")
        XCTAssertEqual(model.connection, .ready)
    }
}
