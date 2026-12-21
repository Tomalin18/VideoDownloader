// Audio-only capability detection across the two code paths that request a
// download: the app's API.add (iPhone add sheet + Mac window) and the share
// extension's decision helper (AudioSupport.swift, compiled into this target).
//
// New hosts echo {"kind":"audio"} from POST /api/jobs; hosts before jobs.kind
// ignore the `audio` flag, queue a normal video, and omit `kind`. A client that
// requested audio must treat a missing/non-"audio" kind as "host too old" rather
// than a silent video download — while a video request must never warn.

import XCTest
@testable import Reelden

final class AudioHostSupportTests: XCTestCase {
    private func body(_ json: String) -> Data { Data(json.utf8) }

    // MARK: API.confirmsAudio (pure classification)

    func testNewHostEchoesAudioKind() {
        XCTAssertTrue(API.confirmsAudio(body(#"{"ok":true,"kind":"audio"}"#)))
    }

    func testVideoKindIsNotAudioConfirmation() {
        XCTAssertFalse(API.confirmsAudio(body(#"{"ok":true,"kind":"video"}"#)))
    }

    func testOldHostOmitsKind() {
        XCTAssertFalse(API.confirmsAudio(body(#"{"ok":true}"#)))
    }

    func testUnknownKindIsNotAudio() {
        XCTAssertFalse(API.confirmsAudio(body(#"{"ok":true,"kind":"podcast"}"#)))
    }

    func testUnparseableOrEmptyBodyIsNotAudio() {
        XCTAssertFalse(API.confirmsAudio(body("not json")))
        XCTAssertFalse(API.confirmsAudio(Data()))
    }

    // MARK: API.add error path (goes red if the throw in API.add is removed)

    private func api() -> API { API(host: Host(origin: "https://host.example.ts.net:8443", token: "tok")) }

    private func runAdd(audio: Bool, responseBody: String) async -> Error? {
        StubHostProtocol.body = body(responseBody)
        URLProtocol.registerClass(StubHostProtocol.self)
        defer { URLProtocol.unregisterClass(StubHostProtocol.self) }
        do {
            try await api().add(url: "https://e.com/x", folder: "f", name: nil, audio: audio)
            return nil
        } catch {
            return error
        }
    }

    private func assertAudioUnsupported(_ error: Error?, _ message: String) {
        guard let apiError = error as? APIError else {
            return XCTFail("\(message): expected APIError, got \(String(describing: error))")
        }
        XCTAssertEqual(apiError.code, "audio_unsupported", message)
    }

    func testAddThrowsWhenAudioRequestedButKindMissing() async {
        assertAudioUnsupported(await runAdd(audio: true, responseBody: #"{"ok":true}"#),
                               "an old host that omits kind must be reported, not treated as success")
    }

    func testAddThrowsWhenAudioRequestedButKindUnknown() async {
        assertAudioUnsupported(await runAdd(audio: true, responseBody: #"{"ok":true,"kind":"podcast"}"#),
                               "a kind other than audio does not confirm an audio-only download")
    }

    func testAddThrowsWhenAudioRequestedButBodyUnparseable() async {
        assertAudioUnsupported(await runAdd(audio: true, responseBody: "not json"),
                               "an unparseable body cannot confirm audio and must be reported")
    }

    func testAddSucceedsWhenAudioConfirmed() async {
        let error = await runAdd(audio: true, responseBody: #"{"ok":true,"kind":"audio"}"#)
        XCTAssertNil(error, "a confirmed audio download must not raise")
    }

    func testVideoRequestNeverWarnsEvenWhenKindMissing() async {
        let error = await runAdd(audio: false, responseBody: #"{"ok":true}"#)
        XCTAssertNil(error, "a video download must not be affected by a missing kind")
    }

    // MARK: Share extension decision (AudioSupport.swift)

    // Both mis-timings resolve by the captured snapshot, not the live toggle:
    // an audio request against an old host warns even if the user later switched off;
    // a video request never warns even if the user later switched on.
    func testShareAudioSnapshotAgainstOldHostWarns() {
        XCTAssertTrue(audioUnsupportedWarningNeeded(requestedAudio: true, responseBody: body(#"{"ok":true}"#)))
    }

    func testShareVideoSnapshotNeverWarns() {
        XCTAssertFalse(audioUnsupportedWarningNeeded(requestedAudio: false, responseBody: body(#"{"ok":true}"#)))
        XCTAssertFalse(audioUnsupportedWarningNeeded(requestedAudio: false, responseBody: body(#"{"ok":true,"kind":"audio"}"#)))
    }

    func testShareAudioConfirmedDoesNotWarn() {
        XCTAssertFalse(audioUnsupportedWarningNeeded(requestedAudio: true, responseBody: body(#"{"ok":true,"kind":"audio"}"#)))
    }

    func testShareAudioUnknownKindWarns() {
        XCTAssertTrue(audioUnsupportedWarningNeeded(requestedAudio: true, responseBody: body(#"{"ok":true,"kind":"podcast"}"#)))
    }
}

/// Answers every request 201 with a fixed body, so API.add's response handling is
/// exercised with no real network.
final class StubHostProtocol: URLProtocol {
    static var body = Data()

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func stopLoading() {}

    override func startLoading() {
        let response = HTTPURLResponse(url: request.url!, statusCode: 201, httpVersion: nil, headerFields: nil)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: StubHostProtocol.body)
        client?.urlProtocolDidFinishLoading(self)
    }
}
