// Bookmarks UI for the player: a small button over the video that opens a list of
// saved timestamps. Tapping a bookmark jumps to it; you can add one at the current
// moment with an optional note, edit the note, or delete it. Bookmarks live on the
// computer (API /api/bookmarks) and are shared by every paired device.

import SwiftUI

/// Formats seconds as `m:ss` (or `h:mm:ss` past an hour) for a bookmark row.
func timecode(_ seconds: Double) -> String {
    let total = Int(seconds.rounded())
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60)
    return h > 0 ? String(format: "%d:%02d:%02d", h, m, s) : String(format: "%d:%02d", m, s)
}

/// The glass button pinned over the player that opens the bookmarks list.
struct BookmarkButton: View {
    let player: Player

    var body: some View {
        Button { player.presentBookmarks() } label: {
            Image(systemName: "bookmark")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 40, height: 40)
                .background(.ultraThinMaterial, in: .circle)
        }
        .accessibilityLabel(Text("player.bookmarks"))
        .environment(\.colorScheme, .dark)
    }
}

struct BookmarksSheet: View {
    let player: Player
    let api: API
    let video: Video

    @Environment(\.dismiss) private var dismiss
    @State private var marks: [Bookmark] = []
    @State private var note: String = ""
    @State private var editing: Bookmark?
    @State private var editNote: String = ""

    var body: some View {
        NavigationStack {
            List {
                Section {
                    HStack {
                        Text(timecode(player.positionSeconds)).monospacedDigit().foregroundStyle(Theme.accent)
                        TextField("player.bookmark_note", text: $note)
                        Button("player.bookmark_save", action: add).disabled(false)
                    }
                }
                Section {
                    if marks.isEmpty {
                        Text("player.bookmark_empty").foregroundStyle(Theme.secondary)
                    }
                    ForEach(marks) { mark in
                        Button { jump(mark) } label: {
                            HStack(spacing: 12) {
                                Text(timecode(mark.seconds)).monospacedDigit().foregroundStyle(Theme.accent)
                                Text(mark.note.isEmpty ? " " : mark.note).foregroundStyle(.primary).lineLimit(2)
                            }
                        }
                        .swipeActions(edge: .trailing) {
                            Button("player.bookmark_delete", role: .destructive) { delete(mark) }
                            Button("player.bookmark_note") { startEdit(mark) }.tint(Theme.accent)
                        }
                    }
                }
            }
            .navigationTitle(Text("player.bookmarks"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("player.bookmark_done") { dismiss() }
                }
            }
            .task { await reload() }
            .alert("player.bookmark_note", isPresented: Binding(get: { editing != nil }, set: { if !$0 { editing = nil } })) {
                TextField("player.bookmark_note", text: $editNote)
                Button("player.bookmark_save") { commitEdit() }
                Button("player.cancel_next", role: .cancel) { editing = nil }
            }
        }
    }

    private func reload() async {
        marks = (try? await api.bookmarks(video)) ?? []
    }

    private func add() {
        let seconds = player.positionSeconds
        let text = note
        Task {
            _ = try? await api.addBookmark(video, seconds: seconds, note: text)
            note = ""
            await reload()
        }
    }

    private func jump(_ mark: Bookmark) {
        player.seek(to: mark.seconds)
        dismiss()
    }

    private func delete(_ mark: Bookmark) {
        Task {
            try? await api.deleteBookmark(mark.id)
            await reload()
        }
    }

    private func startEdit(_ mark: Bookmark) {
        editNote = mark.note
        editing = mark
    }

    private func commitEdit() {
        guard let mark = editing else { return }
        let text = editNote
        editing = nil
        Task {
            try? await api.editBookmark(mark.id, note: text)
            await reload()
        }
    }
}
