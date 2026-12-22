// Offline downloads — background URLSession wiring.
//
// Thin by design: every testable decision lives in OfflinePolicy / OfflineFinalizer
// / OfflineStore. This file only drives a background URLSession (download tasks
// only, as the platform requires) and funnels its callbacks into the store on the
// main queue. Background-session behaviour itself is verified on-device.
//
// Gated by OFFLINE_DOWNLOADS, so it is absent from the default build. The single
// background session is created only when the app instantiates this type (never
// in unit tests, which exercise OfflineFinalizer directly).
#if OFFLINE_DOWNLOADS

import Foundation

/// Decides the terminal state of a finished transfer from the bytes received vs.
/// the expected size. Pure, so it is unit-testable without a session — which
/// matters because a *background* URLSession ignores custom URLProtocol, so the
/// delegate can't be driven by a fake protocol in a unit test. The delegate is a
/// thin caller of `outcome(...)`; these functions carry every decision instead.
enum OfflineFinalizer {
    /// The terminal outcome the delegate applies to a finished transfer.
    enum Outcome: Equatable {
        case completed(bytes: Int64)
        case failed(reason: String)
    }

    /// 200 (full) and 206 (ranged resume) carry the real file; anything else is an
    /// error page, not the media.
    static func isSuccessStatus(_ code: Int) -> Bool { code == 200 || code == 206 }

    /// A stable failure reason for a non-success status. 401/403 are terminal
    /// (expired/forbidden token) so the caller must not auto-retry them.
    static func failureReason(forStatus code: Int) -> String {
        switch code {
        case 401, 403: return "unauthorized"
        default: return "server_\(code)"
        }
    }

    /// Whether a failure reason is terminal and must not be auto-resumed (avoids a
    /// retry storm against an expired/forbidden token).
    static func isTerminalFailure(_ reason: String) -> Bool { reason == "unauthorized" }

    /// The resource's full length from a Content-Range value ("bytes 0-99/500" →
    /// 500); nil for "*" or a malformed value.
    static func totalFromContentRange(_ value: String?) -> Int64? {
        guard let value, let slash = value.lastIndex(of: "/") else { return nil }
        let total = value[value.index(after: slash)...].trimmingCharacters(in: .whitespaces)
        return Int64(total)
    }

    /// The authoritative *full* length of the resource. Content-Range wins (its
    /// total is right for both 200 and 206). On a plain 200 the Content-Length is
    /// the full length. On a 206 without Content-Range, Content-Length is only the
    /// remaining slice, so fall back to the stored expected size rather than trust
    /// it — otherwise a resumed download looks "incomplete" and gets deleted.
    static func expectedTotal(statusCode: Int, contentRange: String?, contentLength: Int64?, storedExpected: Int64?) -> Int64? {
        if let fromRange = totalFromContentRange(contentRange) { return fromRange }
        if statusCode == 200, let contentLength, contentLength >= 0 { return contentLength }
        return storedExpected
    }

    static func finalize(received: Int64, expected: Int64?) -> OfflineState {
        if let expected, expected > 0, received != expected {
            return .failed(reason: "incomplete")
        }
        return .completed(bytes: received)
    }

    /// The whole decision for a finished transfer: reject error-status bodies, then
    /// verify the received bytes against the true full length.
    static func outcome(statusCode: Int, contentRange: String?, contentLength: Int64?,
                        storedExpected: Int64?, receivedBytes: Int64) -> Outcome {
        guard isSuccessStatus(statusCode) else { return .failed(reason: failureReason(forStatus: statusCode)) }
        let expected = expectedTotal(statusCode: statusCode, contentRange: contentRange,
                                     contentLength: contentLength, storedExpected: storedExpected)
        switch finalize(received: receivedBytes, expected: expected) {
        case .completed(let bytes): return .completed(bytes: bytes)
        default: return .failed(reason: "incomplete")
        }
    }

