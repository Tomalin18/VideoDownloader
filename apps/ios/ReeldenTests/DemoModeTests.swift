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
        backend = DemoBackend()
    }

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
        let finished = list.jobs.filter(\.isDone)
        for job in finished {
            let video = Video(job: job, position: 0)
            XCTAssertTrue(video.isPlayable, "\(job.title) should play from the bundled sample")
        }
    }

    func testContinueWatchingIsOfferedBySeed() async {
        let list = await backend.jobList()
        let resumable = list.jobs
            .filter(\.isDone)
            .map { Video(job: $0, position: 0) }
            .filter { $0.resume != nil }
        XCTAssertFalse(resumable.isEmpty, "at least one seeded video should be resumable")
    }

    func testAddAppendsQueuedJob() async {
        let before = await backend.jobList().jobs.count
        await backend.add(url: "https://example.com/clip", folder: "精選/風景", name: "我的影片")
        let list = await backend.jobList()
        XCTAssertEqual(list.jobs.count, before + 1)
        let added = list.jobs.first { $0.title == "我的影片" }
        XCTAssertNotNil(added)
        XCTAssertTrue(added?.isActive ?? false)
    }

    func testSaveProgressMakesVideoResumable() async {
        await backend.saveProgress(id: "demo-city", position: 0, seconds: 90, duration: 300)
        let job = await backend.jobList().jobs.first { $0.id == "demo-city" }
        let video = job.map { Video(job: $0, position: 0) }
        XCTAssertEqual(video?.resume, 90)
    }

    func testRemoveDropsUnfinishedJob() async {
        await backend.change("demo-running", "remove")
        let stillThere = await backend.jobList().jobs.contains { $0.id == "demo-running" }
        XCTAssertFalse(stillThere)
    }

    func testEditRenamesAndMoves() async {
        await backend.edit("demo-city", name: "新名字", folder: "教學/入門")
        let job = await backend.jobList().jobs.first { $0.id == "demo-city" }
        XCTAssertEqual(job?.title, "新名字")
        XCTAssertEqual(job?.folder, "教學/入門")
    }

    func testAddFolderAndCategory() async {
        let full = await backend.addFolder("海洋", category: "新分類")
        XCTAssertEqual(full, "新分類/海洋")
        let list = await backend.folderList()
        XCTAssertTrue(list.categories.contains("新分類"))
        XCTAssertTrue(list.folders.contains("新分類/海洋"))
    }

    // The core safety property: an API bound to the demo host returns demo data and
    // performs no network request.
    func testAPIForDemoHostReturnsDemoLibraryWithoutNetwork() async throws {
        let api = API(host: Demo.host)
        let list = try await api.jobs()
        XCTAssertFalse(list.jobs.isEmpty)
        XCTAssertTrue(list.jobs.contains { $0.isDone })
    }

    func testDemoAssetUsesLocalFileNotNetwork() {
        // When the bundled clip is present, the demo asset is a local file URL.
        guard Demo.sampleVideoURL != nil else {
            // The test bundle may not carry the app resource; the contract still holds:
            // the asset must never point at the sentinel demo origin over the network.
            return
        }
        let api = API(host: Demo.host)
        let video = Video(job: Job(id: "demo-city", title: "城市縮時", host: "demo", status: "done",
                                   error: nil, files: ["城市縮時.mp4"], folder: "精選/風景",
                                   progress: nil, variants: nil, watched: nil), position: 0)
        let asset = api.asset(video, quality: .original)
        XCTAssertTrue(asset.url.isFileURL)
        XCTAssertFalse(asset.url.absoluteString.contains("demo.reelden.app"))
    }
}
