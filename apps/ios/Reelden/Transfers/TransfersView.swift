import SwiftUI
import MarkdownUI
import UserNotifications

final class TransferDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication, handleEventsForBackgroundURLSession identifier: String,
                     completionHandler: @escaping () -> Void) {
        guard identifier.hasPrefix(Outbox.prefix),
              let job = Outbox.read(String(identifier.dropFirst(Outbox.prefix.count))),
              let token = KeychainTokenStore().token(forOrigin: job.origin), job.matches(token) else {
            completionHandler()
            return
        }
        FileUpload.connect(job, token: token, finish: completionHandler)
    }
}

struct Transfer: Decodable, Identifiable {
    let id, name, mode, status: String
    let size, received: Int
    let reason: String?
}

extension FileUpload {
    // An interrupted background session can be empty after a force quit. Ask
    // the paired host for its committed blocks before scheduling anything.
    static func recover(_ host: Host) async {
        let api = API(host: host)
        let files = Outbox.pending(host.origin, host.token)
        guard !files.isEmpty,
              let data = try? await api.send(api.request("/api/transfers")),
              let transfers = try? JSONDecoder().decode([Transfer].self, from: data) else { return }
        for file in files {
            let remote = transfers.first { $0.id == file.id }
            if remote?.status == "cancelled" {
                await connect(file, token: host.token).cancel()
                continue
            }
            try? await resume(file, api: api, status: remote?.status)
        }
    }

    static func resume(_ file: Outbox, api: API, status: String?) async throws {
        struct Info: Decodable { let blocks: Set<Int> }
        let received: Set<Int>
        if status == "uploading" {
            let data = try await api.send(api.request("/api/transfers/" + file.id))
            received = try JSONDecoder().decode(Info.self, from: data).blocks
        } else if status == nil || status == "waiting" {
            received = []
        } else {
            received = Set(0..<file.count)
        }
        try await file.submit(token: api.host.token, received: received)
    }
}

enum DownloadFilter { case all, media, files }

@MainActor @Observable
final class TransferCenter {
    var filter = DownloadFilter.all
    var listID = UUID()

    func showAll() {
        filter = .all
        listID = UUID()
    }

    private(set) var items: [Transfer] = []
    private(set) var pending: [String: Outbox] = [:]
    private(set) var offline = false
    var importing = false
    var showError = false
    private var revision = 0

    var active: [Transfer] { items.filter { !["done", "failed", "cancelled"].contains($0.status) } }
    var failed: [Transfer] { items.filter { $0.status == "failed" } }

    func reload(_ api: API) async {
        guard !api.host.isDemo else { return }
        revision += 1
        let request = revision
        // Publish newly staged files even when the host is slow or offline.
        let previous = items.filter { $0.status != "waiting" }
        merge(previous, host: api.host)
        var remote: [Transfer]
        do {
            let data = try await api.send(api.request("/api/transfers"))
            remote = try JSONDecoder().decode([Transfer].self, from: data)
            guard request == revision, !Task.isCancelled else { return }
            offline = false
        } catch {
            guard request == revision, !Task.isCancelled else { return }
            offline = true
            return
        }
        merge(remote, host: api.host)
    }

    private func merge(_ remote: [Transfer], host: Host) {
        let local = Outbox.pending(host.origin, host.token)
        pending = Dictionary(uniqueKeysWithValues: local.map { ($0.id, $0) })
        let ids = Set(remote.map(\.id))
        items = local.filter { !ids.contains($0.id) }.map {
            Transfer(id: $0.id, name: $0.name, mode: $0.mode, status: "waiting", size: $0.size, received: 0, reason: nil)
        } + remote
    }

    func act(_ api: API, _ item: Transfer, cancel: Bool) {
        let file = pending[item.id]
        Task {
            let path = "/api/transfers/" + item.id
            do {
                if cancel || item.status == "failed" {
                    if cancel, let file { await FileUpload.connect(file, token: api.host.token).cancel() }
                    if item.status != "waiting" {
                        try await api.send(api.request(path, method: "POST", body: ["action": cancel ? "cancel" : "retry"]))
                    }
                } else if let file {
                    try await FileUpload.resume(file, api: api, status: item.status)
                }
            } catch { showError = true }
            await reload(api)
        }
    }
}

// Break only the display copy into bounded runs. Prefer complete subtitle
// cues and lines, even when the source uses CRLF. Never split a grapheme.
private func displayChunks(_ source: String) -> [String] {
    var chunks = [String]()
    var start = source.startIndex
    while start < source.endIndex {
        let limit = source.index(start, offsetBy: 640, limitedBy: source.endIndex) ?? source.endIndex
        if limit == source.endIndex {
            chunks.append(String(source[start...]))
            break
        }
        let window = source[start..<limit]
        let split = window.lastIndex { indexCharacter in indexCharacter.isNewline }
        let end: String.Index
        if let split {
            let paragraph = window.indices.reversed().first { index in
                index > start && source[index].isNewline && source[source.index(before: index)].isNewline
            }
            end = source.index(after: paragraph ?? split)
        } else {
            end = limit
        }
        chunks.append(String(source[start..<end]))
        start = end
    }
    return chunks
}

