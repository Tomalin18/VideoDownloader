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

    /// A response from a previous host (an earlier generation) must not repaint the
    /// library after a switch. Exercises the generation guard in `ingest` directly:
    /// delete that guard and this test fails.
    @MainActor
    func testStaleResponseIsDroppedAfterSwitch() async {
        let model = AppModel()
        await model.paired(Demo.host)
        XCTAssertEqual(model.connection, .ready)
        let staleToken = model.refreshToken
        let jobs = model.jobs.count
        let folders = model.folders
        let categories = model.categoryNames
        let unfiled = model.unfiled

        // A later switch advances the generation, so `staleToken` is now old.
        await model.switchTo(Demo.host)
        XCTAssertGreaterThan(model.refreshToken, staleToken, "switching advances the generation")

        // A reply carrying the old token must be ignored entirely.
        let intruder = JobList(jobs: [], folders: ["INTRUDER"], categories: ["INTRUDER"],
                               unfiled: "INTRUDER", disk: false)
        model.ingest(intruder, categories: ["INTRUDER"], unfiled: "INTRUDER", token: staleToken)

        XCTAssertEqual(model.jobs.count, jobs, "stale response must not change jobs")
        XCTAssertEqual(model.folders, folders, "stale response must not change folders")
        XCTAssertEqual(model.categoryNames, categories, "stale response must not change categories")
        XCTAssertEqual(model.unfiled, unfiled, "stale response must not change the default folder")
        XCTAssertTrue(model.diskReady, "stale response must not change disk state")
    }

    /// The switch announcement speaks only for the switch that's still current, and
    /// distinguishes a sign-out (needs re-pairing) from a plain "loaded".
    func testSwitchAnnouncementKeys() {
        XCTAssertEqual(SwitchAnnouncement.key(connection: .ready, fresh: true), "home.switched")
        XCTAssertEqual(SwitchAnnouncement.key(connection: .signedOut, fresh: true), "home.switch_needs_pairing",
                       "an expired token announces re-pairing, not success")
        XCTAssertEqual(SwitchAnnouncement.key(connection: .offline, fresh: true), "home.switch_failed")
        XCTAssertNil(SwitchAnnouncement.key(connection: .connecting, fresh: true), "still connecting: nothing to say yet")
        XCTAssertNil(SwitchAnnouncement.key(connection: .unpaired, fresh: true))
        // Superseded by a later switch: silent whatever the connection says.
        XCTAssertNil(SwitchAnnouncement.key(connection: .ready, fresh: false),
                     "a stale switch (B after switching to C) must not announce B loaded")
        XCTAssertNil(SwitchAnnouncement.key(connection: .signedOut, fresh: false))
        XCTAssertNil(SwitchAnnouncement.key(connection: .offline, fresh: false))
    }
}
