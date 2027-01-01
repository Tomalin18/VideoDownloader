// App state: the current host's library, kept fresh while the app is open.

import Foundation
import Observation

enum Connection: Equatable {
    /// No paired host yet.
    case unpaired
    case connecting
    case ready
    /// The host refused this device (revoked or expired).
    case signedOut
    /// The host can't be reached (asleep, off, no network).
    case offline
}

/// What VoiceOver should announce once a host switch settles. Pure, so it's unit
/// testable. A result is announced only for the switch that's still current
/// (`fresh` == same generation and still the current host); a stale switch
/// (superseded by a later one) stays silent, and a still-connecting one waits.
enum SwitchAnnouncement {
    static func key(connection: Connection, fresh: Bool) -> String? {
        guard fresh else { return nil }
        switch connection {
        case .ready: return "home.switched"
        case .signedOut: return "home.switch_needs_pairing"
        case .offline: return "home.switch_failed"
        case .connecting, .unpaired: return nil
        }
    }

    /// Whether a just-finished switch is still the one the user is waiting on: no
    /// later switch has superseded it (same generation) and it is still the current
    /// host. Pure, so the "announce only the current switch" rule is unit-testable
    /// and a B→C race can't make B's stale result speak.
    static func isCurrent(generation gen: Int, latest: Int, currentOrigin: String?, target: String) -> Bool {
        gen == latest && currentOrigin == target
    }
}

@Observable
final class AppModel {
    let hosts = HostStore()

    #if OFFLINE_DOWNLOADS
    /// Offline downloads (behind the compile flag; surfaced only when the runtime
    /// toggle is on). The store is observable so the downloads list updates live.
    let offlineStore = OfflineStore.appStore()
    @ObservationIgnored lazy var downloader = OfflineDownloader(store: offlineStore)
    static let offlineEnabledKey = "offlineDownloadsEnabled"
    #endif
    private(set) var connection: Connection = .connecting
    /// How the phone is reaching the current host (for the connection label and
    /// the slow-path quality drop). Re-probed when the host or connection changes.
    private(set) var connectionKind: ConnectionKind = .unknown
    private(set) var jobs: [Job] = []
    private(set) var trims: [TrimTask] = []
    private(set) var folders: [String] = []
    private(set) var diskReady = true
    /// The host's categories and default folder.
    private(set) var categoryNames: [String] = []
    private(set) var unfiled = ""
    /// Set by deep links and pairing pages; RootView shows the pairing flow.
    var pairingLink: String?
    /// Selected bottom tab (0 home, 1 library, 2 downloads, 3 settings). Owned by
    /// the model so the home host menu's "manage hosts" can jump to settings.
    var tab = 0

    private var polling: Task<Void, Never>?
    /// Bumped whenever the current host changes. A `refresh()` captures it before
    /// awaiting and discards its result if it changed meanwhile, so a response
    /// already in flight for a previous host (or demo) can't overwrite the new one.
    private(set) var generation = 0
    var refreshToken: Int { generation }

    #if DEBUG
    /// Test seam: when set, `refresh()` fetches the job list through this instead of
    /// the network, so a test can drive the real 401 / offline branches (and their
    /// resulting connection state and switch announcement) deterministically. nil in
    /// every production path.
    var jobsOverride: (() async throws -> JobList)?
    #endif

    init() {
        connection = hosts.current == nil ? .unpaired : .connecting
    }

    var api: API? { hosts.current.map(API.init) }

    private func fetchJobs(_ api: API) async throws -> JobList {
        #if DEBUG
        if let jobsOverride { return try await jobsOverride() }
        #endif
        return try await api.jobs()
    }

    // MARK: Refresh

    @MainActor
    func refresh() async {
        guard let api else {
            connection = .unpaired
            return
        }
        let token = generation
        let host = hosts.current
        do {
            let list = try await fetchJobs(api)
            guard token == generation else { return }
            var categories = categoryNames
            var unfiledFolder = unfiled
            if let listCategories = list.categories, let listUnfiled = list.unfiled {
                categories = listCategories
                unfiledFolder = listUnfiled
            } else if categoryNames.isEmpty, let info = try? await api.folders() {
                guard token == generation else { return }
                categories = info.categories
                unfiledFolder = info.unfiled
            }
            ingest(list, categories: categories, unfiled: unfiledFolder, token: token)
            mark(host, .ok)
            if connectionKind == .unknown { await probeConnection(token: token) }
        } catch let error as APIError where error.status == 401 {
            guard token == generation else { return }
            connection = .signedOut
            mark(host, .needsPairing)
        } catch {
            guard token == generation else { return }
            if connection != .ready || jobs.isEmpty { connection = .offline }
            mark(host, .offline)
        }
    }

    /// Records the reachability of the host a refresh was talking to, but only for
    /// a real (non-demo) host that is still the current one, so a late response
    /// from a host we've since switched away from can't mislabel the new host.
    @MainActor
    private func mark(_ host: Host?, _ status: HostStatus) {
        guard let host, !host.isDemo, host.origin == hosts.current?.origin else { return }
        hosts.mark(host.origin, status)
    }

