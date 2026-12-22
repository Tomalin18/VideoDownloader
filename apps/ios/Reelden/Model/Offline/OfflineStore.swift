// Offline downloads — the catalog store.
//
// Owns the on-disk index (a JSON catalog) and the saved files, plus all
// add/remove/update/space bookkeeping. Pure of any URLSession so it is fully
// unit-testable against a throwaway directory. Gated by OFFLINE_DOWNLOADS, so it
// is absent from the default build.
#if OFFLINE_DOWNLOADS

import Foundation
import Observation

enum OfflineError: Error, Equatable {
    /// Not enough free space (after leaving the safety margin) to start.
    case insufficientSpace
    /// This video is already downloaded or downloading.
    case alreadyExists
}

/// The offline catalog and files. Files live under a per-host subdirectory so two
/// paired computers with the same job id never collide on disk. Observable so the
/// downloads UI updates as states change.
@Observable
final class OfflineStore {
    /// Whether the on-disk catalog could be trusted on the last load/write. `reconcile`
    /// deletes nothing unless the catalog was read or written successfully, so a catalog
    /// that is missing (possibly deleted by mistake) or corrupt can never make cleanup
    /// wipe the downloaded files it otherwise can't account for.
    enum CatalogStatus: Equatable {
        /// An existing catalog decoded, or a valid one was just written.
        case loaded
        /// No catalog file on disk — first use, or the catalog was deleted.
        case missing
        /// A catalog file exists but could not be decoded (corrupt).
        case unreadable
    }

    private(set) var items: [OfflineItem] = []
    /// Locally-recorded playback positions, keyed by `OfflineItem.id`. Persisted with
    /// the catalog; reserved for Line 3 to drain (`pendingProgress`/`markSynced`).
    private(set) var progress: [String: OfflineProgress] = [:]
    /// The result of the last catalog load or write; informational (see `needsRecovery`
    /// for what actually gates deletion).
    private(set) var catalogStatus: CatalogStatus = .missing
    /// Whether the store is in recovery mode: the catalog was found corrupt, or absent
    /// while offline media still sat on disk (e.g. after a backup restore). Backed by a
    /// persistent root-level marker file so it survives relaunches and — unlike
    /// `catalogStatus` — is *not* cleared by a later successful `persist`. While set,
    /// `reconcile` deletes nothing; only an explicit, user-confirmed `cleanupUnrecognized`
    /// clears it. This closes the window where one `persist` (a new download, a state
    /// update, even recorded progress) would otherwise re-enable cleanup and wipe the
    /// pre-corruption files it can no longer account for.
    private(set) var needsRecovery: Bool = false
    private let root: URL
    private let fileManager: FileManager
    /// Free space (bytes) on the volume, injectable so the space guard is testable
    /// without depending on the real disk.
    @ObservationIgnored var freeSpaceProvider: () -> Int64

    init(root: URL, fileManager: FileManager = .default, freeSpaceProvider: (() -> Int64)? = nil) {
        self.root = root
        self.fileManager = fileManager
        self.freeSpaceProvider = freeSpaceProvider ?? { .max }
        ensureRoot()
        load()
    }

    func catalogURL() -> URL { root.appendingPathComponent("catalog.json") }

    func fileURL(for item: OfflineItem) -> URL {
        root.appendingPathComponent(Self.originDir(item.origin), isDirectory: true)
            .appendingPathComponent(item.fileName)
    }

    /// Deterministic from the id alone (no mutable state), so a background delegate
    /// can move a finished temp file here synchronously, off the main actor.
    func stagingURL(for id: String) -> URL { root.appendingPathComponent("staging-\(Self.originDir(id)).part") }
    /// Where a paused download's resume data is kept, so it survives relaunch.
    func resumeDataURL(for id: String) -> URL { root.appendingPathComponent("resume-\(Self.originDir(id)).dat") }

