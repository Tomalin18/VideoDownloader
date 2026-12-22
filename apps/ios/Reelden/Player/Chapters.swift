// Chapter helpers for the player: decide when to skip a skippable segment, and
// the manual "skip" button shown while inside one.

import SwiftUI

/// Small tolerance (seconds) so we don't re-fire a skip right at a segment's end.
private let skipTolerance = 0.3

/// When `seconds` falls inside a skippable segment, returns the time to jump to
/// (the segment's end); otherwise nil. Pure, so it is unit tested without a
/// player. The caller decides whether to act (auto-skip) or offer a button.
func autoSkipTarget(_ chapters: [Chapter], at seconds: Double) -> Double? {
    for chapter in chapters where chapter.isSkippable {
        if seconds >= chapter.start && seconds < chapter.end - skipTolerance {
            return chapter.end
        }
    }
    return nil
}

/// Manual skip prompt: visible only while inside a skippable segment (auto-skip
/// off). Plain wording, no third-party name.
struct SkipButton: View {
    let player: Player

    var body: some View {
        if player.skipTarget != nil {
            Button { player.skipCurrentSegment() } label: {
                Label("player.skip_segment", systemImage: "forward.fill")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.white)
                    .padding(.horizontal, 16).padding(.vertical, 10)
                    .background(.ultraThinMaterial, in: .capsule)
            }
            .environment(\.colorScheme, .dark)
            .transition(.opacity)
        }
    }
}