    /// Applies a fetched list only if the current host hasn't changed since the
    /// fetch began. Internal so tests can exercise the stale-response guard.
    @MainActor
    func ingest(_ list: JobList, categories: [String], unfiled: String, token: Int) {
        guard token == generation else { return }
        jobs = list.jobs
        trims = list.trims ?? []
        folders = list.folders
        diskReady = list.disk
        connection = .ready
        categoryNames = categories
        self.unfiled = unfiled
    }

    /// Measures how the phone is reaching the current host (and the round-trip
    /// time) and records the bucket, unless a newer host switch has superseded
    /// this one. A failure or an older host leaves the kind `unknown`.
    @MainActor
    func probeConnection(token: Int) async {
        guard let api else { return }
        let probe = await api.connectionProbe()
        guard token == generation else { return }
        connectionKind = probe.map { ConnectionKind.classify(via: $0.via, rttMs: $0.rttMs) } ?? .unknown
    }

    /// Polls while the app is in the foreground: faster while something downloads.
    @MainActor
    func startPolling() {
        polling?.cancel()
        polling = Task { [weak self] in
            while !Task.isCancelled {
                await self?.refresh()
                let busy = self.map { $0.jobs.contains(where: \.isActive) || $0.trims.contains(where: \.isActive) } ?? false
                try? await Task.sleep(for: .seconds(busy ? 2 : 10))
            }
        }
    }

    func stopPolling() {
        polling?.cancel()
        polling = nil
    }

    /// Switches to `host` and returns the generation this switch ran under, so a
    /// caller can tell whether it's still the current switch before announcing a
    /// result (a later switch bumps the generation and makes this one stale).
    @MainActor
    @discardableResult
    func switchTo(_ host: Host) async -> Int {
        generation += 1
        let gen = generation
        hosts.select(host)
        jobs = []
        trims = []
        folders = []
        categoryNames = []
        unfiled = ""
        connection = .connecting
        connectionKind = .unknown
        await refresh()
        return gen
    }

    @MainActor
    func paired(_ host: Host) async {
        generation += 1
        hosts.save(host)
        jobs = []
        trims = []
        folders = []
        categoryNames = []
        unfiled = ""
        connection = .connecting
        connectionKind = .unknown
        await refresh()
    }

    @MainActor
    func forget(_ host: Host) async {
        generation += 1
        #if os(iOS)
        for file in Outbox.pending(host.origin, host.token) {
            await FileUpload.connect(file, token: host.token).cancel()
        }
        #endif
        hosts.remove(host)
        jobs = []
        trims = []
        folders = []
        categoryNames = []
        unfiled = ""
        connection = hosts.current == nil ? .unpaired : .connecting
        connectionKind = .unknown
        await refresh()
    }

    // MARK: Library views

    var videos: [Video] {
        jobs.filter(\.isDone).flatMap { job in job.files.indices.map { Video(job: job, position: $0) } }
    }

    /// Started but not finished, most recent first.
    var continueWatching: [Video] {
        videos.filter { $0.resume != nil }
            .sorted { ($0.watched?.updated_at ?? 0) > ($1.watched?.updated_at ?? 0) }
    }

    /// Newest finished downloads (the host lists newest jobs first).
    var recent: [Video] { Array(videos.prefix(20)) }

    var downloading: [Job] { jobs.filter { $0.isActive || $0.status == "failed" } }

    /// The video a finished cut left behind, while it is still in the library.
    func result(of trim: TrimTask) -> Video? {
        trim.isDone ? videos.first { $0.id == trim.resultID } : nil
    }

    /// Top-level categories (the part before "/"), in the host's order.
    var categories: [String] {
        var seen: [String] = categoryNames
        for folder in folders {
            let category = folder.components(separatedBy: "/").first ?? folder
            if !seen.contains(category) { seen.append(category) }
        }
        return seen
    }

    /// The category holding the default folder; it can't be deleted.
    var unfiledCategory: String { unfiled.components(separatedBy: "/").first ?? "" }

    func folders(in category: String) -> [String] {
        folders.filter { $0 == category || $0.hasPrefix(category + "/") }
    }

    func children(of parent: String) -> [String] {
        folders.filter { $0.parentFolder == parent }
    }

    func roots(in category: String) -> [String] {
        // Imported libraries may contain a bare title without a category prefix.
        folders.filter { $0 == category || $0.parentFolder == category }
    }

    /// Episodes of a folder in natural title order ("第2集" before "第10集").
    func videos(in folder: String) -> [Video] {
        videos.filter { $0.folder == folder }
            .sorted { $0.title.localizedStandardCompare($1.title) == .orderedAscending }
    }

    func next(after video: Video) -> Video? {
        let list = videos(in: video.folder)
        guard let index = list.firstIndex(where: { $0.id == video.id }) else { return nil }
        return list[safe: index + 1]
    }

