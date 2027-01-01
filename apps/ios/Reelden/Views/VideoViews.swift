// Thumbnails, cards and rows for videos.

import SwiftUI

/// Large card for the home shelves.
struct VideoCard: View {
    let video: Video
    var width: CGFloat? = 240
    /// Layout order, so only the first few visible preparing cards animate.
    var order = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ZStack(alignment: .bottom) {
                Thumbnail(video: video, badge: .full)
                if let fraction = video.fraction, video.resume != nil {
                    WatchBar(fraction: fraction)
                }
                if !video.isPlayable {
                    Text("library.preparing")
                        .font(.caption2.bold()).foregroundStyle(Theme.accent.opacity(0.9))
                        .padding(.horizontal, 8).padding(.vertical, 3)
                        .background(.black.opacity(0.6), in: .capsule)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
                        .padding(6)
                }
            }
            // The ring hugs the thumbnail (16:9); title and subtitle sit outside it.
            .clipShape(.rect(cornerRadius: 10))
            .preparingGlow(active: !video.isPlayable, cornerRadius: 10, id: video.id, order: order)
            Text(video.title).font(.subheadline.weight(.medium)).lineLimit(2)
            Text(video.folder.relativeFolder).font(.caption).foregroundStyle(Theme.secondary).lineLimit(1)
        }
        .frame(width: width)
        .preparingLabel(!video.isPlayable, title: video.title)
    }
}

/// Episode row in a folder or search results.
struct VideoRow: View {
    let video: Video
    var showFolder = false
    /// Layout order, so only the first few visible preparing rows animate.
    var order = 0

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
                    if showFolder { Text(video.folder.relativeFolder).foregroundStyle(Theme.secondary) }
                    if video.isFinished {
                        Image(systemName: "checkmark.circle.fill").foregroundStyle(Theme.accent)
                    } else if !video.isPlayable {
                        Text("library.preparing").foregroundStyle(Theme.accent.opacity(0.9))
                    }
                }
                .font(.caption)
            }
            Spacer(minLength: 0)
        }
        .contentShape(.rect)
        // The ring wraps the whole row (default 12pt corner), inside its edge.
        .preparingGlow(active: !video.isPlayable, cornerRadius: 12, id: video.id, order: order)
        .preparingLabel(!video.isPlayable, title: video.title)
    }
}

/// A destructive swipe removes the row optimistically. Keep it in the list
/// while the dialog is open and let the host refresh drive actual removal.
struct DeletePromptButton: View {
    let title: LocalizedStringKey
    let prompt: () -> Void

    init(_ title: LocalizedStringKey, prompt: @escaping () -> Void) {
        self.title = title
        self.prompt = prompt
    }

    var body: some View {
        Button(action: prompt) { Label(title, systemImage: "trash") }
            .tint(Theme.danger)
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
            #if OFFLINE_DOWNLOADS
            if model.offlineEnabled, !(model.hosts.current?.isDemo ?? true) {
                Divider()
                offlineMenuItem
            }
            #endif
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            DeletePromptButton("manage.delete") { action = .delete }
            Button { action = .move } label: { Label("manage.move", systemImage: "folder") }.tint(.indigo)
            Button { action = .rename } label: { Label("manage.rename", systemImage: "pencil") }.tint(.gray)
        }
        .modifier(VideoManager(video: video, action: $action))
        .alert("library.preparing", isPresented: $preparing) {} message: { Text("video.preparing") }
    }

    #if OFFLINE_DOWNLOADS
    /// Download, cancel, or remove the offline copy, depending on current state.
    @ViewBuilder private var offlineMenuItem: some View {
        switch model.offlineState(for: video) {
        case .completed?:
            Button(role: .destructive) { model.removeOffline(video) } label: {
                Label("offline.remove", systemImage: "trash")
            }
        case .some:
            Button(role: .destructive) { model.removeOffline(video) } label: {
                Label("offline.cancel", systemImage: "xmark.circle")
            }
        case nil:
            Button { model.downloadOffline(video) } label: {
                Label("offline.download", systemImage: "arrow.down.circle")
            }
            .disabled(!video.isPlayable)
        }
    }
    #endif
}
