// Library: categories → folders → episodes, and search across everything.

import SwiftUI

struct LibraryView: View {
    @Environment(AppModel.self) private var model
    @State private var query = ""

    var body: some View {
        List {
            if query.isEmpty {
                ForEach(model.categories, id: \.self) { category in
                    Section(category) {
                        ForEach(model.folders(in: category), id: \.self) { folder in
                            NavigationLink(value: folder) { FolderRow(folder: folder) }
                        }
                    }
                }
            } else {
                let results = model.search(query)
                if results.isEmpty {
                    Text("library.no_results").foregroundStyle(Theme.secondary)
                }
                ForEach(results) { video in
                    PlayButton(video: video) { VideoRow(video: video, showFolder: true) }
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.background)
        .navigationTitle("tab.library")
        .searchable(text: $query, prompt: "library.search")
        .navigationDestination(for: String.self) { folder in FolderView(folder: folder) }
        .refreshable { await model.refresh() }
    }
}

struct FolderRow: View {
    @Environment(AppModel.self) private var model
    let folder: String

    var body: some View {
        let videos = model.videos(in: folder)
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
                Text("library.episodes \(videos.count)").font(.caption).foregroundStyle(Theme.secondary)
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
    let folder: String

    var body: some View {
        let videos = model.videos(in: folder)
        List {
            if videos.isEmpty {
                Text("library.empty_folder").foregroundStyle(Theme.secondary)
            }
            ForEach(videos) { video in
                PlayButton(video: video) { VideoRow(video: video) }
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.background)
        .navigationTitle(folder.leaf)
        .refreshable { await model.refresh() }
    }
}
