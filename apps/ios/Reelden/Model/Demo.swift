// Demo mode: a self-contained sample library so Reelden can be explored (and App
// Store review can run the whole flow) without pairing a real computer.
//
// Everything here stays on the device. The demo host is never contacted over the
// network: `API` and the share extension recognise `Demo.origin` and answer from
// this in-memory store instead of making any request. Playback uses a bundled
// sample clip (`demo-sample.mp4`), generated locally, not downloaded from anywhere.
// Demo mode touches no backend, no relay, no payment and no credentials.
//
// The sample library behaves like the real host (crates/engine/src/manage.rs):
// deleting a video removes it, renaming a folder/category moves its videos, and
// deleting a non-empty folder/category is refused with the host's error code.

import AVFoundation
import Foundation

enum Demo {
    /// Sentinel host. Recognised everywhere by `Host.isDemo`; never dialled.
    static let origin = "https://demo.reelden.app"
    static let token = "demo"
    static var host: Host { Host(origin: origin, token: token) }

    /// Length of the bundled sample clip, in seconds. Seed watch positions stay
    /// within this so the demo's "continue watching" seeks to a valid point.
    static let sampleSeconds: Double = 30

    /// Entry points a reviewer can use from the pairing screen's paste field.
    static func isTrigger(_ text: String) -> Bool {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return t == "demo" || t == "reelden://demo" || t == "videodownloader://demo"
    }

    /// The bundled sample clip every demo video plays (local file, no network).
    static var sampleVideoURL: URL? {
        Bundle.main.url(forResource: "demo-sample", withExtension: "mp4")
    }

    /// The bundled audio-only sample an audio demo item plays (local file, no
    /// network; a short, silent AAC track with no video).
    static var sampleAudioURL: URL? {
        Bundle.main.url(forResource: "demo-audio", withExtension: "m4a")
    }

    /// A local (non-network) placeholder used when the sample clip is missing, so
    /// demo playback fails closed instead of falling back to the sentinel origin.
    static var missingSampleURL: URL {
        URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("reelden-demo-missing.mp4")
    }

    /// App-group keys shared with the share extension (see ShareViewController).
    /// Namespaced so they never collide with real paired-host data. These three are
    /// single-writer (only the app writes; the extension reads), so a plain key is
    /// safe. The share inbox is NOT a key — it is one file per share (see below) so
    /// the app and the extension never write the same object concurrently.
    enum Shared {
        static let folders = "demo.folders"   // [String]
        static let categories = "demo.categories" // [String]
        static let unfiled = "demo.unfiled"   // String
    }

    enum ShareError: Error {
        /// The app-group container is unavailable, so there is nowhere the extension
        /// and the app can both reach. Enqueue must fail loudly rather than write
        /// somewhere only this process can read.
        case containerUnavailable
    }

    /// Test seam: when set, the inbox lives under this base instead of the app-group
    /// container, so unit tests get a hermetic, writable directory without depending
    /// on an App Group being provisioned in the test host. Production leaves it nil.
    static var inboxBaseOverride: URL?

    /// Directory in the app group holding one JSON file per queued share. The share
    /// extension writes a uniquely named file; the app reads and deletes each file
    /// independently, so two processes never mutate the same object (no read-modify
    /// -write race on a shared array). Returns nil when there is no shared container:
    /// we never fall back to a per-process temp dir, because the app and the extension
    /// have different private temps, so such a "queued" share could never be delivered.
    static func inboxDirectory() -> URL? {
        let base: URL
        if let override = inboxBaseOverride {
            base = override
        } else if let container = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: SharedStore.group) {
            base = container
        } else {
            return nil
        }
        return base.appendingPathComponent("demo-inbox", isDirectory: true)
    }

    /// Writes one share into the inbox as its own file (used by the share extension).
    /// Throws if the shared container is unavailable or the write fails, so the caller
    /// shows an error instead of a false "added".
    static func enqueueShare(url: String, folder: String, name: String?, audio: Bool = false) throws {
        guard let dir = inboxDirectory() else { throw ShareError.containerUnavailable }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var entry = ["url": url, "folder": folder]
        if let name, !name.isEmpty { entry["name"] = name }
        if audio { entry["audio"] = "true" }
        let file = dir.appendingPathComponent(UUID().uuidString + ".json")
        let data = try JSONSerialization.data(withJSONObject: entry)
        try data.write(to: file, options: .atomic)
    }

    static func text(_ key: String, _ fallback: String) -> String {
        NSLocalizedString(key, value: fallback, comment: "")
    }
}

