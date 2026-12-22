// Settings: paired computers, playback on cellular, versions.

import SwiftUI

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @AppStorage(Player.compactKey) private var compactOnCellular = true
    @AppStorage(Player.autoSkipKey) private var autoSkip = false
    @AppStorage(Player.autoCompactKey) private var autoCompactOnSlow = true
    #if OFFLINE_DOWNLOADS
    @AppStorage(AppModel.offlineEnabledKey) private var offlineEnabled = false
    @State private var confirmRecover = false
    #endif
    @State private var pairing = false
    @State private var markSegments = false

    /// Required attribution for the skippable-segment data. Shown verbatim in
    /// English; this is the only place a third-party name appears in the app.
    private let segmentAttribution = "Uses SponsorBlock data licensed under CC BY-NC-SA 4.0 from https://sponsor.ajay.app/."

    var body: some View {
        List {
            Section("settings.hosts") {
                ForEach(model.hosts.hosts) { host in
                    Button {
                        Task { await model.switchTo(host) }
                    } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(host.name).foregroundStyle(.white)
                                Text(host.url.host ?? "").font(.caption).foregroundStyle(Theme.secondary)
                            }
                            Spacer()
                            if host == model.hosts.current {
                                Text("settings.current").font(.caption).foregroundStyle(Theme.accent)
                            }
                        }
                    }
                    .swipeActions {
                        Button("settings.forget", role: .destructive) { Task { await model.forget(host) } }
                    }
                }
                Button { pairing = true } label: { Label("settings.add_host", systemImage: "plus") }
            }
            Section {
                if let key = model.connectionKind.displayKey {
                    LabeledContent("settings.connection") { Text(LocalizedStringKey(key)) }
                }
                Toggle("settings.compact_cellular", isOn: $compactOnCellular)
                Toggle("settings.auto_compact_slow", isOn: $autoCompactOnSlow)
            } header: {
                Text("settings.playback")
            } footer: {
                Text("settings.auto_compact_slow_hint")
            }
            Section {
                Toggle("settings.mark_segments", isOn: Binding(
                    get: { markSegments },
                    set: { setMarkSegments($0) }))
                if markSegments {
                    Toggle("settings.auto_skip", isOn: $autoSkip)
                }
            } header: {
                Text("settings.segments")
            } footer: {
                Text("settings.mark_segments_hint")
            }
            #if OFFLINE_DOWNLOADS
            Section {
                Toggle("settings.offline", isOn: $offlineEnabled)
                // Keep the manage/cleanup entry reachable when the toggle is off but
                // downloads still exist, so orphaned files can always be deleted.
                if offlineEnabled || !model.offlineStore.items.isEmpty {
                    NavigationLink {
                        OfflineView()
                    } label: {
                        LabeledContent("settings.offline_manage", value: offlineSpaceText)
                    }
                }
                // Recovery: offered only when the catalog was lost/corrupt and files the
                // app can no longer identify remain on disk. Nothing is deleted until the
                // user taps this and confirms.
                if model.offlineStore.needsRecovery {
                    Button("offline.recover", role: .destructive) { confirmRecover = true }
                }
            } footer: {
                Text(model.offlineStore.needsRecovery ? "offline.recover.hint" : "settings.offline_hint")
            }
            .confirmationDialog("offline.recover", isPresented: $confirmRecover, titleVisibility: .visible) {
                Button("offline.recover.confirm", role: .destructive) { model.cleanupUnrecognizedOffline() }
                Button("offline.recover.cancel", role: .cancel) {}
            } message: {
                Text("offline.recover.message")
            }
            #endif
            Section("settings.version") {
                LabeledContent("settings.app_version", value: Self.version)
                LabeledContent("settings.downloads_folder") {
                    Text(model.diskReady ? "settings.disk_ready" : "settings.disk_missing")
                }
            }
            Section("settings.about") {
                Text(verbatim: segmentAttribution)
                    .font(.footnote)
                    .foregroundStyle(Theme.secondary)
                    .textSelection(.enabled)
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.background)
        .navigationTitle("tab.settings")
        .sheet(isPresented: $pairing) { PairingView(dismissible: true) }
        .task { markSegments = (try? await model.api?.settings())?.sponsorblock ?? false }
    }

    /// Writes the host-side toggle; on failure (for example a non-owner device)
    /// the switch snaps back so it always reflects the host's real state.
    private func setMarkSegments(_ enabled: Bool) {
        markSegments = enabled
        Task {
            do {
                try await model.api?.setSponsorblock(enabled)
            } catch {
                markSegments = !enabled
            }
        }
    }

    #if OFFLINE_DOWNLOADS
    /// Space the downloaded files occupy on the phone, e.g. "1.2 MB".
    private var offlineSpaceText: String {
        ByteCountFormatter.string(fromByteCount: model.offlineStore.totalBytesOnDisk(), countStyle: .file)
    }
    #endif

    static var version: String {
        let info = Bundle.main.infoDictionary
        let version = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String ?? "?"
        return "\(version) (\(build))"
    }
}
