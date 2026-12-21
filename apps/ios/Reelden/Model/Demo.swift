// Demo mode: a self-contained sample library so Reelden can be explored (and App
// Store review can run the whole flow) without pairing a real computer.
//
// Everything here stays on the device. The demo host is never contacted over the
// network: `API` and the share extension recognise `Demo.origin` and answer from
// this in-memory store instead of making any request. Playback uses a bundled
// sample clip (`demo-sample.mp4`), generated locally, not downloaded from anywhere.
// Demo mode touches no backend, no relay, no payment and no credentials.

import AVFoundation
import Foundation

enum Demo {
    /// Sentinel host. Recognised everywhere by `Host.isDemo`; never dialled.
    static let origin = "https://demo.reelden.app"
    static let token = "demo"
    static var host: Host { Host(origin: origin, token: token) }

    /// Entry points a reviewer can use from the pairing screen's paste field.
    static func isTrigger(_ text: String) -> Bool {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return t == "demo" || t == "reelden://demo" || t == "videodownloader://demo"
    }

    /// The bundled sample clip every demo video plays (local file, no network).
    static var sampleVideoURL: URL? {
        Bundle.main.url(forResource: "demo-sample", withExtension: "mp4")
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

    private var categories: [String]
    private var folders: [String]
    private let unfiled = "精選/未整理"
    private var jobs: [Job]
    private var counter = 100

    init() {
        categories = ["精選", "教學"]
        folders = ["精選/未整理", "精選/風景", "教學/入門"]
        jobs = DemoBackend.seed()
    }

    // MARK: Reads

    func jobList() -> JobList {
        JobList(jobs: jobs, folders: folders, categories: categories, unfiled: unfiled, disk: true)
    }

    func folderList() -> FolderList {
        FolderList(folders: folders, categories: categories, unfiled: unfiled, disk: true)
    }

    // MARK: Writes

    func add(url: String, folder: String, name: String?) {
        counter += 1
        let title = (name?.isEmpty == false ? name! : "示範影片")
        jobs.insert(
            Job(id: "demo-\(counter)", title: title, host: "demo", status: "queued",
                error: nil, files: ["\(title).mp4"], folder: folders.contains(folder) ? folder : unfiled,
                progress: Job.Download(bytes: 0, percent: 0), variants: nil, watched: nil),
            at: 0)
    }

    func change(_ id: String, _ action: String) {
        switch action {
        case "cancel", "remove":
            jobs.removeAll { $0.id == id && $0.status != "done" }
        case "retry":
            replace(id) { job in
                Job(id: job.id, title: job.title, host: job.host, status: "running", error: nil,
                    files: job.files, folder: job.folder,
                    progress: Job.Download(bytes: 0, percent: 10), variants: job.variants, watched: job.watched)
            }
        default:
            break
        }
    }

    func edit(_ id: String, name: String?, folder: String?) {
        replace(id) { job in
            Job(id: job.id, title: name ?? job.title, host: job.host, status: job.status, error: job.error,
                files: job.files, folder: folder ?? job.folder, progress: job.progress,
                variants: job.variants, watched: job.watched)
        }
    }

    func saveProgress(id: String, position: Int, seconds: Double, duration: Double) {
        replace(id) { job in
            var watched = job.watched ?? [:]
            watched[String(position)] = Job.Watched(seconds: seconds, duration: duration,
                                                     updated_at: Int64(Date().timeIntervalSince1970))
            return Job(id: job.id, title: job.title, host: job.host, status: job.status, error: job.error,
                       files: job.files, folder: job.folder, progress: job.progress,
                       variants: job.variants, watched: watched)
        }
    }

    func addFolder(_ name: String, category: String) -> String {
        let full = "\(category)/\(name)"
        if !categories.contains(category) { categories.append(category) }
        if !folders.contains(full) { folders.append(full) }
        return full
    }

    func renameFolder(_ folder: String, to name: String) {
        guard let index = folders.firstIndex(of: folder) else { return }
        let category = folder.components(separatedBy: "/").first ?? folder
        folders[index] = "\(category)/\(name)"
    }

    func deleteFolder(_ folder: String) {
        folders.removeAll { $0 == folder }
    }

    func addCategory(_ name: String) {
        if !categories.contains(name) { categories.append(name) }
    }

    func renameCategory(_ category: String, to name: String) {
        guard let index = categories.firstIndex(of: category) else { return }
        categories[index] = name
        folders = folders.map { $0.hasPrefix(category + "/") ? name + String($0.dropFirst(category.count)) : $0 }
    }

    func deleteCategory(_ category: String) {
        categories.removeAll { $0 == category }
        folders.removeAll { $0.hasPrefix(category + "/") }
    }

    private func replace(_ id: String, _ transform: (Job) -> Job) {
        guard let index = jobs.firstIndex(where: { $0.id == id }) else { return }
        jobs[index] = transform(jobs[index])
    }

    // MARK: Seed library

    private static func seed() -> [Job] {
        let now = Int64(Date().timeIntervalSince1970)
        return [
            Job(id: "demo-running", title: "正在下載的影片", host: "demo", status: "running",
                error: nil, files: [], folder: "精選/未整理",
                progress: Job.Download(bytes: 48_000_000, percent: 42), variants: nil, watched: nil),
            Job(id: "demo-sunset", title: "海邊的日落", host: "demo", status: "done",
                error: nil, files: ["海邊的日落.mp4"], folder: "精選/風景",
                progress: nil, variants: nil,
                watched: ["0": Job.Watched(seconds: 120, duration: 360, updated_at: now - 60)]),
            Job(id: "demo-city", title: "城市縮時", host: "demo", status: "done",
                error: nil, files: ["城市縮時.mp4"], folder: "精選/風景",
                progress: nil, variants: nil, watched: nil),
            Job(id: "demo-lesson-1", title: "入門教學 第1集", host: "demo", status: "done",
                error: nil, files: ["入門教學 第1集.mp4"], folder: "教學/入門",
                progress: nil, variants: nil,
                watched: ["0": Job.Watched(seconds: 300, duration: 300, updated_at: now - 3600)]),
            Job(id: "demo-lesson-2", title: "入門教學 第2集", host: "demo", status: "done",
                error: nil, files: ["入門教學 第2集.mp4"], folder: "教學/入門",
                progress: nil, variants: nil, watched: nil),
        ]
    }
}