// The host separates prompts with a blank line. Preserve single line breaks
// and keep display chunk boundaries independent from copy boundaries.
private func promptParagraphs(_ text: String) -> [String] {
    var paragraphs = [String]()
    var lines = [Substring]()
    for line in text.split(omittingEmptySubsequences: false, whereSeparator: { $0.isNewline }) {
        if line.allSatisfy({ $0.isWhitespace }) {
            if !lines.isEmpty {
                paragraphs.append(lines.joined(separator: "\n"))
                lines.removeAll(keepingCapacity: true)
            }
        } else {
            lines.append(line)
        }
    }
    if !lines.isEmpty { paragraphs.append(lines.joined(separator: "\n")) }
    return paragraphs
}

private struct PromptRow: View {
    let prompt: String
    @State private var copied = false

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Text(verbatim: prompt)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 10)
            Button {
                UIPasteboard.general.string = prompt
                copied = true
            } label: {
                Label(LocalizedStringKey(copied ? "copied" : "transfer.copyPrompt"), systemImage: copied ? "checkmark" : "doc.on.doc")
                    .labelStyle(.iconOnly)
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .task(id: copied) {
                guard copied else { return }
                try? await Task.sleep(for: .seconds(1.5))
                copied = false
            }
        }
    }
}

private struct ResultDocument {
    enum Content {
        case markdown(MarkdownContent)
        case prompts([String])
        case plain([String])
    }

    let original: String
    let file: URL
    let content: Content

    // Called once per response, off the main actor. Switching tabs does no
    // JSON parsing, Markdown parsing, text splitting or export-file writes.
    static func prepare(_ data: Data, id: String, names: [String]) async throws -> [String: Self] {
        let values = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(id)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var documents = [String: Self]()
        for name in names {
            try Task.checkCancellation()
            guard let text = values?[name] as? String else { continue }
            let file = dir.appendingPathComponent(name)
            try Data(text.utf8).write(to: file, options: [.atomic, .completeFileProtection])
            let content: Content
            if name == "prompts.txt" {
                content = .prompts(promptParagraphs(text))
            } else if name.hasSuffix(".md") {
                content = .markdown(MarkdownContent(text))
            } else {
                content = .plain(displayChunks(text))
            }
            documents[name] = Self(original: text, file: file, content: content)
        }
        return documents
    }
}

private struct ResultReader: View {
    let document: ResultDocument

    var body: some View {
        ScrollView {
            switch document.content {
            case .markdown(let markdown):
                Markdown(markdown)
                    .markdownTheme(.basic)
                    // A generated report must not fetch third-party tracking images.
                    .markdownImageProvider(.asset)
                    .markdownInlineImageProvider(.asset)
                    .frame(maxWidth: .infinity, alignment: .leading)
            case .prompts(let prompts):
                LazyVStack(alignment: .leading, spacing: 8) {
                    ForEach(prompts.indices, id: \.self) { index in
                        if index > 0 { Divider() }
                        PromptRow(prompt: prompts[index])
                    }
                }
            case .plain(let chunks):
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(chunks.indices, id: \.self) { index in
                        let chunk = chunks[index]
                        // The row boundary itself supplies one line break.
                        Text(verbatim: chunk.last?.isNewline == true ? String(chunk.dropLast()) : chunk)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
        .textSelection(.enabled)
        .frame(maxHeight: .infinity)
    }
}

struct TransferResults: View {
    let api: API
    let id: String
    @State private var documents: [String: ResultDocument]?
    @State private var failed = false
    @State private var selected = ""
    private let names = ["minutes.md", "tasks.md", "prompts.txt", "transcript.txt", "transcript.srt"]

    var body: some View {
        VStack {
            if failed { Text("transfer.error") }
            else if let documents {
                if let document = documents[selected] {
                    Picker("transfer.results", selection: $selected) {
                        ForEach(names.filter { documents[$0] != nil }, id: \.self) { name in
                            Text(LocalizedStringKey("transfer." + name)).tag(name)
                        }
                    }.pickerStyle(.segmented)
                    ResultReader(document: document).id(selected)
                    HStack {
                        Button(LocalizedStringKey(selected == "prompts.txt" ? "transfer.copyAll" : "transfer.copy")) {
                            UIPasteboard.general.string = document.original
                        }
                        Spacer()
                        ShareLink(item: document.original)
                        Spacer()
                        ShareLink(item: document.file) {
                            Label("transfer.export", systemImage: "doc")
                        }
                    }
                } else { Text("transfer.noResults") }
            } else { ProgressView() }
        }
        .padding()
        .navigationTitle("transfer.results")
        .task {
            do {
                let data = try await api.send(api.request("/api/transfers/" + id))
                let result = try await ResultDocument.prepare(data, id: id, names: names)
                selected = names.first { result[$0] != nil } ?? ""
                documents = result
            } catch {
                if !Task.isCancelled { failed = true }
            }
        }
    }
}
