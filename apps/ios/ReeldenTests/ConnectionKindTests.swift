// The connection classifier and the playback-quality decision, both pure.
//
// classify() turns the host's `via` plus the measured round-trip time into a
// bucket; a tailnet/remote link is "relayed" (slow) only when its RTT is high,
// which is how the phone infers the direct-vs-relayed signal the host can't see.
// PlaybackPolicy.shouldUseCompact() decides when to stream the 720p copy.

import XCTest
@testable import Reelden

final class ConnectionKindTests: XCTestCase {
    func testLanAndRelayAreRttIndependent() {
        XCTAssertEqual(ConnectionKind.classify(via: "lan", rttMs: 500), .lan)
        XCTAssertEqual(ConnectionKind.classify(via: "lan", rttMs: 1), .lan)
        XCTAssertEqual(ConnectionKind.classify(via: "relay", rttMs: 1), .relayed)
        XCTAssertEqual(ConnectionKind.classify(via: "relay", rttMs: 500), .relayed)
    }

    func testRemoteLinkSplitsOnRoundTripTime() {
        let threshold = ConnectionKind.slowRttMs
        // Fast remote link = direct; slow one = treated as relayed.
        XCTAssertEqual(ConnectionKind.classify(via: "tailscale", rttMs: threshold - 1), .direct)
        XCTAssertEqual(ConnectionKind.classify(via: "tailscale", rttMs: threshold + 1), .relayed)
        XCTAssertEqual(ConnectionKind.classify(via: "direct", rttMs: threshold - 1), .direct)
        XCTAssertEqual(ConnectionKind.classify(via: "direct", rttMs: threshold + 1), .relayed)
    }

    func testUnknownViaStaysUnknown() {
        XCTAssertEqual(ConnectionKind.classify(via: "", rttMs: 10), .unknown)
        XCTAssertEqual(ConnectionKind.classify(via: "something-new", rttMs: 10), .unknown)
    }

    func testOnlyRelayedIsSlowAndUnknownShowsNothing() {
        XCTAssertTrue(ConnectionKind.relayed.isSlow)
        XCTAssertFalse(ConnectionKind.lan.isSlow)
        XCTAssertFalse(ConnectionKind.direct.isSlow)
        XCTAssertFalse(ConnectionKind.unknown.isSlow)
        XCTAssertNil(ConnectionKind.unknown.displayKey)
        XCTAssertNotNil(ConnectionKind.lan.displayKey)
        XCTAssertNotNil(ConnectionKind.relayed.displayKey)
    }

    func testCompactChosenForCellularOrSlowWhenEnabled() {
        // Cellular path honours its own toggle.
        XCTAssertTrue(PlaybackPolicy.shouldUseCompact(cellular: true, compactOnCellular: true,
                                                connectionSlow: false, autoOnSlow: false))
        XCTAssertFalse(PlaybackPolicy.shouldUseCompact(cellular: true, compactOnCellular: false,
                                                 connectionSlow: false, autoOnSlow: false))
        // Slow connection honours the auto-downgrade toggle.
        XCTAssertTrue(PlaybackPolicy.shouldUseCompact(cellular: false, compactOnCellular: false,
                                                connectionSlow: true, autoOnSlow: true))
        XCTAssertFalse(PlaybackPolicy.shouldUseCompact(cellular: false, compactOnCellular: false,
                                                 connectionSlow: true, autoOnSlow: false))
        // Fast, off-cellular: always the original.
        XCTAssertFalse(PlaybackPolicy.shouldUseCompact(cellular: false, compactOnCellular: true,
                                                 connectionSlow: false, autoOnSlow: true))
    }
}
