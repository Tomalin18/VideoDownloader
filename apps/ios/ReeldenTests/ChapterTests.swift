// Tests for chapters and skippable segments: JSON decoding, the pure auto-skip
// decision, and the demo-mode chapters/settings backing.

import XCTest
@testable import Reelden

final class ChapterTests: XCTestCase {
    func testChapterDecodesAndClassifies() throws {
        let json = Data(#"{"chapters":[{"start":0,"end":10,"title":"Intro","kind":"chapter"},{"start":10,"end":20,"title":"","kind":"skip"}]}"#.utf8)
        struct Wrapper: Decodable { let chapters: [Chapter] }
        let list = try JSONDecoder().decode(Wrapper.self, from: json).chapters
        XCTAssertEqual(list.count, 2)
        XCTAssertFalse(list[0].isSkippable)
        XCTAssertTrue(list[1].isSkippable)
        XCTAssertEqual(list[1].title, "")
    }

    func testAutoSkipTargetOnlyInsideSkippableSegments() {
        let chapters = [
            Chapter(start: 0, end: 10, title: "Intro", kind: "chapter"),
            Chapter(start: 10, end: 20, title: "", kind: "skip"),
        ]
        XCTAssertNil(autoSkipTarget(chapters, at: 5), "inside a normal chapter: no skip")
        XCTAssertEqual(autoSkipTarget(chapters, at: 12), 20, "inside a skip segment: jump to its end")
        XCTAssertNil(autoSkipTarget(chapters, at: 19.9), "near the end (within tolerance): no re-fire")
        XCTAssertNil(autoSkipTarget(chapters, at: 25), "past all segments: no skip")
    }

    func testDemoChaptersAndSettings() async {
        let backend = DemoBackend()
        let chapters = await backend.chapters(id: "demo-sunset", position: 0)
        XCTAssertFalse(chapters.isEmpty)
        XCTAssertTrue(chapters.contains { $0.isSkippable }, "the demo sample has a skippable segment to review")
        let none = await backend.chapters(id: "demo-city", position: 0)
        XCTAssertTrue(none.isEmpty)

        var settings = await backend.settings()
        XCTAssertFalse(settings.sponsorblock, "marking is off by default")
        await backend.setSponsorblock(true)
        settings = await backend.settings()
        XCTAssertTrue(settings.sponsorblock)
    }
}
