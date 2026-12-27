// Reelden for iPhone: the library and player for videos saved on your own computer.

import AVFoundation
import SwiftUI

@main
struct ReeldenApp: App {
    @UIApplicationDelegateAdaptor(TransferDelegate.self) private var transfers
    @State private var model = AppModel()
    @State private var player = Player()
    @State private var glow = GlowClock()
    @Environment(\.scenePhase) private var phase

    init() {
        // Keeps sound playing with the screen locked, in the background and in picture in picture.
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .moviePlayback)
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .environment(player)
                .environment(\.glowClock, glow)
                .onAppear { player.attach(model) }
                .preferredColorScheme(.dark)
                .tint(Theme.accent)
                .onOpenURL { url in
                    // videodownloader://pair?link=… from the host's pairing page in Safari.
                    if PairingLink(url.absoluteString) != nil { model.pairingLink = url.absoluteString }
                }
        }
        .onChange(of: phase) { _, phase in
            if phase == .active {
                model.startPolling()
                for host in model.hosts.hosts where !host.isDemo {
                    Task { await FileUpload.recover(host) }
                }
                #if OFFLINE_DOWNLOADS
                // Reconcile the on-disk files first (so cleanup never races a resume
                // over a staging file), then pick up unfinished downloads.
                if model.offlineEnabled {
                    model.cleanupOffline()
                    model.downloader.resumeAll()
                }
                #endif
            } else {
                model.stopPolling()
            }
            // Pause every glow ring when the app leaves the foreground.
            glow.scenePaused = phase != .active
        }
    }
}
