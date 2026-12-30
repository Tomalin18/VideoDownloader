import Foundation
import Darwin
import CryptoKit
import UserNotifications

// The extension and containing app exchange a durable manifest, never a credential.
// A separate background session per file lets iOS hand ownership to the app.
struct Outbox: Codable, Identifiable {
    static let group = "group.app.reelden.mobile"
    static let block = 720 * 1024
    static let prefix = "app.reelden.mobile.share.transfer."
    static var root: URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)?.appendingPathComponent("Outbox")
    }
    let id: String
    let origin: String
    let device: Data
    let name: String
    let mode: String
    let size: Int
    var hash: String
    var local: String?
    var pin: String?
    var count: Int { max(1, (size + Self.block - 1) / Self.block) }
    var directory: URL { Self.root!.appendingPathComponent(id) }
    var source: URL { directory.appendingPathComponent("source") }
    var paused: Bool { FileManager.default.fileExists(atPath: directory.appendingPathComponent("paused").path) }

    static func read(_ id: String) -> Outbox? {
        guard let url = root?.appendingPathComponent(id).appendingPathComponent("job"),
              let data = try? Data(contentsOf: url),
              let job = try? JSONDecoder().decode(Self.self, from: data), job.id == id else { return nil }
        return job
    }

    static func pending(_ origin: String, _ token: String) -> [Self] {
        guard let root, let ids = try? FileManager.default.contentsOfDirectory(atPath: root.path) else { return [] }
        return ids.compactMap(read).filter { $0.origin == origin && $0.matches(token) }
    }

    func matches(_ token: String) -> Bool { device == Data(SHA256.hash(data: Data(token.utf8))) }

    static func stage(_ url: URL, name: String, mode: String, origin: String, token: String) async throws -> Self {
        guard let root, !name.isEmpty, name.rangeOfCharacter(from: .controlCharacters) == nil, origin.hasPrefix("https://"), name.utf8.count <= 240, !name.hasPrefix("."),
              !name.contains(":"), !name.contains("\\"), !name.contains("/") else { throw URLError(.badURL) }
        let id = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        // Publish the source and its manifest together, before hashing or network I/O.
        // A killed extension leaves a recoverable job, never an empty hash on the wire.
        let dir = root.appendingPathComponent(".staging-" + id, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        do {
            var resource = dir
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try resource.setResourceValues(values)
            let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize
            guard let size, size <= 16 * 1024 * 1024 * 1024 else { throw URLError(.dataLengthExceedsMaximum) }
            let job = Outbox(id: id, origin: origin, device: Data(SHA256.hash(data: Data(token.utf8))),
                             name: name, mode: mode, size: size, hash: "")
            try JSONEncoder().encode(job).write(to: dir.appendingPathComponent("job"), options: .atomic)
            try FileManager.default.moveItem(at: url, to: dir.appendingPathComponent("source"))
            try FileManager.default.moveItem(at: dir, to: job.directory)
            return job
        } catch {
            try? FileManager.default.removeItem(at: dir)
            throw error
        }
    }

    private func digest() throws -> String {
        let file = try FileHandle(forReadingFrom: source)
        defer { try? file.close() }
        var hash = SHA256()
        var total = 0
        while true {
            try Task.checkCancellation()
            let n = try autoreleasepool { () throws -> Int in
                let bytes = try file.read(upToCount: Self.block) ?? Data()
                hash.update(data: bytes)
                return bytes.count
            }
            if n == 0 { break }
            total += n
        }
        guard total == size else { throw URLError(.cannotDecodeContentData) }
        return hash.finalize().map { String(format: "%02x", $0) }.joined()
    }

    // The app and share extension can wake at the same time. A process exit
    // releases the lock, so recovery never has to guess whether a lock is stale.
    func submit(token: String, received: Set<Int> = []) async throws {
        guard matches(token) else { throw URLError(.userAuthenticationRequired) }
        let lock = open(directory.appendingPathComponent(".prepare").path,
                        O_CREAT | O_RDWR | O_EXLOCK | O_NONBLOCK, 0o600)
        guard lock >= 0 else {
            if errno == EWOULDBLOCK { return }
            throw URLError(.cannotCreateFile)
        }
        defer { close(lock) }
        guard var current = Self.read(id), current.matches(token) else { throw URLError(.fileDoesNotExist) }
        if current.hash.isEmpty {
            do {
                current.hash = try current.digest()
                await current.chooseRoute(token)
                try JSONEncoder().encode(current).write(to: directory.appendingPathComponent("job"), options: .atomic)
            } catch {
                try? Data().write(to: directory.appendingPathComponent("paused"))
                throw error
            }
        }
        await FileUpload.connect(current, token: token).start(received: received)
    }

    func request(_ path: String, token: String, lan: Bool = false) -> URLRequest {
        let target = lan ? (local ?? origin) : origin
        var req = URLRequest(url: URL(string: target + path)!)
        req.httpShouldHandleCookies = false
        req.setValue("__Host-video-device=\(token)", forHTTPHeaderField: "Cookie")
        req.setValue(target, forHTTPHeaderField: "Origin")
        return req
    }

    private mutating func chooseRoute(_ token: String) async {
        var req = request("/api/lan", token: token)
        req.timeoutInterval = 3
        guard let (data, _) = try? await URLSession.shared.data(for: req),
              let descriptor = try? JSONDecoder().decode(LanDescriptor.self, from: data) else { return }
        let session = URLSession(configuration: .ephemeral, delegate: LanPinningDelegate(pinned: descriptor.fingerprint), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        for candidate in LanAccess.candidates(descriptor).prefix(3) {
            guard let url = URL(string: candidate + "/api/labels") else { continue }
            let probe = URLRequest(url: url, timeoutInterval: 1)
            if let (_, response) = try? await session.data(for: probe), (response as? HTTPURLResponse)?.statusCode == 200 {
                local = candidate
                pin = descriptor.fingerprint
                return
            }
        }
    }
}

// Serial delegate queue. Maintain a bounded window of disk-backed requests so
// staging a multi-GB recording doesn't require a second full base64 copy.
final class FileUpload: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
    private let job: Outbox
    private let token: String
    private var finish: (() -> Void)?
    private var session: URLSession!
    private var useLAN: Bool
    private var outcome: String?
    private var retries = [String: Int]()
    private let window = 12

    private static let lock = NSLock()
    private static var active = [String: FileUpload]()

    @discardableResult
    static func connect(_ job: Outbox, token: String, finish: (() -> Void)? = nil) -> FileUpload {
        lock.lock()
        defer { lock.unlock() }
        if let current = active[job.id] {
            if let finish { current.finish = finish }
            return current
        }
        let upload = FileUpload(job, token: token, finish: finish)
        active[job.id] = upload
        return upload
    }

    func urlSession(_ session: URLSession, didBecomeInvalidWithError error: Error?) {
        Self.lock.lock()
        if Self.active[job.id] === self { Self.active[job.id] = nil }
        Self.lock.unlock()
        completeEvents()
    }

    private init(_ job: Outbox, token: String, finish: (() -> Void)? = nil) {
        self.job = job
        self.token = token
        self.finish = finish
        useLAN = job.local != nil
        super.init()
        let config = URLSessionConfiguration.background(withIdentifier: Outbox.prefix + job.id)
        config.sharedContainerIdentifier = Outbox.group
        config.httpMaximumConnectionsPerHost = 3
        config.timeoutIntervalForResource = 3600
        config.httpShouldSetCookies = false
        session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }

    private var acknowledged = Set<Int>()

    func start(received: Set<Int> = []) async {
        await withCheckedContinuation { ready in
            schedule(received: received) { ready.resume() }
        }
    }

    private func schedule(received: Set<Int>, ready: @escaping () -> Void) {
        session.getAllTasks { [self] tasks in
            defer { ready() }
            guard tasks.isEmpty, Outbox.read(job.id) != nil else { return }
            if received.count == job.count {
                try? FileManager.default.removeItem(at: job.directory.appendingPathComponent("paused"))
                poll()
                return
            }
            acknowledged = received
            for lane in 0..<min(window, job.count) {
                try? FileManager.default.removeItem(at: job.directory.appendingPathComponent("lane-\(lane)"))
            }
            try? FileManager.default.removeItem(at: job.directory.appendingPathComponent("paused"))
            for lane in 0..<min(window, job.count) {
                let next = stride(from: lane, to: job.count, by: window).first { !received.contains($0) }
                if let next { enqueue(next) } else { completeLane(lane) }
            }
        }
    }

    // The app and the share extension can run in different processes. Serialize
    // the URLSession file handoff with removal of the staged files in either one.
    // Do not take the preparation lock: it is held while start() awaits scheduling.
    private func withHandoffLock(_ operation: () -> Void) {
        let fd = open(job.directory.appendingPathComponent(".handoff").path,
                      O_CREAT | O_RDWR | O_EXLOCK | O_CLOEXEC, 0o600)
        guard fd >= 0 else { return } // Cancellation may already have removed the directory.
        defer { close(fd) }
        operation()
    }

    private func discardStagedFiles() {
        withHandoffLock {
            try? FileManager.default.removeItem(at: job.directory)
        }
    }

    func cancel() async {
        // Waiting for a share-extension handoff must not block the main thread.
        await Task.detached { self.cancelNow() }.value
    }

    private func cancelNow() {
        discardStagedFiles()
        session.invalidateAndCancel()
    }

    private func enqueue(_ index: Int, delay: TimeInterval = 0) {
        guard !job.hash.isEmpty, !job.paused, Outbox.read(job.id) != nil else { return }
        do {
            let url = job.directory.appendingPathComponent("block-\(index)")
            if !FileManager.default.fileExists(atPath: url.path) {
                try autoreleasepool {
                    let file = try FileHandle(forReadingFrom: job.source)
                    defer { try? file.close() }
                    try file.seek(toOffset: UInt64(index * Outbox.block))
                    let data = try file.read(upToCount: Outbox.block) ?? Data()
                    let body: [String: Any] = ["id": job.id, "name": job.name, "mode": job.mode, "hash": job.hash,
                                               "size": job.size, "n": index, "data": data.base64EncodedString()]
                    try JSONSerialization.data(withJSONObject: body, options: .withoutEscapingSlashes).write(to: url, options: .atomic)
                }
            }
            var req = job.request("/api/transfers", token: token, lan: useLAN)
            req.httpMethod = "POST"
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            // uploadTask(fromFile:) raises an Objective-C exception for a missing
            // file. Cancellation can occur while the block above is being encoded.
            withHandoffLock {
                guard Outbox.read(job.id) != nil, !job.paused,
                      FileManager.default.isReadableFile(atPath: url.path) else { return }
                let task = session.uploadTask(with: req, fromFile: url)
                task.taskDescription = String(index)
                if delay > 0 { task.earliestBeginDate = Date().addingTimeInterval(delay) }
                task.resume()
            }
        } catch { pause() }
    }

    private func pause() {
        try? Data().write(to: job.directory.appendingPathComponent("paused"))
        session.invalidateAndCancel()
    }

    private func completeLane(_ lane: Int) {
        func marker(_ i: Int) -> URL { job.directory.appendingPathComponent("lane-\(i)") }
        do { try Data().write(to: marker(lane)) } catch { pause(); return }
        if (0..<min(window, job.count)).allSatisfy({ FileManager.default.fileExists(atPath: marker($0).path) }) {
            poll()
        }
    }

    private func poll(_ delay: TimeInterval = 0) {
        guard Outbox.read(job.id) != nil, !job.paused else { return }
        outcome = nil
        let task = session.downloadTask(with: job.request("/api/transfers/\(job.id)/wait", token: token, lan: useLAN))
        task.taskDescription = "wait"
        if delay > 0 { task.earliestBeginDate = Date().addingTimeInterval(delay) }
        task.resume()
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        outcome = (try? JSONDecoder().decode([String:String].self, from: Data(contentsOf: location)))?["status"]
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard (error as? URLError)?.code != .cancelled, let key = task.taskDescription, Outbox.read(job.id) != nil, !job.paused else { return }
        let status = (task.response as? HTTPURLResponse)?.statusCode ?? 0
        guard status == 200, error == nil else {
            let attempt = retries[key, default: 0]
            let localFailure = job.local != nil && task.originalRequest?.url?.host == job.local.flatMap({ URL(string: $0)?.host })
            if !localFailure && (attempt >= 6 || (400..<500).contains(status)) { pause(); return }
            let delay = localFailure ? 0 : min(300, 5 * pow(2, Double(attempt)))
            useLAN = false
            retries[key] = attempt + 1
            if let index = Int(key) { enqueue(index, delay: delay) } else { poll(delay) }
            return
        }
        retries[key] = nil
        if let index = Int(key) {
            try? FileManager.default.removeItem(at: job.directory.appendingPathComponent("block-\(index)"))
            var next = index + window
            while acknowledged.contains(next) { next += window }
            if next < job.count { enqueue(next) } else { completeLane(index % window) }
        } else if let outcome, ["done","failed","cancelled"].contains(outcome) {
            if outcome != "cancelled" {
                let content = UNMutableNotificationContent()
                content.title = NSLocalizedString("transfer." + outcome, comment: "")
                content.body = job.name
                UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: job.id, content: content, trigger: nil))
            }
            discardStagedFiles()
            session.finishTasksAndInvalidate()
        } else { poll() }
    }

    func urlSession(_ session: URLSession, didReceive challenge: URLAuthenticationChallenge,
                    completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        if let local = job.local, let pin = job.pin, challenge.protectionSpace.host == URL(string: local)?.host {
            LanPinningDelegate(pinned: pin).urlSession(session, didReceive: challenge, completionHandler: completionHandler)
        } else { completionHandler(.performDefaultHandling, nil) }
    }

    func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
        completeEvents()
    }

    private func completeEvents() {
        Self.lock.lock()
        let callback = finish
        finish = nil
        Self.lock.unlock()
        DispatchQueue.main.async { callback?() }
    }
}
