// Offline downloads live behind the OFFLINE_DOWNLOADS compile flag (default off),
// so the whole suite is gated: in the default build it compiles to nothing and
// the submitted binary carries no offline-download code. These tests drive the
// pure model, policy, and store logic against a throwaway temp directory and
// injected providers — never the real sandbox, the user's library, or a network.
#if OFFLINE_DOWNLOADS

import AVFoundation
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

    // MARK: Store persistence & mutations (Task 3)

    /// A throwaway directory, deleted in tearDown; never the real sandbox.
    private var roots: [URL] = []
    private func tempRoot() -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("reelden-offline-test-\(UUID().uuidString)", isDirectory: true)
        roots.append(url)
        return url
    }

    override func tearDown() {
        for root in roots { try? FileManager.default.removeItem(at: root) }
        roots = []
        super.tearDown()
    }

    /// A finished single-file video for a given host.
    private func sampleVideo(id: String = "j1", file: String = "clip.mp4", folder: String = "f") -> Video {
        let job = Job(id: id, title: "片名", host: "h", status: "done", error: nil,
                      files: [file], folder: folder, progress: nil, variants: nil, watched: nil)
        return Video(job: job, position: 0)
    }

    func testEnqueuePersistsAndReloads() throws {
        let root = tempRoot()
        let origin = "https://a.example"
        let store = OfflineStore(root: root)
        let item = try store.enqueue(sampleVideo(), origin: origin, etag: "\"e\"", expectedBytes: 123)
        XCTAssertEqual(item.state, .queued)

        let reloaded = OfflineStore(root: root)
        XCTAssertEqual(reloaded.items.count, 1)
        XCTAssertEqual(reloaded.items.first?.id, OfflineItem.makeID(origin: origin, jobId: "j1", position: 0))
        XCTAssertEqual(reloaded.items.first?.expectedBytes, 123)
        XCTAssertEqual(reloaded.items.first?.sourcePath, "/files/j1/0")
    }

    func testEnqueueRejectsDuplicate() throws {
        let store = OfflineStore(root: tempRoot())
        _ = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: nil)
        XCTAssertThrowsError(try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: nil)) {
            XCTAssertEqual($0 as? OfflineError, .alreadyExists)
        }
        XCTAssertEqual(store.items.count, 1)
    }

    func testRemoveDeletesFileAndEntry() throws {
        let store = OfflineStore(root: tempRoot())
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: nil)
        let fileURL = store.fileURL(for: item)
        try "data".data(using: .utf8)!.write(to: fileURL)
        XCTAssertTrue(FileManager.default.fileExists(atPath: fileURL.path))

        try store.remove(item.id)
        XCTAssertFalse(FileManager.default.fileExists(atPath: fileURL.path))
        XCTAssertTrue(store.items.isEmpty)
    }

    func testUpdateStateTransitionsPersist() throws {
        let root = tempRoot()
        let store = OfflineStore(root: root)
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: nil)
        store.update(item.id, .downloading(received: 5, total: 10))
        store.update(item.id, .completed(bytes: 10))

        let reloaded = OfflineStore(root: root)
        XCTAssertEqual(reloaded.items.first?.state, .completed(bytes: 10))
    }

    func testRootIsExcludedFromBackup() throws {
        let root = tempRoot()
        _ = OfflineStore(root: root)
        let values = try root.resourceValues(forKeys: [.isExcludedFromBackupKey])
        XCTAssertEqual(values.isExcludedFromBackup, true)
    }

    // MARK: Source URL & space guard (Task 4)

    func testOfflineRequestUsesFilesForPlayableOriginal() {
        let api = API(host: Host(origin: "https://a.example", token: "tok"))
        let req = api.offlineDownloadRequest(sampleVideo(file: "clip.mp4"))
        XCTAssertEqual(req.url?.path, "/files/j1/0")
        XCTAssertNil(req.url?.query)
        XCTAssertEqual(req.value(forHTTPHeaderField: "Cookie"), "__Host-video-device=tok")
        XCTAssertEqual(req.httpMethod, "GET")
    }

    func testOfflineRequestUsesCompatForNonPlayable() {
        let api = API(host: Host(origin: "https://a.example", token: "tok"))
        let job = Job(id: "j9", title: "t", host: "h", status: "done", error: nil,
                      files: ["movie.mkv"], folder: "f", progress: nil, variants: [["compat"]], watched: nil)
        let video = Video(job: job, position: 0)
        XCTAssertTrue(video.needsCompat)
        let req = api.offlineDownloadRequest(video)
        XCTAssertEqual(req.url?.path, "/stream/j9/0")
        XCTAssertEqual(req.url?.query, "q=compat")
    }

    func testEnqueueRefusesWhenSpaceLow() {
        let store = OfflineStore(root: tempRoot(), freeSpaceProvider: { 100 })
        XCTAssertThrowsError(try store.enqueue(sampleVideo(), origin: "https://a.example",
                                               etag: nil, expectedBytes: 1_000_000)) {
            XCTAssertEqual($0 as? OfflineError, .insufficientSpace)
        }
        XCTAssertTrue(store.items.isEmpty)
    }

    // MARK: Finalize (Task 5)

    func testFinalizeFailsOnSizeMismatch() {
        XCTAssertEqual(OfflineFinalizer.finalize(received: 5, expected: 10), .failed(reason: "incomplete"))
    }

    func testFinalizeCompletesOnMatch() {
        XCTAssertEqual(OfflineFinalizer.finalize(received: 10, expected: 10), .completed(bytes: 10))
        // Unknown expected size: trust what we got.
        XCTAssertEqual(OfflineFinalizer.finalize(received: 7, expected: nil), .completed(bytes: 7))
        XCTAssertEqual(OfflineFinalizer.finalize(received: 7, expected: 0), .completed(bytes: 7))
    }

    // MARK: HTTP status & resume-length decisions (QA P2-1 / P2-2)

    /// A download task calls didFinishDownloadingTo even for 4xx/5xx, with the
    /// error page as the body. The outcome must reject it, not save it as the
    /// video. (Removing the status guard in `outcome` turns this test red.)
    func testOutcomeRejectsErrorStatusPages() {
        // 401/403: a matching Content-Length must NOT make it "complete".
        XCTAssertEqual(OfflineFinalizer.outcome(statusCode: 401, contentRange: nil, contentLength: 500,
                                                storedExpected: 500, receivedBytes: 500),
                       .failed(reason: "unauthorized"))
        XCTAssertEqual(OfflineFinalizer.outcome(statusCode: 403, contentRange: nil, contentLength: 500,
                                                storedExpected: 500, receivedBytes: 500),
                       .failed(reason: "unauthorized"))
        XCTAssertEqual(OfflineFinalizer.outcome(statusCode: 500, contentRange: nil, contentLength: nil,
                                                storedExpected: nil, receivedBytes: 123),
                       .failed(reason: "server_500"))
        XCTAssertEqual(OfflineFinalizer.outcome(statusCode: 404, contentRange: nil, contentLength: nil,
                                                storedExpected: nil, receivedBytes: 1),
                       .failed(reason: "server_404"))
    }

    func testOutcomeAcceptsFull200() {
        XCTAssertEqual(OfflineFinalizer.outcome(statusCode: 200, contentRange: nil, contentLength: 500,
                                                storedExpected: nil, receivedBytes: 500),
                       .completed(bytes: 500))
        // 200 whose body is truncated relative to Content-Length ⇒ incomplete.
        XCTAssertEqual(OfflineFinalizer.outcome(statusCode: 200, contentRange: nil, contentLength: 500,
                                                storedExpected: nil, receivedBytes: 480),
                       .failed(reason: "incomplete"))
    }

    /// A 206 resume: URLSession reassembles the full file, so received is the full
    /// length; Content-Length is only the remaining slice. The outcome must use the
    /// Content-Range total, not Content-Length, or a good file is wrongly deleted.
    /// (Making `outcome` trust Content-Length on 206 turns this test red.)
    func testOutcomeResumeUsesContentRangeTotal() {
        XCTAssertEqual(OfflineFinalizer.outcome(statusCode: 206, contentRange: "bytes 200-499/500",
                                                contentLength: 300, storedExpected: 500, receivedBytes: 500),
                       .completed(bytes: 500))
    }

    func testOutcome206WithoutContentRangeFallsBackToStored() {
        // No Content-Range: Content-Length (remaining slice) must be ignored; the
        // stored full size is the yardstick.
        XCTAssertEqual(OfflineFinalizer.outcome(statusCode: 206, contentRange: nil, contentLength: 300,
                                                storedExpected: 500, receivedBytes: 500),
                       .completed(bytes: 500))
    }

    func testTotalFromContentRangeParsing() {
        XCTAssertEqual(OfflineFinalizer.totalFromContentRange("bytes 0-99/500"), 500)
        XCTAssertEqual(OfflineFinalizer.totalFromContentRange("bytes 200-499/500"), 500)
        XCTAssertNil(OfflineFinalizer.totalFromContentRange("bytes 0-99/*"))
        XCTAssertNil(OfflineFinalizer.totalFromContentRange("garbage"))
        XCTAssertNil(OfflineFinalizer.totalFromContentRange(nil))
    }

    func testExpectedTotalPrecedence() {
        // Content-Range total wins over everything.
        XCTAssertEqual(OfflineFinalizer.expectedTotal(statusCode: 206, contentRange: "bytes 0-9/42",
                                                      contentLength: 10, storedExpected: 999), 42)
        // 200: Content-Length is the full length.
        XCTAssertEqual(OfflineFinalizer.expectedTotal(statusCode: 200, contentRange: nil,
                                                      contentLength: 42, storedExpected: 999), 42)
        // 206 without range: ignore Content-Length, fall back to stored.
        XCTAssertEqual(OfflineFinalizer.expectedTotal(statusCode: 206, contentRange: nil,
                                                      contentLength: 10, storedExpected: 42), 42)
    }

    func testTerminalFailureAndReasonMapping() {
        XCTAssertEqual(OfflineFinalizer.failureReason(forStatus: 401), "unauthorized")
        XCTAssertEqual(OfflineFinalizer.failureReason(forStatus: 403), "unauthorized")
        XCTAssertEqual(OfflineFinalizer.failureReason(forStatus: 503), "server_503")
        XCTAssertTrue(OfflineFinalizer.isTerminalFailure("unauthorized"))
        XCTAssertFalse(OfflineFinalizer.isTerminalFailure("incomplete"))
        XCTAssertFalse(OfflineFinalizer.isTerminalFailure("server_500"))
    }

    // MARK: apply() disk+store seam (QA P3 — drives the delegate's finish logic
    // without a background URLSession)

    private func stage(_ store: OfflineStore, _ id: String, bytes: Int) throws -> URL {
        let url = store.stagingURL(for: id)
        try Data(repeating: 1, count: bytes).write(to: url)
        return url
    }

    func testApplyCompletesAndMovesFileOn200() throws {
        let store = OfflineStore(root: tempRoot())
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: 4)
        let staging = try stage(store, item.id, bytes: 4)
        var cleared: [String] = []
        OfflineFinalizer.apply(id: item.id, staging: staging, moved: true, received: 4,
                               statusCode: 200, contentRange: nil, contentLength: 4, etag: "\"e\"",
                               store: store, clearResumeData: { cleared.append($0) })
        XCTAssertEqual(store.items.first?.state, .completed(bytes: 4))
        XCTAssertTrue(FileManager.default.fileExists(atPath: store.fileURL(for: item).path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: staging.path))
        XCTAssertEqual(store.items.first?.etag, "\"e\"")
        XCTAssertEqual(cleared, [item.id])
    }

    /// An error-status body must be deleted and the item failed — not saved as the
    /// video. (If apply skipped removing the staging file, or marked it completed,
    /// this turns red.)
    func testApplyFailsAndRemovesStagingOnErrorStatus() throws {
        let store = OfflineStore(root: tempRoot())
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: 4)
        let staging = try stage(store, item.id, bytes: 20)  // an error page
        var cleared: [String] = []
        OfflineFinalizer.apply(id: item.id, staging: staging, moved: true, received: 20,
                               statusCode: 401, contentRange: nil, contentLength: 20, etag: nil,
                               store: store, clearResumeData: { cleared.append($0) })
        XCTAssertEqual(store.items.first?.state, .failed(reason: "unauthorized"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: staging.path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: store.fileURL(for: item).path))
        XCTAssertEqual(cleared, [item.id])
    }

    func testApplyResumeCompletesViaContentRange() throws {
        let store = OfflineStore(root: tempRoot())
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: 500)
        let staging = try stage(store, item.id, bytes: 500)  // URLSession reassembled the full file
        OfflineFinalizer.apply(id: item.id, staging: staging, moved: true, received: 500,
                               statusCode: 206, contentRange: "bytes 200-499/500", contentLength: 300, etag: nil,
                               store: store, clearResumeData: { _ in })
        XCTAssertEqual(store.items.first?.state, .completed(bytes: 500))
        XCTAssertTrue(FileManager.default.fileExists(atPath: store.fileURL(for: item).path))
    }

    func testApplyRemovesStagingForUnknownItem() throws {
        let store = OfflineStore(root: tempRoot())
        let staging = try stage(store, "ghost", bytes: 3)
        OfflineFinalizer.apply(id: "ghost", staging: staging, moved: true, received: 3,
                               statusCode: 200, contentRange: nil, contentLength: 3, etag: nil,
                               store: store, clearResumeData: { _ in })
        XCTAssertFalse(FileManager.default.fileExists(atPath: staging.path))
        XCTAssertTrue(store.items.isEmpty)
    }

    func testApplyFailsWhenNotMoved() throws {
        let store = OfflineStore(root: tempRoot())
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: 4)
        OfflineFinalizer.apply(id: item.id, staging: store.stagingURL(for: item.id), moved: false, received: 0,
                               statusCode: 200, contentRange: nil, contentLength: 4, etag: nil,
                               store: store, clearResumeData: { _ in })
        XCTAssertEqual(store.items.first?.state, .failed(reason: "write_failed"))
    }

    // MARK: Offline playback (Task 7)

    func testCompletedFileURLNilWhenNotCompleted() throws {
        let store = OfflineStore(root: tempRoot())
        let video = sampleVideo()
        _ = try store.enqueue(video, origin: "https://a.example", etag: nil, expectedBytes: nil)  // queued
        XCTAssertNil(store.completedFileURL(for: video, origin: "https://a.example"))
    }

    func testCompletedFileURLNilWhenFileMissing() throws {
        let store = OfflineStore(root: tempRoot())
        let video = sampleVideo()
        let item = try store.enqueue(video, origin: "https://a.example", etag: nil, expectedBytes: nil)
        store.update(item.id, .completed(bytes: 4))  // marked done but no file on disk
        XCTAssertNil(store.completedFileURL(for: video, origin: "https://a.example"))
    }

    func testCompletedFileURLReturnsURLWhenCompleted() throws {
        let store = OfflineStore(root: tempRoot())
        let video = sampleVideo()
        let item = try store.enqueue(video, origin: "https://a.example", etag: nil, expectedBytes: 4)
        try Data(repeating: 1, count: 4).write(to: store.fileURL(for: item))
        store.update(item.id, .completed(bytes: 4))
        XCTAssertEqual(store.completedFileURL(for: video, origin: "https://a.example"), store.fileURL(for: item))
    }

    func testPlaybackAssetPrefersLocalFile() {
        let local = URL(fileURLWithPath: "/tmp/offline-clip.mp4")
        let streamed = AVURLAsset(url: URL(string: "https://a.example/stream/j1/0")!)
        XCTAssertEqual(Player.playbackAsset(localFile: local, streamed: streamed).url, local)
        XCTAssertEqual(Player.playbackAsset(localFile: nil, streamed: streamed).url, streamed.url)
    }

    // MARK: QA 4b fixes (P2 kill switch, P3 size check & response adapter)

    /// The runtime kill switch must fully disable playback-from-disk: with the
    /// toggle off, a downloaded file is ignored and playback streams. (Removing the
    /// `enabled` gate turns this red.)
    func testPlaybackLocalURLRespectsEnabled() {
        let url = URL(fileURLWithPath: "/tmp/x.mp4")
        XCTAssertEqual(OfflinePolicy.playbackLocalURL(enabled: true, completed: url), url)
        XCTAssertNil(OfflinePolicy.playbackLocalURL(enabled: false, completed: url))
        XCTAssertNil(OfflinePolicy.playbackLocalURL(enabled: true, completed: nil))
    }

    func testCompletedFileURLNilWhenSizeMismatch() throws {
        let store = OfflineStore(root: tempRoot())
        let video = sampleVideo()
        let item = try store.enqueue(video, origin: "https://a.example", etag: nil, expectedBytes: 4)
        try Data(repeating: 1, count: 2).write(to: store.fileURL(for: item))  // truncated: 2 of 4
        store.update(item.id, .completed(bytes: 4))
        XCTAssertNil(store.completedFileURL(for: video, origin: "https://a.example"))
    }

    private func httpResponse(_ status: Int, _ headers: [String: String]) -> HTTPURLResponse {
        HTTPURLResponse(url: URL(string: "https://a.example/files/j1/0")!, statusCode: status,
                        httpVersion: "HTTP/1.1", headerFields: headers)!
    }

    func testApplyFromResponseCompletesOn200() throws {
        let store = OfflineStore(root: tempRoot())
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: 4)
        let staging = try stage(store, item.id, bytes: 4)
        OfflineFinalizer.apply(response: httpResponse(200, ["Content-Length": "4", "ETag": "\"e\""]),
                               id: item.id, staging: staging, moved: true, received: 4,
                               store: store, clearResumeData: { _ in })
        XCTAssertEqual(store.items.first?.state, .completed(bytes: 4))
        XCTAssertEqual(store.items.first?.etag, "\"e\"")
        XCTAssertTrue(FileManager.default.fileExists(atPath: store.fileURL(for: item).path))
    }

    /// The adapter must read the real status (not assume success). (Hardcoding a
    /// 2xx status turns this red.)
    func testApplyFromResponseRejectsErrorStatus() throws {
        let store = OfflineStore(root: tempRoot())
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: 4)
        let staging = try stage(store, item.id, bytes: 20)
        OfflineFinalizer.apply(response: httpResponse(403, ["Content-Length": "20"]),
                               id: item.id, staging: staging, moved: true, received: 20,
                               store: store, clearResumeData: { _ in })
        XCTAssertEqual(store.items.first?.state, .failed(reason: "unauthorized"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: staging.path))
    }

    func testApplyFromResponseResumeUsesContentRange() throws {
        let store = OfflineStore(root: tempRoot())
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: 500)
        let staging = try stage(store, item.id, bytes: 500)
        OfflineFinalizer.apply(response: httpResponse(206, ["Content-Range": "bytes 200-499/500", "Content-Length": "300"]),
                               id: item.id, staging: staging, moved: true, received: 500,
                               store: store, clearResumeData: { _ in })
        XCTAssertEqual(store.items.first?.state, .completed(bytes: 500))
    }

    /// resumeAll runs on every scene-active transition, so it must not start a second
    /// task for an item already downloading. An id already live in the session is
    /// dropped; the rest resume. (Removing the `activeIDs` check makes the first
    /// assertion match the second, turning this red.)
    func testItemsToResumeDedupsActiveTasks() throws {
        let store = OfflineStore(root: tempRoot())
        let downloading = try store.enqueue(sampleVideo(id: "j1"), origin: "https://a.example", etag: nil, expectedBytes: 10)
        store.update(downloading.id, .downloading(received: 5, total: 10))
        let paused = try store.enqueue(sampleVideo(id: "j2"), origin: "https://a.example", etag: nil, expectedBytes: 10)
        store.update(paused.id, .paused)

        let resumed = Set(OfflinePolicy.itemsToResume(items: store.items, activeIDs: [downloading.id]).map(\.id))
        XCTAssertEqual(resumed, [paused.id])

        let all = Set(OfflinePolicy.itemsToResume(items: store.items, activeIDs: []).map(\.id))
        XCTAssertEqual(all, [downloading.id, paused.id])
    }

    /// Dedup aside, resumeAll skips the already-completed and terminal failures
    /// (expired/forbidden token) so a 401/403 never becomes a retry storm; a
    /// retryable network failure is still picked up.
    func testItemsToResumeSkipsCompletedAndTerminalFailures() throws {
        let store = OfflineStore(root: tempRoot())
        let done = try store.enqueue(sampleVideo(id: "j1"), origin: "https://a.example", etag: nil, expectedBytes: 4)
        store.update(done.id, .completed(bytes: 4))
        let forbidden = try store.enqueue(sampleVideo(id: "j2"), origin: "https://a.example", etag: nil, expectedBytes: 4)
        store.update(forbidden.id, .failed(reason: "unauthorized"))
        let retryable = try store.enqueue(sampleVideo(id: "j3"), origin: "https://a.example", etag: nil, expectedBytes: 4)
        store.update(retryable.id, .failed(reason: "network"))

        let resumed = Set(OfflinePolicy.itemsToResume(items: store.items, activeIDs: []).map(\.id))
        XCTAssertEqual(resumed, [retryable.id])
    }

    /// A duplicate/late task can finish after an item is already completed. apply
    /// must not move the duplicate's staging bytes over the good destination file:
    /// the destination keeps its original content, the staging leftover is dropped,
    /// and the state stays completed. (Removing the completed guard in apply lets the
    /// completed branch overwrite the destination, turning the content check red.)
    func testApplyDoesNotRegressCompletedItem() throws {
        let store = OfflineStore(root: tempRoot())
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: 4)
        let original = Data(repeating: 0xAA, count: 4)
        try original.write(to: store.fileURL(for: item))
        store.update(item.id, .completed(bytes: 4))
        // The duplicate finished successfully with different bytes (moved == true, a
        // valid 200 of the right length) — exactly the case that would otherwise
        // clobber the destination.
        let staging = store.stagingURL(for: item.id)
        try Data(repeating: 0xBB, count: 4).write(to: staging)
        OfflineFinalizer.apply(id: item.id, staging: staging, moved: true, received: 4,
                               statusCode: 200, contentRange: nil, contentLength: 4, etag: nil,
                               store: store, clearResumeData: { _ in })
        XCTAssertEqual(store.items.first?.state, .completed(bytes: 4))
        XCTAssertFalse(FileManager.default.fileExists(atPath: staging.path))
        XCTAssertEqual(try Data(contentsOf: store.fileURL(for: item)), original)
    }

    /// nextState enforces that completed is terminal: any proposed transition from a
    /// completed item is ignored; from any other state the proposal passes through.
    /// (Removing the completed short-circuit turns the first assertion red.)
    func testNextStateCompletedIsTerminal() {
        XCTAssertEqual(OfflinePolicy.nextState(current: .completed(bytes: 4), proposed: .paused), .completed(bytes: 4))
        XCTAssertEqual(OfflinePolicy.nextState(current: .completed(bytes: 4), proposed: .failed(reason: "network")), .completed(bytes: 4))
        XCTAssertEqual(OfflinePolicy.nextState(current: .downloading(received: 1, total: 4), proposed: .completed(bytes: 4)), .completed(bytes: 4))
        XCTAssertEqual(OfflinePolicy.nextState(current: .paused, proposed: .failed(reason: "network")), .failed(reason: "network"))
    }

    /// The store is the single choke point: every state write funnels through
    /// nextState, so a completed item cannot be regressed to paused or failed.
    func testStoreUpdateKeepsCompletedTerminal() throws {
        let store = OfflineStore(root: tempRoot())
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: 4)
        store.update(item.id, .completed(bytes: 4))
        store.update(item.id, .paused)
        store.update(item.id, .failed(reason: "network"))
        store.update(item.id, .downloading(received: 1, total: 4))
        XCTAssertEqual(store.items.first?.state, .completed(bytes: 4))
    }

    /// Resume dedup treats both the session's live task ids and the in-flight ids as
    /// active, so a task started an instant before the async snapshot is not started
    /// again. (Dropping inFlightIDs from the union turns this red.)
    func testActiveResumeIDsCombinesSessionAndInFlight() {
        XCTAssertEqual(OfflinePolicy.activeResumeIDs(sessionTaskIDs: ["a"], inFlightIDs: ["b"]), ["a", "b"])
        XCTAssertEqual(OfflinePolicy.activeResumeIDs(sessionTaskIDs: [], inFlightIDs: ["b"]), ["b"])
        XCTAssertEqual(OfflinePolicy.activeResumeIDs(sessionTaskIDs: ["a"], inFlightIDs: []), ["a"])
    }

    /// An id known only through the in-flight set (not yet in the session snapshot)
    /// still dedups its item out of the resume list, via the combined active set.
    func testItemsToResumeSkipsInFlightOnlyID() throws {
        let store = OfflineStore(root: tempRoot())
        let justStarted = try store.enqueue(sampleVideo(id: "j1"), origin: "https://a.example", etag: nil, expectedBytes: 10)
        store.update(justStarted.id, .downloading(received: 0, total: 10))
        let active = OfflinePolicy.activeResumeIDs(sessionTaskIDs: [], inFlightIDs: [justStarted.id])
        XCTAssertTrue(OfflinePolicy.itemsToResume(items: store.items, activeIDs: active).isEmpty)
    }

    // MARK: In-flight registry component

    /// The in-flight registry records started tasks and drops them when no longer
    /// live; its ids feed resume dedup via activeResumeIDs.
    func testInFlightRegisterAndClear() {
        var inFlight = OfflineInFlight()
        XCTAssertFalse(inFlight.contains("a"))
        inFlight.register("a")
        inFlight.register("b")
        XCTAssertTrue(inFlight.contains("a"))
        XCTAssertEqual(inFlight.ids, ["a", "b"])
        inFlight.clear("a")
        XCTAssertFalse(inFlight.contains("a"))
        XCTAssertEqual(inFlight.ids, ["b"])
    }

    /// A just-started id in the registry dedups its item out of the resume plan even
    /// before the session's async snapshot sees the task.
    func testInFlightIDsDedupResume() throws {
        let store = OfflineStore(root: tempRoot())
        let started = try store.enqueue(sampleVideo(id: "j1"), origin: "https://a.example", etag: nil, expectedBytes: 10)
        store.update(started.id, .downloading(received: 0, total: 10))
        var inFlight = OfflineInFlight()
        inFlight.register(started.id)
        let active = OfflinePolicy.activeResumeIDs(sessionTaskIDs: [], inFlightIDs: inFlight.ids)
        XCTAssertTrue(OfflinePolicy.itemsToResume(items: store.items, activeIDs: active).isEmpty)
    }

    // MARK: didCompleteWithError seam

    func testApplyErrorPausesWithResumeData() {
        let data = Data([1, 2, 3])
        XCTAssertEqual(OfflineFinalizer.applyError(currentState: .downloading(received: 1, total: 4), resumeData: data),
                       .pause(writeResumeData: data))
    }

    func testApplyErrorFailsWithoutResumeData() {
        XCTAssertEqual(OfflineFinalizer.applyError(currentState: .downloading(received: 1, total: 4), resumeData: nil),
                       .fail(reason: "network"))
    }

    /// completed is terminal: a late error from a duplicate task is ignored — no
    /// regress to paused/failed, no stale resume-data write. (Changing the completed
    /// case to .fail turns this red.)
    func testApplyErrorIgnoresCompleted() {
        XCTAssertEqual(OfflineFinalizer.applyError(currentState: .completed(bytes: 4), resumeData: Data([1])),
                       .ignore)
    }

    func testApplyErrorIgnoresMissingItem() {
        XCTAssertEqual(OfflineFinalizer.applyError(currentState: nil, resumeData: Data([1])), .ignore)
    }

    // MARK: Offline progress recorded locally (Task 9)

    /// Same rule as Video.resume: nothing to resume in the first 5s or past 95%.
    /// (Removing either bound turns this red.)
    func testResumeSecondsRuleMatchesWatched() {
        XCTAssertNil(OfflinePolicy.resumeSeconds(seconds: 3, duration: 100))
        XCTAssertEqual(OfflinePolicy.resumeSeconds(seconds: 50, duration: 100), 50)
        XCTAssertNil(OfflinePolicy.resumeSeconds(seconds: 96, duration: 100))
        XCTAssertEqual(OfflinePolicy.resumeSeconds(seconds: 50, duration: 0), 50)
    }

    func testRecordProgressUpsertsAndPersists() throws {
        let root = tempRoot()
        let store = OfflineStore(root: root)
        let item = try store.enqueue(sampleVideo(), origin: "https://a.example", etag: nil, expectedBytes: nil)
        store.recordProgress(id: item.id, seconds: 42, duration: 100, at: 1000)
        let reloaded = OfflineStore(root: root)
        XCTAssertEqual(reloaded.progress[item.id], OfflineProgress(seconds: 42, duration: 100, updatedAt: 1000, synced: false))
    }

    func testPendingProgressAndMarkSynced() throws {
        let root = tempRoot()
        let store = OfflineStore(root: root)
        let a = try store.enqueue(sampleVideo(id: "j1"), origin: "https://a.example", etag: nil, expectedBytes: nil)
        let b = try store.enqueue(sampleVideo(id: "j2"), origin: "https://a.example", etag: nil, expectedBytes: nil)
        store.recordProgress(id: a.id, seconds: 10, duration: 100, at: 1)
        store.recordProgress(id: b.id, seconds: 20, duration: 100, at: 2)
        XCTAssertEqual(Set(store.pendingProgress().map(\.id)), [a.id, b.id])
        store.markSynced([a.id])
        XCTAssertEqual(store.pendingProgress().map(\.id), [b.id])
        let reloaded = OfflineStore(root: root)
        XCTAssertEqual(reloaded.pendingProgress().map(\.id), [b.id])
    }

    func testOfflineResumeUsesRecordedPosition() throws {
        let store = OfflineStore(root: tempRoot())
        let video = sampleVideo()
        _ = try store.enqueue(video, origin: "https://a.example", etag: nil, expectedBytes: nil)
        let id = OfflineItem.makeID(origin: "https://a.example", jobId: video.job.id, position: video.position)
        store.recordProgress(id: id, seconds: 50, duration: 100, at: 1)
        XCTAssertEqual(store.offlineResume(for: video, origin: "https://a.example"), 50)
        store.recordProgress(id: id, seconds: 2, duration: 100, at: 2)
        XCTAssertNil(store.offlineResume(for: video, origin: "https://a.example"))
    }

    // MARK: Cleanup / retention (Task 10)

    func testOrphanFileNamesFindsUnknownOnly() {
        XCTAssertEqual(OfflinePolicy.orphanFileNames(onDisk: ["a", "b"], known: ["a"]), ["b"])
        XCTAssertEqual(OfflinePolicy.orphanFileNames(onDisk: ["a"], known: ["a", "x"]), [])
    }

    /// Deletes only orphan media inside the origin subdirs; never a known file, a
    /// nested dir, a symlink's external target, a file outside the root, or the
    /// root-level catalog/staging/resume files.
    func testReconcileDeletesOnlyOrphanMediaInSubdirs() throws {
        let fm = FileManager.default
        let root = tempRoot()
        let store = OfflineStore(root: root)
        let video = sampleVideo(id: "j1")
        let item = try store.enqueue(video, origin: "https://a.example", etag: nil, expectedBytes: 4)
        let known = store.fileURL(for: item)
        try Data(repeating: 1, count: 4).write(to: known)
        let originDir = known.deletingLastPathComponent()

        let orphan = originDir.appendingPathComponent("orphan.mp4")
        try Data(repeating: 2, count: 2).write(to: orphan)
        let traversal = originDir.appendingPathComponent("..evil.mp4")
        try Data(repeating: 2, count: 2).write(to: traversal)
        let nested = originDir.appendingPathComponent("nested", isDirectory: true)
        try fm.createDirectory(at: nested, withIntermediateDirectories: true)

        let external = root.deletingLastPathComponent().appendingPathComponent("external-\(UUID().uuidString).mp4")
        try Data(repeating: 3, count: 3).write(to: external)
        try fm.createSymbolicLink(at: originDir.appendingPathComponent("link.mp4"), withDestinationURL: external)

        let staging = store.stagingURL(for: item.id)
        try Data(repeating: 4, count: 1).write(to: staging)
        let resume = store.resumeDataURL(for: item.id)
        try Data(repeating: 5, count: 1).write(to: resume)

        store.reconcile()

        XCTAssertTrue(fm.fileExists(atPath: known.path))
        XCTAssertFalse(fm.fileExists(atPath: orphan.path))
        var isDir: ObjCBool = false
        XCTAssertTrue(fm.fileExists(atPath: nested.path, isDirectory: &isDir) && isDir.boolValue)
        XCTAssertTrue(fm.fileExists(atPath: external.path))   // symlink target outside root untouched
        XCTAssertTrue(fm.fileExists(atPath: staging.path))
        XCTAssertTrue(fm.fileExists(atPath: resume.path))
        XCTAssertTrue(fm.fileExists(atPath: store.catalogURL().path))
        try? fm.removeItem(at: external)
    }

    func testReconcileDropsStaleProgress() throws {
        let store = OfflineStore(root: tempRoot())
        let live = try store.enqueue(sampleVideo(id: "j1"), origin: "https://a.example", etag: nil, expectedBytes: nil)
        let gone = try store.enqueue(sampleVideo(id: "j2"), origin: "https://a.example", etag: nil, expectedBytes: nil)
        store.recordProgress(id: live.id, seconds: 10, duration: 100, at: 1)
        store.recordProgress(id: gone.id, seconds: 10, duration: 100, at: 1)
        // Removing an item leaves its progress entry behind until reconcile prunes it —
        // the real path by which progress goes stale (recordProgress itself refuses
        // unknown ids, see testRecordProgressIgnoresUnknownItem).
        try store.remove(gone.id)
        store.reconcile()
        XCTAssertNotNil(store.progress[live.id])
        XCTAssertNil(store.progress[gone.id])
    }

    /// recordProgress never creates a position from nothing: an id not in the catalog
    /// is ignored, so progress can't accumulate for a video that was never downloaded.
    /// (Removing the existence guard in recordProgress turns this red.)
    func testRecordProgressIgnoresUnknownItem() throws {
        let store = OfflineStore(root: tempRoot())
        store.recordProgress(id: "https://a.example|ghost/0", seconds: 10, duration: 100, at: 1)
        XCTAssertTrue(store.progress.isEmpty)
    }

    /// A corrupt catalog must never let cleanup wipe the downloaded files. `load`
    /// distinguishes corrupt from absent (marking `.unreadable`), preserves the corrupt
    /// bytes under a root-level `catalog.corrupt-*` name rather than overwriting them,
    /// and `reconcile` deletes nothing while unreadable. (Removing the `.loaded` guard
    /// in `reconcile` turns the file-survival assertion red.)
    func testZZCorruptCatalogDoesNotWipeFiles() throws {
        let fm = FileManager.default
        let root = tempRoot()
        // A healthy store with one completed download on disk.
        let store = OfflineStore(root: root)
        let video = sampleVideo(id: "j1")
        let item = try store.enqueue(video, origin: "https://a.example", etag: nil, expectedBytes: 4)
        let fileURL = store.fileURL(for: item)
        try Data(repeating: 1, count: 4).write(to: fileURL)
        store.update(item.id, .completed(bytes: 4))
        XCTAssertTrue(fm.fileExists(atPath: fileURL.path))

        // Corrupt the catalog with bytes that will not decode as JSON.
        try Data("this is not a valid catalog".utf8).write(to: store.catalogURL())

        // A fresh store loads it: must be flagged unreadable and arm recovery, not
        // silently emptied.
        let reloaded = OfflineStore(root: root)
        XCTAssertEqual(reloaded.catalogStatus, .unreadable)
        XCTAssertTrue(reloaded.needsRecovery)
        XCTAssertTrue(fm.fileExists(atPath: reloaded.recoveryMarkerURL().path))
        XCTAssertTrue(reloaded.items.isEmpty)  // could not decode
        // The corrupt bytes are preserved at the root (not overwritten), and the
        // original catalog.json has been moved aside.
        let preserved = try fm.contentsOfDirectory(at: root, includingPropertiesForKeys: nil)
            .filter { $0.lastPathComponent.hasPrefix("catalog.corrupt-") }
        XCTAssertEqual(preserved.count, 1)

        // Cleanup must NOT delete the downloaded file while recovery is armed.
        reloaded.reconcile()
        XCTAssertTrue(fm.fileExists(atPath: fileURL.path))
    }

    /// Catalog absent with files still on disk (e.g. the catalog was deleted by
    /// mistake): reconcile is conservative and deletes nothing, since those files may
    /// still be wanted. (The `.loaded` guard also covers the `.missing` case.)
    func testReconcileKeepsFilesWhenCatalogAbsent() throws {
        let fm = FileManager.default
        let root = tempRoot()
        let store = OfflineStore(root: root)
        let item = try store.enqueue(sampleVideo(id: "j1"), origin: "https://a.example", etag: nil, expectedBytes: 4)
        let fileURL = store.fileURL(for: item)
        try Data(repeating: 1, count: 4).write(to: fileURL)
        store.update(item.id, .completed(bytes: 4))
        // Simulate an accidental loss of the catalog while the media remains.
        try fm.removeItem(at: store.catalogURL())

        let reloaded = OfflineStore(root: root)
        XCTAssertEqual(reloaded.catalogStatus, .missing)
        XCTAssertTrue(reloaded.needsRecovery)  // catalog gone but media present ⇒ recover
        reloaded.reconcile()
        XCTAssertTrue(fm.fileExists(atPath: fileURL.path))
    }

    /// The residual-window fix: after a corrupt catalog, a later successful persist
    /// (a new download, a state update, recorded progress) must NOT re-enable the sweep.
    /// The recovery marker survives the persist, so reconcile still refuses to delete the
    /// pre-corruption file. (Clearing needsRecovery on persist turns this red.)
    func testRecoveryMarkerSurvivesPersistAndBlocksReconcile() throws {
        let fm = FileManager.default
        let root = tempRoot()
        let store = OfflineStore(root: root)
        let old = try store.enqueue(sampleVideo(id: "old"), origin: "https://a.example", etag: nil, expectedBytes: 4)
        let oldFile = store.fileURL(for: old)
        try Data(repeating: 1, count: 4).write(to: oldFile)
        store.update(old.id, .completed(bytes: 4))

        try Data("corrupt".utf8).write(to: store.catalogURL())
        let recovered = OfflineStore(root: root)
        XCTAssertTrue(recovered.needsRecovery)

        // A new download persists a fresh catalog (items no longer references the old
        // file) — exactly the write that used to re-arm the sweep.
        let new = try recovered.enqueue(sampleVideo(id: "new"), origin: "https://a.example", etag: nil, expectedBytes: 4)
        try Data(repeating: 2, count: 4).write(to: recovered.fileURL(for: new))
        recovered.update(new.id, .completed(bytes: 4))
        XCTAssertTrue(recovered.needsRecovery)  // persist did not clear recovery

        recovered.reconcile()
        XCTAssertTrue(fm.fileExists(atPath: oldFile.path))   // pre-corruption file survives
    }

    /// The user-confirmed recovery action sweeps the unaccountable files, then clears the
    /// marker and the preserved corrupt copies.
    func testCleanupUnrecognizedDeletesOrphansAndClearsMarker() throws {
        let fm = FileManager.default
        let root = tempRoot()
        let store = OfflineStore(root: root)
        let item = try store.enqueue(sampleVideo(id: "j1"), origin: "https://a.example", etag: nil, expectedBytes: 4)
        let file = store.fileURL(for: item)
        try Data(repeating: 1, count: 4).write(to: file)
        store.update(item.id, .completed(bytes: 4))

        try Data("corrupt".utf8).write(to: store.catalogURL())
        let recovered = OfflineStore(root: root)
        XCTAssertTrue(recovered.needsRecovery)
        XCTAssertEqual(recovered.items.count, 0)  // the file is now unaccountable

        recovered.cleanupUnrecognized()

        XCTAssertFalse(recovered.needsRecovery)
        XCTAssertFalse(fm.fileExists(atPath: recovered.recoveryMarkerURL().path))
        XCTAssertFalse(fm.fileExists(atPath: file.path))  // swept as unrecognized
        let corrupt = try fm.contentsOfDirectory(at: root, includingPropertiesForKeys: nil)
            .filter { $0.lastPathComponent.hasPrefix("catalog.corrupt-") }
        XCTAssertTrue(corrupt.isEmpty)
    }

    /// A fresh install (no catalog, no media on disk) is normal and must never arm
    /// recovery or write a marker.
    func testFirstInstallCreatesNoRecoveryMarker() throws {
        let fm = FileManager.default
        let root = tempRoot()
        let store = OfflineStore(root: root)
        XCTAssertFalse(store.needsRecovery)
        XCTAssertEqual(store.catalogStatus, .missing)
        XCTAssertFalse(fm.fileExists(atPath: store.recoveryMarkerURL().path))
    }

    /// Only the newest three preserved corrupt copies are kept.
    func testCorruptCatalogRetentionCapsAtThree() throws {
        let fm = FileManager.default
        let root = tempRoot()
        _ = OfflineStore(root: root)  // create the root
        for i in 0..<5 {
            try Data("corrupt \(i)".utf8).write(to: root.appendingPathComponent("catalog.json"))
            _ = OfflineStore(root: root)
        }
        let corrupt = try fm.contentsOfDirectory(at: root, includingPropertiesForKeys: nil)
            .filter { $0.lastPathComponent.hasPrefix("catalog.corrupt-") }
        XCTAssertEqual(corrupt.count, 3)
    }

    func testRemoveAllClearsFilesAndCatalog() throws {
        let fm = FileManager.default
        let root = tempRoot()
        let store = OfflineStore(root: root)
        let a = try store.enqueue(sampleVideo(id: "j1"), origin: "https://a.example", etag: nil, expectedBytes: 4)
        let b = try store.enqueue(sampleVideo(id: "j2"), origin: "https://a.example", etag: nil, expectedBytes: 4)
        try Data(repeating: 1, count: 4).write(to: store.fileURL(for: a))
        try Data(repeating: 1, count: 4).write(to: store.fileURL(for: b))
        store.recordProgress(id: a.id, seconds: 10, duration: 100, at: 1)

        try store.removeAll()

        XCTAssertTrue(store.items.isEmpty)
        XCTAssertTrue(store.progress.isEmpty)
        XCTAssertFalse(fm.fileExists(atPath: store.fileURL(for: a).path))
        XCTAssertFalse(fm.fileExists(atPath: store.fileURL(for: b).path))
        XCTAssertTrue(fm.fileExists(atPath: root.path))
        let excluded = try root.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup
        XCTAssertEqual(excluded, true)
    }
}

#endif
