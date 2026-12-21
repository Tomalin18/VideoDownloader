// Pure maths behind the "preparing" glow ring: per-item phase, the window wrap a
// path trim needs, the visible-item animation cap and the reduce-motion breath.

import XCTest
@testable import Reelden

final class PreparingGlowTests: XCTestCase {
    // MARK: Phase

    // The starting phase is a stable per-id offset inside one 2.4s lap, so the same
    // item always starts at the same point and different items are spread out.
    func testPhaseOffsetIsStableAndWithinOneLap() {
        for id in ["demo-1/0", "進撃/3", "", "a"] {
            let offset = GlowMath.phaseOffsetSeconds(id)
            XCTAssertGreaterThanOrEqual(offset, 0)
            XCTAssertLessThan(offset, GlowMath.period)
            XCTAssertEqual(offset, GlowMath.phaseOffsetSeconds(id), "offset must be stable")
        }
    }

    // trimStart wraps into [0,1) and advances one full lap every 2.4s.
    func testTrimStartWrapsEachPeriod() {
        let id = "x/0"
        let a = GlowMath.trimStart(id: id, time: 0)
        let b = GlowMath.trimStart(id: id, time: GlowMath.period)
        XCTAssertEqual(a, b, accuracy: 1e-9, "one lap later is the same point")
        let quarter = GlowMath.trimStart(id: id, time: GlowMath.period / 4)
        XCTAssertEqual((quarter - a + 1).truncatingRemainder(dividingBy: 1), 0.25, accuracy: 1e-9)
        let start = GlowMath.trimStart(id: id, time: 123.456)
        XCTAssertGreaterThanOrEqual(start, 0)
        XCTAssertLessThan(start, 1)
    }

    // MARK: Window wrap

    func testWindowDoesNotWrap() {
        let windows = GlowMath.windows(start: 0.1, length: 0.3)
        XCTAssertEqual(windows.count, 1)
        XCTAssertEqual(windows[0].from, 0.1, accuracy: 1e-9)
        XCTAssertEqual(windows[0].to, 0.4, accuracy: 1e-9)
    }

    func testWindowWrapsPastOne() {
        let windows = GlowMath.windows(start: 0.9, length: 0.3)
        XCTAssertEqual(windows.count, 2)
        // The part before the seam and the part after, together 0.3 long.
        let total = windows.reduce(0) { $0 + ($1.to - $1.from) }
        XCTAssertEqual(total, 0.3, accuracy: 1e-9)
        XCTAssertEqual(windows.contains { $0.from == 0 }, true)
        XCTAssertEqual(windows.contains { $0.to == 1 }, true)
    }

    // MARK: Animation cap (top N visible)

    private func items(_ orders: [Int]) -> [(id: String, order: Int)] {
        orders.map { ("item-\($0)", $0) }
    }

    func testOnlyTheFirstSixAnimate() {
        let visible = items(Array(0..<8))
        let animated = GlowMath.animated(visible: visible)
        XCTAssertEqual(animated.count, 6)
        for order in 0..<6 { XCTAssertTrue(animated.contains("item-\(order)")) }
        for order in 6..<8 { XCTAssertFalse(animated.contains("item-\(order)")) }
    }

    func testFewerThanCapAllAnimate() {
        let visible = items([0, 1, 2])
        XCTAssertEqual(GlowMath.animated(visible: visible).count, 3)
    }

    // Order wins first; id breaks ties so the choice is deterministic.
    func testLowestOrderWinsWithStableTieBreak() {
        let visible = [("z", 1), ("a", 1), ("m", 0)].map { (id: $0.0, order: $0.1) }
        let animated = GlowMath.animated(visible: visible, cap: 2)
        XCTAssertEqual(animated, ["m", "a"])
    }

    // MARK: Reduce-motion breath

    func testBreathStaysWithinBounds() {
        for t in stride(from: 0.0, through: 6.0, by: 0.1) {
            let o = GlowMath.breatheOpacity(time: t)
            XCTAssertGreaterThanOrEqual(o, GlowMath.breatheLow - 1e-9)
            XCTAssertLessThanOrEqual(o, GlowMath.breatheHigh + 1e-9)
        }
    }

    func testBreathHitsItsExtremes() {
        XCTAssertEqual(GlowMath.breatheOpacity(time: 0), GlowMath.breatheLow, accuracy: 1e-9)
        XCTAssertEqual(GlowMath.breatheOpacity(time: GlowMath.breathePeriod / 2),
                       GlowMath.breatheHigh, accuracy: 1e-9)
        XCTAssertEqual(GlowMath.breatheOpacity(time: GlowMath.breathePeriod),
                       GlowMath.breatheLow, accuracy: 1e-9)
    }

    // MARK: Clock coordinator

    @MainActor
    func testClockPicksSixAndReactsToVisibility() {
        let clock = GlowClock()
        for order in 0..<8 { clock.show("item-\(order)", order: order) }
        XCTAssertEqual(clock.animated.count, 6)
        XCTAssertTrue(clock.isAnimated("item-0"))
        XCTAssertFalse(clock.isAnimated("item-7"))

        // When an early item leaves, a later one takes its slot.
        clock.hide("item-0")
        XCTAssertEqual(clock.animated.count, 6)
        XCTAssertTrue(clock.isAnimated("item-6"))
        XCTAssertFalse(clock.isAnimated("item-0"))
    }

    @MainActor
    func testClockPauseCombinesSceneAndPower() {
        let clock = GlowClock()
        XCTAssertFalse(clock.paused)
        clock.scenePaused = true
        XCTAssertTrue(clock.paused)
    }
}
