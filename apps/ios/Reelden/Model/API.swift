// The host's HTTP API (crates/engine/src/http.rs), signed in with the device cookie.

import AVFoundation
import Foundation

struct JobList: Decodable {
    let jobs: [Job]
    let folders: [String]
    /// Missing from hosts before 0.5.0.
    let categories: [String]?
    let unfiled: String?
    let disk: Bool
    /// Cuts since the computer app started, newest first. Missing from older hosts.
    var trims: [TrimTask]?
}

struct Job: Decodable, Identifiable, Hashable {
    struct Download: Decodable, Hashable {
        let bytes: Int64?
        let percent: Int?
    }

    struct Watched: Decodable, Hashable {
        let seconds: Double
        let duration: Double
        let updated_at: Int64
    }

    /// How far a transiently-failed download has got through its retries.
    struct Retry: Decodable, Hashable {
        let done: Int
        let total: Int
    }

    let id: String
    let title: String
    let host: String
    let status: String
    let error: String?
    let files: [String]
    let folder: String
    let progress: Download?
    let variants: [[String]]?
    let watched: [String: Watched]?
    /// "video" or "audio"; missing from hosts before audio downloads, where a
    /// nil kind is treated as video.
    var kind: String? = nil
    /// Plain-language failure text from newer hosts (covers every failure cause);
    /// nil on older hosts, where the UI shows a generic message instead.
    var reason: String? = nil
    /// Present only while a transient failure is being retried.
    var retry: Retry? = nil

    var isDone: Bool { status == "done" }
    var isActive: Bool { ["queued", "running", "canceling"].contains(status) }
    var isRetrying: Bool { retry != nil }
}

/// One playable file of a finished job (most jobs have exactly one).
struct Video: Identifiable, Hashable {
    let job: Job
    let position: Int

    var id: String { "\(job.id)/\(position)" }
    var file: String { job.files[position] }
    var title: String {
        job.files.count > 1 ? (file as NSString).deletingPathExtension : job.title
    }
    var folder: String { job.folder }
    /// Key for the stable poster hue; the web uses `folder ?? title` (app.js hueOf).
    var artKey: String { folder.isEmpty ? title : folder }
    var watched: Job.Watched? { job.watched?[String(position)] }
    var variants: [String] { job.variants?[safe: position] ?? [] }

    /// Seconds to resume from (nil when unwatched or practically finished).
    var resume: Double? {
        guard let watched, watched.seconds > 5 else { return nil }
        if watched.duration > 0, watched.seconds / watched.duration >= 0.95 { return nil }
        return watched.seconds
    }

    var isFinished: Bool {
        guard let watched, watched.duration > 0 else { return false }
        return watched.seconds / watched.duration >= 0.95
    }

    var fraction: Double? {
        guard let watched, watched.duration > 0 else { return nil }
        return min(1, watched.seconds / watched.duration)
    }

    /// An audio-only download: no video track. The host serves it as-is and
    /// AVPlayer plays it directly, so it never needs a compatible copy or variants.
    /// New hosts mark it with kind == "audio"; for older hosts (nil kind) an audio
    /// file extension is the only signal.
    var isAudio: Bool {
        job.kind == "audio" || ["m4a", "mp3", "aac"].contains((file as NSString).pathExtension.lowercased())
    }

    /// AVPlayer plays MP4/MOV (H.264/HEVC/AAC) and audio-only files directly. Other
    /// files play from the host's compatible copy once it has been prepared.
    var needsCompat: Bool {
        if isAudio { return false }
        return !["mp4", "m4v", "mov"].contains((file as NSString).pathExtension.lowercased())
    }

    var isPlayable: Bool { !needsCompat || variants.contains("compat") }
}

/// One chapter of a finished file. `kind` is "chapter" (a normal chapter, keeps
/// its title) or "skip" (a segment the viewer may skip; title is empty so no
/// third-party name is shown).
struct Chapter: Decodable, Hashable {
    let start: Double
    let end: Double
    let title: String
    let kind: String

    var isSkippable: Bool { kind == "skip" }
}

private struct ChapterList: Decodable {
    let chapters: [Chapter]
}

/// Host-wide player settings. Named `AppSettings` (not `Settings`) so it does not
/// shadow SwiftUI's `Settings` scene used by the Mac library app's `@main` body.
struct AppSettings: Decodable {
    let sponsorblock: Bool
}

