// Home, downloads, adding a link, and settings.

import AppKit
import SwiftUI

struct HomePage: View {
    @Environment(AppModel.self) private var model
    @Binding var adding: AddRequest?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 30) {
                if model.videos.isEmpty && model.downloading.isEmpty {
                    ContentUnavailableView {
                        Label("home.empty.title", systemImage: "sparkles.tv")
                    } description: {
                        Text("mac.empty.body")
                    } actions: {
                        Button("mac.add_download") { adding = AddRequest() }.buttonStyle(.borderedProminent)
                    }
                    .padding(.top, 80)
                }
                if !model.continueWatching.isEmpty {
                    shelf("home.continue", Array(model.continueWatching.prefix(12)))
                }
                let active = model.downloading.filter(\.isActive)
                if !active.isEmpty {
                    VStack(alignment: .leading, spacing: 10) {
                        Text("home.downloading").font(.title2.bold())
                        ForEach(active.prefix(4)) { job in JobLine(job: job) }
                    }
                }
                if !model.recent.isEmpty {
                    shelf("home.recent", model.recent)
                }
            }
            .padding(28)
        }
        .background(Theme.background)
        .navigationTitle(Text("tab.home"))
        .navigationSubtitle(model.hosts.current?.name ?? "")
    }

    private func shelf(_ title: LocalizedStringKey, _ videos: [Video]) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title).font(.title2.bold())
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 220, maximum: 300), spacing: 18, alignment: .top)],
                      alignment: .leading, spacing: 22) {
                ForEach(Array(videos.enumerated()), id: \.element.id) { index, video in
                    Poster(video: video, order: index)
                }
            }
        }
    }
}

/// A thumbnail card; click plays, right-click manages.
struct Poster: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow
    let video: Video
    var order = 0
    @State private var action: VideoAction?
    @State private var preparing = false
    @State private var hovering = false

    var body: some View {
        Button {
            if video.isPlayable { openWindow(id: "player", value: video.id) } else { preparing = true }
        } label: {
            VStack(alignment: .leading, spacing: 7) {
                Thumbnail(model: model, video: video, badge: .full)
                    .overlay(alignment: .bottom) {
                        if let fraction = video.fraction, !video.isFinished { WatchBar(fraction: fraction) }
                    }
                    .overlay {
                        if hovering {
                            Image(systemName: "play.circle.fill").font(.system(size: 42))
                                .foregroundStyle(.white, .black.opacity(0.45))
                        }
                    }
                    .clipShape(.rect(cornerRadius: 10))
                    // The ring hugs the poster thumbnail; title and meta sit outside it.
                    .preparingGlow(active: !video.isPlayable, cornerRadius: 10, id: video.id, order: order)
                    .scaleEffect(hovering ? 1.02 : 1)
                    .animation(.easeOut(duration: 0.15), value: hovering)
                Text(video.title).font(.body.weight(.medium)).lineLimit(2)
                HStack(spacing: 6) {
                    Text(video.folder.relativeFolder)
                    WatchState(video: video)
                }
                .font(.caption).foregroundStyle(Theme.secondary)
            }
            .contentShape(.rect)
            .preparingLabel(!video.isPlayable, title: video.title)
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .contextMenu {
            Button { openWindow(id: "player", value: video.id) } label: {
                Label(video.resume == nil ? "video.play" : "video.resume", systemImage: "play.fill")
            }
            .disabled(!video.isPlayable)
            if video.isFinished {
                Button("video.mark_unwatched") { Task { await model.markWatched(video, false) } }
            } else {
                Button("video.mark_watched") { Task { await model.markWatched(video, true) } }
            }
            if let file = LocalLibrary.file(for: video, origin: model.hosts.current?.origin) {
                Button("mac.reveal") { NSWorkspace.shared.activateFileViewerSelecting([file]) }
            }
            Divider()
            VideoMenuItems(action: $action)
        }
        .modifier(VideoManager(video: video, action: $action))
        .alert("library.preparing", isPresented: $preparing) {} message: { Text("video.preparing") }
    }
}

