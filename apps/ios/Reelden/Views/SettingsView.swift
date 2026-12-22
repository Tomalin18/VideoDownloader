// Settings: paired computers, playback on cellular, versions.

import SwiftUI

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @AppStorage(Player.compactKey) private var compactOnCellular = true
    @AppStorage(Player.autoCompactKey) private var autoCompactOnSlow = true
    @State private var pairing = false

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
            Section("settings.version") {
                LabeledContent("settings.app_version", value: Self.version)
                LabeledContent("settings.downloads_folder") {
                    Text(model.diskReady ? "settings.disk_ready" : "settings.disk_missing")
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.background)
        .navigationTitle("tab.settings")
        .sheet(isPresented: $pairing) { PairingView(dismissible: true) }
    }

    static var version: String {
        let info = Bundle.main.infoDictionary
        let version = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String ?? "?"
        return "\(version) (\(build))"
    }
}