/// One timestamp bookmark on a finished file, with an optional note. Stored on
/// the computer and shared by every paired device (crates/engine bookmarks table).
struct Bookmark: Decodable, Identifiable, Hashable {
    let id: String
    let seconds: Double
    let note: String
    let updated_at: Int64
}

/// State of a cut running on the host. `cuts` are the ranges as the host applied them.
struct Trim: Decodable, Equatable {
    let status: String
    let percent: Int
    let error: String?
    let cuts: [[Double]]
    /// Name of the new video, when the range was saved instead of cut out.
    var saved_as: String?

    var isActive: Bool { ["queued", "running"].contains(status) }

    /// Where a moment of the uncut video is now.
    func shifted(_ seconds: Double) -> Double {
        seconds - cuts.filter { $0.count == 2 }.reduce(0) { $0 + max(0, min(seconds, $1[1]) - $1[0]) }
    }
}

/// A cut in the activity list.
struct TrimTask: Decodable, Identifiable, Hashable {
    let id: String
    let job: String
    let position: Int
    /// Title of the video it was cut from.
    let title: String
    let status: String
    let percent: Int
    let error: String?
    let saved_as: String?
    let saved_job: String?

    var isActive: Bool { ["queued", "running"].contains(status) }
    var isDone: Bool { status == "done" }
    /// The video to open once done: the new one, or the one that was cut.
    var resultID: String { saved_job.map { "\($0)/0" } ?? "\(job)/\(position)" }
}

private struct BookmarkList: Decodable {
    let bookmarks: [Bookmark]
}

enum Quality: String, CaseIterable, Identifiable {
    /// Original file (or the compatible copy when the original can't play).
    case original
    /// The host's 720p copy, for cellular data.
    case compact
    var id: String { rawValue }
}

/// Mirrors the host's share-text delimiters. Send the original text so the
/// engine remains responsible for URL validation and canonicalization.
struct DownloadLinks {
    private static let pattern = try! NSRegularExpression(pattern: #"(?i)https?://[^\s<>"「」【】《》，。！？、]+"#)
    let urls: [String]
    var isBatch: Bool { urls.count > 1 }

    init(_ text: String) {
        let source = text as NSString
        urls = Self.pattern.matches(in: text, range: NSRange(location: 0, length: source.length))
            .map { source.substring(with: $0.range) }
    }
}

struct APIError: Error, Equatable {
    let code: String
    let status: Int
    var rejectedURLs: [String] = []
}

/// A failed job's diagnostic log and its plain-language reason, as returned by
/// `/api/diagnostics/{id}`. Older hosts that lack the endpoint return nothing,
/// which the caller treats as "no diagnostics".
struct Diagnostics: Decodable {
    let log: String
    let reason: String?
}

struct API {
    let host: Host

    private var session: URLSession { URLSession.shared }

    func request(_ path: String, method: String = "GET", body: [String: Any]? = nil, timeout: TimeInterval = 15) -> URLRequest {
        var request = URLRequest(url: URL(string: host.origin + path)!, timeoutInterval: timeout)
        request.httpMethod = method
        request.httpShouldHandleCookies = false
        request.setValue("\(SharedStore.cookie)=\(host.token)", forHTTPHeaderField: "Cookie")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        if let body {
            // The host accepts writes only as same-origin JSON.
            request.setValue(host.origin, forHTTPHeaderField: "Origin")
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try? JSONSerialization.data(withJSONObject: body)
        }
        return request
    }

    @discardableResult
    func send(_ request: URLRequest) async throws -> Data {
        let (data, response) = try await session.data(for: request)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else {
            let code = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["error"] as? String
            throw APIError(code: code ?? "http_\(status)", status: status)
        }
        return data
    }

    func jobs() async throws -> JobList {
        if host.isDemo { return await DemoBackend.shared.jobList() }
        return try JSONDecoder().decode(JobList.self, from: try await send(request("/api/jobs")))
    }

    func folders() async throws -> FolderList {
        if host.isDemo { return await DemoBackend.shared.folderList() }
        return try JSONDecoder().decode(FolderList.self, from: try await send(request("/api/folders")))
    }

