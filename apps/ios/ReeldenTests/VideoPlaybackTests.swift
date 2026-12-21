// Playability rules for audio-only downloads and older (kind-less) libraries.
//
// Audio has no video track, so the native player streams it as-is: it must never be
// judged "preparing" (needs a compatible copy) and must never request ?q=compat from
// the host. Older hosts omit `kind`; a missing kind is treated as video.

import XCTest
@testable import Reelden

final class VideoPlaybackTests: XCTestCase {
    private func video(kind: String?, file: String, variants: [[String]]? = nil) -> Video {
        let job = Job(id: "j", title: "t", host: "h", status: "done", error: nil,
                      files: [file], folder: "f", progress: nil, variants: variants,
                      watched: nil, kind: kind)
        return Video(job: job, position: 0)
    }

    // kind == "audio" + an audio file + no variants ([[]] → an empty variant list for
    // this position) must play directly: audio, not needing a compat copy, playable.
    func testAudioKindPlaysDirectlyWithoutVariants() {
        let v = video(kind: "audio", file: "song.m4a", variants: [[]])
        XCTAssertTrue(v.isAudio)
        XCTAssertFalse(v.needsCompat)
        XCTAssertTrue(v.isPlayable)
        XCTAssertFalse(v.variants.contains("compat"), "audio plays without any prepared variant")
    }

    // Older hosts don't send `kind`; an audio file extension is then the only signal.
    func testAudioFileWithoutKindPlaysDirectly() {
        for ext in ["m4a", "mp3", "aac"] {
            let v = video(kind: nil, file: "track.\(ext)")
            XCTAssertTrue(v.isAudio, "\(ext) should be recognised as audio")
            XCTAssertFalse(v.needsCompat)
            XCTAssertTrue(v.isPlayable)
        }
    }

    // A kind-less job (old library data) is treated as video, not audio: an MP4 plays,
    // an unusual container is still "preparing" until a compat copy exists.
    func testMissingKindIsTreatedAsVideo() {
        let mp4 = video(kind: nil, file: "clip.mp4")
        XCTAssertFalse(mp4.isAudio)
        XCTAssertFalse(mp4.needsCompat)
        XCTAssertTrue(mp4.isPlayable)

        let mkv = video(kind: nil, file: "clip.mkv")
        XCTAssertFalse(mkv.isAudio)
        XCTAssertTrue(mkv.needsCompat)
        XCTAssertFalse(mkv.isPlayable)
    }

    // kind == "video" keeps the existing behaviour: unusual containers need a compat copy.
    func testVideoKindStillNeedsCompat() {
        let unprepared = video(kind: "video", file: "clip.mkv")
        XCTAssertFalse(unprepared.isAudio)
        XCTAssertTrue(unprepared.needsCompat)
        XCTAssertFalse(unprepared.isPlayable)

        let prepared = video(kind: "video", file: "clip.mkv", variants: [["compat"]])
        XCTAssertTrue(prepared.isPlayable)
    }

    // The native fix for the old server-fallback gap: audio is streamed from the plain
    // /stream path, never ?q=compat, for both quality choices (audio has no compact copy).
    func testAudioAssetNeverRequestsCompat() {
        let api = API(host: Host(origin: "https://host.example.ts.net:8443", token: "tok"))
        let v = video(kind: "audio", file: "song.m4a")
        XCTAssertEqual(api.asset(v, quality: .original).url.absoluteString,
                       "https://host.example.ts.net:8443/stream/j/0")
        XCTAssertEqual(api.asset(v, quality: .compact).url.absoluteString,
                       "https://host.example.ts.net:8443/stream/j/0")
    }
}