    /// Applies a finished transfer to disk and the store: a kept outcome moves the
    /// staging file to its destination and marks the item completed; a rejected
    /// outcome removes the staging file and marks it failed. This is the injectable
    /// seam the background delegate calls — it is pure of URLSession, so a test can
    /// drive the whole move/fail path with a temp store and a staging file, with no
    /// background session (which a unit test can't run).
    static func apply(id: String, staging: URL, moved: Bool, received: Int64,
                      statusCode: Int, contentRange: String?, contentLength: Int64?, etag: String?,
                      store: OfflineStore, clearResumeData: (String) -> Void,
                      fileManager: FileManager = .default) {
        let fm = fileManager
        guard let item = store.items.first(where: { $0.id == id }) else {
            try? fm.removeItem(at: staging)
            return
        }
        // A completed item's file is already in place; a redundant/late task (a
        // duplicate from a repeated resumeAll, a superseded retry) must not move its
        // own staging bytes over the good destination file. Drop the staging leftover
        // and keep the completed download. (store.update enforces the same no-regress
        // rule for the state; this guard additionally protects the destination file.
        // Removing it lets the duplicate overwrite the destination — the apply test
        // goes red.)
        if case .completed = item.state {
            try? fm.removeItem(at: staging)
            return
        }
        guard moved else {
            store.update(id, .failed(reason: "write_failed"))
            return
        }
        switch outcome(statusCode: statusCode, contentRange: contentRange, contentLength: contentLength,
                       storedExpected: item.expectedBytes, receivedBytes: received) {
        case .failed(let reason):
            // Error page or truncated body: never keep it. Clear resume data; a
            // terminal reason (401/403) also keeps resumeAll from retrying.
            try? fm.removeItem(at: staging)
            clearResumeData(id)
            store.update(id, .failed(reason: reason))
        case .completed(let bytes):
            let destination = store.fileURL(for: item)
            try? fm.createDirectory(at: destination.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? fm.removeItem(at: destination)
            guard (try? fm.moveItem(at: staging, to: destination)) != nil else {
                store.update(id, .failed(reason: "write_failed"))
                return
            }
            clearResumeData(id)
            store.setETag(etag, for: id)
            store.update(id, .completed(bytes: bytes))
        }
    }

    /// Adapter the background delegate calls: pulls the status and length headers
    /// from the response, then applies. Separated and testable with a constructed
    /// HTTPURLResponse, since the delegate itself can't run in a unit test.
    static func apply(response: HTTPURLResponse?, id: String, staging: URL, moved: Bool, received: Int64,
                      store: OfflineStore, clearResumeData: (String) -> Void, fileManager: FileManager = .default) {
        apply(id: id, staging: staging, moved: moved, received: received,
              statusCode: response?.statusCode ?? 0,
              contentRange: response?.value(forHTTPHeaderField: "Content-Range"),
              contentLength: response?.value(forHTTPHeaderField: "Content-Length").flatMap { Int64($0) },
              etag: response?.value(forHTTPHeaderField: "ETag"),
              store: store, clearResumeData: clearResumeData, fileManager: fileManager)
    }

    /// What the delegate should do when a transfer *fails* (didCompleteWithError).
    enum ErrorOutcome: Equatable {
        case ignore                       // item gone, or already completed (terminal)
        case pause(writeResumeData: Data) // retryable; keep the resume data
        case fail(reason: String)
    }

    /// The decision for a failed transfer, from the item's current state and whether
    /// the error carried resume data. Pure/session-free so the completed-is-terminal
    /// and no-stale-resume-file rules are unit-testable with mutation, rather than
    /// living untested inside the background delegate. A completed item is terminal:
    /// a late error from a duplicate/superseded task is ignored (no regress to paused
    /// or failed, and no stale resume-data file written). (Changing the completed
    /// case to `.fail` makes testApplyErrorIgnoresCompleted red.)
    static func applyError(currentState: OfflineState?, resumeData: Data?) -> ErrorOutcome {
        guard let currentState else { return .ignore }
        if case .completed = currentState { return .ignore }
        if let resumeData { return .pause(writeResumeData: resumeData) }
        return .fail(reason: "network")
    }
}

final class OfflineDownloader: NSObject {
    static let sessionIdentifier = "app.reelden.mobile.offline"

    private let store: OfflineStore
    private let tokens: TokenStoring
    /// Ids of tasks started this session that may not yet appear in the session's
    /// async task snapshot. Unioned with that snapshot in `resumeAll` so a task
    /// started an instant earlier is not started again. Touched only on the main
    /// queue (every mutation is in a main-queue body), matching the store convention.
    private var inFlight = OfflineInFlight()
    /// Set from the app's background-events hook; called once the session finishes
    /// delivering events after a relaunch.
    var backgroundCompletionHandler: (() -> Void)?

    private lazy var session: URLSession = {
        let config = URLSessionConfiguration.background(withIdentifier: Self.sessionIdentifier)
        config.isDiscretionary = false
        config.sessionSendsLaunchEvents = true
        config.allowsCellularAccess = true
        return URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }()

    init(store: OfflineStore, tokens: TokenStoring = KeychainTokenStore()) {
        self.store = store
        self.tokens = tokens
        super.init()
        _ = session  // bind the delegate so restored tasks report in after relaunch
    }

    // MARK: Control (call on the main queue)

    /// Begins downloading a library video for offline playback.
    func start(_ video: Video, origin: String) {
        let id = OfflineItem.makeID(origin: origin, jobId: video.job.id, position: video.position)
        let item = store.items.first { $0.id == id }
            ?? (try? store.enqueue(video, origin: origin, etag: nil, expectedBytes: nil))
        guard let item else { return }
        startTask(for: item, resumeData: nil)
    }

    /// Pauses a running download, keeping resume data so it can continue later.
    func pause(_ id: String) {
        session.getTasksWithCompletionHandler { _, _, downloads in
            for task in downloads where task.taskDescription == id {
                task.cancel(byProducingResumeData: { data in
                    DispatchQueue.main.async {
                        self.inFlight.clear(id)
                        if let data { self.writeResumeData(data, for: id) }
                        self.store.update(id, .paused)
                    }
                })
            }
        }
    }

    /// Cancels and removes a download, with any partial file and resume data.
    func cancelAndRemove(_ id: String) {
        session.getTasksWithCompletionHandler { _, _, downloads in
            for task in downloads where task.taskDescription == id { task.cancel() }
        }
        inFlight.clear(id)
        clearResumeData(for: id)
        try? store.remove(id)
    }

