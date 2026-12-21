// Playability rules for audio-only downloads and older (kind-less) libraries.
//
// Audio has no video track, so the native player streams it as-is: it must never be
// judged "preparing" (needs a compatible copy) and must never request ?q=compat from
// the host. Older hosts omit `kind`; a missing kind is treated as video.

import SwiftUI
import UIKit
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

    // The poster hue must match the web (app.js HUES / hueOf), keyed on folder, so an
    // item is the same colour everywhere. Known vectors from the JS formula.
    func testPosterHueMatchesWeb() {
        XCTAssertEqual(Palette.hue(for: ""), 28)      // hash 0 -> HUES[0]
        XCTAssertEqual(Palette.hue(for: "A"), 12)     // 65 % 10 = 5 -> HUES[5]
        XCTAssertTrue(Palette.hues.contains(Palette.hue(for: "精選/風景")))
        XCTAssertEqual(Palette.hue(for: "精選/風景"), Palette.hue(for: "精選/風景"))
    }

    func testHSLColourConversion() {
        func rgb(_ color: Color) -> [CGFloat] {
            var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0, a: CGFloat = 0
            UIColor(color).getRed(&r, green: &g, blue: &b, alpha: &a)
            return [r, g, b]
        }
        for (got, want) in [(rgb(Color(hslHue: 0, 1, 0.5)), [1, 0, 0] as [CGFloat]),
                            (rgb(Color(hslHue: 120, 1, 0.5)), [0, 1, 0]),
                            (rgb(Color(hslHue: 0, 0, 0.5)), [0.5, 0.5, 0.5])] {
            for (a, b) in zip(got, want) { XCTAssertEqual(a, b, accuracy: 0.01) }
        }
    }

    // API.add(audio:) must put audio:true in the POST body only when requested.
    func testAddSendsAudioFlag() async throws {
        let api = API(host: Host(origin: "https://host.example.ts.net:8443", token: "tok"))

        try await capture { try await api.add(url: "https://e.com/x", folder: "f", name: nil, audio: true) }
        let on = try XCTUnwrap(CaptureProtocol.lastBody)
        XCTAssertEqual(on["audio"] as? Bool, true)
        XCTAssertEqual(on["urls"] as? String, "https://e.com/x")

        try await capture { try await api.add(url: "https://e.com/y", folder: "f", name: nil, audio: false) }
        let off = try XCTUnwrap(CaptureProtocol.lastBody)
        XCTAssertNil(off["audio"], "a video download must not send the audio flag")
    }

    // The share extension's audio toggle must read a real localized key, not only the
    // in-code fallback; the key must exist in the extension's bundled strings.
    func testShareExtensionLocalisesAudioToggle() throws {
        guard let plugIns = Bundle.main.builtInPlugInsURL,
              let appex = (try? FileManager.default.contentsOfDirectory(at: plugIns, includingPropertiesForKeys: nil))?
                  .first(where: { $0.pathExtension == "appex" }),
              let bundle = Bundle(url: appex) else {
            throw XCTSkip("ShareExtension.appex is not embedded in this test host; cannot inspect its resources")
        }
        let value = bundle.localizedString(forKey: "audio_only", value: "__missing__", table: nil)
        XCTAssertEqual(value, "只下載音訊")
    }

    private func capture(_ work: () async throws -> Void) async throws {
        CaptureProtocol.lastBody = nil
        URLProtocol.registerClass(CaptureProtocol.self)
        defer { URLProtocol.unregisterClass(CaptureProtocol.self) }
        try await work()
    }
}

/// Captures the JSON body of a POST (the share flow uses its own URLSession, so this
/// covers the app's API.add path) and answers 201, so no real network is used.
final class CaptureProtocol: URLProtocol {
    static var lastBody: [String: Any]?

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func stopLoading() {}

    override func startLoading() {
        // Echo the created kind like a current host (crates/engine/src/http.rs
        // add_jobs), so an audio request is confirmed and API.add does not treat it
        // as an old, kind-less host.
        var kind = "video"
        if let data = request.bodyData,
           let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            CaptureProtocol.lastBody = json
            if json["audio"] as? Bool == true { kind = "audio" }
        }
        let response = HTTPURLResponse(url: request.url!, statusCode: 201, httpVersion: nil, headerFields: nil)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(#"{"ok":true,"kind":"\#(kind)"}"#.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
}

private extension URLRequest {
    /// URLSession moves httpBody into httpBodyStream for a custom URLProtocol.
    var bodyData: Data? {
        if let body = httpBody { return body }
        guard let stream = httpBodyStream else { return nil }
        stream.open(); defer { stream.close() }
        var data = Data()
        let size = 4096
        let buffer = UnsafeMutablePointer<UInt8>.allocate(capacity: size)
        defer { buffer.deallocate() }
        while stream.hasBytesAvailable {
            let read = stream.read(buffer, maxLength: size)
            if read <= 0 { break }
            data.append(buffer, count: read)
        }
        return data
    }
}
