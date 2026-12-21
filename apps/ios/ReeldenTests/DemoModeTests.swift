// Tests for demo mode: the built-in sample library used to explore Reelden (and to
// let App Store review run the full flow) without pairing a real computer and without
// any network, backend, relay, payment or credentials.

import XCTest
@testable import Reelden

final class DemoModeTests: XCTestCase {
    // A fresh backend per test so mutations don't leak between cases.
    private var backend: DemoBackend!

    // A unique inbox base per test, so the share-inbox tests are hermetic and don't
    // depend on an App Group being provisioned in the unit-test host.
    private var inboxBase: URL!

    override func setUp() {
        super.setUp()
        inboxBase = FileManager.default.temporaryDirectory.appendingPathComponent("reelden-inbox-" + UUID().uuidString)
        Demo.inboxBaseOverride = inboxBase
        backend = DemoBackend()
    }

    override func tearDown() {
        Demo.inboxBaseOverride = nil
        if let inboxBase { try? FileManager.default.removeItem(at: inboxBase) }
        inboxBase = nil
        super.tearDown()
    }

    // MARK: Recognition / triggers

    func testDemoHostIsRecognised() {
        XCTAssertTrue(Demo.host.isDemo)
        XCTAssertFalse(Host(origin: "https://example.ts.net:8443", token: "x").isDemo)
    }

    func testTriggerWords() {
        XCTAssertTrue(Demo.isTrigger("demo"))
        XCTAssertTrue(Demo.isTrigger("  DEMO "))
        XCTAssertTrue(Demo.isTrigger("reelden://demo"))
        XCTAssertFalse(Demo.isTrigger("https://host.ts.net/pair#a.b"))
        XCTAssertFalse(Demo.isTrigger(""))
    }

    // MARK: Seed library

    func testSeedLibraryHasFinishedAndActiveVideos() async {
        let list = await backend.jobList()
        XCTAssertTrue(list.disk)
        XCTAssertFalse(list.jobs.isEmpty)
        XCTAssertTrue(list.jobs.contains { $0.isDone }, "demo library should contain playable videos")
        XCTAssertTrue(list.jobs.contains { $0.isActive }, "demo library should show a download in progress")
        XCTAssertFalse(list.folders.isEmpty)
        XCTAssertFalse(list.categories?.isEmpty ?? true)
    }

    func testSeedVideosArePlayable() async {
        let list = await backend.jobList()
        for job in list.jobs.filter(\.isDone) {
            XCTAssertTrue(Video(job: job, position: 0).isPlayable, "\(job.title) should play from the bundled sample")
        }
    }

    // P2-6: the default "continue watching" entry must seek inside the sample clip.
    func testContinueWatchingPositionIsWithinSampleLength() async {
        let list = await backend.jobList()
        let resumable = list.jobs
            .filter(\.isDone)
            .map { Video(job: $0, position: 0) }
            .compactMap(\.resume)
        XCTAssertFalse(resumable.isEmpty, "at least one seeded video should be resumable")
        for seconds in resumable {
            XCTAssertLessThanOrEqual(seconds, Demo.sampleSeconds,
                                     "resume position \(seconds)s exceeds the \(Demo.sampleSeconds)s sample clip")
        }
    }

    // MARK: Add / progress

    func testAddAppendsQueuedJob() async {
        let before = await backend.jobList().jobs.count
        let scenery = await sceneryFolder()
        await backend.add(url: "https://example.com/clip", folder: scenery, name: "我的影片")
        let list = await backend.jobList()
        XCTAssertEqual(list.jobs.count, before + 1)
        let added = list.jobs.first { $0.title == "我的影片" }
        XCTAssertNotNil(added)
        XCTAssertTrue(added?.isActive ?? false)
        XCTAssertEqual(added?.folder, scenery)
    }

    func testSaveProgressMakesVideoResumable() async {
        await backend.saveProgress(id: "demo-city", position: 0, seconds: 10, duration: Demo.sampleSeconds)
        let job = await backend.jobList().jobs.first { $0.id == "demo-city" }
        XCTAssertEqual(job.map { Video(job: $0, position: 0) }?.resume, 10)
    }

    // MARK: Delete / folder management (P2-5)

    func testDeleteRemovesFinishedVideo() async {
        await backend.change("demo-city", "delete")
        let stillThere = await backend.jobList().jobs.contains { $0.id == "demo-city" }
        XCTAssertFalse(stillThere, "a finished video must be removed by the delete action the UI sends")
    }

