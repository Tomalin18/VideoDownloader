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

    /// The menu row shows status as a glyph; VoiceOver must read the status in
    /// words, not the icon name. The spoken label spells it out for a host that
    /// needs attention and is just the name for a healthy one.
    func testAccessibilityLabelSpellsOutStatus() {
        XCTAssertEqual(HostAccessibility.label(name: "mac", status: .ok), "mac",
                       "a healthy host reads as just its name")
        XCTAssertEqual(HostAccessibility.label(name: "mac", status: .offline), "mac，目前連不上",
                       "an offline host reads name then status in words")
        XCTAssertEqual(HostAccessibility.label(name: "mac", status: .needsPairing), "mac，需要重新配對")
        XCTAssertNil(HostAccessibility.statusKey(.ok))
        XCTAssertEqual(HostAccessibility.statusKey(.offline), "home.host.offline")
        XCTAssertEqual(HostAccessibility.statusKey(.needsPairing), "home.host.needs_pairing")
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

    /// A switch to a host whose token has expired must end in `.signedOut` and
    /// announce re-pairing, not "loaded". Drives the real 401 branch through a fake
    /// jobs provider, so changing that branch to `.ready` (or dropping the
    /// `.signedOut` → re-pairing mapping) turns this red.
    @MainActor
    func testSwitchThroughExpiredTokenAnnouncesRePairing() async {
        let model = AppModel()
        model.jobsOverride = { throw APIError(code: "http_401", status: 401) }
        let expired = host("expired")
        let gen = await model.switchTo(expired)
        XCTAssertEqual(model.connection, .signedOut, "a 401 on switch signs the device out")
        let fresh = SwitchAnnouncement.isCurrent(generation: gen, latest: model.refreshToken,
                                                 currentOrigin: model.hosts.current?.origin, target: expired.origin)
        XCTAssertTrue(fresh, "the just-finished switch is still the current one")
        XCTAssertEqual(SwitchAnnouncement.key(connection: model.connection, fresh: fresh),
                       "home.switch_needs_pairing")
    }

    /// A switch to an unreachable host ends `.offline` and announces failure.
    @MainActor
    func testSwitchThroughNetworkFailureAnnouncesFailed() async {
        let model = AppModel()
        model.jobsOverride = { throw URLError(.timedOut) }
        let asleep = host("asleep")
        let gen = await model.switchTo(asleep)
        XCTAssertEqual(model.connection, .offline, "an unreachable host on switch is offline")
        let fresh = SwitchAnnouncement.isCurrent(generation: gen, latest: model.refreshToken,
                                                 currentOrigin: model.hosts.current?.origin, target: asleep.origin)
        XCTAssertEqual(SwitchAnnouncement.key(connection: model.connection, fresh: fresh), "home.switch_failed")
    }

    /// A rapid B→C switch: B's result is stale (its generation is no longer the
    /// latest and it is no longer the current host), so it must stay silent even
    /// though its connection would otherwise speak.
    @MainActor
    func testStaleSwitchStaysSilent() async {
        let model = AppModel()
        model.jobsOverride = { throw APIError(code: "http_401", status: 401) }
        let b = host("b")
        let c = host("c")
        let genB = await model.switchTo(b)
        _ = await model.switchTo(c)
        let bFresh = SwitchAnnouncement.isCurrent(generation: genB, latest: model.refreshToken,
                                                  currentOrigin: model.hosts.current?.origin, target: b.origin)
        XCTAssertFalse(bFresh, "B is superseded by C")
        XCTAssertNil(SwitchAnnouncement.key(connection: model.connection, fresh: bFresh),
                     "a superseded switch must not announce")
    }

    /// Switching A → B → A, where the two A's share an origin: only the generation
    /// (not the origin) tells the current switch from the stale earlier one. The
    /// three refreshes finish out of order — the latest A returns 200 first, the old
    /// B a 401 next, the old A a timeout last — yet the latest A stays `ready` and is
    /// the only one that announces. Matching on origin alone (dropping the
    /// generation comparison) would let the earlier A, which shares the origin,
    /// speak and repaint: this test then turns red.
    @MainActor
    func testSameOriginSwitchDistinguishedByGenerationNotOrigin() async {
        let model = AppModel()
        let a = host("a")
        let b = host("b")

        // Each in-flight refresh suspends on a gate keyed by the generation it runs
        // under, so we can release them in any order.
        var gates: [Int: CheckedContinuation<Void, Never>] = [:]
        model.jobsOverride = {
            let gen = model.refreshToken
            await withCheckedContinuation { gates[gen] = $0 }
            switch gen {
            case 2: throw APIError(code: "http_401", status: 401)                                   // old B
            case 1: throw URLError(.timedOut)                                                       // old A
            default: return JobList(jobs: [], folders: [], categories: [], unfiled: "", disk: true) // latest A (gen 3)
            }
        }

        // Start the switches one at a time so the generations are a deterministic
        // 1 (old A), 2 (old B), 3 (latest A); each parks inside its refresh.
        let t1 = Task { await model.switchTo(a) }
        while gates[1] == nil { await Task.yield() }
        let t2 = Task { await model.switchTo(b) }
        while gates[2] == nil { await Task.yield() }
        let t3 = Task { await model.switchTo(a) }
        while gates[3] == nil { await Task.yield() }

        // Finish out of order: latest A first, then old B's 401, then old A's timeout.
        gates[3]!.resume(); let g3 = await t3.value
        gates[2]!.resume(); let g2 = await t2.value
        gates[1]!.resume(); let g1 = await t1.value

        XCTAssertEqual(model.refreshToken, g3)
        XCTAssertEqual(model.hosts.current?.origin, a.origin)
        XCTAssertEqual(model.connection, .ready,
                       "the late 401/timeout for older generations must not unseat the ready latest A")

        func fresh(_ gen: Int, _ target: Host) -> Bool {
            SwitchAnnouncement.isCurrent(generation: gen, latest: model.refreshToken,
                                         currentOrigin: model.hosts.current?.origin, target: target.origin)
        }
        XCTAssertTrue(fresh(g3, a), "the latest A is current")
        XCTAssertEqual(SwitchAnnouncement.key(connection: model.connection, fresh: fresh(g3, a)), "home.switched",
                       "only the latest A announces, and it announces loaded")
        XCTAssertFalse(fresh(g1, a),
                       "the earlier A shares the origin but is an older generation — it must stay silent")
        XCTAssertFalse(fresh(g2, b), "the earlier B is stale on both counts")
        XCTAssertNil(SwitchAnnouncement.key(connection: model.connection, fresh: fresh(g1, a)))
    }
}
