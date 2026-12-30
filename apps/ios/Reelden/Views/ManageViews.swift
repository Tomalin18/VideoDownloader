// Library management: rename, move and delete videos; create, rename and delete folders.

import SwiftUI

enum VideoAction: Identifiable {
    case rename, move, delete
    var id: Self { self }
}

/// Picks a destination folder, grouped by category.
struct FolderPicker: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let current: String?
    let choose: (String) -> Void

    var body: some View {
        NavigationStack {
            List {
                ForEach(model.categories, id: \.self) { category in
                    Section(category) {
                        ForEach(model.folders(in: category), id: \.self) { folder in
                            Button {
                                // Before dismissing: closing the sheet may clear what the caller is moving.
                                choose(folder)
                                dismiss()
                            } label: {
                                HStack {
                                    Label(folder.relativeFolder, systemImage: "folder")
                                    Spacer()
                                    if folder == current {
                                        Image(systemName: "checkmark").foregroundStyle(Theme.accent)
                                    }
                                }
                            }
                            .disabled(folder == current)
                        }
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(Theme.background)
            .navigationTitle("manage.move_title")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #else
            .frame(minWidth: 360, minHeight: 420)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("manage.cancel") { dismiss() } }
            }
        }
    }
}

/// Rename / move / delete prompts for one video; `action` is set from its menu.
struct VideoManager: ViewModifier {
    @Environment(AppModel.self) private var model
    let video: Video
    @Binding var action: VideoAction?
    @State private var name = ""
    @State private var failure: String?

    func body(content: Content) -> some View {
        content
            .alert("manage.rename_title", isPresented: showing(.rename)) {
                TextField("manage.name", text: $name)
                Button("manage.cancel", role: .cancel) {}
                Button("manage.save") { run { try await $0.edit(video.job, name: name) } }
            }
            .confirmationDialog(Text("manage.delete_title \(video.job.title)"), isPresented: showing(.delete),
                                titleVisibility: .visible) {
                Button("manage.delete", role: .destructive) { run { try await $0.change(video.job, "delete") } }
            } message: {
                Text("manage.delete_message")
            }
            .sheet(isPresented: showing(.move)) {
                FolderPicker(current: video.folder) { folder in
                    run { try await $0.edit(video.job, folder: folder) }
                }
            }
            .alert("manage.failed", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) {
            } message: {
                Text(failure ?? "")
            }
            .onChange(of: action) { _, new in
                if new == .rename { name = video.job.title }
            }
    }

    private func showing(_ kind: VideoAction) -> Binding<Bool> {
        Binding(get: { action == kind }, set: { if !$0, action == kind { action = nil } })
    }

    private func run(_ work: @escaping (API) async throws -> Void) {
        Task {
            if let message = await model.change(work) { failure = message }
        }
    }
}

/// Menu entries shared by a video's context menu.
struct VideoMenuItems: View {
    @Binding var action: VideoAction?

    var body: some View {
        Button { action = .rename } label: { Label("manage.rename", systemImage: "pencil") }
        Button { action = .move } label: { Label("manage.move", systemImage: "folder") }
        Button(role: .destructive) { action = .delete } label: { Label("manage.delete", systemImage: "trash") }
    }
}

enum FolderAction: Identifiable {
    case create(category: String)
    case rename(folder: String)
    case delete(folder: String)
    case createCategory
    case renameCategory(String)
    case deleteCategory(String)

    var id: String {
        switch self {
        case .create(let category): "create:\(category)"
        case .rename(let folder): "rename:\(folder)"
        case .delete(let folder): "delete:\(folder)"
        case .createCategory: "create-category"
        case .renameCategory(let category): "rename-category:\(category)"
        case .deleteCategory(let category): "delete-category:\(category)"
        }
    }
}

/// New / rename / delete folder prompts; `done` runs after a successful rename or delete.
struct FolderManager: ViewModifier {
    @Environment(AppModel.self) private var model
    @Binding var action: FolderAction?
    var done: () -> Void = {}
    @State private var name = ""
    @State private var failure: String?