    func testRemoveDropsUnfinishedJob() async {
        await backend.change("demo-running", "remove")
        let stillThere = await backend.jobList().jobs.contains { $0.id == "demo-running" }
        XCTAssertFalse(stillThere)
    }

    func testDeleteNonEmptyFolderIsRefused() async {
        let scenery = await sceneryFolder()
        do {
            try await backend.deleteFolder(scenery)
            XCTFail("deleting a folder that still holds videos should fail")
        } catch let error as APIError {
            XCTAssertEqual(error.code, "folder_not_empty")
        } catch {
            XCTFail("unexpected error: \(error)")
        }
    }

    func testDeleteEmptyFolderSucceeds() async throws {
        let created = await backend.addFolder("臨時", category: "精選")
        try await backend.deleteFolder(created)
        let gone = await backend.folderList().folders.contains(created) == false
        XCTAssertTrue(gone)
    }

    func testRenameFolderMovesVideosWithNoOrphans() async throws {
        let scenery = await sceneryFolder()
        let category = scenery.components(separatedBy: "/").first!
        let renamed = "\(category)/新風景"
        let movedCount = await backend.jobList().jobs.filter { $0.folder == scenery }.count
        XCTAssertGreaterThan(movedCount, 0)
        try await backend.renameFolder(scenery, to: "新風景")
        let list = await backend.jobList()
        XCTAssertFalse(list.jobs.contains { $0.folder == scenery }, "no video should be left in the old folder name")
        XCTAssertEqual(list.jobs.filter { $0.folder == renamed }.count, movedCount)
        XCTAssertTrue(list.folders.contains(renamed))
        XCTAssertFalse(list.folders.contains(scenery))
    }

    func testDeleteNonEmptyCategoryIsRefused() async {
        let category = await sceneryFolder().components(separatedBy: "/").first!
        do {
            try await backend.deleteCategory(category)
            XCTFail("deleting a category that still has folders should fail")
        } catch let error as APIError {
            XCTAssertEqual(error.code, "category_not_empty")
        } catch {
            XCTFail("unexpected error: \(error)")
        }
    }

    func testRenameCategoryMovesVideosWithNoOrphans() async throws {
        let scenery = await sceneryFolder()
        // This is the default category (it holds the unfiled folder), reachable from
        // the category menu, so renaming it must carry unfiled and leave no orphans.
        let category = scenery.components(separatedBy: "/").first!
        let before = await backend.jobList().jobs.filter { $0.folder.hasPrefix(category + "/") }.count
        XCTAssertGreaterThan(before, 0)
        try await backend.renameCategory(category, to: "封面")
        let list = await backend.folderList()
        let jobs = await backend.jobList().jobs
        XCTAssertFalse(jobs.contains { $0.folder.hasPrefix(category + "/") }, "no video should keep the old category prefix")
        XCTAssertEqual(jobs.filter { $0.folder.hasPrefix("封面/") }.count, before)

        // P2-1: the default folder must still exist after its category is renamed.
        XCTAssertTrue(list.folders.contains(list.unfiled), "unfiled must point at an existing folder after the rename")
        XCTAssertTrue(list.unfiled.hasPrefix("封面/"), "unfiled should have moved into the renamed category")
        // P2-2: renaming must not create duplicate folder/category identifiers.
        XCTAssertEqual(Set(list.folders).count, list.folders.count, "no duplicate folders")
        XCTAssertEqual(Set(list.categories).count, list.categories.count, "no duplicate categories")
        // A later "add to default" must land in a real folder, not an orphan.
        await backend.add(url: "https://example.com/x", folder: list.unfiled, name: "之後新增")
        let after = await backend.jobList()
        let added = after.jobs.first { $0.title == "之後新增" }
        XCTAssertEqual(added?.folder, list.unfiled)
        XCTAssertTrue(after.folders.contains(added?.folder ?? ""), "the new job must not be an orphan")
    }

