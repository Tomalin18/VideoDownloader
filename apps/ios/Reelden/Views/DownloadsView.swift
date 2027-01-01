import SwiftUI
import UserNotifications

struct DownloadsView: View {
    @Environment(AppModel.self) private var model
    @Environment(TransferCenter.self) private var center
    @State private var notifications = false
    @State private var expanded = false

    var body: some View {
        @Bindable var center = center
        let files = center.filter != .media && model.api?.host.isDemo == false
        let media = center.filter != .files
        let jobs = media ? model.downloading : []
        let trims = media ? model.trims : []
        let trimmed = trims.filter(\.isDone)
        // A cut's own row already opens its video.
        let results = Set(trimmed.map(\.resultID))
        let videos = media ? model.videos.filter { !results.contains($0.id) } : []
        let complete = files ? center.items.filter { $0.status == "done" } : []
        List {
            if model.api?.host.isDemo == false {
                Picker("downloads.filter", selection: $center.filter) {
                    Text("downloads.all").tag(DownloadFilter.all)
                    Text("downloads.media").tag(DownloadFilter.media)
                    Text("downloads.files").tag(DownloadFilter.files)
                }
                .pickerStyle(.segmented)
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets())
            }
            if media && !model.diskReady {
                Label("downloads.disk", systemImage: "externaldrive.badge.exclamationmark")
                    .foregroundStyle(Theme.danger)
            }
            if files && center.offline { Label("transfer.offline", systemImage: "wifi.slash") }
            group("downloads.active", jobs.filter(\.isActive), files ? center.active : [], files && center.importing,
                  trims.filter(\.isActive))
            group("downloads.attention", jobs.filter { !$0.isActive }, files ? center.failed : [], false,
                  trims.filter { $0.status == "failed" })
            if !complete.isEmpty || !videos.isEmpty || !trimmed.isEmpty {
                Section("downloads.completed") {
                    fileRows(Array(complete.prefix(expanded ? complete.count : 3)))
                    ForEach(trimmed.prefix(expanded ? trimmed.count : 3)) { trim in
                        Group {
                            if let video = model.result(of: trim) {
                                PlayButton(video: video) {
                                    HStack {
                                        trimLabel(trim)
                                        Image(systemName: "chevron.right").font(.caption).foregroundStyle(Theme.secondary)
                                    }.contentShape(.rect)
                                }
                            } else {
                                trimLabel(trim)
                            }
                        }
                        .swipeActions(allowsFullSwipe: false) { remove(trim) }
                    }
                    ForEach(videos.prefix(expanded ? videos.count : 3)) { video in
                        PlayButton(video: video) {
                            HStack {
                                Image(systemName: video.isAudio ? "music.note" : "film").foregroundStyle(Theme.accent)
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(video.title).font(.subheadline.weight(.medium)).lineLimit(2)
                                    Text(video.isPlayable ? "downloads.saved" : "library.preparing")
                                        .font(.caption).foregroundStyle(Theme.secondary)
                                }
                                Spacer()
                                Image(systemName: "chevron.right").font(.caption).foregroundStyle(Theme.secondary)
                            }.contentShape(.rect).padding(.vertical, 4)
                        }
                    }
                    if complete.count > 3 || videos.count > 3 || trimmed.count > 3 {
                        Button(expanded ? "downloads.less" : "downloads.more") { expanded.toggle() }
                    }
                }
            } else if jobs.isEmpty && trims.isEmpty && (!files || (center.active.isEmpty && center.failed.isEmpty && !center.importing && !center.offline)) {
                ContentUnavailableView("downloads.none", systemImage: "tray").listRowBackground(Color.clear)
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.background)
        .navigationTitle("tab.downloads")
        .toolbar {
            if files && !notifications {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("transfer.notify", systemImage: "bell") { requestNotifications() }
                }
            }
            ToolbarItem(placement: .primaryAction) { AddMenu() }
        }
        .onChange(of: center.filter) { expanded = false }
        .task {
            notifications = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus == .authorized
        }
        .refreshable {
            async let refresh: Void = model.refresh()
            if let api = model.api { await center.reload(api) }
            await refresh
        }
    }

    @ViewBuilder
    private func group(_ title: LocalizedStringKey, _ jobs: [Job], _ files: [Transfer], _ preparing: Bool,
                       _ trims: [TrimTask]) -> some View {
        if preparing || !jobs.isEmpty || !files.isEmpty || !trims.isEmpty {
            Section(title) {
                if preparing { ProgressView("transfer.preparing") }
                fileRows(files)
                ForEach(trims) { trim in
                    trimLabel(trim).swipeActions(allowsFullSwipe: false) {
                        if trim.isActive {
                            Button("downloads.cancel", systemImage: "xmark", role: .destructive) { change(trim, "cancel") }.labelStyle(.iconOnly)
                        } else {
                            remove(trim)
                        }
                    }
                }
                ForEach(jobs) { job in
                    HStack {
                        Image(systemName: job.isActive ? "arrow.down.circle" : "exclamationmark.circle")
                            .foregroundStyle(job.isActive ? Theme.accent : Theme.danger)
                        JobRow(job: job)
                    }
                    .swipeActions(allowsFullSwipe: false) {
                        if job.isActive {
                            Button("downloads.cancel", systemImage: "xmark", role: .destructive) { change(job, "cancel") }.labelStyle(.iconOnly)
                        } else {
                            Button("downloads.remove", systemImage: "trash", role: .destructive) { change(job, "remove") }.labelStyle(.iconOnly)
                            Button("downloads.retry", systemImage: "arrow.clockwise") { change(job, "retry") }.tint(Theme.accent).labelStyle(.iconOnly)
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func fileRows(_ items: [Transfer]) -> some View {
        if let api = model.api {
            ForEach(items) { item in
                let file = center.pending[item.id]
                let finished = item.status == "done"
                Group {
                    if item.mode != "file" && (finished || item.status == "failed") {
                        NavigationLink { TransferResults(api: api, id: item.id) } label: { fileLabel(item, file) }
                    } else {
                        fileLabel(item, file)
                    }
                }
                .swipeActions(allowsFullSwipe: false) {
                    if !finished {
                        Button("downloads.cancel", systemImage: "xmark", role: .destructive) { center.act(api, item, cancel: true) }.labelStyle(.iconOnly)
                    }
                    if item.status == "failed" && item.reason != "checksum" || file != nil && ["waiting","uploading"].contains(item.status) {
                        Button("downloads.retry", systemImage: "arrow.clockwise") { center.act(api, item, cancel: false) }.tint(Theme.accent).labelStyle(.iconOnly)
                    }
                }
            }
        }
    }

    private func fileLabel(_ item: Transfer, _ file: Outbox?) -> some View {
        let doneKey = item.mode == "meeting" ? "minutes.md" : item.mode == "transcript" ? "transcript.txt" : "done"
        let state = item.status == "done" ? doneKey : file?.paused == true ? "paused" : file?.hash.isEmpty == true ? "preparing" : item.status
        return HStack {
            Image(systemName: item.mode == "file" ? "arrow.up.doc" : item.status == "done" ? "doc.text" : "waveform")
                .foregroundStyle(Theme.accent)
            VStack(alignment: .leading, spacing: 5) {
                Text(item.name).font(.subheadline.weight(.medium)).lineLimit(2)
                HStack {
                    Text(LocalizedStringKey("transfer." + state))
                    Spacer()
                    Text(ByteCountFormatter.string(fromByteCount: Int64(item.size), countStyle: .file))
                }.font(.caption).foregroundStyle(Theme.secondary)
                if item.status == "uploading" { ProgressView(value: Double(item.received), total: Double(max(1, item.size))) }
                if let reason = item.reason { Text(LocalizedStringKey("transfer.reason." + reason)).font(.caption).foregroundStyle(Theme.danger) }
            }
        }.padding(.vertical, 4)
    }

    private func requestNotifications() {
        Task {
            let service = UNUserNotificationCenter.current()
            if await service.notificationSettings().authorizationStatus == .denied {
                if let url = URL(string: UIApplication.openSettingsURLString) { await UIApplication.shared.open(url) }
            } else {
                notifications = (try? await service.requestAuthorization(options: [.alert, .sound])) == true
            }
        }
    }

    private func trimLabel(_ trim: TrimTask) -> some View {
        HStack {
            Image(systemName: trim.status == "failed" ? "exclamationmark.circle" : "scissors")
                .foregroundStyle(trim.status == "failed" ? Theme.danger : Theme.accent)
            TrimRow(trim: trim)
        }
    }

    private func remove(_ trim: TrimTask) -> some View {
        Button("downloads.remove", systemImage: "trash", role: .destructive) { change(trim, "remove") }.labelStyle(.iconOnly)
    }

    private func change(_ trim: TrimTask, _ action: String) {
        Task {
            do { try await model.api?.change(trim, action) } catch { center.showError = true }
            await model.refresh()
        }
    }

    private func change(_ job: Job, _ action: String) {
        Task {
            do { try await model.api?.change(job, action) } catch { center.showError = true }
            await model.refresh()
        }
    }
}

struct JobRow: View {
    let job: Job
    @State private var showingDiagnostics = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(job.title).font(.subheadline.weight(.medium)).lineLimit(2)
            HStack {
                Text(statusText).foregroundStyle(job.status == "failed" ? Theme.danger : Theme.secondary)
                Text(job.folder.relativeFolder).foregroundStyle(Theme.secondary)
                Spacer()
                if !job.isRetrying, let percent = job.progress?.percent { Text("\(percent)%").monospacedDigit() }
            }
            .font(.caption)
            if job.status == "running" && !job.isRetrying {
                ProgressView(value: Double(job.progress?.percent ?? 0), total: 100)
            }
            // Plain-language failure reason, with a way to view the diagnostics.
            if let failureText {
                Text(failureText).font(.caption).foregroundStyle(Theme.secondary)
                Button("downloads.view_diagnostics") { showingDiagnostics = true }
                    .font(.caption).buttonStyle(.borderless).tint(Theme.accent)
            }
        }
        .padding(.vertical, 4)
        .sheet(isPresented: $showingDiagnostics) { DiagnosticsSheet(job: job) }
    }

    private var statusText: String {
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

    /// The reason shown under a failed job: the host's plain-language text, or a
    /// generic message for older hosts that don't send one.
    private var failureText: String? {
        guard job.status == "failed" else { return nil }
        return job.reason ?? NSLocalizedString("downloads.failed_generic", comment: "")
    }
}

/// Shows a failed job's masked diagnostic log with a copy button. The log stays
/// on the host unless the person copies it here themselves.
struct DiagnosticsSheet: View {
    let job: Job
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var diagnostics: Diagnostics?
    @State private var copied = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let reason = diagnostics?.reason ?? job.reason {
                        Text(reason).font(.callout)
                    }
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
                .padding()
            }
            .scrollContentBackground(.hidden)
            .background(Theme.background)
            .navigationTitle("downloads.diagnostics_title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("add.cancel") { dismiss() } }
                ToolbarItem(placement: .primaryAction) {
                    Button(copied ? "copied" : "downloads.copy") {
                        UIPasteboard.general.string = diagnostics?.log ?? ""
                        copied = true
                    }
                    .disabled((diagnostics?.log ?? "").isEmpty)
                }
            }
        }
        // On an older host without the endpoint this resolves to an empty log,
        // which shows "no diagnostics" rather than spinning forever.
        .task { diagnostics = (try? await model.api?.diagnostics(job.id)) ?? Diagnostics(log: "", reason: nil) }
    }
}

/// Add a link: URL, optional file name, folder.
struct AddView: View {
    @Environment(TransferCenter.self) private var center
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var url = ""
    @State private var name = ""
    @State private var folder = ""
    @State private var audio = false
    @State private var list: FolderList?
    @State private var sending = false
    @State private var message: String?

    var body: some View {
        let links = DownloadLinks(url)
        NavigationStack {
            Form {
                Section("add.url") {
                    HStack {
                        TextField("add.url_hint", text: $url, axis: .vertical)
                            .lineLimit(2...6)
                            .keyboardType(.default).textInputAutocapitalization(.never).autocorrectionDisabled()
                        PasteButton(payloadType: String.self) { strings in
                            url = strings.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
                        }
                        .labelStyle(.iconOnly)
                    }
                }
                Section {
                    Toggle("add.audio", isOn: $audio)
                } footer: {
                    Text("add.audio_hint")
                }
                if !links.isBatch {
                    Section("add.name") {
                        TextField("add.name_hint", text: $name)
                    }
                }
                Section("add.folder") {
                    if let list {
                        Picker("add.folder", selection: $folder) {
                            Text("add.unfiled").tag(list.unfiled)
                            ForEach(list.folders.filter { $0 != list.unfiled }, id: \.self) { name in
                                Text(name.replacingOccurrences(of: "/", with: " / ")).tag(name)
                            }
                        }
                        .pickerStyle(.navigationLink)
                    } else {
                        ProgressView()
                    }
                }
                if !links.isBatch, let api = model.api { SeriesActions(api: api, url: url, folder: folder, audio: audio) }
                if sending { Text("add.checking").foregroundStyle(Theme.secondary) }
                if let message {
                    Text(message).foregroundStyle(Theme.danger)
                }
            }
            .disabled(sending)
            .scrollContentBackground(.hidden)
            .background(Theme.background)
            .navigationTitle("add.title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("add.cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button { send() } label: { if sending { ProgressView() } else { (links.isBatch ? Text("add.batch \(links.urls.count)") : Text("add.send")).bold() } }
                        .disabled(sending || url.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || list == nil)
                }
            }
        }
        .task {
            audio = SharedStore.defaults.bool(forKey: "lastAudioOnly")
            list = try? await model.api?.folders()
            if let list {
                let last = SharedStore.defaults.string(forKey: "lastFolder")
                folder = list.folders.contains(last ?? "") ? last! : list.unfiled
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
                UINotificationFeedbackGenerator().notificationOccurred(.success)
                center.filter = .all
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
