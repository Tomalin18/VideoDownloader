// Reelden for Mac: the native library window. The menu bar app (apps/host) runs the
// download engine and opens this app with `reelden-library://signin?link=…`, an owner
// invitation it creates, so the window signs in as this computer without asking.

import SwiftUI

@main
struct ReeldenMacApp: App {
    @State private var model = AppModel()
    @State private var glow = GlowClock()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        Window(Text(verbatim: "Reelden"), id: "library") {
            MacRootView()
                .environment(model)
                .environment(\.glowClock, glow)
                .frame(minWidth: 880, minHeight: 560)
                .preferredColorScheme(.dark)
                .tint(Theme.accent)
                .task { model.startPolling() }
                .onChange(of: phase) { _, phase in glow.scenePaused = phase != .active }
        }
        .defaultSize(width: 1180, height: 760)
        .commands { LibraryCommands() }

        WindowGroup(id: "player", for: String.self) { $videoID in
            PlayerWindow(videoID: videoID)
                .environment(model)
                .preferredColorScheme(.dark)
                .tint(Theme.accent)
        }
        .defaultSize(width: 1024, height: 576)
        .windowStyle(.hiddenTitleBar)

        Settings {
            MacSettingsView()
                .environment(model)
                .preferredColorScheme(.dark)
                .tint(Theme.accent)
        }
    }
}

/// Menu commands; the library window handles them through `LibraryAction`.
struct LibraryCommands: Commands {
    @FocusedValue(\.libraryAction) private var perform

    var body: some Commands {
        CommandGroup(after: .newItem) {
            Button("mac.add_download") { perform?(.addDownload) }
                .keyboardShortcut("n")
                .disabled(perform == nil)
            Button("folder.new") { perform?(.newFolder) }
                .keyboardShortcut("n", modifiers: [.command, .shift])
                .disabled(perform == nil)
        }
        CommandGroup(after: .toolbar) {
            Button("mac.refresh") { perform?(.refresh) }
                .keyboardShortcut("r")
                .disabled(perform == nil)
        }
    }
}

enum LibraryAction {
    case addDownload, newFolder, refresh
}

struct LibraryActionKey: FocusedValueKey {
    typealias Value = (LibraryAction) -> Void
}

extension FocusedValues {
    var libraryAction: ((LibraryAction) -> Void)? {
        get { self[LibraryActionKey.self] }
        set { self[LibraryActionKey.self] = newValue }
    }
}
