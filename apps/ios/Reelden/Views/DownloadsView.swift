// Downloads: what the computer is fetching, with cancel / retry / remove, and adding links.

import SwiftUI

struct DownloadsView: View {
    @Environment(AppModel.self) private var model
    @State private var adding = false

    var body: some View {
        List {
            if !model.diskReady {
                Label("downloads.disk", systemImage: "externaldrive.badge.exclamationmark")
                    .foregroundStyle(Theme.danger)
            }
            if model.downloading.isEmpty {
                Text("downloads.empty").foregroundStyle(Theme.secondary)
            }
            ForEach(model.downloading) { job in
                JobRow(job: job)
                    .swipeActions {
                        if job.isActive {
                            Button("downloads.cancel", role: .destructive) { change(job, "cancel") }
                        } else {
                            Button("downloads.remove", role: .destructive) { change(job, "remove") }
                            Button("downloads.retry") { change(job, "retry") }.tint(Theme.accent)
                        }
                    }
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.background)
        .navigationTitle("tab.downloads")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button { adding = true } label: { Image(systemName: "plus") }
                    .accessibilityLabel(Text("downloads.add"))
            }
        }
        .sheet(isPresented: $adding) { AddView() }
        .refreshable { await model.refresh() }
    }

    private func change(_ job: Job, _ action: String) {
        Task {
            try? await model.api?.change(job, action)
            await model.refresh()
        }
    }
}

struct JobRow: View {
    let job: Job

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(job.title).font(.subheadline.weight(.medium)).lineLimit(2)
            HStack {
                Text(statusKey).foregroundStyle(job.status == "failed" ? Theme.danger : Theme.secondary)
                Text(job.folder.leaf).foregroundStyle(Theme.secondary)
                Spacer()
                if let percent = job.progress?.percent { Text("\(percent)%").monospacedDigit() }
            }
            .font(.caption)
            if job.status == "running" {
                ProgressView(value: Double(job.progress?.percent ?? 0), total: 100)
            }
        }
        .padding(.vertical, 4)
    }

    private var statusKey: LocalizedStringKey {
        switch job.status {
        case "running": "downloads.running"
        case "canceling": "downloads.canceling"
        case "failed": "downloads.failed"
        default: "downloads.queued"
        }
    }
}

/// Add a link: URL, optional file name, folder.
struct AddView: View {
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
        NavigationStack {
            Form {
                Section("add.url") {
                    HStack {
                        TextField("add.url_hint", text: $url)
                            .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                        PasteButton(payloadType: String.self) { strings in
                            if let text = strings.first { url = text.trimmingCharacters(in: .whitespacesAndNewlines) }
                        }
                        .labelStyle(.iconOnly)
                    }
                }
                Section {
                    Toggle("add.audio", isOn: $audio)
                } footer: {
                    Text("add.audio_hint")
                }
                Section("add.name") {
                    TextField("add.name_hint", text: $name)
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
                if let message {
                    Text(message).foregroundStyle(Theme.danger)
                }
            }
            .scrollContentBackground(.hidden)
            .background(Theme.background)
            .navigationTitle("add.title")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("add.cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button { send() } label: { if sending { ProgressView() } else { Text("add.send").bold() } }
                        .disabled(sending || url.trimmingCharacters(in: .whitespaces).isEmpty || list == nil)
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
        sending = true
        message = nil
        Task {
            do {
                try await model.api?.add(url: url.trimmingCharacters(in: .whitespaces), folder: folder,
                                          name: name.trimmingCharacters(in: .whitespaces), audio: audio)
                SharedStore.defaults.set(folder, forKey: "lastFolder")
                SharedStore.defaults.set(audio, forKey: "lastAudioOnly")
                UINotificationFeedbackGenerator().notificationOccurred(.success)
                await model.refresh()
                dismiss()
            } catch {
                message = errorMessage(error)
            }
            sending = false
        }
    }
}
