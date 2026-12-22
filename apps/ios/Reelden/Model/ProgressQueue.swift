// Offline queue for playback progress. When a progress save can't reach the
// computer (offline, between networks), it is stored on disk with the moment it
// was watched (updatedAt, seconds) and retried later. Because the host keeps the
// newest position per device, a late upload of an older position is ignored, so
// replaying the queue is always safe.
//
// Line 4 (offline downloads) writes progress the same way: call
// API.saveProgress(..., updatedAt:) — offline writes land here and sync on
// reconnect, no separate path needed.

import Foundation

/// One unsent progress save.
struct PendingProgress: Codable, Equatable {
    let origin: String
    let id: String
    let position: Int
    let seconds: Double
    let duration: Double
    let updatedAt: Int64
}

actor ProgressQueue {
    static let shared = ProgressQueue()

    /// Test seam: when set, the queue persists here instead of the caches dir.
    static var fileOverride: URL?

    private var entries: [PendingProgress] = []
    private var loaded = false

    private var fileURL: URL {
        if let override = Self.fileOverride { return override }
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return base.appendingPathComponent("reelden-progress-queue.json")
    }

    private func load() {
        guard !loaded else { return }
        loaded = true
        if let data = try? Data(contentsOf: fileURL),
           let saved = try? JSONDecoder().decode([PendingProgress].self, from: data) {
            entries = saved
        }
    }

    private func persist() {
        if let data = try? JSONEncoder().encode(entries) {
            try? data.write(to: fileURL, options: .atomic)
        }
    }

    /// Queues a save, keeping only the newest entry per (origin, id, position):
    /// an older position for the same file is always superseded, so the queue
    /// stays small and never resurrects a stale position.
    func enqueue(_ entry: PendingProgress) {
        load()
        entries.removeAll { $0.origin == entry.origin && $0.id == entry.id && $0.position == entry.position && $0.updatedAt <= entry.updatedAt }
        let newerExists = entries.contains { $0.origin == entry.origin && $0.id == entry.id && $0.position == entry.position }
        if !newerExists { entries.append(entry) }
        persist()
    }

    func pending(for origin: String) -> [PendingProgress] {
        load()
        return entries.filter { $0.origin == origin }
    }

    func count() -> Int {
        load()
        return entries.count
    }

    /// Sends every queued save for `api`'s host, oldest first, removing each as it
    /// succeeds. Stops at the first failure (still offline) and keeps the rest.
    func flush(_ api: API) async {
        load()
        let mine = entries.filter { $0.origin == api.host.origin }.sorted { $0.updatedAt < $1.updatedAt }
        for entry in mine {
            do {
                try await api.postProgress(entry)
                entries.removeAll { $0 == entry }
                persist()
            } catch {
                break
            }
        }
    }
}
