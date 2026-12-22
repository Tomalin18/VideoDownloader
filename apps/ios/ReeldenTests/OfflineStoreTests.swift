// Offline downloads live behind the OFFLINE_DOWNLOADS compile flag (default off),
// so the whole suite is gated: in the default build it compiles to nothing and
// the submitted binary carries no offline-download code. These tests drive the
// pure model, policy, and store logic against a throwaway temp directory and
// injected providers — never the real sandbox, the user's library, or a network.
#if OFFLINE_DOWNLOADS

import XCTest
@testable import Reelden

final class OfflineStoreTests: XCTestCase {

    // MARK: Models & policy (Task 2)

    func testCatalogRoundTripsThroughJSON() throws {
        let items = [
            OfflineItem(origin: "https://a.example", jobId: "j1", position: 0, title: "一", folder: "f",
                        etag: "\"abc\"", expectedBytes: 10, state: .queued, fileName: "j1_0.mp4"),
            OfflineItem(origin: "https://a.example", jobId: "j2", position: 1, title: "二", folder: "f",
                        etag: nil, expectedBytes: nil, state: .downloading(received: 3, total: 10), fileName: "j2_1.m4a"),
            OfflineItem(origin: "https://a.example", jobId: "j3", position: 0, title: "三", folder: "",
                        etag: "\"x\"", expectedBytes: 99, state: .completed(bytes: 99), fileName: "j3_0.mp4"),
            OfflineItem(origin: "https://a.example", jobId: "j4", position: 0, title: "四", folder: "",
                        etag: nil, expectedBytes: nil, state: .failed(reason: "bad"), fileName: "j4_0.mp4"),
            OfflineItem(origin: "https://a.example", jobId: "j5", position: 0, title: "五", folder: "",
                        etag: nil, expectedBytes: nil, state: .paused, fileName: "j5_0.mp4"),
        ]
        let catalog = OfflineCatalog(items: items)
        let data = try JSONEncoder().encode(catalog)
        let decoded = try JSONDecoder().decode(OfflineCatalog.self, from: data)
        XCTAssertEqual(decoded, catalog)
    }

    func testShouldRedownloadWhenETagChanged() {
        XCTAssertTrue(OfflinePolicy.shouldRedownload(stored: "\"A\"", current: "\"B\""))
        XCTAssertFalse(OfflinePolicy.shouldRedownload(stored: "\"A\"", current: "\"A\""))
        // Unknown validator on either side ⇒ re-download to be safe.
        XCTAssertTrue(OfflinePolicy.shouldRedownload(stored: "\"A\"", current: nil))
        XCTAssertTrue(OfflinePolicy.shouldRedownload(stored: nil, current: "\"A\""))
        XCTAssertTrue(OfflinePolicy.shouldRedownload(stored: nil, current: nil))
    }

    func testHasEnoughSpaceLeavesMargin() {
        let margin: Int64 = 200 * 1024 * 1024
        XCTAssertTrue(OfflinePolicy.hasEnoughSpace(requiredBytes: 1_000, freeBytes: 1_000 + margin, marginBytes: margin))
        XCTAssertFalse(OfflinePolicy.hasEnoughSpace(requiredBytes: 1_000, freeBytes: 1_000 + margin - 1, marginBytes: margin))
        // Unknown required size still needs at least the margin free.
        XCTAssertTrue(OfflinePolicy.hasEnoughSpace(requiredBytes: nil, freeBytes: margin, marginBytes: margin))
        XCTAssertFalse(OfflinePolicy.hasEnoughSpace(requiredBytes: nil, freeBytes: margin - 1, marginBytes: margin))
    }

    func testStableIdAndFileNameDerivation() {
        let id = OfflineItem.makeID(origin: "https://a.example", jobId: "abc123", position: 2)
        XCTAssertEqual(id, "https://a.example|abc123/2")
        let name = OfflineItem.fileName(jobId: "abc123", position: 2, ext: "mp4")
        XCTAssertEqual(name, "abc123_2.mp4")
        // A job id with path-unsafe characters cannot escape the download directory.
        let safe = OfflineItem.fileName(jobId: "../../etc", position: 0, ext: "")
        XCTAssertFalse(safe.contains("/"))
        XCTAssertFalse(safe.contains(".."))
        XCTAssertTrue(safe.hasSuffix(".mp4"))  // empty ext falls back to mp4
    }
}

#endif
