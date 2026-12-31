import AVFoundation
import SwiftUI

// Hundredths keep repeated ±0.01 adjustments exact. AVKit's own speed menu
// updates defaultRate too, so keep each window's controls tied to its player.
enum PlaybackSpeed {
    static let range = 25...200
    static let key = "playbackSpeedHundredths"

    static func restore(on player: AVPlayer) {
        let saved = UserDefaults.standard.integer(forKey: key)
        player.defaultRate = range.contains(saved) ? Float(saved) / 100 : 1
    }

    static func apply(_ value: Int, to player: AVPlayer) {
        let rate = Float(min(range.upperBound, max(range.lowerBound, value))) / 100
        let playing = player.rate > 0
        player.defaultRate = rate
        if playing { player.rate = rate }
    }
}

struct PlaybackSpeedButton: View {
    let player: AVPlayer
    let onExpansion: (Bool) -> Void
    @State private var expanded = false
    @State private var speed = 100

    private func label(_ value: Int) -> String {
        String(format: NSLocalizedString("player.speed_value", comment: ""), Double(value) / 100)
    }

    var body: some View {
        Button { expanded = true } label: {
            Text(label(speed))
                .font(.subheadline.weight(.semibold)).monospacedDigit()
                .foregroundStyle(.white)
                .padding(.horizontal, 10)
                .frame(minHeight: 44)
                .background(.ultraThinMaterial, in: Capsule())
        }
        .onChange(of: expanded) { _, value in onExpansion(value) }
        .buttonStyle(.plain)
        .accessibilityLabel(Text("player.speed"))
        .accessibilityValue(label(speed))
        .environment(\.colorScheme, .dark)
        .onAppear { speed = Int((player.defaultRate * 100).rounded()) }
        .onReceive(player.publisher(for: \.defaultRate, options: [.new]).removeDuplicates()) { rate in
            let value = Int((rate * 100).rounded())
            guard PlaybackSpeed.range.contains(value) else { return }
            speed = value
            UserDefaults.standard.set(value, forKey: PlaybackSpeed.key)
        }
        #if os(iOS)
        .sheet(isPresented: $expanded) {
            ScrollView { controls }
                .presentationDetents([.height(246), .large])
                .presentationDragIndicator(.visible)
        }
        #else
        .popover(isPresented: $expanded) { controls.frame(width: 360) }
        #endif
    }

    private var controls: some View {
        VStack(spacing: 8) {
            Text("player.speed").font(.headline)
            HStack(spacing: 4) {
                adjust(-10, "player.speed_down_tenth")
                adjust(-1, "player.speed_down")
                Text(label(speed)).font(.headline).monospacedDigit()
                    .frame(maxWidth: .infinity)
                adjust(1, "player.speed_up")
                adjust(10, "player.speed_up_tenth")
            }
            Slider(value: Binding(get: { Double(speed) }, set: { PlaybackSpeed.apply(Int($0.rounded()), to: player) }),
                   in: Double(PlaybackSpeed.range.lowerBound)...Double(PlaybackSpeed.range.upperBound), step: 1) { Text("player.speed") }
                .labelsHidden()
                .accessibilityValue(label(speed))
            HStack(spacing: 4) {
                ForEach([50, 100, 125, 150, 200], id: \.self) { value in
                    Button { PlaybackSpeed.apply(value, to: player) } label: {
                        Text(label(value)).frame(maxWidth: .infinity, minHeight: 44)
                            .background(speed == value ? Theme.accent.opacity(0.25) : Color.clear, in: Capsule())
                    }
                }
            }
        }
        .buttonStyle(.plain)
        .font(.subheadline)
        .lineLimit(1)
        .minimumScaleFactor(0.7)
        .tint(Theme.accent)
        .padding()
    }

    private func adjust(_ delta: Int, _ title: LocalizedStringKey) -> some View {
        Button { PlaybackSpeed.apply(speed + delta, to: player) } label: {
            Text(title).frame(minWidth: 44, minHeight: 44)
                .background(.thinMaterial, in: Capsule())
        }
        .disabled(delta < 0 ? speed == PlaybackSpeed.range.lowerBound : speed == PlaybackSpeed.range.upperBound)
    }
}
