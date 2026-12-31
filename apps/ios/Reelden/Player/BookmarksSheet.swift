// Bookmarks are shared by paired devices through the host.
import AVFoundation
import SwiftUI

/// Formats seconds as `m:ss` (or `h:mm:ss` past an hour) for a bookmark row.
func timecode(_ seconds: Double) -> String {
    let total = Int(seconds.rounded())
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60)
    return h > 0 ? String(format: "%d:%02d:%02d", h, m, s) : String(format: "%d:%02d", m, s)
}

struct BookmarksSheet: View {
    let player: AVPlayer
    let api: API
    let video: Video

    let back: () -> Void
    let close: () -> Void
    @State private var failure: String?
    @State private var busy = false
    @State private var position: Double = 0
    @State private var marks: [Bookmark] = []
    @State private var note: String = ""
    @State private var editing: Bookmark?
    @State private var editNote: String = ""

    var body: some View {
        NavigationStack {
            List {
                Section {
                    HStack {
                        Text(timecode(position)).monospacedDigit().foregroundStyle(Theme.accent)
                        TextField("player.bookmark_note", text: $note)
                        Button("player.bookmark_save", action: add).disabled(busy)
                    }
                }
                Section {
                    if let failure {
                        Text(failure)
                        Button("connection.retry") { Task { await reload() } }
                    } else if marks.isEmpty && !busy {
                        Text("player.bookmark_empty").foregroundStyle(Theme.secondary)
                    }
                    ForEach(marks) { mark in
                        HStack {
                            Button { jump(mark) } label: {
                                HStack(spacing: 12) {
                                    Text(timecode(mark.seconds)).monospacedDigit().foregroundStyle(Theme.accent)
                                    Text(mark.note.isEmpty ? " " : mark.note).foregroundStyle(.primary).lineLimit(2)
                                }
                            }
                            .buttonStyle(.plain)
                            Spacer()
                            Menu {
                                Button("player.bookmark_edit") { startEdit(mark) }
                                Button("player.bookmark_delete", role: .destructive) { delete(mark) }
                            } label: {
                                Image(systemName: "ellipsis.circle").frame(minWidth: 44, minHeight: 44)
                            }
                            .accessibilityLabel(Text("player.bookmark_edit"))
                            .disabled(busy)
                        }
                    }
                }
            }
            .navigationTitle(Text("player.bookmarks"))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(action: back) { Label("player.options", systemImage: "chevron.left") }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("player.bookmark_done", action: close)
                }
            }
            .task { await reload() }
            .onReceive(Timer.publish(every: 0.5, on: .main, in: .common).autoconnect()) { _ in
                position = currentPosition
            }
            .onAppear { position = currentPosition }
            .alert("player.bookmark_note", isPresented: Binding(get: { editing != nil }, set: { if !$0 { editing = nil } })) {
                TextField("player.bookmark_note", text: $editNote)
                Button("player.bookmark_save") { commitEdit() }
                Button("player.cancel_next", role: .cancel) { editing = nil }
            }
        }
    }

    private var currentPosition: Double {
        let seconds = player.currentTime().seconds
        return seconds.isFinite ? max(0, seconds) : 0
    }

    private func reload() async {
        busy = true
        defer { busy = false }
        do {
            marks = try await api.bookmarks(video)
            failure = nil
        } catch { failure = errorMessage(error) }
    }

    private func update(_ action: @escaping () async throws -> Void) {
        guard !busy else { return }
        busy = true
        Task { @MainActor in
            do {
                try await action()
                await reload()
            } catch {
                busy = false
                failure = errorMessage(error)
            }
        }
    }

    private func add() {
        let seconds = currentPosition
        let text = note
        update {
            try await api.addBookmark(video, seconds: seconds, note: text)
            if note == text { note = "" }
        }
    }

    private func jump(_ mark: Bookmark) {
        player.seek(to: CMTime(seconds: mark.seconds, preferredTimescale: 600))
        close()
    }

    private func delete(_ mark: Bookmark) {
        update { try await api.deleteBookmark(mark.id) }
    }

    private func startEdit(_ mark: Bookmark) {
        editNote = mark.note
        editing = mark
    }

    private func commitEdit() {
        guard let mark = editing else { return }
        let text = editNote
        editing = nil
        update { try await api.editBookmark(mark.id, note: text) }
    }
}