    func testRenameFolderToExistingNameIsRefusedAndKeepsState() async {
        let unfiledLeaf = await backend.folderList().unfiled.components(separatedBy: "/").last!
        let scenery = await sceneryFolder()
        let foldersBefore = await backend.folderList().folders
        do {
            // Rename the scenery folder onto the (existing) default folder's name.
            try await backend.renameFolder(scenery, to: unfiledLeaf)
            XCTFail("renaming a folder onto an existing sibling should fail")
        } catch let error as APIError {
            XCTAssertEqual(error.code, "folder_exists")
        } catch {
            XCTFail("unexpected error: \(error)")
        }
        let foldersAfter = await backend.folderList().folders
        XCTAssertEqual(foldersAfter, foldersBefore, "state must be unchanged after a refused rename")
        XCTAssertEqual(Set(foldersAfter).count, foldersAfter.count, "no duplicate folders")
    }

    func testRenameCategoryToExistingNameIsRefusedAndKeepsState() async {
        let list = await backend.folderList()
        let categories = list.categories
        guard categories.count >= 2 else { return XCTFail("need two categories") }
        let (first, second) = (categories[0], categories[1])
        let foldersBefore = list.folders
        do {
            try await backend.renameCategory(second, to: first)
            XCTFail("renaming a category onto an existing one should fail")
        } catch let error as APIError {
            XCTAssertEqual(error.code, "category_exists")
        } catch {
            XCTFail("unexpected error: \(error)")
        }
        let after = await backend.folderList()
        XCTAssertEqual(after.categories, categories, "categories must be unchanged after a refused rename")
        XCTAssertEqual(after.folders, foldersBefore, "folders must be unchanged after a refused rename")
    }

    func testEditRenamesAndMoves() async {
        let intro = await folder(ofJob: "demo-lesson-1")
        await backend.edit("demo-city", name: "新名字", folder: intro)
        let job = await backend.jobList().jobs.first { $0.id == "demo-city" }
        XCTAssertEqual(job?.title, "新名字")
        XCTAssertEqual(job?.folder, intro)
    }

    func testAddFolderAndCategory() async {
        let full = await backend.addFolder("海洋", category: "新分類")
        XCTAssertEqual(full, "新分類/海洋")
        let list = await backend.folderList()
        XCTAssertTrue(list.categories.contains("新分類"))
        XCTAssertTrue(list.folders.contains("新分類/海洋"))
    }

    // MARK: Share-extension import (P2-4)

    func testImportSharedAddsToLibrary() async {
        let scenery = await sceneryFolder()
        let before = await backend.jobList().jobs.count
        await backend.importShared([["url": "https://example.com/a", "folder": scenery, "name": "來自分享"]])
        let list = await backend.jobList()
        XCTAssertEqual(list.jobs.count, before + 1)
        let added = list.jobs.first { $0.title == "來自分享" }
        XCTAssertEqual(added?.folder, scenery)
        XCTAssertTrue(added?.isActive ?? false)
    }

    func testJobListDrainsPerFileInboxAndDeletesEachFile() async throws {
        let unfiled = await backend.folderList().unfiled
        // The extension writes one file per share; enqueue two to prove each is
        // consumed independently (no shared read-modify-write).
        try Demo.enqueueShare(url: "https://example.com/b", folder: unfiled, name: "分享進來的")
        try Demo.enqueueShare(url: "https://example.com/c", folder: unfiled, name: "第二個分享")
        let list = await backend.jobList()
        XCTAssertTrue(list.jobs.contains { $0.title == "分享進來的" })
        XCTAssertTrue(list.jobs.contains { $0.title == "第二個分享" }, "both queued shares should import")
        let remaining = try? FileManager.default.contentsOfDirectory(at: Demo.inboxDirectory()!, includingPropertiesForKeys: nil)
        XCTAssertEqual(remaining?.filter { $0.pathExtension == "json" }.count, 0, "each inbox file should be deleted after import")
    }

    func testDrainIsIdempotentAcrossRefreshes() async throws {
        try Demo.enqueueShare(url: "https://example.com/d", folder: await backend.folderList().unfiled, name: "只匯入一次")
        _ = await backend.jobList()
        let countAfterFirst = await backend.jobList().jobs.filter { $0.title == "只匯入一次" }.count
        XCTAssertEqual(countAfterFirst, 1, "a share must import exactly once, not again on the next refresh")
    }

