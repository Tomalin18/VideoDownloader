// Audio-only capability decision for the share extension, kept as free functions
// so it can be unit-tested without the UIViewController (the ShareExtension target
// has no test host; ReeldenTests compiles this file in directly). Mirrors
// API.confirmsAudio in the app target — the extension can't import the app module.

import Foundation

/// Whether the host confirmed an audio-only download from its POST /api/jobs
/// response. New hosts echo `{"kind":"audio"}`; hosts before jobs.kind ignore the
/// `audio` flag and omit `kind`, so a missing or non-"audio" kind means the host is
/// too old for audio-only downloads.
func hostConfirmsAudio(_ responseBody: Data) -> Bool {
    let object = try? JSONSerialization.jsonObject(with: responseBody) as? [String: Any]
    return (object?["kind"] as? String) == "audio"
}

/// Whether to warn that the host ignored an audio-only request and queued a video.
/// `requestedAudio` must be the value captured when the request was sent, not the
/// live toggle: the user can flip the switch during the in-flight request, which
/// would otherwise cause a missed warning (switched off after an audio send) or a
/// false warning (switched on after a video send). Video requests never warn, even
/// against an old host that omits `kind`.
func audioUnsupportedWarningNeeded(requestedAudio: Bool, responseBody: Data) -> Bool {
    requestedAudio && !hostConfirmsAudio(responseBody)
}
