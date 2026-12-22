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
/// the expected size. Pure, so it is unit-testable without a session.
enum OfflineFinalizer {
    static func finalize(received: Int64, expected: Int64?) -> OfflineState {
        if let expected, expected > 0, received != expected {
            return .failed(reason: "incomplete")
        }
        return .completed(bytes: received)
    }
}

final class OfflineDownloader: NSObject {
    static let sessionIdentifier = "app.reelden.mobile.offline"

    private let store: OfflineStore
    private let tokens: TokenStoring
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
        clearResumeData(for: id)
        try? store.remove(id)
    }

    /// Resumes every not-yet-completed item (on launch or when back online).
    func resumeAll() {
        for item in store.items {
            if case .completed = item.state { continue }
            startTask(for: item, resumeData: readResumeData(for: item.id))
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
        // The temp file is deleted when this returns, so move it out now. The
        // staging path is derived from the id alone (no mutable store state), so
        // this is safe off the main queue; finalize runs on main.
        guard let id = downloadTask.taskDescription else { return }
        let staging = store.stagingURL(for: id)
        let fm = FileManager.default
        try? fm.removeItem(at: staging)
        let moved = (try? fm.moveItem(at: location, to: staging)) != nil
        let attrs = try? fm.attributesOfItem(atPath: staging.path)
        let received = (attrs?[.size] as? NSNumber)?.int64Value ?? 0
        let count = downloadTask.countOfBytesExpectedToReceive  // -1 when unknown
        let etag = (downloadTask.response as? HTTPURLResponse)?.value(forHTTPHeaderField: "ETag")
        DispatchQueue.main.async {
            self.finish(id: id, staging: staging, moved: moved, received: received,
                        countExpected: count, etag: etag)
        }
    }

    private func finish(id: String, staging: URL, moved: Bool, received: Int64, countExpected: Int64, etag: String?) {
        let fm = FileManager.default
        guard let item = store.items.first(where: { $0.id == id }) else {
            try? fm.removeItem(at: staging)
            return
        }
        let destination = store.fileURL(for: item)
        try? fm.createDirectory(at: destination.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? fm.removeItem(at: destination)
        guard moved, (try? fm.moveItem(at: staging, to: destination)) != nil else {
            store.update(id, .failed(reason: "write_failed"))
            return
        }
        let expected: Int64? = countExpected >= 0 ? countExpected : item.expectedBytes
        let state = OfflineFinalizer.finalize(received: received, expected: expected)
        if case .failed = state { try? fm.removeItem(at: destination) }
        clearResumeData(for: id)
        store.setETag(etag, for: id)
        store.update(id, state)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let id = task.taskDescription, let error else { return }  // success handled above
        let resumeData = (error as NSError).userInfo[NSURLSessionDownloadTaskResumeData] as? Data
        DispatchQueue.main.async {
            if let resumeData {
                self.writeResumeData(resumeData, for: id)
                self.store.update(id, .paused)
            } else if let item = self.store.items.first(where: { $0.id == id }) {
                if case .completed = item.state { return }
                self.store.update(id, .failed(reason: "network"))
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