    func body(content: Content) -> some View {
        content
            .alert(title, isPresented: naming) {
                TextField(isCategory ? "category.name" : "folder.name", text: $name)
                Button("manage.cancel", role: .cancel) {}
                Button(isCreating ? "folder.create" : "manage.save") { submit() }
            }
            .confirmationDialog(Text("folder.delete_title \(deleting?.leaf ?? "")"), isPresented: confirmingDelete,
                                titleVisibility: .visible) {
                Button("folder.delete", role: .destructive) {
                    guard let folder = deleting else { return }
                    run(after: done) { try await $0.deleteFolder(folder) }
                }
            } message: {
                Text("folder.delete_message")
            }
            .confirmationDialog(Text("category.delete_title \(deletingCategory ?? "")"), isPresented: confirmingCategoryDelete,
                                titleVisibility: .visible) {
                Button("category.delete", role: .destructive) {
                    guard let category = deletingCategory else { return }
                    run(after: done) { try await $0.deleteCategory(category) }
                }
            } message: {
                Text("category.delete_message")
            }
            .alert("manage.failed", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) {
            } message: {
                Text(failure ?? "")
            }
            .onChange(of: action?.id) { _, _ in
                switch action {
                case .rename(let folder): name = folder.leaf
                case .renameCategory(let category): name = category
                default: name = ""
                }
            }
    }

    private var isCreating: Bool {
        switch action {
        case .create, .createCategory: true
        default: false
        }
    }

    private var isCategory: Bool {
        switch action {
        case .createCategory, .renameCategory: true
        default: false
        }
    }

    private var title: LocalizedStringKey {
        switch action {
        case .create(let category): "folder.new_in \(category)"
        case .createCategory: "category.new"
        case .renameCategory: "category.rename"
        default: "folder.rename"
        }
    }

    private var naming: Binding<Bool> {
        Binding(get: {
            switch action {
            case .create, .rename, .createCategory, .renameCategory: true
            default: false
            }
        }, set: { if !$0, deleting == nil, deletingCategory == nil { action = nil } })
    }

    private var deletingCategory: String? {
        if case .deleteCategory(let category) = action { return category }
        return nil
    }

    private var confirmingCategoryDelete: Binding<Bool> {
        Binding(get: { deletingCategory != nil }, set: { if !$0, deletingCategory != nil { action = nil } })
    }

    private var deleting: String? {
        if case .delete(let folder) = action { return folder }
        return nil
    }

    private var confirmingDelete: Binding<Bool> {
        Binding(get: { deleting != nil }, set: { if !$0, deleting != nil { action = nil } })
    }

    private func submit() {
        let text = name.trimmingCharacters(in: .whitespaces)
        switch action {
        case .create(let category):
            run { try await $0.addFolder(text, category: category) }
        case .rename(let folder):
            run(after: done) { try await $0.renameFolder(folder, to: text) }
        case .createCategory:
            run { try await $0.addCategory(text) }
        case .renameCategory(let category):
            run(after: done) { try await $0.renameCategory(category, to: text) }
        default:
            break
        }
    }

    private func run(after: @escaping () -> Void = {}, _ work: @escaping (API) async throws -> Void) {
        Task {
            if let message = await model.change(work) {
                failure = message
            } else {
                after()
            }
        }
    }
}

/// Create inside a folder, or manage the folder itself.
///
/// `model` is passed in rather than read from `@Environment`: on macOS a context
/// menu's content is hosted in a detached NSHostingView that does not carry the
/// scene's injected `AppModel`, so an `@Environment(AppModel.self)` read here would
/// trap ("No Observable object of type AppModel found") when the menu is shown.
struct FolderMenuItems: View {
    let model: AppModel
    let folder: String
    @Binding var action: FolderAction?

    var body: some View {
        Button { action = .create(category: folder) } label: {
            Label("folder.new_child", systemImage: "folder.badge.plus")
        }
        .disabled(!model.diskReady)
        if model.isEditable(folder) {
            Button { action = .rename(folder: folder) } label: { Label("folder.rename", systemImage: "pencil") }
            Button(role: .destructive) { action = .delete(folder: folder) } label: {
                Label("folder.delete", systemImage: "trash")
            }
        }
    }
}

/// New folder / rename / delete entries for a category; the default folder's category can't be deleted.
///
/// `model` is passed in (not read from `@Environment`) for the same reason as
/// `FolderMenuItems`: its content is realised in a detached menu NSHostingView.
struct CategoryMenuItems: View {
    let model: AppModel
    let category: String
    @Binding var action: FolderAction?

    var body: some View {
        Button { action = .create(category: category) } label: { Label("folder.new", systemImage: "folder.badge.plus") }
        Button { action = .renameCategory(category) } label: { Label("category.rename", systemImage: "pencil") }
        if category != model.unfiledCategory {
            Button(role: .destructive) { action = .deleteCategory(category) } label: {
                Label("category.delete", systemImage: "trash")
            }
        }
    }
}

extension AppModel {
    /// The default folder can't be renamed or deleted.
    func isEditable(_ folder: String) -> Bool {
        folder.contains("/") && folder != unfiled
    }
}