extension Host {
    var isDemo: Bool { origin == Demo.origin }
}

/// In-memory backing for demo mode. Mutations (add, rename, progress, delete) stick
/// for the session so the reviewer sees a convincing, reactive library, then reset
/// on next launch. Nothing is persisted off-device and nothing leaves the device.
actor DemoBackend {
    static let shared = DemoBackend()

    // Localised at init so a session's folders and jobs stay consistent.
    private let featured = Demo.text("demo.category.featured", "精選")
    private let lessons = Demo.text("demo.category.lessons", "教學")
    /// The default folder. Moves with its category when that category is renamed,
    /// so a later "add to default" never lands in a folder that no longer exists.
    private var unfiled: String
    private var categories: [String]
    private var folders: [String]
    private var jobs: [Job]
    private var counter = 100
    /// UUIDs of shares imported during this process. Premise: there is exactly one
    /// live consumer of the inbox — the app's single `DemoBackend.shared` — while the
    /// share extension only enqueues files and never drains. Under that single-consumer
    /// model a share is imported at most once: if cleaning up its claim file fails, a
    /// later drain by the same consumer re-finds the claim, sees the UUID here, skips
    /// the (already done) import and only retries the cleanup.
    private var importedShareIDs: Set<String> = []

    init() {
        let featured = self.featured
        let lessons = self.lessons
        unfiled = "\(featured)/\(Demo.text("demo.folder.unfiled", "未整理"))"
        let scenery = "\(featured)/\(Demo.text("demo.folder.scenery", "風景"))"
        let intro = "\(lessons)/\(Demo.text("demo.folder.intro", "入門"))"
        categories = [featured, lessons]
        folders = [unfiled, scenery, intro]
        jobs = DemoBackend.seed(unfiled: unfiled, scenery: scenery, intro: intro)
        publishFolders()
    }

    // MARK: Reads

    func jobList() -> JobList {
        drainInbox()
        return JobList(jobs: jobs, folders: folders, categories: categories, unfiled: unfiled, disk: true)
    }

    func folderList() -> FolderList {
        drainInbox()
        return FolderList(folders: folders, categories: categories, unfiled: unfiled, disk: true)
    }

    // MARK: Writes

    func add(url: String, folder: String, name: String?, audio: Bool = false) {
        counter += 1
        let title = (name?.isEmpty == false) ? name! : Demo.text("demo.video.default", "示範影片")
        let file = audio ? "\(title).m4a" : "\(title).mp4"
        jobs.insert(
            Job(id: "demo-\(counter)", title: title, host: "demo", status: "queued",
                error: nil, files: [file], folder: folders.contains(folder) ? folder : unfiled,
                progress: Job.Download(bytes: 0, percent: 0), variants: nil, watched: nil,
                kind: audio ? "audio" : "video"),
            at: 0)
    }

    func change(_ id: String, _ action: String) {
        switch action {
        case "delete":
            // The video UI sends "delete" for a finished video; remove it outright,
            // like the host (crates/engine/src/http.rs change_job "delete").
            jobs.removeAll { $0.id == id }
        case "cancel", "remove":
            jobs.removeAll { $0.id == id && $0.status != "done" }
        case "retry":
            replace(id) { job in
                Job(id: job.id, title: job.title, host: job.host, status: "running", error: nil,
                    files: job.files, folder: job.folder,
                    progress: Job.Download(bytes: 0, percent: 10), variants: job.variants,
                    watched: job.watched, kind: job.kind)
            }
        default:
            break
        }
    }

    func edit(_ id: String, name: String?, folder: String?) {
        replace(id) { job in
            Job(id: job.id, title: name ?? job.title, host: job.host, status: job.status, error: job.error,
                files: job.files, folder: folder ?? job.folder, progress: job.progress,
                variants: job.variants, watched: job.watched, kind: job.kind)
        }
    }

    func saveProgress(id: String, position: Int, seconds: Double, duration: Double,
                      updatedAt: Int64 = Int64(Date().timeIntervalSince1970)) {
        replace(id) { job in
            var watched = job.watched ?? [:]
            watched[String(position)] = Job.Watched(seconds: seconds, duration: duration,
                                                     updated_at: updatedAt)
            return Job(id: job.id, title: job.title, host: job.host, status: job.status, error: job.error,
                       files: job.files, folder: job.folder, progress: job.progress,
                       variants: job.variants, watched: watched, kind: job.kind)
        }
    }

    // MARK: Chapters and settings (in-memory)

    private var sponsorblockOn = false

    /// The sunset sample carries a couple of chapters so the player's chapter
    /// menu and skip prompt can be reviewed; other items have none.
    func chapters(id: String, position: Int) -> [Chapter] {
        guard id == "demo-sunset", position == 0 else { return [] }
        let d = Demo.sampleSeconds
        return [
            Chapter(start: 0, end: d / 2, title: Demo.text("demo.chapter.intro", "開場"), kind: "chapter"),
            Chapter(start: d / 2, end: d * 0.7, title: "", kind: "skip"),
            Chapter(start: d * 0.7, end: d, title: Demo.text("demo.chapter.ending", "結尾"), kind: "chapter"),
        ]
    }

    func settings() -> AppSettings { AppSettings(sponsorblock: sponsorblockOn) }

    func setSponsorblock(_ enabled: Bool) { sponsorblockOn = enabled }

    // MARK: Bookmarks (in-memory, keyed by "jobId/position")

    private var bookmarkStore: [String: [Bookmark]] = [:]

    func bookmarks(id: String, position: Int) -> [Bookmark] {
        bookmarkStore["\(id)/\(position)", default: []].sorted { $0.seconds < $1.seconds }
    }

    func addBookmark(id: String, position: Int, seconds: Double, note: String) -> Bookmark {
        counter += 1
        let mark = Bookmark(id: "demo-bm-\(counter)", seconds: seconds,
                            note: String(note.prefix(500)), updated_at: Int64(Date().timeIntervalSince1970))
        bookmarkStore["\(id)/\(position)", default: []].append(mark)
        return mark
    }

    func editBookmark(_ id: String, note: String?, seconds: Double?) {
        for (key, marks) in bookmarkStore {
            bookmarkStore[key] = marks.map { mark in
                guard mark.id == id else { return mark }
                return Bookmark(id: mark.id, seconds: seconds ?? mark.seconds,
                                note: note.map { String($0.prefix(500)) } ?? mark.note,
                                updated_at: Int64(Date().timeIntervalSince1970))
            }
        }
    }

    func deleteBookmark(_ id: String) {
        for key in bookmarkStore.keys {
            bookmarkStore[key]?.removeAll { $0.id == id }
        }
    }

    func addFolder(_ name: String, category: String) -> String {
        let full = "\(category)/\(name)"
        if !category.contains("/") && !categories.contains(category) { categories.append(category) }
        if !folders.contains(full) { folders.append(full) }
        publishFolders()
        return full
    }

    /// Renames a folder and moves its videos with it, like the host
    /// (manage.rs rename_folder UPDATEs jobs.folder). Refuses a name that already
    /// exists in the same category (host: folder_exists), leaving everything as is.
    func renameFolder(_ folder: String, to name: String) throws {
        guard folders.contains(folder), let category = folder.parentFolder else { return }
        let renamed = "\(category)/\(name)"
        if renamed == folder { return }
        if !renamed.caseInsensitiveEquals(folder), folders.contains(where: { $0.caseInsensitiveEquals(renamed) }) {
            throw APIError(code: "folder_exists", status: 409)
        }
        func updated(_ path: String) -> String {
            guard path == folder || path.hasPrefix(folder + "/") else { return path }
            return renamed + String(path.dropFirst(folder.count))
        }
        folders = folders.map(updated)
        jobs = jobs.map { job in
            let target = updated(job.folder)
            return target == job.folder ? job : Self.moved(job, to: target)
        }
        publishFolders()
    }

    /// Deletes an empty folder; refuses a non-empty one with the host's error code.
    func deleteFolder(_ folder: String) throws {
        if folders.contains(where: { $0.hasPrefix(folder + "/") }) || jobs.contains(where: { $0.folder == folder }) {
            throw APIError(code: "folder_not_empty", status: 409)
        }
        folders.removeAll { $0 == folder }
        publishFolders()
    }

    func addCategory(_ name: String) {
        if !categories.contains(name) { categories.append(name) }
        publishFolders()
    }

    /// Renames a category across its folders, their videos and the default folder
    /// pointer (manage.rs rename_category UPDATEs folders, jobs and the `unfiled`
    /// meta). Refuses a name already used by a category or a folder title
    /// (host: category_exists), leaving everything as is.
    func renameCategory(_ category: String, to name: String) throws {
        guard let index = categories.firstIndex(of: category) else { return }
        if name == category { return }
        if !name.caseInsensitiveEquals(category) {
            let folderTitles = folders.map(\.relativeFolder)
            if categories.contains(where: { $0.caseInsensitiveEquals(name) })
                || folderTitles.contains(where: { $0.caseInsensitiveEquals(name) }) {
                throw APIError(code: "category_exists", status: 409)
            }
        }
        categories[index] = name
        let prefix = category + "/"
        let reprefix: (String) -> String = { $0.hasPrefix(prefix) ? name + "/" + String($0.dropFirst(prefix.count)) : $0 }
        folders = folders.map(reprefix)
        // Keep the default folder pointing at its (renamed) folder, so a later
        // "add to default" doesn't orphan the new job.
        unfiled = reprefix(unfiled)
        jobs = jobs.map { job in
            guard job.folder.hasPrefix(prefix) else { return job }
            return Self.moved(job, to: name + "/" + String(job.folder.dropFirst(prefix.count)))
        }
        publishFolders()
    }

    /// Deletes a category with no folders; refuses one that still has folders.
    func deleteCategory(_ category: String) throws {
        let prefix = category + "/"
        if folders.contains(where: { $0.hasPrefix(prefix) }) {
            throw APIError(code: "category_not_empty", status: 409)
        }
        categories.removeAll { $0 == category }
        publishFolders()
    }

    // MARK: Share-sheet inbox (from the extension, via the app group)

    /// Imports links the share extension queued while in demo mode, so they show up
    /// in the library after the reviewer returns to the app. Test seam.
    func importShared(_ entries: [[String: String]]) {
        for entry in entries {
            guard let url = entry["url"] else { continue }
            let name = entry["name"]
            add(url: url, folder: entry["folder"] ?? unfiled, name: name?.isEmpty == true ? nil : name,
                audio: entry["audio"] == "true")
        }
    }

    /// Drains the share inbox. Each share is one file the extension wrote atomically.
    /// Premise: only one live consumer ever drains — the app's single
    /// `DemoBackend.shared` — while the share extension only enqueues files. The
    /// per-process de-duplication below relies on that single consumer; it is not a
    /// mutual-exclusion scheme for two concurrent drainers.
    /// The guarantee is at-least-once delivery with no loss, de-duplicated by UUID —
    /// not "never lost" in the sense of an all-or-nothing transaction:
    ///   - A fresh `<uuid>.json` is read and decoded first (a retryable read failure
    ///     keeps the file for a later refresh; genuinely corrupt JSON is dropped so
    ///     it can never wedge the inbox), then atomically renamed to a recoverable
    ///     `<uuid>.processing` claim. Only after the claim succeeds is the entry
    ///     imported, and only then is the claim removed to acknowledge it.
    ///   - If the process stops between the claim and the acknowledgement, the
    ///     `.processing` file survives, so a later drain — even in a new process,
    ///     whose in-memory library started empty — recovers and imports it. The
    ///     delete-as-claim window that could lose a share before the first import
    ///     is gone.
    ///   - Within one process each imported UUID is remembered, so a failed cleanup
    ///     only retries the cleanup and never imports the share twice.
    private func drainInbox() {
        guard let dir = Demo.inboxDirectory(),
              let files = try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)
        else { return }
        for file in files {
            switch file.pathExtension {
            case "processing": recoverClaim(file)
            case "json": claimAndImport(file, in: dir)
            default: continue
            }
        }
    }

    /// Imports a recoverable claim an earlier drain left behind — including one from
    /// a prior process that stopped before acknowledging it — then removes it. If
    /// this process already imported that UUID (an earlier cleanup failure), the
    /// import is skipped and only the cleanup is retried, so the same single consumer
    /// never imports the share twice (this assumes one live consumer; see `drainInbox`).
    private func recoverClaim(_ file: URL) {
        let id = file.deletingPathExtension().lastPathComponent
        if importedShareIDs.contains(id) {
            try? FileManager.default.removeItem(at: file)
            return
        }
        guard let entry = decodedEntry(file) else { return }
        importShared([entry])
        importedShareIDs.insert(id)
        try? FileManager.default.removeItem(at: file)
    }

    /// Claims a fresh share by atomically renaming it to a recoverable `.processing`
    /// file, then imports and acknowledges it. A read failure or a failed claim (for
    /// example a read-only inbox) leaves the original file for a later retry;
    /// genuinely corrupt JSON is dropped.
    private func claimAndImport(_ file: URL, in dir: URL) {
        let id = file.deletingPathExtension().lastPathComponent
        guard let entry = decodedEntry(file) else { return }
        let claim = dir.appendingPathComponent(id + ".processing")
        do {
            try FileManager.default.moveItem(at: file, to: claim)
        } catch {
            return
        }
        importShared([entry])
        importedShareIDs.insert(id)
        try? FileManager.default.removeItem(at: claim)
    }

    /// Reads and decodes one inbox file. Returns nil when the file is momentarily
    /// unreadable (left in place for a retry) or when it is genuinely corrupt (then
    /// removed so it can never wedge the inbox).
    private func decodedEntry(_ file: URL) -> [String: String]? {
        guard let data = try? Data(contentsOf: file) else { return nil }
        guard let object = try? JSONSerialization.jsonObject(with: data),
              let entry = object as? [String: String] else {
            try? FileManager.default.removeItem(at: file)
            return nil
        }
        return entry
    }

    /// Publishes the current folders so the share extension offers the same ones
    /// (including any the user created in the app). Keyed, so no divergence from
    /// re-translating in the extension.
    private func publishFolders() {
        let defaults = SharedStore.defaults
        defaults.set(folders, forKey: Demo.Shared.folders)
        defaults.set(categories, forKey: Demo.Shared.categories)
        defaults.set(unfiled, forKey: Demo.Shared.unfiled)
    }

    private static func moved(_ job: Job, to folder: String) -> Job {
        Job(id: job.id, title: job.title, host: job.host, status: job.status, error: job.error,
            files: job.files, folder: folder, progress: job.progress, variants: job.variants,
            watched: job.watched, kind: job.kind)
    }

    private func replace(_ id: String, _ transform: (Job) -> Job) {
        guard let index = jobs.firstIndex(where: { $0.id == id }) else { return }
        jobs[index] = transform(jobs[index])
    }

    // MARK: Seed library

    private static func seed(unfiled: String, scenery: String, intro: String) -> [Job] {
        let now = Int64(Date().timeIntervalSince1970)
        // Watch positions stay inside the sample clip (Demo.sampleSeconds).
        let partial = (Demo.sampleSeconds / 3).rounded()   // a resumable position, < 95% of length
        return [
            Job(id: "demo-running", title: Demo.text("demo.video.downloading", "正在下載的影片"),
                host: "demo", status: "running", error: nil, files: [], folder: unfiled,
                progress: Job.Download(bytes: 48_000_000, percent: 42), variants: nil, watched: nil),
            Job(id: "demo-sunset", title: Demo.text("demo.video.sunset", "海邊的日落"),
                host: "demo", status: "done", error: nil, files: ["sunset.mp4"], folder: scenery,
                progress: nil, variants: nil,
                watched: ["0": Job.Watched(seconds: partial, duration: Demo.sampleSeconds, updated_at: now - 60)]),
            Job(id: "demo-city", title: Demo.text("demo.video.city", "城市縮時"),
                host: "demo", status: "done", error: nil, files: ["city.mp4"], folder: scenery,
                progress: nil, variants: nil, watched: nil),
            Job(id: "demo-lesson-1", title: Demo.text("demo.video.lesson1", "入門教學 第1集"),
                host: "demo", status: "done", error: nil, files: ["lesson-1.mp4"], folder: intro,
                progress: nil, variants: nil,
                watched: ["0": Job.Watched(seconds: Demo.sampleSeconds, duration: Demo.sampleSeconds, updated_at: now - 3600)]),
            Job(id: "demo-lesson-2", title: Demo.text("demo.video.lesson2", "入門教學 第2集"),
                host: "demo", status: "done", error: nil, files: ["lesson-2.mp4"], folder: intro,
                progress: nil, variants: nil, watched: nil),
            // A finished audio-only item, so the library has a playable audio sample
            // to review. It plays the bundled audio-only clip (no video track).
            Job(id: "demo-audio", title: Demo.text("demo.audio.sample", "放鬆音樂"),
                host: "demo", status: "done", error: nil, files: ["relax.m4a"], folder: scenery,
                progress: nil, variants: nil, watched: nil, kind: "audio"),
        ]
    }
}

private extension String {
    func caseInsensitiveEquals(_ other: String) -> Bool {
        caseInsensitiveCompare(other) == .orderedSame
    }
}
