// Tests for timestamp bookmarks: JSON decoding and the demo-mode in-memory store
// that backs the player's bookmark UI without a paired computer.

import XCTest
@testable import Reelden

final class BookmarkTests: XCTestCase {
    func testBookmarkDecodesFromHostJSON() throws {
        let json = Data(#"{"id":"abc","seconds":12.5,"note":"開場","updated_at":1700000000}"#.utf8)
        let mark = try JSONDecoder().decode(Bookmark.self, from: json)
        XCTAssertEqual(mark.id, "abc")
        XCTAssertEqual(mark.seconds, 12.5)
        XCTAssertEqual(mark.note, "開場")
        XCTAssertEqual(mark.updated_at, 1_700_000_000)
    }

    func testDemoAddListEditDeleteRoundTrips() async {
        let backend = DemoBackend()
        let added = await backend.addBookmark(id: "demo-sunset", position: 0, seconds: 5, note: "日落")
        XCTAssertEqual(added.note, "日落")

        var marks = await backend.bookmarks(id: "demo-sunset", position: 0)
        XCTAssertEqual(marks.count, 1)
        XCTAssertEqual(marks[0].seconds, 5)

        await backend.editBookmark(added.id, note: "海邊", seconds: 9)
        marks = await backend.bookmarks(id: "demo-sunset", position: 0)
        XCTAssertEqual(marks[0].note, "海邊")
        XCTAssertEqual(marks[0].seconds, 9)

        await backend.deleteBookmark(added.id)
        marks = await backend.bookmarks(id: "demo-sunset", position: 0)
        XCTAssertTrue(marks.isEmpty)
    }

    func testTimecodeFormatting() {
        XCTAssertEqual(timecode(0), "0:00")
        XCTAssertEqual(timecode(5), "0:05")
        XCTAssertEqual(timecode(65), "1:05")
        XCTAssertEqual(timecode(3661), "1:01:01")
        XCTAssertEqual(timecode(599), "9:59")
    }

    func testDemoBookmarksAreSortedAndNoteCapped() async {
        let backend = DemoBackend()
        for s in [30.0, 5.0, 17.0] {
            await backend.addBookmark(id: "demo-city", position: 0, seconds: s, note: "")
        }
        let marks = await backend.bookmarks(id: "demo-city", position: 0)
        XCTAssertEqual(marks.map(\.seconds), [5, 17, 30])

        let long = String(repeating: "あ", count: 600)
        let capped = await backend.addBookmark(id: "demo-city", position: 1, seconds: 1, note: long)
        XCTAssertEqual(capped.note.count, 500, "note is capped at 500 characters like the host")
    }
}