    func add(url: String, folder: String, name: String?, audio: Bool = false, check: Bool = true) async throws {
        let links = DownloadLinks(url)
        let singleName = links.isBatch ? nil : name
        if host.isDemo {
            var seen = Set<String>()
            let items = links.urls.filter { seen.insert($0).inserted }
            guard items.count <= 30 else { throw APIError(code: "too_many", status: 400) }
            for item in items.isEmpty ? [url] : items {
                await DemoBackend.shared.add(url: item, folder: folder, name: singleName, audio: audio)
            }
            return
        }
        var body: [String: Any] = ["urls": url, "folder": folder]
        if let name = singleName, !name.isEmpty { body["name"] = name }
        if audio { body["audio"] = true }
        // The host tries the link first and refuses one it cannot download.
        if check { body["check"] = true }
        let data = try await send(request("/api/jobs", method: "POST", body: body, timeout: check ? 45 : 15))
        // A host before jobs.kind ignores the `audio` flag and has already queued a
        // normal video download; it omits `kind` from the response. Surface that as
        // an error instead of a silent video download (the caller's message tells the
        // user to update the host and remove the video it created). See confirmsAudio.
        if let result = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let rejected = result["rejected"] as? [[String: Any]], !rejected.isEmpty {
            throw APIError(code: "some_rejected", status: 201, rejectedURLs: rejected.compactMap { $0["url"] as? String })
        }
        if let result = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           result["added"] as? Int == 0 {
            throw APIError(code: "duplicate", status: 201)
        }
        if audio, !API.confirmsAudio(data) {
            throw APIError(code: "audio_unsupported", status: 201)
        }
    }

    /// Whether the host confirmed an audio-only download from its POST /api/jobs
    /// response. New hosts echo `{"kind":"audio"}`; hosts before jobs.kind ignore
    /// the `audio` flag and omit `kind`, so a missing or non-"audio" kind means the
    /// host is too old for audio-only downloads.
    static func confirmsAudio(_ responseBody: Data) -> Bool {
        let object = try? JSONSerialization.jsonObject(with: responseBody) as? [String: Any]
        return (object?["kind"] as? String) == "audio"
    }

    func change(_ job: Job, _ action: String) async throws {
        if host.isDemo { return await DemoBackend.shared.change(job.id, action) }
        try await send(request("/api/jobs/\(job.id)/\(action)", method: "POST", body: [:]))
    }

    /// The masked diagnostic log stored for a failed job (empty on older hosts
    /// that don't keep one). Fetched on demand when the person opens diagnostics.
    func diagnostics(_ jobId: String) async throws -> Diagnostics {
        if host.isDemo { return Diagnostics(log: "", reason: nil) }
        return try JSONDecoder().decode(Diagnostics.self, from: try await send(request("/api/diagnostics/\(jobId)")))
    }

