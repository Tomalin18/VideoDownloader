// Tests for cross-device progress sync: the offline queue's persistence and
// newest-wins de-duplication, and that a supplied updatedAt is honoured.

import XCTest
@testable import Reelden

final class ProgressSyncTests: XCTestCase {
    private var file: URL!

    override func setUp() {
        super.setUp()
        file = FileManager.default.temporaryDirectory.appendingPathComponent("reelden-pq-" + UUID().uuidString + ".json")
        ProgressQueue.fileOverride = file
    }

    override func tearDown() {
        ProgressQueue.fileOverride = nil
        if let file { try? FileManager.default.removeItem(at: file) }
        file = nil
        super.tearDown()
    }

    private func entry(_ id: String, _ seconds: Double, _ updatedAt: Int64, origin: String = "https://host") -> PendingProgress {
        PendingProgress(origin: origin, id: id, position: 0, seconds: seconds, duration: 100, updatedAt: updatedAt)
    }

    func testQueuePersistsAcrossInstances() async {
        let queue = ProgressQueue()
        await queue.enqueue(entry("a", 10, 1))
        await queue.enqueue(entry("b", 20, 2))
        // A fresh instance reads the same file.
        let reopened = ProgressQueue()
        let pending = await reopened.pending(for: "https://host")
        XCTAssertEqual(pending.count, 2)
        XCTAssertEqual(Set(pending.map(\.id)), ["a", "b"])
    }

    func testQueueKeepsOnlyNewestPerFile() async {
        let queue = ProgressQueue()
        await queue.enqueue(entry("a", 100, 100))
        await queue.enqueue(entry("a", 10, 50))   // older: ignored
        var pending = await queue.pending(for: "https://host")
        XCTAssertEqual(pending.count, 1)
        XCTAssertEqual(pending.first?.seconds, 100, "the older update must not replace the newer one")

        await queue.enqueue(entry("a", 200, 200))  // newer: replaces
        pending = await queue.pending(for: "https://host")
        XCTAssertEqual(pending.count, 1)
        XCTAssertEqual(pending.first?.seconds, 200)
    }

    func testPendingFiltersByOrigin() async {
        let queue = ProgressQueue()
        await queue.enqueue(entry("a", 10, 1, origin: "https://one"))
        await queue.enqueue(entry("b", 20, 2, origin: "https://two"))
        let one = await queue.pending(for: "https://one")
        XCTAssertEqual(one.map(\.id), ["a"])
    }

    func testDemoSaveProgressHonoursUpdatedAt() async {
        let backend = DemoBackend()
        await backend.saveProgress(id: "demo-sunset", position: 0, seconds: 7, duration: 30, updatedAt: 123_456)
        let list = await backend.jobList()
        let job = list.jobs.first { $0.id == "demo-sunset" }
        XCTAssertEqual(job?.watched?["0"]?.updated_at, 123_456)
        XCTAssertEqual(job?.watched?["0"]?.seconds, 7)
    }
}
