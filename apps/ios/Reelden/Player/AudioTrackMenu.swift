import AVFoundation
import SwiftUI

/// Only the audible group is touched. Subtitle selection stays with AVKit.
struct AudioTracks {
    let item: AVPlayerItem
    let group: AVMediaSelectionGroup
    let options: [AVMediaSelectionOption]

    static func load(_ item: AVPlayerItem) async -> AudioTracks? {
        guard let group = try? await item.asset.loadMediaSelectionGroup(for: .audible) else { return nil }
        let playable = group.options.filter(\.isPlayable)
        guard playable.count > 1 else { return nil }
        return AudioTracks(item: item, group: group, options: playable)
    }

    var selected: AVMediaSelectionOption? {
        item.currentMediaSelection.selectedMediaOption(in: group)
    }

    func select(_ option: AVMediaSelectionOption) {
        item.select(option, in: group)
    }
}

struct AudioTrackMenu: View {
    let player: AVPlayer
    let onExpansion: (Bool) -> Void
    @State private var item: AVPlayerItem?
    @State private var tracks: AudioTracks?
    @State private var expanded = false
    @State private var selected: AVMediaSelectionOption?

    var body: some View {
        VStack(spacing: 0) {
            if let tracks {
                Button {
                    selected = tracks.selected
                    expanded = true
                } label: {
                    Image(systemName: "waveform")
                        .font(.headline)
                        .foregroundStyle(.white)
                        .frame(width: 44, height: 44)
                        .background(.ultraThinMaterial, in: Circle())
                        .environment(\.colorScheme, .dark)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("player.audio_tracks"))
                .accessibilityValue(selected?.displayName ?? "")
                .popover(isPresented: $expanded) {
                    ScrollView { choices(tracks) }
                        .frame(width: 250, height: min(244, 64 + 44 * CGFloat(tracks.options.count)))
                        .scrollBounceBehavior(.basedOnSize)
                        #if os(iOS)
                        .presentationCompactAdaptation(.popover)
                        #endif
                }
            }
        }
        .onChange(of: expanded) { _, open in onExpansion(open) }
        .onReceive(player.publisher(for: \.currentItem).removeDuplicates()) { current in
            guard current !== item else { return }
            expanded = false
            tracks = nil
            item = current
        }
        .task(id: item) {
            guard let item, let result = await AudioTracks.load(item),
                  !Task.isCancelled, player.currentItem === item else { return }
            selected = result.selected
            tracks = result
        }
        .onReceive(NotificationCenter.default.publisher(for: AVPlayerItem.mediaSelectionDidChangeNotification,
                                                       object: item)) { _ in
            selected = tracks?.selected
        }
    }

    private func choices(_ tracks: AudioTracks) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("player.audio_tracks").font(.headline).padding(.bottom, 8)
            ForEach(tracks.options.indices, id: \.self) { index in
                let option = tracks.options[index]
                Button {
                    guard player.currentItem === tracks.item else { return }
                    tracks.select(option)
                    expanded = false
                } label: {
                    HStack {
                        if tracks.options.filter({ $0.displayName == option.displayName }).count > 1 {
                            Text("player.audio_number \(index + 1) \(option.displayName)")
                        } else {
                            Text(option.displayName)
                        }
                        Spacer()
                        if option == selected {
                            Image(systemName: "checkmark").foregroundStyle(Theme.accent)
                        }
                    }
                    .frame(minHeight: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(option == selected ? .isSelected : [])
            }
        }
        .padding()
        .frame(width: 250)
    }
}