struct DownloadsPage: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow
    @Binding var adding: AddRequest?

    var body: some View {
        List {
            ForEach(model.trims.filter(\.isActive)) { trimLine($0) }
            ForEach(model.downloading) { job in
                JobLine(job: job)
                    .contextMenu { actions(job) }
            }
            ForEach(model.trims.filter { !$0.isActive }) { trimLine($0) }
        }
        .overlay {
            if model.downloading.isEmpty && model.trims.isEmpty {
                ContentUnavailableView {
                    Label("downloads.empty", systemImage: "arrow.down.circle")
                } actions: {
                    Button("mac.add_download") { adding = AddRequest() }
                }
            }
        }
        .navigationTitle(Text("tab.downloads"))
    }

    private func trimLine(_ trim: TrimTask) -> some View {
        HStack(spacing: 14) {
            Image(systemName: trim.status == "failed" ? "exclamationmark.circle" : "scissors")
                .foregroundStyle(trim.status == "failed" ? Theme.danger : Theme.accent)
            TrimRow(trim: trim)
            if trim.isActive {
                Button("downloads.cancel") { change(trim, "cancel") }
            } else {
                if let video = model.result(of: trim), video.isPlayable {
                    Button("video.play") { openWindow(id: "player", value: video.id) }
                }
                Button("downloads.remove") { change(trim, "remove") }
            }
        }
    }

    private func change(_ trim: TrimTask, _ action: String) {
        Task { _ = await model.change { try await $0.change(trim, action) } }
    }

    @ViewBuilder
    private func actions(_ job: Job) -> some View {
        if job.isActive {
            Button("downloads.cancel") { change(job, "cancel") }
        } else {
            Button("downloads.retry") { change(job, "retry") }
            Button("downloads.remove", role: .destructive) { change(job, "remove") }
        }
    }

    private func change(_ job: Job, _ action: String) {
        Task { _ = await model.change { try await $0.change(job, action) } }
    }
}

/// One download: title, folder, state and progress, with its buttons.
struct JobLine: View {
    @Environment(AppModel.self) private var model
    let job: Job
    @State private var showingDiagnostics = false

    var body: some View {
        HStack(spacing: 14) {
            VStack(alignment: .leading, spacing: 5) {
                Text(job.title).font(.body.weight(.medium)).lineLimit(1)
                HStack(spacing: 8) {
                    Text(status).foregroundStyle(job.status == "failed" ? Theme.danger : Theme.secondary)
                    Text(job.folder.relativeFolder).foregroundStyle(Theme.secondary)
                    if !job.host.isEmpty { Text(job.host).foregroundStyle(Theme.secondary) }
                }
                .font(.caption)
                if job.status == "running" && !job.isRetrying {
                    ProgressView(value: Double(job.progress?.percent ?? 0), total: 100).controlSize(.small)
                }
                if let failureText {
                    Text(failureText).font(.caption).foregroundStyle(Theme.secondary).lineLimit(2)
                }
            }
            Spacer()
            if !job.isRetrying, let percent = job.progress?.percent { Text("\(percent)%").monospacedDigit().foregroundStyle(Theme.secondary) }
            if job.isActive {
                Button("downloads.cancel") { change("cancel") }
            } else {
                if job.status == "failed" { Button("downloads.view_diagnostics") { showingDiagnostics = true } }
                Button("downloads.retry") { change("retry") }
                Button("downloads.remove") { change("remove") }
            }
        }
        .padding(.vertical, 6)
        .sheet(isPresented: $showingDiagnostics) { MacDiagnosticsSheet(job: job) }
    }

    private var status: String {
        if let retry = job.retry {
            return String(format: NSLocalizedString("downloads.retrying", comment: ""), "\(retry.done)", "\(retry.total)")
        }
        switch job.status {
        case "running": return NSLocalizedString("downloads.running", comment: "")
        case "canceling": return NSLocalizedString("downloads.canceling", comment: "")
        case "failed": return NSLocalizedString("downloads.failed", comment: "")
        default: return NSLocalizedString("downloads.queued", comment: "")
        }
    }

    private var failureText: String? {
        guard job.status == "failed" else { return nil }
        return job.reason ?? NSLocalizedString("downloads.failed_generic", comment: "")
    }

    private func change(_ action: String) {
        Task { _ = await model.change { try await $0.change(job, action) } }
    }
}