    func search(_ text: String) -> [Video] {
        let words = text.lowercased().split(separator: " ")
        guard !words.isEmpty else { return [] }
        return videos.filter { video in
            let haystack = (video.title + " " + video.folder).lowercased()
            return words.allSatisfy { haystack.contains($0) }
        }
    }

    // MARK: Changes

    /// Runs a library change and refreshes; returns a message to show if it failed.
    @MainActor
    func change(_ work: (API) async throws -> Void) async -> String? {
        guard let api else { return errorMessage(URLError(.notConnectedToInternet)) }
        do {
            try await work(api)
            await refresh()
            return nil
        } catch {
            await refresh()
            return errorMessage(error)
        }
    }

    @MainActor
    func markWatched(_ video: Video, _ watched: Bool) async {
        guard let api else { return }
        let duration = max(video.watched?.duration ?? 1, 1)
        await api.saveProgress(video, seconds: watched ? duration : 0, duration: duration)
        await refresh()
    }

    #if OFFLINE_DOWNLOADS
    // MARK: Offline downloads (surfaced only when the runtime toggle is on)

    /// Whether the offline-downloads feature is turned on in Settings.
    var offlineEnabled: Bool { UserDefaults.standard.bool(forKey: Self.offlineEnabledKey) }

    /// The offline state of a video on the current host (nil = not downloaded).
    func offlineState(for video: Video) -> OfflineState? {
        guard let origin = hosts.current?.origin else { return nil }
        return offlineStore.state(for: video, origin: origin)
    }

    /// The local file for a completed offline download on the current host, or nil.
    /// Honours the runtime kill switch: with the toggle off, playback streams even
    /// if a downloaded file is still on disk.
    func offlineFileURL(for video: Video) -> URL? {
        guard let origin = hosts.current?.origin else { return nil }
        return OfflinePolicy.playbackLocalURL(enabled: offlineEnabled,
                                              completed: offlineStore.completedFileURL(for: video, origin: origin))
    }

    /// Starts downloading a video for offline playback on the current host.
    @MainActor
    func downloadOffline(_ video: Video) {
        guard let origin = hosts.current?.origin, !(hosts.current?.isDemo ?? true) else { return }
        downloader.start(video, origin: origin)
    }

    /// Cancels and removes an offline download of a video on the current host.
    @MainActor
    func removeOffline(_ video: Video) {
        guard let origin = hosts.current?.origin else { return }
        downloader.cancelAndRemove(OfflineItem.makeID(origin: origin, jobId: video.job.id, position: video.position))
    }

    /// Records a playback position locally for offline resume (reserved for Line 3 to
    /// sync). Only when the toggle is on; stores metadata on the phone, never POSTs.
    func recordOfflineProgress(_ video: Video, seconds: Double, duration: Double) {
        guard offlineEnabled, let origin = hosts.current?.origin else { return }
        let id = OfflineItem.makeID(origin: origin, jobId: video.job.id, position: video.position)
        offlineStore.recordProgress(id: id, seconds: seconds, duration: duration,
                                    at: Int64(Date().timeIntervalSince1970))
    }

    /// A locally-recorded resume position for a video on the current host, or nil.
    func offlineResume(for video: Video) -> Double? {
        guard offlineEnabled, let origin = hosts.current?.origin else { return nil }
        return offlineStore.offlineResume(for: video, origin: origin)
    }

    /// Reconciles the on-disk offline files against the catalog (deletes orphans,
    /// prunes stale progress). Call this before `resumeAll()` on scene activation so
    /// the two never race over an in-progress download's staging file.
    @MainActor
    func cleanupOffline() {
        guard offlineEnabled else { return }
        offlineStore.reconcile()
    }

    /// Removes every offline copy from the phone (cancels any in-flight downloads
    /// first). Does not affect the library on the host.
    @MainActor
    func removeAllOffline() {
        for item in offlineStore.items where item.isActive {
            downloader.cancelAndRemove(item.id)
        }
        try? offlineStore.removeAll()
    }

    /// The user-confirmed recovery action: deletes the offline files that can no longer
    /// be accounted for (after a corrupt or lost catalog) and clears the recovery state.
    /// Reached from Settings only when `offlineStore.needsRecovery`, behind a dialog;
    /// deliberately not gated on the runtime toggle so leftover files can always be
    /// cleaned up. Does not affect the library on the host.
    @MainActor
    func cleanupUnrecognizedOffline() {
        offlineStore.cleanupUnrecognized()
    }
    #endif
}

extension String {
    /// Keep the parent path separate from the title and the category-relative picker label.
    var parentFolder: String? { lastIndex(of: "/").map { String(self[..<$0]) } }
    var relativeFolder: String { firstIndex(of: "/").map { String(self[index(after: $0)...]) } ?? self }
    var leaf: String { components(separatedBy: "/").last ?? self }
}
