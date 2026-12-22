// Offline downloads — data model and pure decision logic.
//
// The whole feature is gated behind the OFFLINE_DOWNLOADS compile flag, which is
// OFF in the default (shipped/submitted) build: this file then compiles to an
// empty translation unit, so the binary carries no offline-download code. The
// App Store review notes (docs/app-store/review-notes.md) state the iPhone app
// keeps no offline copy; that stays true for every build with the flag off.
#if OFFLINE_DOWNLOADS

import Foundation

/// Where one offline download is in its life. Codable (enum with associated
/// values) so the catalog persists across launches and the background session.
enum OfflineState: Codable, Hashable {
    case queued
    case downloading(received: Int64, total: Int64)
    case completed(bytes: Int64)
    case failed(reason: String)
    case paused
}

/// One video/audio file saved (or being saved) on the phone, keyed to the host
/// it came from so two paired computers never collide.
struct OfflineItem: Codable, Identifiable, Hashable {
    let origin: String
    let jobId: String
    let position: Int
    var title: String
    var folder: String
    /// The host's ETag at the time of download, for resume validation and change
    /// detection. nil when the host sent none.
    var etag: String?
    /// The file's full size as reported by the host (Content-Length), for the
    /// completion size check. nil when unknown.
    var expectedBytes: Int64?
    var state: OfflineState
    /// The on-disk file name within the offline directory.
    var fileName: String
    /// The host path to fetch from (e.g. "/files/j/0" or "/stream/j/0?q=compat").
    /// Stored so a background task can be rebuilt from the item alone, with no
    /// `Video` in hand, after an app relaunch. Defaults empty for older catalogs.
    var sourcePath: String = ""

    var id: String { Self.makeID(origin: origin, jobId: jobId, position: position) }

    /// Still working (queued or downloading), so the UI offers cancel not remove.
    var isActive: Bool {
        switch state {
        case .queued, .downloading: return true
        case .completed, .failed, .paused: return false
        }
    }

    /// Stable, host-scoped identity for an item (matches `Video.id` suffix).
    static func makeID(origin: String, jobId: String, position: Int) -> String {
        "\(origin)|\(jobId)/\(position)"
    }

    /// A path-safe file name derived from the job id and position. The job id is
    /// reduced to alphanumerics so a crafted id can't escape the directory, and
    /// an empty/odd extension falls back to mp4.
    static func fileName(jobId: String, position: Int, ext: String) -> String {
        func keepAlphanumerics(_ s: String) -> String {
            String(s.unicodeScalars.filter(CharacterSet.alphanumerics.contains).map(Character.init))
        }
        let job = keepAlphanumerics(jobId).isEmpty ? "item" : keepAlphanumerics(jobId)
        let safeExt = keepAlphanumerics(ext.lowercased())
        let finalExt = safeExt.isEmpty ? "mp4" : safeExt
        return "\(job)_\(position).\(finalExt)"
    }

    /// The host path to download a playable copy: the compatible copy when the
    /// original can't play (and that copy exists), else the original file. Shared
    /// by `API.offlineDownloadRequest` and `OfflineStore.enqueue` so the request
    /// and the stored item always agree.
    static func sourcePath(jobId: String, position: Int, needsCompat: Bool, hasCompat: Bool) -> String {
        (needsCompat && hasCompat)
            ? "/stream/\(jobId)/\(position)?q=compat"
            : "/files/\(jobId)/\(position)"
    }
}

/// One video's locally-recorded playback position. Kept on the phone so an offline
/// session's resume point survives with no network, and reserved for Line 3 to sync
/// to the host later (`synced` marks what Line 3 has drained). 4c records and exposes
/// these; it never POSTs them or touches any server table.
struct OfflineProgress: Codable, Hashable {
    var seconds: Double
    var duration: Double
    var updatedAt: Int64
    var synced: Bool
}

/// The persisted catalog of offline items and locally-recorded progress.
struct OfflineCatalog: Codable, Hashable {
    var items: [OfflineItem] = []
    /// Keyed by `OfflineItem.id`. Defaults empty so older catalogs decode.
    var progress: [String: OfflineProgress] = [:]
}

/// Tracks the ids of download tasks started this session but possibly not yet
/// visible in the session's async task snapshot, so resume dedup (see
/// `OfflinePolicy.activeResumeIDs`) never starts a second task for one. A plain
/// value type, so its register/clear bookkeeping is unit-testable without a
/// URLSession — the downloader owns one and mutates it only on the main queue.
struct OfflineInFlight: Equatable {
    private(set) var ids: Set<String> = []