    /// The category field accepts a root category or a full parent path.
    @discardableResult
    func addFolder(_ name: String, category: String) async throws -> String {
        if host.isDemo { return await DemoBackend.shared.addFolder(name, category: category) }
        let data: Data
        do {
            data = try await send(request("/api/folders", method: "POST", body: ["name": name, "category": category]))
        } catch let error as APIError where error.code == "invalid_folder" && category.contains("/") {
            throw APIError(code: "invalid_subfolder", status: error.status)
        }
        return (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["folder"] as? String ?? "\(category)/\(name)"
    }

    func renameFolder(_ folder: String, to name: String) async throws {
        if host.isDemo { return try await DemoBackend.shared.renameFolder(folder, to: name) }
        try await send(request("/api/folders/rename", method: "POST", body: ["folder": folder, "name": name]))
    }

    func deleteFolder(_ folder: String) async throws {
        if host.isDemo { return try await DemoBackend.shared.deleteFolder(folder) }
        try await send(request("/api/folders/delete", method: "POST", body: ["folder": folder]))
    }

    func addCategory(_ name: String) async throws {
        if host.isDemo { return await DemoBackend.shared.addCategory(name) }
        try await send(request("/api/categories/add", method: "POST", body: ["name": name]))
    }

    func renameCategory(_ category: String, to name: String) async throws {
        if host.isDemo { return try await DemoBackend.shared.renameCategory(category, to: name) }
        try await send(request("/api/categories/rename", method: "POST", body: ["category": category, "name": name]))
    }

    func deleteCategory(_ category: String) async throws {
        if host.isDemo { return try await DemoBackend.shared.deleteCategory(category) }
        try await send(request("/api/categories/delete", method: "POST", body: ["category": category]))
    }

    /// Renames a finished video and/or moves it to another folder.
    func edit(_ job: Job, name: String? = nil, folder: String? = nil) async throws {
        if host.isDemo { return await DemoBackend.shared.edit(job.id, name: name, folder: folder) }
        var body: [String: Any] = [:]
        if let name { body["name"] = name }
        if let folder { body["folder"] = folder }
        try await send(request("/api/jobs/\(job.id)", method: "POST", body: body))
    }

    /// Saves the playback position. `updatedAt` (seconds since 1970) is the moment
    /// it was watched; the host keeps the newest per device, so a later upload of an
    /// older position is ignored. If the save can't reach the host it is queued and
    /// retried; a successful save also drains any backlog for this host.
    func saveProgress(_ video: Video, seconds: Double, duration: Double,
                      updatedAt: Int64 = Int64(Date().timeIntervalSince1970)) async {
        if host.isDemo {
            return await DemoBackend.shared.saveProgress(id: video.job.id, position: video.position,
                                                         seconds: seconds, duration: duration, updatedAt: updatedAt)
        }
        let pending = PendingProgress(origin: host.origin, id: video.job.id, position: video.position,
                                      seconds: seconds, duration: duration, updatedAt: updatedAt)
        do {
            try await postProgress(pending)
            await ProgressQueue.shared.flush(self)
        } catch {
            await ProgressQueue.shared.enqueue(pending)
        }
    }

    /// Posts one progress save to the host (throws on any failure). Used by
    /// `saveProgress` and by the offline queue's replay.
    func postProgress(_ p: PendingProgress) async throws {
        let body: [String: Any] = ["id": p.id, "position": p.position, "seconds": p.seconds,
                                   "duration": p.duration, "updated_at": p.updatedAt]
        _ = try await send(request("/api/progress", method: "POST", body: body))
    }

    /// Retries any queued progress saves for this host (offline → online).
    func flushProgress() async {
        if host.isDemo { return }
        await ProgressQueue.shared.flush(self)
    }

    // MARK: Chapters and settings

    func chapters(_ video: Video) async throws -> [Chapter] {
        if host.isDemo { return await DemoBackend.shared.chapters(id: video.job.id, position: video.position) }
        let data = try await send(request("/api/chapters/\(video.job.id)/\(video.position)"))
        return try JSONDecoder().decode(ChapterList.self, from: data).chapters
    }

    func settings() async throws -> AppSettings {
        if host.isDemo { return await DemoBackend.shared.settings() }
        return try JSONDecoder().decode(AppSettings.self, from: try await send(request("/api/settings")))
    }

    /// Older hosts don't expose the role in settings. HEAD checks the
    /// owner-only page without fetching the list of paired devices.
    func canManageSettings() async throws -> Bool {
        if host.isDemo { return true }
        do {
            try await send(request("/devices", method: "HEAD"))
            return true
        } catch let error as APIError where error.status == 403 {
            return false
        }
    }

    /// Turns segment marking on or off (owner only; a non-owner request throws).
    func setSponsorblock(_ enabled: Bool) async throws {
        if host.isDemo { return await DemoBackend.shared.setSponsorblock(enabled) }
        try await send(request("/api/settings", method: "POST", body: ["sponsorblock": enabled]))
    }

    // MARK: Bookmarks

    func bookmarks(_ video: Video) async throws -> [Bookmark] {
        if host.isDemo { return await DemoBackend.shared.bookmarks(id: video.job.id, position: video.position) }
        let data = try await send(request("/api/bookmarks/\(video.job.id)/\(video.position)"))
        return try JSONDecoder().decode(BookmarkList.self, from: data).bookmarks
    }

    @discardableResult
    func addBookmark(_ video: Video, seconds: Double, note: String) async throws -> Bookmark {
        if host.isDemo {
            return await DemoBackend.shared.addBookmark(id: video.job.id, position: video.position, seconds: seconds, note: note)
        }
        let data = try await send(request("/api/bookmarks/\(video.job.id)/\(video.position)", method: "POST",
                                          body: ["seconds": seconds, "note": note]))
        return try JSONDecoder().decode(Bookmark.self, from: data)
    }

    func editBookmark(_ id: String, note: String? = nil, seconds: Double? = nil) async throws {
        if host.isDemo { return await DemoBackend.shared.editBookmark(id, note: note, seconds: seconds) }
        var body: [String: Any] = [:]
        if let note { body["note"] = note }
        if let seconds { body["seconds"] = seconds }
        try await send(request("/api/bookmark/\(id)/edit", method: "POST", body: body))
    }

    func deleteBookmark(_ id: String) async throws {
        if host.isDemo { return await DemoBackend.shared.deleteBookmark(id) }
        try await send(request("/api/bookmark/\(id)/delete", method: "POST", body: [:]))
    }

    // MARK: Cutting

    /// Progress of the latest cut of a file on the host.
    func trim(_ video: Video) async throws -> Trim {
        try JSONDecoder().decode(Trim.self, from: try await trimRequest(video))
    }

    /// Cuts `range` out of the video on the host, replacing the file there.
    /// `duration` lets the host refuse times taken from an outdated copy.
    func startTrim(_ video: Video, removing range: ClosedRange<Double>, duration: Double) async throws {
        try await trimRequest(video, body: ["cuts": [[range.lowerBound, range.upperBound]], "duration": duration])
    }

    /// Saves `range` as a new video next to this one, which stays as it is.
    func startClip(_ video: Video, keeping range: ClosedRange<Double>, name: String, duration: Double) async throws {
        try await trimRequest(video, body: ["keep": [range.lowerBound, range.upperBound], "name": name, "duration": duration])
    }

    func cancelTrim(_ video: Video) async throws {
        try await trimRequest(video, "/cancel", body: [:])
    }

    /// `cancel` while it is active, `remove` once it settled.
    func change(_ trim: TrimTask, _ action: String) async throws {
        try await send(request("/api/trims/\(trim.id)/\(action)", method: "POST", body: [:]))
    }

    @discardableResult
    private func trimRequest(_ video: Video, _ action: String = "", body: [String: Any]? = nil) async throws -> Data {
        do {
            return try await send(request("/api/trim/\(video.job.id)/\(video.position)\(action)",
                                          method: body == nil ? "GET" : "POST", body: body, timeout: 45))
        } catch let error as APIError where error.code == "http_404" {
            // A host without this route; a missing video answers with its own code.
            throw APIError(code: "trim_unsupported", status: error.status)
        }
    }

    func thumbnail(_ video: Video) -> URLRequest {
        request("/thumb/\(video.job.id)/\(video.position)")
    }

    /// Player item for a video; AVPlayer sends the device cookie with every range request.
    func asset(_ video: Video, quality: Quality) -> AVURLAsset {
        // Demo mode plays a bundled local clip; nothing is streamed from the network.
        // Fail closed: if the clip is somehow missing, use a local placeholder path
        // (playback fails) rather than falling back to the sentinel demo origin.
        if host.isDemo {
            if video.isAudio {
                return AVURLAsset(url: Demo.sampleAudioURL ?? Demo.missingSampleURL)
            }
            return AVURLAsset(url: Demo.sampleVideoURL ?? Demo.missingSampleURL)
        }
        var path = "/stream/\(video.job.id)/\(video.position)"
        if quality == .compact, video.variants.contains("compact") {
            path += "?q=compact"
        } else if video.needsCompat {
            path += "?q=compat"
        }
        let cookie = HTTPCookie(properties: [
            .name: SharedStore.cookie, .value: host.token, .domain: host.url.host ?? "",
            .path: "/", .secure: "TRUE",
        ])
        return AVURLAsset(url: URL(string: host.origin + path)!, options: [AVURLAssetHTTPCookiesKey: [cookie].compactMap { $0 }])
    }
}

struct FolderList: Decodable {
    let folders: [String]
    let categories: [String]
    let unfiled: String
    let disk: Bool
}

extension Array {
    subscript(safe index: Int) -> Element? { indices.contains(index) ? self[index] : nil }
}

#if OFFLINE_DOWNLOADS
extension API {
    /// The request to download `video` for offline playback, carrying the device
    /// sign-in cookie. Uses the host's compatible copy when the original can't play
    /// (and that copy exists); otherwise the original file. Both endpoints support
    /// HTTP Range / ETag resume (crates/engine/src/http.rs::media).
    func offlineDownloadRequest(_ video: Video) -> URLRequest {
        request(OfflineItem.sourcePath(jobId: video.job.id, position: video.position,
                                       needsCompat: video.needsCompat, hasCompat: video.variants.contains("compat")))
    }
}
#endif
