// Settings: paired computers, playback on cellular, versions.

import SwiftUI

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @AppStorage(Player.compactKey) private var compactOnCellular = true
    @AppStorage(Player.autoSkipKey) private var autoSkip = false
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
                Toggle("settings.compact_cellular", isOn: $compactOnCellular)
            } footer: {
                Text("settings.compact_cellular_hint")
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

    static var version: String {
        let info = Bundle.main.infoDictionary
        let version = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String ?? "?"
        return "\(version) (\(build))"
    }
}
