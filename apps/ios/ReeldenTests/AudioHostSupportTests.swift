// Audio-only capability detection: whether the host confirmed an audio-only
// download from its POST /api/jobs response. New hosts echo {"kind":"audio"};
// hosts before jobs.kind ignore the `audio` flag and omit kind, so the client
// must read a missing/"video" kind as "host too old" rather than a silent video
// download. See API.confirmsAudio and crates/engine/src/http.rs add_jobs.

import XCTest
@testable import Reelden

final class AudioHostSupportTests: XCTestCase {
    private func body(_ json: String) -> Data { Data(json.utf8) }

    func testNewHostEchoesAudioKind() {
        XCTAssertTrue(API.confirmsAudio(body(#"{"ok":true,"kind":"audio"}"#)))
    }

    func testVideoKindIsNotAudioConfirmation() {
        XCTAssertFalse(API.confirmsAudio(body(#"{"ok":true,"kind":"video"}"#)))
    }

    func testOldHostOmitsKind() {
        // Pre-jobs.kind hosts respond {"ok":true} and have already queued a video.
        XCTAssertFalse(API.confirmsAudio(body(#"{"ok":true}"#)))
    }

    func testUnparseableOrEmptyBodyIsNotAudio() {
        XCTAssertFalse(API.confirmsAudio(body("not json")))
        XCTAssertFalse(API.confirmsAudio(Data()))
    }
}
