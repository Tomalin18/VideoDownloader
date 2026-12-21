// Picks the screen for the connection state: pairing, connecting, problems, or the app.

import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        ZStack {
            Theme.background.ignoresSafeArea()
            switch model.connection {
            case .unpaired:
                PairingView()
            case .signedOut:
                ProblemView(title: "connection.signed_out.title", message: "connection.signed_out.body", repair: true)
            case .offline where model.jobs.isEmpty:
                ProblemView(title: "connection.offline.title", message: "connection.offline.body", repair: false)
            default:
                // .ready, and .connecting (initial load or a host switch): keep the
                // tabs so the home screen shows its title menu over a skeleton
                // instead of replacing everything with a full-screen spinner.
                tabs
            }
        }
        .sheet(isPresented: Binding(get: { model.pairingLink != nil && model.connection != .unpaired },
                                    set: { if !$0 { model.pairingLink = nil } })) {
            PairingView(dismissible: true)
        }
    }

    private var tabs: some View {
        @Bindable var model = model
        return TabView(selection: $model.tab) {
            NavigationStack { HomeView() }
                .tabItem { Label("tab.home", systemImage: "house.fill") }.tag(0)
            NavigationStack { LibraryView() }
                .tabItem { Label("tab.library", systemImage: "square.grid.2x2.fill") }.tag(1)
            NavigationStack { DownloadsView() }
                .tabItem { Label("tab.downloads", systemImage: "arrow.down.circle.fill") }.tag(2)
                .badge(model.downloading.filter(\.isActive).count)
            NavigationStack { SettingsView() }
                .tabItem { Label("tab.settings", systemImage: "gearshape.fill") }.tag(3)
        }
    }
}

/// Offline or signed out, with what to do next.
struct ProblemView: View {
    @Environment(AppModel.self) private var model
    let title: LocalizedStringKey
    let message: LocalizedStringKey
    let repair: Bool
    @State private var pairing = false
    @State private var retrying = false

    var body: some View {
        VStack(spacing: 14) {
            Image(systemName: repair ? "person.crop.circle.badge.exclamationmark" : "wifi.exclamationmark")
                .font(.system(size: 44)).foregroundStyle(Theme.secondary)
            Text(title).font(.title3.bold())
            Text(message).foregroundStyle(Theme.secondary).multilineTextAlignment(.center)
            if let host = model.hosts.current {
                Text(host.url.host ?? "").font(.footnote).foregroundStyle(Theme.secondary)
            }
            VStack(spacing: 10) {
                if repair {
                    Button("connection.repair") { pairing = true }.buttonStyle(PrimaryButtonStyle())
                } else {
                    Button {
                        Task { retrying = true; await model.refresh(); retrying = false }
                    } label: {
                        if retrying { ProgressView() } else { Text("connection.retry") }
                    }
                    .buttonStyle(PrimaryButtonStyle())
                }
                if model.hosts.hosts.count > 1 {
                    Menu {
                        ForEach(model.hosts.hosts) { host in
                            Button(host.name) { Task { await model.switchTo(host) } }
                        }
                    } label: { Text("connection.switch") }
                    .buttonStyle(SecondaryButtonStyle())
                }
                if !repair {
                    Button("connection.repair") { pairing = true }.buttonStyle(SecondaryButtonStyle())
                }
            }
            .padding(.top, 8)
        }
        .padding(28)
        .sheet(isPresented: $pairing) { PairingView(dismissible: true) }
    }
}
