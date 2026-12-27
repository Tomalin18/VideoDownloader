import SwiftUI
import UniformTypeIdentifiers

struct AddMenu: View {
    @Environment(AppModel.self) private var model
    @Environment(TransferCenter.self) private var transfers
    @State private var adding = false
    @State private var picking = false
    @State private var meetingConsent = false
    @State private var mode = "file"

    var body: some View {
        Menu {
            Button("add.media", systemImage: "link") { adding = true }
            if let host = model.hosts.current, !host.isDemo {
                Menu("add.recording", systemImage: "waveform") {
                    Button("add.transcribe", systemImage: "text.alignleft") { pick("transcript") }
                    Button("add.minutes", systemImage: "doc.text") { meetingConsent = true }
                }
                Button("add.file", systemImage: "arrow.up.doc") { pick("file") }
            }
        } label: {
            Image(systemName: "plus").frame(minWidth: 44, minHeight: 44)
        }
        .accessibilityLabel(Text("add.new"))
        .disabled(transfers.importing)
        .sheet(isPresented: $adding) { AddView() }
        .alert("add.minutes", isPresented: $meetingConsent) {
            Button("add.cancel", role: .cancel) {}
            Button("add.choose") { pick("meeting") }
        } message: { Text("add.disclosure") }
        .fileImporter(isPresented: $picking, allowedContentTypes: mode == "file" ? [.data] : [.audio, .movie]) { result in
            guard let api = model.api, !api.host.isDemo else { return }
            guard case .success(let url) = result else { transfers.showError = true; return }
            let center = transfers
            let selected = mode
            center.importing = true
            center.showAll()
            model.tab = 2
            Task {
                do {
                    let job = try await Self.stageCopy(url, mode: selected, host: api.host)
                    center.importing = false
                    async let refresh: Void = center.reload(api)
                    try await job.submit(token: api.host.token)
                    await refresh
                } catch {
                    center.importing = false
                    center.showError = true
                }
                await center.reload(api)
            }
        }
    }

    private func pick(_ value: String) {
        mode = value
        picking = true
    }

    // Outbox.stage takes ownership of its input. Only hand it a private copy.
    private nonisolated static func stageCopy(_ url: URL, mode: String, host: Host) async throws -> Outbox {
        let accessed = url.startAccessingSecurityScopedResource()
        defer { if accessed { url.stopAccessingSecurityScopedResource() } }
        let copy = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: copy) }
        var coordinationError: NSError?
        var result: Result<Void, Error>?
        NSFileCoordinator().coordinate(readingItemAt: url, options: [], error: &coordinationError) { source in
            result = Result {
                let values = try source.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .isSymbolicLinkKey])
                guard values.isRegularFile == true, values.isSymbolicLink != true,
                      let size = values.fileSize, size <= 16 * 1024 * 1024 * 1024 else {
                    throw URLError(.dataLengthExceedsMaximum)
                }
                try FileManager.default.copyItem(at: source, to: copy)
            }
        }
        if let coordinationError { throw coordinationError }
        guard let result else { throw URLError(.cannotOpenFile) }
        try result.get()
        return try await Outbox.stage(copy, name: url.lastPathComponent, mode: mode, origin: host.origin, token: host.token)
    }
}