    // A retryable read failure (the file is there but momentarily unreadable) must
    // leave the file in place for a later refresh, not silently drop the share. We
    // simulate an unreadable entry with a directory named like a share file: it is
    // listed by the drain but cannot be read as Data.
    func testDrainKeepsFileItCannotRead() async {
        let dir = Demo.inboxDirectory()!
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let unreadable = dir.appendingPathComponent(UUID().uuidString + ".json", isDirectory: true)
        try? FileManager.default.createDirectory(at: unreadable, withIntermediateDirectories: true)
        let before = await backend.jobList().jobs.count
        _ = await backend.jobList()
        let after = await backend.jobList().jobs.count
        XCTAssertEqual(after, before, "an unreadable entry must not import a job")
        XCTAssertTrue(FileManager.default.fileExists(atPath: unreadable.path),
                      "a retryable read failure must keep the file for a later refresh, not delete it")
    }

    // Genuinely corrupt JSON cannot be retried, so it is dropped (not kept forever),
    // and never imported.
    func testDrainDropsCorruptFileWithoutImporting() async throws {
        let dir = Demo.inboxDirectory()!
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        // Baseline before writing the corrupt file, so a job wrongly created on the
        // very first drain cannot hide in the comparison.
        let before = await backend.jobList().jobs.count
        let corrupt = dir.appendingPathComponent(UUID().uuidString + ".json")
        try Data(">>> not json <<<".utf8).write(to: corrupt)
        XCTAssertTrue(FileManager.default.fileExists(atPath: corrupt.path),
                      "the corrupt file must actually exist before we assert it is dropped")
        _ = await backend.jobList()
        let after = await backend.jobList().jobs.count
        XCTAssertEqual(after, before, "a corrupt entry must not import a job")
        XCTAssertFalse(FileManager.default.fileExists(atPath: corrupt.path),
                       "undecodable JSON must be dropped so it cannot wedge the inbox")
    }

    // A share claimed by an earlier drain that was interrupted before the import
    // (process killed after the atomic claim, before the job was created) must be
    // recovered and delivered — not lost. We reproduce that on-disk state directly:
    // a `<uuid>.processing` claim file the extension's JSON was renamed into, which
    // was never acknowledged. A later drain (even a fresh backend, i.e. a new
    // process) must import it exactly once and then clean the claim up.
    func testClaimedShareIsRecoveredAfterInterruptedImport() async throws {
        let dir = Demo.inboxDirectory()!
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let claim = dir.appendingPathComponent(UUID().uuidString + ".processing")
        let entry = ["url": "https://example.com/pending", "folder": await backend.folderList().unfiled, "name": "中斷後恢復"]
        try JSONSerialization.data(withJSONObject: entry).write(to: claim)
        // A new backend stands in for a new process: its in-memory library is empty
        // of this share and must recover the unacknowledged claim from disk.
        let fresh = DemoBackend()
        _ = await fresh.jobList()
        let imported = await fresh.jobList().jobs.filter { $0.title == "中斷後恢復" }.count
        XCTAssertEqual(imported, 1, "a claimed-but-unimported share must be recovered exactly once, not lost")
        XCTAssertFalse(FileManager.default.fileExists(atPath: claim.path),
                       "a recovered claim must be cleaned up after it is delivered")
    }

