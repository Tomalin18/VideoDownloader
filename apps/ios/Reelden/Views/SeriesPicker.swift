import SwiftUI

/// The presenting form supplies its current host and destination. Keep both
/// fixed for the lifetime of a picker, including in-flight page changes.
struct SeriesActions: View {
    let api: API
    let url: String
    let folder: String
    let audio: Bool
    @State private var sheet: SeriesSheet?

    var body: some View {
        if !api.host.isDemo {
            Button("series.pick") { sheet = .playlist }
                .disabled(folder.isEmpty || url.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            Button("series.feeds") { sheet = .feeds }
                .sheet(item: $sheet) { mode in
                    SeriesPicker(api: api, url: url, folder: folder, audio: audio, mode: mode)
                }
        }
    }
}

private enum SeriesSheet: String, Identifiable {
    case playlist, feeds
    var id: String { rawValue }
}

private struct EpisodePage: Decodable {
    struct Entry: Decodable { let url: String; let title: String }
    let entries: [Entry]
    let more: Bool
}

private struct Followed: Decodable {
    struct Feed: Decodable, Identifiable {
        let id: String
        let url: String
        let folder: String
        let kind: String
        let failed: Bool
    }
    let feeds: [Feed]
}

private struct SeriesPicker: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(AppModel.self) private var model
    let api: API
    let url: String
    let folder: String
    let audio: Bool
    let mode: SeriesSheet
    @State private var entries: [EpisodePage.Entry] = []
    @State private var feeds: [Followed.Feed] = []
    @State private var selection = Set<String>()
    @State private var page = 0
    @State private var more = false
    @State private var confirmAll = false
    @State private var busy = false
    @State private var message: String?

    var body: some View {
        NavigationStack {
            List {
                if let message { Text(message).foregroundStyle(Theme.danger) }
                if busy { ProgressView() }
                if mode == .playlist { episodes } else { subscriptions }
            }
            .disabled(busy)
            .navigationTitle(mode == .playlist ? Text("series.pick") : Text("series.feeds"))
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("add.cancel") { dismiss() }.disabled(busy)
                }
                if mode == .playlist {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("add.send") { perform { try await submit() } }
                            .disabled(busy || selection.isEmpty)
                    }
                }
            }
        }
        #if os(macOS)
        .frame(minWidth: 480, minHeight: 420)
        #endif
        .confirmationDialog("series.confirm", isPresented: $confirmAll, titleVisibility: .visible) {
            Button("series.whole") { perform {
                _ = try await api.send(api.request("/api/playlist/all", method: "POST",
                    body: ["url": url, "folder": folder, "audio": audio], timeout: 55))
                await model.refresh()
                dismiss()
            } }
        }
        .interactiveDismissDisabled(busy)
        .task { await run { try await load() } }
        .onChange(of: model.hosts.current?.origin) { _, _ in dismiss() }
    }

    @ViewBuilder private var episodes: some View {
        Section {
            Text(api.host.name + " · " + folder)
            if audio { Label("add.audio", systemImage: "waveform") }
            if !entries.isEmpty {
                Button("series.subscribe") { perform {
                    _ = try await api.send(api.request("/api/subscriptions", method: "POST",
                        body: ["url": url, "folder": folder, "audio": audio], timeout: 55))
                    dismiss()
                } }
            }
        }
        if !entries.isEmpty {
            if more || page > 0 { Button("series.whole") { confirmAll = true } }
            let all = Set(entries.map(\.url))
            Button(selection == all ? "series.none" : "series.all") {
                selection = selection == all ? [] : all
            }
            ForEach(entries.indices, id: \.self) { index in
                let entry = entries[index]
                Button {
                    if !selection.insert(entry.url).inserted { selection.remove(entry.url) }
                } label: {
                    Label(entry.title.isEmpty ? entry.url : entry.title,
                          systemImage: selection.contains(entry.url) ? "checkmark.circle.fill" : "circle")
                }
            }
        } else if !busy && message == nil { Text("error.playlist_empty") }
        if page > 0 { Button("series.prev") { turn(-1) } }
        if more { Button("series.next") { turn(1) } }
    }

    @ViewBuilder private var subscriptions: some View {
        if feeds.isEmpty && !busy && message == nil { Text("series.empty") }
        ForEach(feeds) { feed in
            VStack(alignment: .leading) {
                Text(feed.url).lineLimit(2)
                Text(feed.folder).foregroundStyle(.secondary)
                if feed.kind == "audio" { Text("add.audio") }
                if feed.failed { Text("series.failed").foregroundStyle(Theme.danger) }
                Button("series.unsubscribe", role: .destructive) { perform {
                    _ = try await api.send(api.request("/api/subscriptions/\(feed.id)/remove", method: "POST", body: [:]))
                    feeds.removeAll { $0.id == feed.id }
                } }
            }
        }
    }

    private func perform(_ operation: @escaping @MainActor () async throws -> Void) {
        Task { await run(operation) }
    }

    @MainActor private func run(_ operation: @MainActor () async throws -> Void) async {
        guard !busy, model.hosts.current?.origin == api.host.origin else { return }
        busy = true
        message = nil
        defer { busy = false }
        do { try await operation() } catch { message = errorMessage(error) }
    }

    private func turn(_ delta: Int) {
        perform { try await load(page + delta) }
    }

    private func load(_ number: Int = 0) async throws {
        if mode == .feeds {
            let data = try await api.send(api.request("/api/subscriptions"))
            feeds = try JSONDecoder().decode(Followed.self, from: data).feeds
        } else {
            let data = try await api.send(api.request("/api/playlist", method: "POST",
                                                     body: ["url": url, "page": number], timeout: 55))
            let result = try JSONDecoder().decode(EpisodePage.self, from: data)
            selection.removeAll()
            page = number
            entries = result.entries
            more = result.more
        }
    }

    private func submit() async throws {
        let urls = entries.map(\.url).filter(selection.contains).joined(separator: "\n")
        try await api.add(url: urls, folder: folder, name: nil, audio: audio, check: false)
        await model.refresh()
        dismiss()
    }
}
