// The main window: sidebar (home, downloads, categories and folders) and the selected page.

import SwiftUI
import UniformTypeIdentifiers

enum SidebarItem: Hashable {
    case home
    case downloads
    case folder(String)
}

/// A link to add, e.g. dropped onto the window.
struct AddRequest: Identifiable {
    let id = UUID()
    var url = ""
}

struct LibraryWindow: View {
    @Environment(AppModel.self) private var model
    @State private var selection: SidebarItem? = .home
    @State private var query = ""
    @State private var adding: AddRequest?
    @State private var folderAction: FolderAction?
    @State private var dropping = false

    var body: some View {
        NavigationSplitView {
            sidebar
        } detail: {
            detail
        }
        .searchable(text: $query, placement: .toolbar, prompt: "library.search")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button { adding = AddRequest() } label: { Label("mac.add_download", systemImage: "plus") }
                    .help(Text("mac.add_download"))
            }
        }
        .focusedSceneValue(\.libraryAction, perform)
        .modifier(FolderManager(action: $folderAction, done: { selection = .home }))
        .sheet(item: $adding) { request in AddDownloadView(url: request.url) }
        // Drop a link (from the browser's address bar or a page) to download it.
        .dropDestination(for: URL.self) { urls, _ in
            guard let url = urls.first(where: { ["http", "https"].contains($0.scheme ?? "") }) else { return false }
            adding = AddRequest(url: url.absoluteString)
            return true
        } isTargeted: { dropping = $0 }
        .overlay {
            if dropping {
                RoundedRectangle(cornerRadius: 14).strokeBorder(Theme.accent, lineWidth: 3)
                    .overlay(Label("mac.drop_hint", systemImage: "arrow.down.circle").font(.title3.bold())
                        .padding(14).background(.regularMaterial, in: .capsule))
                    .padding(8)
                    .allowsHitTesting(false)
            }
        }
    }

    private var sidebar: some View {
        List(selection: $selection) {
            Section {
                Label("tab.home", systemImage: "house").tag(SidebarItem.home)
                Label("tab.downloads", systemImage: "arrow.down.circle")
                    .badge(model.downloading.filter(\.isActive).count)
                    .tag(SidebarItem.downloads)
            }
            ForEach(model.categories, id: \.self) { category in
                Section {
                    ForEach(model.folders(in: category), id: \.self) { folder in
                        Label(folder.leaf, systemImage: "folder")
                            .badge(model.videos(in: folder).count)
                            .tag(SidebarItem.folder(folder))
                            .contextMenu {
                                FolderMenuItems(model: model, folder: folder, action: $folderAction)
                                Divider()
                                Button("folder.new") { folderAction = .create(category: category) }
                            }
                    }
                } header: {
                    HStack {
                        Text(category)
                        Spacer()
                        Button { folderAction = .create(category: category) } label: { Image(systemName: "plus") }
                            .buttonStyle(.borderless)
                            .help(Text("folder.new_in \(category)"))
                    }
                    .contentShape(.rect)
                    .contextMenu { CategoryMenuItems(model: model, category: category, action: $folderAction) }
                }
            }
        }
        .contextMenu {
            Button("category.new") { folderAction = .createCategory }
        }
        .navigationSplitViewColumnWidth(min: 200, ideal: 230, max: 320)
        .safeAreaInset(edge: .bottom) {
            VStack(alignment: .leading, spacing: 0) {
                if let space = diskNotice {
                    Label(space, systemImage: "externaldrive.badge.exclamationmark")
                        .font(.caption).foregroundStyle(Theme.danger)
                        .padding(10)
                }
                Button { folderAction = .createCategory } label: { Label("category.new", systemImage: "plus") }
                    .buttonStyle(.borderless)
                    .disabled(!model.diskReady)
                    .padding(.horizontal, 12).padding(.vertical, 10)
            }
        }
    }

    private var diskNotice: LocalizedStringKey? {
        model.diskReady ? nil : "downloads.disk"
    }

    @ViewBuilder
    private var detail: some View {
        if !query.isEmpty {
            VideoTable(model: model, videos: model.search(query), showFolder: true, empty: "library.no_results")
                .navigationTitle(Text("library.search"))
        } else {
            switch selection ?? .home {
            case .home:
                HomePage(adding: $adding)
            case .downloads:
                DownloadsPage(adding: $adding)
            case .folder(let folder):
                VideoTable(model: model, videos: model.videos(in: folder), showFolder: false, empty: "library.empty_folder")
                    .navigationTitle(folder.leaf)
                    .navigationSubtitle(folder.components(separatedBy: "/").first ?? "")
            }
        }
    }

    private func perform(_ action: LibraryAction) {
        switch action {
        case .addDownload:
            adding = AddRequest()
        case .newFolder:
            if case .folder(let folder) = selection, let category = folder.components(separatedBy: "/").first {
                folderAction = .create(category: category)
            } else if !model.unfiledCategory.isEmpty {
                folderAction = .create(category: model.unfiledCategory)
            }
        case .refresh:
            Task { await model.refresh() }
        }
    }
}