/// Shows a failed job's masked diagnostic log with a copy button (Mac).
struct MacDiagnosticsSheet: View {
    let job: Job
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var diagnostics: Diagnostics?
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("downloads.diagnostics_title").font(.headline)
            if let reason = diagnostics?.reason ?? job.reason {
                Text(reason).font(.callout)
            }
            ScrollView {
                if let log = diagnostics?.log, !log.isEmpty {
                    Text(log)
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } else if diagnostics != nil {
                    Text("downloads.diagnostics_empty").foregroundStyle(Theme.secondary)
                } else {
                    ProgressView()
                }
            }
            .frame(minWidth: 460, minHeight: 280)
            HStack {
                Spacer()
                Button(copied ? "copied" : "downloads.copy") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(diagnostics?.log ?? "", forType: .string)
                    copied = true
                }
                .disabled((diagnostics?.log ?? "").isEmpty)
                Button("add.cancel") { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
        .padding()
        // Older hosts lack the endpoint; fall back to an empty log, not a spinner.
        .task { diagnostics = (try? await model.api?.diagnostics(job.id)) ?? Diagnostics(log: "", reason: nil) }
    }
}

/// Add a link: URL, optional file name, folder.
struct AddDownloadView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State var url: String
    @State private var name = ""
    @State private var folder = ""
    @State private var audio = false
    @State private var sending = false
    @State private var message: String?

    var body: some View {
        let links = DownloadLinks(url)
        Form {
            TextField("add.url", text: $url, prompt: Text("add.url_hint"), axis: .vertical)
                .lineLimit(2...6)
                .autocorrectionDisabled()
            // The audio toggle sits next to the URL: it changes what is fetched.
            Toggle("add.audio", isOn: $audio).help("add.audio_hint")
            if !links.isBatch {
                TextField("add.name", text: $name, prompt: Text("add.name_hint"))
            }
            Picker("add.folder", selection: $folder) {
                ForEach(model.categories, id: \.self) { category in
                    Section(category) {
                        ForEach(model.folders(in: category), id: \.self) { name in
                            Text(name.relativeFolder).tag(name)
                        }
                    }
                }
            }
            if !links.isBatch, let api = model.api { SeriesActions(api: api, url: url, folder: folder, audio: audio) }
            if sending { Text("add.checking").foregroundStyle(Theme.secondary) }
            if let message {
                Text(message).foregroundStyle(Theme.danger)
            }
        }
        .disabled(sending)
        .formStyle(.grouped)
        .frame(width: 480)
        .navigationTitle(Text("add.title"))
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("add.cancel") { dismiss() } }
            ToolbarItem(placement: .confirmationAction) {
                Button { send() } label: {
                    if links.isBatch { Text("add.batch \(links.urls.count)") } else { Text("add.send") }
                }
                .disabled(sending || url.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || folder.isEmpty)
            }
        }
        .onAppear {
            audio = SharedStore.defaults.bool(forKey: "lastAudioOnly")
            let last = SharedStore.defaults.string(forKey: "lastFolder")
            folder = model.folders.contains(last ?? "") ? last! : (model.unfiled.isEmpty ? model.folders.first ?? "" : model.unfiled)
            if url.isEmpty, let copied = NSPasteboard.general.string(forType: .string) {
                let text = copied.trimmingCharacters(in: .whitespacesAndNewlines)
                if text.lowercased().hasPrefix("https://") || text.lowercased().hasPrefix("http://") {
                    url = text
                }
            }
        }
    }

    private func send() {
        guard !sending, let api = model.api else { return }
        sending = true
        message = nil
        Task {
            do {
                try await api.add(url: url.trimmingCharacters(in: .whitespacesAndNewlines), folder: folder,
                                          name: name.trimmingCharacters(in: .whitespaces), audio: audio)
                SharedStore.defaults.set(folder, forKey: "lastFolder")
                SharedStore.defaults.set(audio, forKey: "lastAudioOnly")
                await model.refresh()
                dismiss()
            } catch {
                if let failure = error as? APIError, !failure.rejectedURLs.isEmpty {
                    url = failure.rejectedURLs.joined(separator: "\n")
                    name = ""
                    await model.refresh()
                }
                message = errorMessage(error)
            }
            sending = false
        }
    }
}

struct MacSettingsView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Form {
            Section("settings.hosts") {
                ForEach(model.hosts.hosts) { host in
                    HStack {
                        Text(host.name)
                        Text(host.origin).font(.caption).foregroundStyle(Theme.secondary)
                        Spacer()
                        if host.origin == model.hosts.current?.origin {
                            Text("settings.current").foregroundStyle(Theme.accent)
                        } else {
                            Button("connection.switch") { Task { await model.switchTo(host) } }
                        }
                        Button("settings.forget", role: .destructive) { Task { await model.forget(host) } }
                    }
                }
            }
            Section {
                LabeledContent("settings.app_version",
                               value: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "")
            }
        }
        .formStyle(.grouped)
        .frame(width: 520, height: 320)
    }
}