    // Once a claimed share has been imported, a failure to clean up its claim file
    // must only retry the cleanup — never import the share again. We import a claim
    // with cleanup blocked (read-only inbox), refresh repeatedly, and confirm the
    // share is imported exactly once; when cleanup becomes possible the claim is
    // removed.
    func testRecoveredShareIsNotDuplicatedWhenCleanupFails() async throws {
        let dir = Demo.inboxDirectory()!
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let claim = dir.appendingPathComponent(UUID().uuidString + ".processing")
        let entry = ["url": "https://example.com/ack", "folder": await backend.folderList().unfiled, "name": "清理失敗"]
        try JSONSerialization.data(withJSONObject: entry).write(to: claim)
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: dir.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path) }
        _ = await backend.jobList()
        _ = await backend.jobList()
        let whileBlocked = await backend.jobList().jobs.filter { $0.title == "清理失敗" }.count
        XCTAssertEqual(whileBlocked, 1, "a claim whose cleanup fails must still import exactly once, never duplicated")
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path)
        _ = await backend.jobList()
        let afterCleanup = await backend.jobList().jobs.filter { $0.title == "清理失敗" }.count
        XCTAssertEqual(afterCleanup, 1, "the share stays imported exactly once after the claim is finally cleaned up")
        XCTAssertFalse(FileManager.default.fileExists(atPath: claim.path),
                       "the claim is removed once cleanup is possible")
    }

    // A share that is readable but not yet deletable (delete failure) must NOT be
    // imported until it can be claimed (removed); otherwise two refreshes make two
    // jobs. We block unlink by making the inbox directory read-only.
    func testDrainDoesNotDuplicateWhenDeleteFails() async throws {
        let dir = Demo.inboxDirectory()!
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let unfiled = await backend.folderList().unfiled
        try Demo.enqueueShare(url: "https://example.com/dup", folder: unfiled, name: "刪除失敗")
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: dir.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path) }
        _ = await backend.jobList()
        _ = await backend.jobList()
        let whileBlocked = await backend.jobList().jobs.filter { $0.title == "刪除失敗" }.count
        XCTAssertEqual(whileBlocked, 0, "a share must not import while its file cannot be claimed (deleted)")
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path)
        _ = await backend.jobList()
        let afterClaimable = await backend.jobList().jobs.filter { $0.title == "刪除失敗" }.count
        XCTAssertEqual(afterClaimable, 1, "once claimable, the share imports exactly once, never duplicated")
    }

    // The enqueue helper must report failure instead of silently reporting success
    // when it cannot write into the shared container (so the share UI can show an
    // error rather than a false "added"). We point the inbox at a path that cannot
    // be created (a child of a regular file).
    func testEnqueueThrowsWhenItCannotWriteToSharedContainer() async throws {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data("x".utf8).write(to: base)   // a regular file, so <base>/demo-inbox can't be made
        defer { try? FileManager.default.removeItem(at: base) }
        Demo.inboxBaseOverride = base
        defer { Demo.inboxBaseOverride = nil }
        do {
            try Demo.enqueueShare(url: "https://example.com/e", folder: "精選/未整理", name: "寫入失敗")
            XCTFail("enqueue must throw when it cannot write into the shared container")
        } catch {
            // Expected: enqueue reports the failure instead of pretending success.
        }
    }

    func testBackendPublishesFoldersForTheExtension() async {
        // The extension reads these keys to offer the same folders (incl. app-created).
        let created = await backend.addFolder("分享目標", category: "精選")
        let published = SharedStore.defaults.stringArray(forKey: Demo.Shared.folders) ?? []
        XCTAssertTrue(published.contains(created))
    }

    // MARK: API wiring

    func testAPIForDemoHostReturnsDemoLibraryWithoutNetwork() async throws {
        // Intercept every URL request so we can assert the demo API path makes none.
        NetworkGuard.reset()
        URLProtocol.registerClass(NetworkGuard.self)
        defer { URLProtocol.unregisterClass(NetworkGuard.self) }

        let api = API(host: Demo.host)
        let list = try await api.jobs()
        XCTAssertFalse(list.jobs.isEmpty)
        XCTAssertTrue(list.jobs.contains { $0.isDone })
        _ = try await api.folders()
        try await api.add(url: "https://example.com/z", folder: list.unfiled ?? "", name: "n")
        try? await api.deleteFolder(list.unfiled ?? "")

        XCTAssertEqual(NetworkGuard.requestCount, 0, "demo API calls must make no network request")
    }

    func testDemoAssetUsesLocalFileNotNetwork() {
        // Fail closed: the bundled clip must exist, and the asset must never point at
        // the sentinel demo origin over the network.
        guard let bundled = Demo.sampleVideoURL else {
            return XCTFail("bundled demo-sample.mp4 is missing; demo playback must fail closed, not hit the network")
        }
        XCTAssertTrue(bundled.isFileURL)
        let api = API(host: Demo.host)
        let video = Video(job: Job(id: "demo-city", title: "城市縮時", host: "demo", status: "done",
                                   error: nil, files: ["city.mp4"], folder: "精選/風景",
                                   progress: nil, variants: nil, watched: nil), position: 0)
        let asset = api.asset(video, quality: .original)
        XCTAssertTrue(asset.url.isFileURL)
        XCTAssertFalse(asset.url.absoluteString.contains("demo.reelden.app"))
    }

    // MARK: Audio

    func testSeedHasFinishedPlayableAudioItem() async {
        let list = await backend.jobList()
        let audio = list.jobs.filter { $0.isDone }.map { Video(job: $0, position: 0) }.filter(\.isAudio)
        XCTAssertFalse(audio.isEmpty, "demo library should include a finished audio item to review")
        XCTAssertTrue(audio.allSatisfy(\.isPlayable))
    }

    func testDemoAudioAssetIsLocalNotNetwork() throws {
        guard let bundled = Demo.sampleAudioURL else {
            return XCTFail("bundled demo-audio.m4a is missing; audio demo playback must fail closed")
        }
        XCTAssertTrue(bundled.isFileURL)
        let api = API(host: Demo.host)
        let video = Video(job: Job(id: "demo-audio", title: "放鬆音樂", host: "demo", status: "done",
                                   error: nil, files: ["relax.m4a"], folder: "精選/風景",
                                   progress: nil, variants: nil, watched: nil, kind: "audio"), position: 0)
        XCTAssertTrue(video.isAudio)
        let asset = api.asset(video, quality: .original)
        XCTAssertTrue(asset.url.isFileURL)
        XCTAssertTrue(asset.url.lastPathComponent.hasSuffix(".m4a"))
        XCTAssertFalse(asset.url.absoluteString.contains("demo.reelden.app"))
    }

    func testAddAudioCreatesAudioKindJob() async {
        await backend.add(url: "https://e.com/a", folder: "精選/風景", name: "歌", audio: true)
        let list = await backend.jobList()
        let job = list.jobs.first { $0.title == "歌" }
        XCTAssertEqual(job?.kind, "audio")
        XCTAssertEqual(job?.files.first.map { ($0 as NSString).pathExtension }, "m4a")
    }

    func testImportedAudioShareKeepsAudioKind() async {
        await backend.importShared([["url": "https://e.com/s", "folder": "精選/風景",
                                     "name": "分享歌", "audio": "true"]])
        let list = await backend.jobList()
        XCTAssertEqual(list.jobs.first { $0.title == "分享歌" }?.kind, "audio")
    }

    func testEditKeepsAudioKind() async {
        await backend.add(url: "https://e.com/a", folder: "精選/風景", name: "歌", audio: true)
        var list = await backend.jobList()
        let id = list.jobs.first { $0.title == "歌" }!.id
        await backend.edit(id, name: "改名的歌", folder: nil)
        list = await backend.jobList()
        XCTAssertEqual(list.jobs.first { $0.id == id }?.kind, "audio", "renaming must not drop the audio kind")
    }

    // MARK: Host isolation (P2-3)

    @MainActor
    func testStaleRefreshFromPriorHostIsIgnored() async {
        let model = AppModel()
        await model.paired(Demo.host)                 // generation bumped; demo library loaded
        XCTAssertEqual(model.connection, .ready)
        let demoCount = model.jobs.count
        XCTAssertGreaterThan(demoCount, 0)
        // A response that began under a previous host (an earlier generation) arrives
        // late; it must not overwrite the demo library now showing.
        let stale = JobList(
            jobs: [Job(id: "real-1", title: "real", host: "h", status: "done", error: nil,
                       files: ["r.mp4"], folder: "a/b", progress: nil, variants: nil, watched: nil)],
            folders: ["a/b"], categories: ["a"], unfiled: "a/b", disk: false)
        model.ingest(stale, categories: ["a"], unfiled: "a/b", token: model.refreshToken - 1)
        XCTAssertEqual(model.jobs.count, demoCount)
        XCTAssertTrue(model.jobs.allSatisfy { $0.host == "demo" }, "demo library must survive a stale prior-host response")
    }

    // MARK: Helpers

    /// A non-default folder that holds seeded videos (the scenery folder).
    private func sceneryFolder() async -> String {
        await folder(ofJob: "demo-sunset")
    }

    private func folder(ofJob id: String) async -> String {
        await backend.jobList().jobs.first { $0.id == id }!.folder
    }
}

/// Counts (and blocks) every URL request, so a test can assert that a code path —
/// here, the demo API — makes no network request at all.
final class NetworkGuard: URLProtocol {
    private static let lock = NSLock()
    private static var count = 0

    static func reset() { lock.lock(); count = 0; lock.unlock() }
    static var requestCount: Int { lock.lock(); defer { lock.unlock() }; return count }

    override class func canInit(with request: URLRequest) -> Bool {
        lock.lock(); count += 1; lock.unlock()
        return true
    }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        client?.urlProtocol(self, didFailWithError: URLError(.networkConnectionLost))
    }
    override func stopLoading() {}
}
