// Home: continue watching, downloads in progress, recently added.

import SwiftUI

struct HomeView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 26) {
                if model.videos.isEmpty && model.downloading.isEmpty {
                    empty
                }
                if !model.continueWatching.isEmpty {
                    shelf("home.continue", model.continueWatching)
                }
                let active = model.downloading.filter(\.isActive)
                if !active.isEmpty {
                    VStack(alignment: .leading, spacing: 10) {
                        Text("home.downloading").font(.title3.bold()).padding(.horizontal)
                        ForEach(active.prefix(3)) { job in
                            JobRow(job: job).padding(.horizontal)
                        }
                    }
                }
                if !model.recent.isEmpty {
                    shelf("home.recent", model.recent)
                }
            }
            .padding(.vertical)
        }
        .background(Theme.background)
        .navigationTitle(model.hosts.current?.name ?? "Reelden")
        .refreshable { await model.refresh() }
    }

    private func shelf(_ title: LocalizedStringKey, _ videos: [Video]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title).font(.title3.bold()).padding(.horizontal)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: 14) {
                    ForEach(Array(videos.enumerated()), id: \.element.id) { index, video in
                        PlayButton(video: video) { VideoCard(video: video, order: index) }
                    }
                }
                .padding(.horizontal)
            }
        }
    }

    private var empty: some View {
        VStack(spacing: 12) {
            Image(systemName: "sparkles.tv").font(.system(size: 44)).foregroundStyle(Theme.secondary)
            Text("home.empty.title").font(.title3.bold())
            Text("home.empty.body").foregroundStyle(Theme.secondary).multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(32)
    }
}
