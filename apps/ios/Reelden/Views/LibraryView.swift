// Library: categories → folders → episodes, search across everything, and folder / video management.

import SwiftUI

struct LibraryView: View {
    @Environment(AppModel.self) private var model
    @State private var query = ""
    @State private var folderAction: FolderAction?

    var body: some View {
        List {
            if query.isEmpty {
                ForEach(model.categories, id: \.self) { category in
                    Section {
                        if model.roots(in: category).isEmpty {
                            Text("category.empty").foregroundStyle(Theme.secondary)
                        }
                        ForEach(model.roots(in: category), id: \.self) { folder in
                            NavigationLink(value: folder) { FolderRow(folder: folder) }
                                .contextMenu { FolderMenuItems(model: model, folder: folder, action: $folderAction) }
                                .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                                    if model.isEditable(folder) {
                                        DeletePromptButton("folder.delete") {
                                            folderAction = .delete(folder: folder)
                                        }
                                        Button { folderAction = .rename(folder: folder) } label: {
                                            Label("folder.rename", systemImage: "pencil")
                                        }
                                    }
                                }
                        }
                    } header: {
                        HStack {
                            Text(category)
                            Spacer()
                            Menu {
                                CategoryMenuItems(model: model, category: category, action: $folderAction)
                            } label: {
                                Image(systemName: "ellipsis.circle").imageScale(.large)
                            }
                            .accessibilityLabel(Text("category.manage \(category)"))
                            .disabled(!model.diskReady)
                        }
                    }
                }
            } else {
                let results = model.search(query)
                if results.isEmpty {
                    Text("library.no_results").foregroundStyle(Theme.secondary)
                }
                ForEach(Array(results.enumerated()), id: \.element.id) { index, video in
                    PlayButton(video: video) { VideoRow(video: video, showFolder: true, order: index) }
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.background)
        .navigationTitle("tab.library")
        .searchable(text: $query, prompt: "library.search")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu {
                    Section("folder.new") {
                        ForEach(model.categories, id: \.self) { category in
                            Button { folderAction = .create(category: category) } label: {
                                Label(category, systemImage: "folder.badge.plus")
                            }
                        }
                    }
                    Button { folderAction = .createCategory } label: {
                        Label("category.new", systemImage: "square.grid.2x2")
                    }
                } label: {
                    Image(systemName: "folder.badge.plus")
                }
                .accessibilityLabel("folder.new")
                .disabled(!model.diskReady)
            }
        }
        .modifier(FolderManager(action: $folderAction))
        .navigationDestination(for: String.self) { folder in FolderView(folder: folder) }
        .refreshable { await model.refresh() }
    }
}

struct FolderRow: View {
    @Environment(AppModel.self) private var model
    let folder: String

    var body: some View {
        let videos = model.videos(in: folder)
        let subfolders = model.children(of: folder).count
        let unwatched = videos.filter { !$0.isFinished && $0.resume == nil }.count
        HStack(spacing: 12) {
            if let first = videos.first {
                Thumbnail(video: first).frame(width: 86).clipShape(.rect(cornerRadius: 6))
            } else {
                Image(systemName: "folder").frame(width: 86, height: 48).foregroundStyle(Theme.secondary)
                    .background(Theme.surface, in: .rect(cornerRadius: 6))
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(folder.leaf).font(.body.weight(.medium))
                HStack {
                    if subfolders > 0 { Text("library.subfolders \(subfolders)") }
                    if !videos.isEmpty || subfolders == 0 { Text("library.episodes \(videos.count)") }
                }
                .font(.caption).foregroundStyle(Theme.secondary)
            }
            Spacer()
            if unwatched > 0 {
                Text("\(unwatched)").font(.caption.bold()).foregroundStyle(Theme.accentInk)
                    .padding(.horizontal, 7).padding(.vertical, 2).background(Theme.accent, in: .capsule)
            }
        }
    }
}

struct FolderView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let folder: String
    @State private var editMode: EditMode = .inactive
    @State private var selection = Set<String>()
    @State private var folderAction: FolderAction?
    @State private var moving = false
    @State private var confirmDelete = false
    @State private var failure: String?

    var body: some View {
        let videos = model.videos(in: folder)
        let children = model.children(of: folder)
        // Keep selection handling off navigation rows while browsing.
        List(selection: editMode.isEditing ? $selection : nil) {
            ForEach(children, id: \.self) { child in
                if editMode.isEditing {
                    FolderRow(folder: child).selectionDisabled().disabled(true)
                } else {
                    NavigationLink(value: child) { FolderRow(folder: child) }
                }
            }
            if videos.isEmpty && children.isEmpty {
                Text("library.empty_folder").foregroundStyle(Theme.secondary)
            }
            ForEach(Array(videos.enumerated()), id: \.element.id) { index, video in
                PlayButton(video: video) { VideoRow(video: video, order: index) }.tag(video.id)
            }
        }
        .environment(\.editMode, $editMode)
        .scrollContentBackground(.hidden)
        .background(Theme.background)
        .navigationTitle(folder.leaf)
        .refreshable { await model.refresh() }
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                if editMode.isEditing {
                    Button("manage.done") { finishSelecting() }.bold()
                } else {
                    Menu {
                        Button { editMode = .active } label: { Label("manage.select", systemImage: "checkmark.circle") }
                            .disabled(videos.isEmpty)
                        FolderMenuItems(model: model, folder: folder, action: $folderAction)
                    } label: {
                        Image(systemName: "ellipsis.circle")
                    }
                }
            }
        }
        .safeAreaInset(edge: .bottom) {
            if editMode.isEditing { selectionBar }
        }
        .modifier(FolderManager(action: $folderAction, done: { dismiss() }))
        .sheet(isPresented: $moving) {
            FolderPicker(current: folder) { target in
                bulk { api, job in try await api.edit(job, folder: target) }
            }
        }
        .confirmationDialog(Text("manage.delete_selected \(selection.count)"), isPresented: $confirmDelete,
                            titleVisibility: .visible) {
            Button("manage.delete", role: .destructive) { bulk { api, job in try await api.change(job, "delete") } }
        } message: {
            Text("manage.delete_message")
        }
        .alert("manage.failed", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) {
        } message: {
            Text(failure ?? "")
        }
    }

    private var selectionBar: some View {
        HStack {
            Button { moving = true } label: { Label("manage.move", systemImage: "folder") }
            Spacer()
            Text("manage.selected \(selection.count)").font(.footnote).foregroundStyle(Theme.secondary)
            Spacer()
            Button(role: .destructive) { confirmDelete = true } label: { Label("manage.delete", systemImage: "trash") }
                .tint(Theme.danger)
        }
        .disabled(selection.isEmpty)
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .background(.bar)
    }

    private func finishSelecting() {
        editMode = .inactive
        selection.removeAll()
    }

    /// Applies a change to every selected video's download, once per download.
    private func bulk(_ work: @escaping (API, Job) async throws -> Void) {
        let jobs = Dictionary(model.videos(in: folder).filter { selection.contains($0.id) }.map { ($0.job.id, $0.job) },
                              uniquingKeysWith: { first, _ in first }).values
        Task {
            let message = await model.change { api in
                for job in jobs { try await work(api, job) }
            }
            if let message { failure = message } else { finishSelecting() }
        }
    }
}