    /// Records a task just started for `id`.
    mutating func register(_ id: String) { ids.insert(id) }
    /// Drops `id` once its task is no longer live (finished, failed, cancelled, paused).
    mutating func clear(_ id: String) { ids.remove(id) }
    /// Whether a live task is already tracked for `id`.
    func contains(_ id: String) -> Bool { ids.contains(id) }
}

/// Pure decisions, kept out of the store/session so they are unit-testable
/// without any filesystem or network.
enum OfflinePolicy {
    /// Default headroom kept free so a download never fills the device.
    static let defaultMargin: Int64 = 200 * 1024 * 1024

    /// Whether a stored partial download must be discarded and re-fetched. Any
    /// unknown validator, or a changed one, means the bytes on disk can't be
    /// trusted, so re-download.
    static func shouldRedownload(stored: String?, current: String?) -> Bool {
        guard let stored, let current else { return true }
        return stored != current
    }

    /// Whether `requiredBytes` (nil = unknown) fit while leaving `marginBytes`
    /// free. An unknown size still demands at least the margin.
    static func hasEnoughSpace(requiredBytes: Int64?, freeBytes: Int64, marginBytes: Int64 = defaultMargin) -> Bool {
        freeBytes >= (requiredBytes ?? 0) + marginBytes
    }

    /// The local file to play, honouring the runtime kill switch: when offline
    /// downloads are turned off, playback always streams (nil) even if a file is
    /// still on disk, so toggling off fully disables the feature. (Removing the
    /// `enabled` gate here makes the kill-switch test red.)
    static func playbackLocalURL(enabled: Bool, completed: URL?) -> URL? {
        enabled ? completed : nil
    }

    /// Which items `resumeAll` should (re)start, given the ids of the download
    /// tasks already live in the background session. Dedups against `activeIDs`
    /// so returning to the foreground never starts a second task for an item that
    /// is already downloading — a duplicate task's late finish can otherwise
    /// regress a completed item and waste traffic. Also skips the already-
    /// completed and terminal failures (e.g. an expired token), so a 401/403 never
    /// becomes a retry storm. (Removing the `activeIDs` check makes the dedup test
    /// red.)
    static func itemsToResume(items: [OfflineItem], activeIDs: Set<String>) -> [OfflineItem] {
        items.filter { item in
            if activeIDs.contains(item.id) { return false }
            switch item.state {
            case .completed: return false
            case .failed(let reason) where OfflineFinalizer.isTerminalFailure(reason): return false
            default: return true
            }
        }
    }

    /// The ids that count as "already downloading" for resume dedup: the session's
    /// live tasks (from the async getTasksWithCompletionHandler snapshot) plus the
    /// in-flight ids we started this session. Unioning both closes the timing window
    /// where a task started an instant ago is not yet in the snapshot and would be
    /// started a second time. (Dropping `inFlightIDs` makes the in-flight dedup test
    /// red.)
    static func activeResumeIDs(sessionTaskIDs: Set<String>, inFlightIDs: Set<String>) -> Set<String> {
        sessionTaskIDs.union(inFlightIDs)
    }

    /// The state to actually persist, enforcing that `completed` is terminal: once an
    /// item has completed, no later transition may move it back to downloading,
    /// paused or failed. A background session can deliver a late callback from a
    /// duplicate or superseded task (a repeated resumeAll, a cancel race, a resume-
    /// data error) after the item is already done; funnelling every state write
    /// through here keeps that single rule in one place. (Removing the completed
    /// short-circuit makes the nextState test red.)
    static func nextState(current: OfflineState, proposed: OfflineState) -> OfflineState {
        if case .completed = current { return current }
        return proposed
    }

    /// Seconds to resume playback from, or nil when there is effectively nothing to
    /// resume: within the first 5 seconds, or practically finished (>= 95%). Mirrors
    /// `Video.resume` so offline playback resumes the same way; deliberately kept as
    /// its own copy rather than refactoring the shared `Video.resume` (that lives in
    /// `API.swift`, which Line 3 also edits, and this type is compiled out of the
    /// default build). (Removing either bound makes the resumeSeconds test red.)
    static func resumeSeconds(seconds: Double, duration: Double) -> Double? {
        guard seconds > 5 else { return nil }
        if duration > 0, seconds / duration >= 0.95 { return nil }
        return seconds
    }

    /// File names present on disk but not referenced by the catalog — the orphans to
    /// delete during cleanup. Exact set difference, never a substring/`contains`
    /// match, so a name is removed only when it is literally not a known file.
    /// (Returning `onDisk` unchanged — ignoring `known` — makes the orphan test red.)
    static func orphanFileNames(onDisk: Set<String>, known: Set<String>) -> Set<String> {
        onDisk.subtracting(known)
    }
}

#endif
