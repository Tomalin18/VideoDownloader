import AVFoundation
import SwiftUI

// Hundredths keep repeated ±0.01 adjustments exact.
enum PlaybackSpeed {
    static let range = 25...200
    static let key = "playbackSpeedHundredths"

    static func restore(on player: AVPlayer) {
        let saved = UserDefaults.standard.integer(forKey: key)
        player.defaultRate = range.contains(saved) ? Float(saved) / 100 : 1
    }

    static func apply(_ value: Int, to player: AVPlayer) {
        let clamped = min(range.upperBound, max(range.lowerBound, value))
        let rate = Float(clamped) / 100
        let playing = player.rate > 0
        UserDefaults.standard.set(clamped, forKey: key)
        player.defaultRate = rate
        if playing { player.rate = rate }
    }
}

extension AVPlayer {
    @MainActor
    func switchQuality(to item: AVPlayerItem, at position: CMTime? = nil) {
        let time = position ?? currentTime()
        let playing = timeControlStatus != .paused
        let speed = defaultRate
        pause()
        replaceCurrentItem(with: item)
        defaultRate = speed
        if time.isNumeric { seek(to: time, toleranceBefore: .zero, toleranceAfter: .zero) }
        if playing { play() }
    }
}

protocol PlaybackMenuSource: AnyObject {
    @MainActor var player: AVPlayer { get }
    @MainActor var video: Video? { get }
    @MainActor var api: API? { get }
    @MainActor var quality: Quality { get }
    @MainActor func changeQuality(_ choice: Quality)
    /// Reopens the video after its file changed on the host, keeping play or pause.
    @MainActor func reload(_ video: Video, at seconds: Double)
}

struct PlaybackMenu: View {
    let source: any PlaybackMenuSource
    let onExpansion: (Bool) -> Void
    @State private var expanded = false
    @State private var bookmarks = false
    @State private var trimming = false
    @State private var trimmer = Trimmer()

    var body: some View {
        Button {
            bookmarks = false
            trimming = false
            expanded = true
        } label: {
            Image(systemName: "ellipsis")
                .font(.headline)
                .foregroundStyle(.white)
                .frame(width: 44, height: 44)
                .background(.ultraThinMaterial, in: Circle())
                .environment(\.colorScheme, .dark)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text("player.options"))
        .onChange(of: expanded) { _, value in onExpansion(value) }
        .onChange(of: source.video?.id) { _, _ in expanded = false }
        #if os(iOS)
        .sheet(isPresented: $expanded) {
            panel
                .presentationDetents([.height(430), .large])
                .presentationDragIndicator(.visible)
        }
        #else
        .popover(isPresented: $expanded) {
            panel.frame(width: 370, height: bookmarks || trimming ? 430 : 390)
        }
        #endif
    }

    @ViewBuilder private var panel: some View {
        if bookmarks, let api = source.api, let video = source.video {
            BookmarksSheet(player: source.player, api: api, video: video,
                           back: { bookmarks = false }, close: { expanded = false })
                .id(video.id)
        } else if trimming, let api = source.api, let video = source.video {
            TrimSheet(source: source, api: api, video: video, trimmer: trimmer,
                      back: { trimming = false }, close: { expanded = false })
                .id(video.id)
        } else {
            ScrollView {
                VStack(spacing: 0) {
                    SpeedControls(player: source.player)
                    Divider()
                    Button { bookmarks = true } label: {
                        HStack {
                            Label("player.bookmarks", systemImage: "bookmark")
                            Spacer()
                            Image(systemName: "chevron.right").foregroundStyle(.secondary)
                        }
                        .frame(minHeight: 48).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    if let video = source.video, !video.isAudio, source.api?.host.isDemo == false,
                       source.player.currentItem?.asset.isPlayableOffline != true {
                        Divider()
                        Button { trimming = true } label: {
                            HStack {
                                Label("player.trim", systemImage: "scissors")
                                Spacer()
                                Image(systemName: "chevron.right").foregroundStyle(.secondary)
                            }
                            .frame(minHeight: 48).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                    if let video = source.video, !video.isAudio,
                       video.variants.contains("compact"), source.player.currentItem?.asset.isPlayableOffline != true {
                        Divider()
                        Picker("player.quality", selection: Binding(get: { source.quality }, set: source.changeQuality)) {
                            Text("player.quality.original").tag(Quality.original)
                            Text("player.quality.compact").tag(Quality.compact)
                        }
                        .pickerStyle(.menu)
                        .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
                    }
                }
                .padding(.horizontal)
            }
        }
    }
}

private extension AVAsset {
    var isPlayableOffline: Bool { (self as? AVURLAsset)?.url.isFileURL == true }
}

private struct SpeedControls: View {
    let player: AVPlayer
    @State private var speed = 100

    private func label(_ value: Int) -> String {
        String(format: NSLocalizedString("player.speed_value", comment: ""), Double(value) / 100)
    }

    var body: some View {
        controls
            .onReceive(player.publisher(for: \.defaultRate).removeDuplicates()) { rate in
                speed = Int((rate * 100).rounded())
            }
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
        .padding(.vertical)
    }

    private func adjust(_ delta: Int, _ title: LocalizedStringKey) -> some View {
        Button { PlaybackSpeed.apply(speed + delta, to: player) } label: {
            Text(title).frame(minWidth: 44, minHeight: 44)
                .background(.thinMaterial, in: Capsule())
        }
        .disabled(delta < 0 ? speed == PlaybackSpeed.range.lowerBound : speed == PlaybackSpeed.range.upperBound)
    }
}