    func load() {
        // A marker from a previous launch persists recovery mode across relaunches.
        needsRecovery = fileManager.fileExists(atPath: recoveryMarkerURL().path)
        let url = catalogURL()
        guard fileManager.fileExists(atPath: url.path) else {
            // Absent catalog. On a fresh install (nothing on disk) this is normal and
            // must NOT arm recovery. But a catalog that is gone while offline media is
            // still present (an accidental deletion, or a device/backup restore that
            // dropped the catalog) means we can no longer account for those files, so
            // arm recovery and keep them until the user decides.
            if hasMediaOnDisk() { enterRecovery() }
            items = []
            progress = [:]
            catalogStatus = .missing
            return
        }
        // Present but undecodable: corrupt. Preserve the bytes (never overwrite them with
        // an empty catalog) and arm recovery so reconcile refuses to delete.
        guard let data = try? Data(contentsOf: url),
              let catalog = try? JSONDecoder().decode(OfflineCatalog.self, from: data) else {
            preserveCorruptCatalog(at: url)
            enterRecovery()
            items = []
            progress = [:]
            catalogStatus = .unreadable
            return
        }
        items = catalog.items
        progress = catalog.progress
        catalogStatus = .loaded
    }

    /// Whether any offline media file sits in a per-origin subdirectory. Only the
    /// subdirectories are scanned (like `reconcile`), so the root-level marker and
    /// `catalog.corrupt-*` copies never count as media — otherwise a lone preserved
    /// copy could falsely look like a library worth protecting.
    private func hasMediaOnDisk() -> Bool {
        let keys: [URLResourceKey] = [.isDirectoryKey, .isSymbolicLinkKey]
        let rootEntries = (try? fileManager.contentsOfDirectory(at: root, includingPropertiesForKeys: keys, options: [])) ?? []
        for dir in rootEntries {
            let rv = try? dir.resourceValues(forKeys: Set(keys))
            guard rv?.isSymbolicLink != true, rv?.isDirectory == true else { continue }
            let files = (try? fileManager.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil, options: [])) ?? []
            if !files.isEmpty { return true }
        }
        return false
    }

    /// The persistent recovery marker. Its mere existence arms recovery; contents are
    /// unimportant (a timestamp, for a human reading the sandbox).
    func recoveryMarkerURL() -> URL { root.appendingPathComponent("needs-recovery") }

    /// Arms recovery: sets the flag and writes the persistent marker. Idempotent.
    private func enterRecovery() {
        needsRecovery = true
        let marker = recoveryMarkerURL()
        if !fileManager.fileExists(atPath: marker.path) {
            try? Data(String(Int64(Date().timeIntervalSince1970)).utf8).write(to: marker, options: .atomic)
        }
    }

    /// Moves a corrupt catalog aside so a later write never clobbers it and cleanup
    /// never scans it. The copy is named `catalog.corrupt-<6-digit monotonic seq>-<unix
    /// seconds>` at the root level: reconcile only enumerates per-origin subdirectories,
    /// so it is never treated as an orphan, and the leading sequence makes the copies
    /// sort in creation order even within the same second. Only the newest 3 are kept.
    private func preserveCorruptCatalog(at url: URL) {
        let stamp = Int64(Date().timeIntervalSince1970)
        let nextSeq = (corruptCatalogURLs().compactMap { Self.corruptSeq($0.lastPathComponent) }.max() ?? -1) + 1
        let seqStr = String(repeating: "0", count: max(0, 6 - String(nextSeq).count)) + String(nextSeq)
        let name = "catalog.corrupt-\(seqStr)-\(stamp).json"
        try? fileManager.moveItem(at: url, to: root.appendingPathComponent(name))
        pruneCorruptCatalogs(keeping: 3)
    }

    /// All preserved corrupt-catalog copies at the root.
    private func corruptCatalogURLs() -> [URL] {
        let entries = (try? fileManager.contentsOfDirectory(at: root, includingPropertiesForKeys: nil, options: [])) ?? []
        return entries.filter { $0.lastPathComponent.hasPrefix("catalog.corrupt-") }
    }

    /// The monotonic sequence encoded in a `catalog.corrupt-NNNNNN-...` name, for ordering.
    static func corruptSeq(_ name: String) -> Int? {
        guard name.hasPrefix("catalog.corrupt-") else { return nil }
        return name.dropFirst("catalog.corrupt-".count).split(separator: "-").first.flatMap { Int($0) }
    }

    /// Keeps only the newest `limit` corrupt-catalog copies (by sequence), deleting older.
    private func pruneCorruptCatalogs(keeping limit: Int) {
        let sorted = corruptCatalogURLs().sorted {
            (Self.corruptSeq($0.lastPathComponent) ?? -1) < (Self.corruptSeq($1.lastPathComponent) ?? -1)
        }
        let excess = sorted.count - limit
        guard excess > 0 else { return }
        for url in sorted.prefix(excess) { try? fileManager.removeItem(at: url) }
    }

    /// Adds a queued item. Throws `.alreadyExists` for a duplicate and
    /// `.insufficientSpace` when the expected size won't fit (Task 4 feeds a real
    /// free-space provider; the default provider never blocks).
    @discardableResult
    func enqueue(_ video: Video, origin: String, etag: String?, expectedBytes: Int64?) throws -> OfflineItem {
        let id = OfflineItem.makeID(origin: origin, jobId: video.job.id, position: video.position)
        if items.contains(where: { $0.id == id }) { throw OfflineError.alreadyExists }
        guard OfflinePolicy.hasEnoughSpace(requiredBytes: expectedBytes, freeBytes: freeSpaceProvider()) else {
            throw OfflineError.insufficientSpace
        }
        let ext = (video.file as NSString).pathExtension
        let item = OfflineItem(
            origin: origin, jobId: video.job.id, position: video.position,
            title: video.title, folder: video.folder, etag: etag, expectedBytes: expectedBytes,
            state: .queued, fileName: OfflineItem.fileName(jobId: video.job.id, position: video.position, ext: ext),
            sourcePath: OfflineItem.sourcePath(jobId: video.job.id, position: video.position,
                                               needsCompat: video.needsCompat, hasCompat: video.variants.contains("compat")))
        try? fileManager.createDirectory(at: fileURL(for: item).deletingLastPathComponent(), withIntermediateDirectories: true)
        items.append(item)
        persist()
        return item
    }

    /// Writes a new state for `id`, but never regresses a completed item: all state
    /// writes funnel through `OfflinePolicy.nextState`, so a late callback from a
    /// duplicate/superseded background task cannot turn a finished download back into
    /// downloading/paused/failed. Re-downloading requires removing the item first.
    func update(_ id: String, _ state: OfflineState) {
        guard let index = items.firstIndex(where: { $0.id == id }) else { return }
        let resolved = OfflinePolicy.nextState(current: items[index].state, proposed: state)
        guard resolved != items[index].state else { return }
        items[index].state = resolved
        persist()
    }

    /// Records the host ETag seen for an item (for later change detection).
    func setETag(_ etag: String?, for id: String) {
        guard let etag, let index = items.firstIndex(where: { $0.id == id }) else { return }
        items[index].etag = etag
        persist()
    }

    func remove(_ id: String) throws {
        guard let index = items.firstIndex(where: { $0.id == id }) else { return }
        let url = fileURL(for: items[index])
        if fileManager.fileExists(atPath: url.path) {
            try fileManager.removeItem(at: url)
        }
        items.remove(at: index)
        persist()
    }

    /// The local file for a completed offline download of `video` on `origin`, or
    /// nil when it isn't downloaded (or the file has gone missing). Used to play
    /// offline and to show the "downloaded" state in the library.
    func completedFileURL(for video: Video, origin: String) -> URL? {
        let id = OfflineItem.makeID(origin: origin, jobId: video.job.id, position: video.position)
        guard let item = items.first(where: { $0.id == id }), case let .completed(bytes) = item.state else { return nil }
        let url = fileURL(for: item)
        // Verify the file on disk still matches the size we recorded (and the host's
        // expected total when known): a truncated/altered file is not a valid copy.
        guard let attrs = try? fileManager.attributesOfItem(atPath: url.path),
              let size = (attrs[.size] as? NSNumber)?.int64Value, size == bytes else { return nil }
        if let expected = item.expectedBytes, expected > 0, size != expected { return nil }
        return url
    }

    /// The offline state of `video` on `origin`, or nil when it has no offline item.
    func state(for video: Video, origin: String) -> OfflineState? {
        let id = OfflineItem.makeID(origin: origin, jobId: video.job.id, position: video.position)
        return items.first(where: { $0.id == id })?.state
    }

    /// Bytes currently occupied by the saved files (not the catalog).
    func totalBytesOnDisk() -> Int64 {
        items.reduce(0) { sum, item in
            let attrs = try? fileManager.attributesOfItem(atPath: fileURL(for: item).path)
            return sum + ((attrs?[.size] as? NSNumber)?.int64Value ?? 0)
        }
    }

    private func persist() {
        guard let data = try? JSONEncoder().encode(OfflineCatalog(items: items, progress: progress)) else { return }
        // A successful write makes the on-disk catalog readable again. It deliberately
        // does NOT clear `needsRecovery`: once recovery is armed, only an explicit,
        // user-confirmed cleanup lifts it, so a stray write (new download, state update,
        // recorded progress) can never silently re-enable the orphan sweep.
        if (try? data.write(to: catalogURL(), options: .atomic)) != nil {
            catalogStatus = .loaded
        }
    }

    // MARK: Cleanup / retention

    /// Deletes files that are on disk but not referenced by the catalog, and prunes
    /// progress entries for ids no longer present. Deletion is confined to the
    /// per-origin subdirectories under the root: the root-level `catalog.json`,
    /// `staging-*.part`, and `resume-*.dat` are never enumerated, so an in-progress
    /// download's partial/resume data is never touched. Symlinks are not followed and
    /// subdirectories are never deleted, so a nested dir or a link to an external
    /// target cannot be removed by mistake; orphans are decided by exact filename set
    /// difference (`OfflinePolicy.orphanFileNames`), never a substring match.
    func reconcile() {
        // Never delete while recovery is armed (catalog corrupt, or absent with media
        // still on disk): `items` is then an untrustworthy index — empty or partial —
        // which would make pre-existing downloads look like orphans and wipe the user's
        // offline library. The marker persists across relaunches and across any
        // intervening `persist`, so this stays closed until the user explicitly cleans
        // up. (Removing this guard makes testZZCorruptCatalogDoesNotWipeFiles red.)
        guard !needsRecovery else { return }
        sweepOrphans()
    }

    /// The actual orphan sweep, shared by `reconcile` (gated on recovery) and the
    /// user-confirmed `cleanupUnrecognized` (which runs it deliberately). Deletion is
    /// confined to the per-origin subdirectories under the root: the root-level
    /// `catalog.json`, `catalog.corrupt-*`, `needs-recovery`, `staging-*.part`, and
    /// `resume-*.dat` are never enumerated, so neither an in-progress download's
    /// partial/resume data nor the recovery bookkeeping is ever touched. Symlinks are
    /// not followed and subdirectories are never deleted; orphans are decided by exact
    /// filename set difference (`OfflinePolicy.orphanFileNames`), never a substring match.
    private func sweepOrphans() {
        let fm = fileManager
        var knownByDir: [String: Set<String>] = [:]
        for item in items {
            knownByDir[Self.originDir(item.origin), default: []].insert(item.fileName)
        }
        let keys: [URLResourceKey] = [.isDirectoryKey, .isSymbolicLinkKey]
        let rootEntries = (try? fm.contentsOfDirectory(at: root, includingPropertiesForKeys: keys, options: [])) ?? []
        for dir in rootEntries {
            let rv = try? dir.resourceValues(forKeys: Set(keys))
            // Only descend into real subdirectories (origin dirs); skip symlinks and
            // the root-level catalog/staging/resume/marker files.
            guard rv?.isSymbolicLink != true, rv?.isDirectory == true else { continue }
            let known = knownByDir[dir.lastPathComponent] ?? []
            let files = (try? fm.contentsOfDirectory(at: dir, includingPropertiesForKeys: keys, options: [])) ?? []
            let onDisk = Set(files.map { $0.lastPathComponent })
            for name in OfflinePolicy.orphanFileNames(onDisk: onDisk, known: known) {
                let target = dir.appendingPathComponent(name)
                let trv = try? target.resourceValues(forKeys: [.isDirectoryKey])
                if trv?.isDirectory == true { continue }  // never delete a (sub)directory
                try? fm.removeItem(at: target)
            }
        }
        let liveIDs = Set(items.map(\.id))
        let stale = progress.keys.filter { !liveIDs.contains($0) }
        if !stale.isEmpty {
            for id in stale { progress.removeValue(forKey: id) }
            persist()
        }
    }

    /// The user-confirmed recovery action (reached from Settings when `needsRecovery`):
    /// deletes the offline files the catalog can no longer account for, then clears the
    /// recovery marker and the preserved `catalog.corrupt-*` copies. Any downloads the
    /// user re-made after the loss are in `items` and are kept; everything else in the
    /// origin subdirectories is swept. Must only be called behind a confirmation dialog.
    func cleanupUnrecognized() {
        sweepOrphans()
        try? fileManager.removeItem(at: recoveryMarkerURL())
        for url in corruptCatalogURLs() { try? fileManager.removeItem(at: url) }
        needsRecovery = false
    }

    /// Removes every offline copy on the phone: deletes each saved file and resets the
    /// catalog and progress, keeping the (backup-excluded) root. Does not affect the
    /// library on the host.
    func removeAll() throws {
        for item in items {
            let url = fileURL(for: item)
            if fileManager.fileExists(atPath: url.path) { try fileManager.removeItem(at: url) }
        }
        items = []
        progress = [:]
        // Record the removal, then sweep leftover orphan media directly (not via
        // reconcile, which is gated on recovery): the user explicitly confirmed removing
        // every offline copy, so clear any recovery state and preserved corrupt copies
        // too — removeAll is itself a complete, intentional wipe.
        persist()
        sweepOrphans()
        try? fileManager.removeItem(at: recoveryMarkerURL())
        for url in corruptCatalogURLs() { try? fileManager.removeItem(at: url) }
        needsRecovery = false
        ensureRoot()  // keep the directory and its backup-exclusion
    }

    // MARK: Offline playback progress (recorded locally; reserved for Line 3 sync)

    /// Upserts a locally-recorded playback position for `id`, marked unsynced so
    /// Line 3 can later drain it. Never POSTs anything.
    func recordProgress(id: String, seconds: Double, duration: Double, at updatedAt: Int64) {
        // Only record for an item that is actually in the catalog: never conjure a
        // position for a video that was never downloaded, so progress can't accumulate
        // for streamed-only playback. (Removing this guard makes
        // testRecordProgressIgnoresUnknownItem red.)
        guard items.contains(where: { $0.id == id }) else { return }
        progress[id] = OfflineProgress(seconds: seconds, duration: duration, updatedAt: updatedAt, synced: false)
        persist()
    }

    /// Where to resume `video` on `origin` from a locally-recorded position, or nil
    /// when there is nothing worth resuming (same rule as `Video.resume`).
    func offlineResume(for video: Video, origin: String) -> Double? {
        let id = OfflineItem.makeID(origin: origin, jobId: video.job.id, position: video.position)
        guard let p = progress[id] else { return nil }
        return OfflinePolicy.resumeSeconds(seconds: p.seconds, duration: p.duration)
    }

    /// The locally-recorded positions not yet synced — the reserved drain hook for
    /// Line 3. 4c only buffers and exposes; it does not sync to the host.
    func pendingProgress() -> [(id: String, progress: OfflineProgress)] {
        progress.filter { !$0.value.synced }.map { (id: $0.key, progress: $0.value) }
    }

    /// Marks locally-recorded positions as synced (called by Line 3 after it pushes
    /// them). Unknown ids are ignored.
    func markSynced(_ ids: [String]) {
        var changed = false
        for id in ids where progress[id] != nil {
            progress[id]?.synced = true
            changed = true
        }
        if changed { persist() }
    }

    private func ensureRoot() {
        try? fileManager.createDirectory(at: root, withIntermediateDirectories: true)
        var url = root
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
    }

    /// Free space (bytes) on the volume holding `url`, for the real provider. Uses
    /// the "important usage" figure, which reflects what iOS will actually free for
    /// a non-purgeable write. Not unit-tested (depends on the real disk).
    static func volumeFreeBytes(at url: URL) -> Int64 {
        let values = try? url.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
        return Int64(values?.volumeAvailableCapacityForImportantUsage ?? 0)
    }

    /// The app's offline directory: an Application Support subfolder (excluded from
    /// backup by `ensureRoot`). Falls back to a temp dir if Application Support is
    /// somehow unavailable.
    static func defaultRoot() -> URL {
        let base = (try? FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                                 appropriateFor: nil, create: true)) ?? FileManager.default.temporaryDirectory
        return base.appendingPathComponent("OfflineDownloads", isDirectory: true)
    }

    /// The real store the app uses, with the real volume free-space provider.
    static func appStore() -> OfflineStore {
        let root = defaultRoot()
        let store = OfflineStore(root: root)
        store.freeSpaceProvider = { volumeFreeBytes(at: root) }
        return store
    }

    /// A stable, path-safe directory name for a host origin (FNV-1a, so it is the
    /// same across launches — unlike Swift's randomized `hashValue`).
    static func originDir(_ origin: String) -> String {
        var hash: UInt64 = 1469598103934665603  // FNV-1a 64-bit offset basis
        for byte in origin.utf8 {
            hash ^= UInt64(byte)
            hash = hash &* 1099511628211
        }
        return String(hash, radix: 16)
    }
}

#endif
