// Thumbnails, cards and rows for videos.

import SwiftUI

/// Thumbnail from the host (needs the device cookie, so AsyncImage can't load it).
struct Thumbnail: View {
    @Environment(AppModel.self) private var model
    let video: Video
    @State private var image: UIImage?

    private static let cache = NSCache<NSString, UIImage>()

    var body: some View {
        // Always 16:9; other shapes fill and crop.
        Theme.surface
            .aspectRatio(16 / 9, contentMode: .fit)
            .overlay {
                if let image {
                    Image(uiImage: image).resizable().scaledToFill()
                } else {
                    Image(systemName: "film").font(.title2).foregroundStyle(Theme.secondary.opacity(0.5))
                }
            }
            .clipped()
        .task(id: video.id) { await load() }
    }

    private func load() async {
        let key = "\(model.hosts.current?.origin ?? "")/\(video.id)" as NSString
        if let cached = Self.cache.object(forKey: key) {
            image = cached
            return
        }
        guard let api = model.api,
              let data = try? await api.send(api.thumbnail(video)),
              let loaded = UIImage(data: data) else { return }
        Self.cache.setObject(loaded, forKey: key)
        image = loaded
    }
}

/// Watched fraction under a thumbnail.
struct WatchBar: View {
    let fraction: Double
    var body: some View {
        GeometryReader { geometry in
            ZStack(alignment: .leading) {
                Rectangle().fill(.white.opacity(0.25))
                Rectangle().fill(Theme.accent).frame(width: geometry.size.width * fraction)
            }
        }
        .frame(height: 3)
    }
}

/// Large card for the home shelves.
struct VideoCard: View {
    let video: Video
    var width: CGFloat = 240

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ZStack(alignment: .bottom) {
                Thumbnail(video: video)
                if let fraction = video.fraction, video.resume != nil {
                    WatchBar(fraction: fraction)
                }
                if !video.isPlayable {
                    Text("library.preparing")
                        .font(.caption2.bold()).padding(.horizontal, 8).padding(.vertical, 3)
                        .background(.black.opacity(0.6), in: .capsule)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
                        .padding(6)
                }
            }
            .clipShape(.rect(cornerRadius: 10))
            Text(video.title).font(.subheadline.weight(.medium)).lineLimit(2)
            Text(video.folder.leaf).font(.caption).foregroundStyle(Theme.secondary).lineLimit(1)
        }
        .frame(width: width)
    }
}

/// Episode row in a folder or search results.
struct VideoRow: View {
    let video: Video
    var showFolder = false

    var body: some View {
        HStack(spacing: 12) {
            ZStack(alignment: .bottom) {
                Thumbnail(video: video)
                if let fraction = video.fraction, video.resume != nil { WatchBar(fraction: fraction) }
            }
            .frame(width: 132)
            .clipShape(.rect(cornerRadius: 8))
            VStack(alignment: .leading, spacing: 4) {
                Text(video.title).font(.subheadline.weight(.medium)).lineLimit(2)
                HStack(spacing: 6) {
                    if showFolder { Text(video.folder.leaf) }
                    if video.isFinished {
                        Image(systemName: "checkmark.circle.fill").foregroundStyle(Theme.accent)
                    } else if !video.isPlayable {
                        Text("library.preparing")
                    }
                }
                .font(.caption).foregroundStyle(Theme.secondary)
            }
            Spacer(minLength: 0)
        }
        .contentShape(.rect)
    }
}

/// Opens the player; its context menu offers watched / unwatched, rename, move and delete.
struct PlayButton<Content: View>: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    let video: Video
    @ViewBuilder let label: () -> Content
    @State private var preparing = false
    @State private var action: VideoAction?
    @Environment(\.editMode) private var editMode

    var body: some View {
        // While selecting in a list, a tap selects the row instead of playing.
        if editMode?.wrappedValue.isEditing == true {
            label()
        } else {
            playButton
        }
    }

    private var playButton: some View {
        Button {
            if video.isPlayable { player.play(video) } else { preparing = true }
        } label: { label() }
        .buttonStyle(.plain)
        .contextMenu {
            Button { player.play(video) } label: {
                Label(video.resume == nil ? "video.play" : "video.resume", systemImage: "play.fill")
            }
            .disabled(!video.isPlayable)
            if video.isFinished {
                Button { Task { await model.markWatched(video, false) } } label: {
                    Label("video.mark_unwatched", systemImage: "circle")
                }
            } else {
                Button { Task { await model.markWatched(video, true) } } label: {
                    Label("video.mark_watched", systemImage: "checkmark.circle")
                }
            }
            Divider()
            VideoMenuItems(action: $action)
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            Button(role: .destructive) { action = .delete } label: { Label("manage.delete", systemImage: "trash") }
            Button { action = .move } label: { Label("manage.move", systemImage: "folder") }.tint(.indigo)
        }
        .modifier(VideoManager(video: video, action: $action))
        .alert("library.preparing", isPresented: $preparing) {} message: { Text("video.preparing") }
    }
}