    /// Resumes items worth continuing (on launch or when back online). Called on
    /// every scene-active transition, so it first asks the session which tasks are
    /// already live and dedups against them (`OfflinePolicy.itemsToResume`): without
    /// this, each return to the foreground would start a second task for an in-flight
    /// item, and the later duplicate (finishing with no moved file) could overwrite a
    /// completed item and waste traffic. It also skips the already-completed and
    /// terminal failures (e.g. an expired token), so a 401/403 never becomes a retry
    /// storm. A still-retryable failure (network) is picked up.
    func resumeAll() {
        session.getTasksWithCompletionHandler { _, _, downloads in
            let sessionIDs = Set(downloads.compactMap { $0.taskDescription })
            DispatchQueue.main.async {
                let activeIDs = OfflinePolicy.activeResumeIDs(sessionTaskIDs: sessionIDs, inFlightIDs: self.inFlight.ids)
                for item in OfflinePolicy.itemsToResume(items: self.store.items, activeIDs: activeIDs) {
                    self.startTask(for: item, resumeData: self.readResumeData(for: item.id))
                }
            }
        }
    }

    private func startTask(for item: OfflineItem, resumeData: Data?) {
        let task: URLSessionDownloadTask
        if let resumeData {
            task = session.downloadTask(withResumeData: resumeData)
        } else if let request = request(for: item) {
            task = session.downloadTask(with: request)
        } else {
            store.update(item.id, .failed(reason: "no_token"))
            return
        }
        task.taskDescription = item.id
        inFlight.register(item.id)  // visible to resumeAll before the session snapshot catches up
        store.update(item.id, .downloading(received: 0, total: item.expectedBytes ?? 0))
        task.resume()
    }

    /// Rebuilds the authenticated request from the stored item alone (no `Video`),
    /// so a background task can be recreated after a relaunch.
    private func request(for item: OfflineItem) -> URLRequest? {
        guard !item.sourcePath.isEmpty,
              let url = URL(string: item.origin + item.sourcePath),
              let token = tokens.token(forOrigin: item.origin), !token.isEmpty else { return nil }
        var request = URLRequest(url: url)
        request.httpShouldHandleCookies = false
        request.setValue("\(SharedStore.cookie)=\(token)", forHTTPHeaderField: "Cookie")
        return request
    }

    // MARK: Resume-data persistence

    private func writeResumeData(_ data: Data, for id: String) { try? data.write(to: store.resumeDataURL(for: id), options: .atomic) }
    private func readResumeData(for id: String) -> Data? { try? Data(contentsOf: store.resumeDataURL(for: id)) }
    private func clearResumeData(for id: String) { try? FileManager.default.removeItem(at: store.resumeDataURL(for: id)) }
}

// MARK: - URLSessionDownloadDelegate (background queue)

extension OfflineDownloader: URLSessionDownloadDelegate {
    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask,
                    didWriteData bytesWritten: Int64, totalBytesWritten: Int64, totalBytesExpectedToWrite: Int64) {
        guard let id = downloadTask.taskDescription else { return }
        DispatchQueue.main.async { self.store.update(id, .downloading(received: totalBytesWritten, total: totalBytesExpectedToWrite)) }
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        // The temp file is deleted when this returns, so move it to the staging path
        // (derived from the id alone, so this is safe off the main queue) now; the
        // outcome (status/length checks, move or delete) is applied on main. A
        // download task calls this even for a 4xx/5xx — the error page is the body —
        // so the response's status gates whether the body is kept.
        guard let id = downloadTask.taskDescription else { return }
        let staging = store.stagingURL(for: id)
        let fm = FileManager.default
        try? fm.removeItem(at: staging)
        let moved = (try? fm.moveItem(at: location, to: staging)) != nil
        let received = ((try? fm.attributesOfItem(atPath: staging.path))?[.size] as? NSNumber)?.int64Value ?? 0
        let response = downloadTask.response as? HTTPURLResponse
        DispatchQueue.main.async {
            self.inFlight.clear(id)
            OfflineFinalizer.apply(response: response, id: id, staging: staging, moved: moved, received: received,
                                   store: self.store, clearResumeData: { self.clearResumeData(for: $0) })
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let id = task.taskDescription, let error else { return }  // success handled above
        let resumeData = (error as NSError).userInfo[NSURLSessionDownloadTaskResumeData] as? Data
        DispatchQueue.main.async {
            self.inFlight.clear(id)
            switch OfflineFinalizer.applyError(currentState: self.store.items.first(where: { $0.id == id })?.state,
                                               resumeData: resumeData) {
            case .ignore:
                break
            case .pause(let data):
                self.writeResumeData(data, for: id)
                self.store.update(id, .paused)
            case .fail(let reason):
                self.store.update(id, .failed(reason: reason))
            }
        }
    }

    func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
        DispatchQueue.main.async {
            self.backgroundCompletionHandler?()
            self.backgroundCompletionHandler = nil
        }
    }
}

#endif
