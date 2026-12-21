// Audio playability on the Mac library app (same shared Model as iPhone): an audio
// item plays directly, with no compat copy and no ?q=compat request.

import XCTest
@testable import Reelden_Library

final class AudioPlaybackTests: XCTestCase {
    private func video(kind: String?, file: String) -> Video {
        Video(job: Job(id: "j", title: "t", host: "h", status: "done", error: nil,
                       files: [file], folder: "f", progress: nil, variants: nil,
                       watched: nil, kind: kind), position: 0)
    }

    func testAudioIsDirectlyPlayable() {
        let v = video(kind: "audio", file: "song.m4a")
        XCTAssertTrue(v.isAudio)
        XCTAssertFalse(v.needsCompat)
        XCTAssertTrue(v.isPlayable)
    }

    func testAudioAssetHasNoCompatQuery() {
        let api = API(host: Host(origin: "https://host.example.ts.net:8443", token: "tok"))
        let v = video(kind: "audio", file: "song.m4a")
        XCTAssertEqual(api.asset(v, quality: .original).url.absoluteString,
                       "https://host.example.ts.net:8443/stream/j/0")
    }

    func testMissingKindVideoStillNeedsCompat() {
        let v = video(kind: nil, file: "clip.mkv")
        XCTAssertFalse(v.isAudio)
        XCTAssertTrue(v.needsCompat)
        XCTAssertFalse(v.isPlayable)
    }

    func testPosterHueMatchesWeb() {
        XCTAssertEqual(Palette.hue(for: ""), 28)
        XCTAssertEqual(Palette.hue(for: "A"), 12)
    }
}
