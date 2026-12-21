// Tests for demo mode: the built-in sample library used to explore Reelden (and to
// let App Store review run the full flow) without pairing a real computer and without
// any network, backend, relay, payment or credentials.

import XCTest
@testable import Reelden

final class DemoModeTests: XCTestCase {
    // A fresh backend per test so mutations don't leak between cases.
    private var backend: DemoBackend!

    override func setUp() {
        super.setUp()
        // Clear the shared demo inbox so the app-group drain tests are hermetic.
        SharedStore.defaults.removeObject(forKey: Demo.Shared.inbox)
        backend = DemoBackend()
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
        let category = scenery.components(separatedBy: "/").first!
        let before = await backend.jobList().jobs.filter { $0.folder.hasPrefix(category + "/") }.count
        XCTAssertGreaterThan(before, 0)
        try await backend.renameCategory(category, to: "封面")
        let list = await backend.jobList()
        XCTAssertFalse(list.jobs.contains { $0.folder.hasPrefix(category + "/") }, "no video should keep the old category prefix")
        XCTAssertEqual(list.jobs.filter { $0.folder.hasPrefix("封面/") }.count, before)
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

    func testJobListDrainsSharedInboxAndClearsIt() async {
        let unfiled = await backend.folderList().unfiled
        SharedStore.defaults.set([["url": "https://example.com/b", "folder": unfiled, "name": "分享進來的"]],
                                 forKey: Demo.Shared.inbox)
        let list = await backend.jobList()
        XCTAssertTrue(list.jobs.contains { $0.title == "分享進來的" }, "a queued share should appear in the library")
        XCTAssertNil(SharedStore.defaults.array(forKey: Demo.Shared.inbox), "the inbox should be cleared after import")
    }

    func testBackendPublishesFoldersForTheExtension() async {
        // The extension reads these keys to offer the same folders (incl. app-created).
        let created = await backend.addFolder("分享目標", category: "精選")
        let published = SharedStore.defaults.stringArray(forKey: Demo.Shared.folders) ?? []
        XCTAssertTrue(published.contains(created))
    }

    // MARK: API wiring

    func testAPIForDemoHostReturnsDemoLibraryWithoutNetwork() async throws {
        let api = API(host: Demo.host)
        let list = try await api.jobs()
        XCTAssertFalse(list.jobs.isEmpty)
        XCTAssertTrue(list.jobs.contains { $0.isDone })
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
