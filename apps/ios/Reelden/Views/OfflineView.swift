// Downloaded-to-phone list: progress, cancel, delete, and total space used.
//
// Behind OFFLINE_DOWNLOADS, and reached only from the Settings toggle, so the
// default build has no offline-downloads entry anywhere.
#if OFFLINE_DOWNLOADS

import SwiftUI

struct OfflineView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        List {
            if model.offlineStore.items.isEmpty {
                Text("offline.empty").foregroundStyle(Theme.secondary)
            }
            ForEach(model.offlineStore.items) { item in
                OfflineRow(item: item)
                    .swipeActions {
                        Button(item.isActive ? "offline.cancel" : "offline.remove", role: .destructive) {
                            model.downloader.cancelAndRemove(item.id)
                        }
                    }
            }
        }
        .scrollContentBackground(.hidden)
        .background(Theme.background)
        .navigationTitle("offline.title")
        .navigationBarTitleDisplayMode(.inline)
        .safeAreaInset(edge: .bottom) {
            if !model.offlineStore.items.isEmpty {
                Text(String(format: NSLocalizedString("offline.space", comment: ""),
                            ByteCountFormatter.string(fromByteCount: model.offlineStore.totalBytesOnDisk(), countStyle: .file)))
                    .font(.caption).foregroundStyle(Theme.secondary)
                    .frame(maxWidth: .infinity).padding(.vertical, 8).background(Theme.background)
            }
        }
    }
}

struct OfflineRow: View {
    let item: OfflineItem

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(item.title).font(.subheadline.weight(.medium)).lineLimit(2)
            HStack {
                Text(statusText).font(.caption).foregroundStyle(statusColor)
                Spacer()
                if case let .downloading(received, total) = item.state, total > 0 {
                    Text("\(Int(Double(received) / Double(total) * 100))%").font(.caption).monospacedDigit()
                }
            }
            if case let .downloading(received, total) = item.state, total > 0 {
                ProgressView(value: Double(received), total: Double(total))
            }
        }
        .padding(.vertical, 4)
    }

    private var statusText: String {
        switch item.state {
        case .queued: return NSLocalizedString("offline.queued", comment: "")
        case .downloading: return NSLocalizedString("offline.downloading", comment: "")
        case .completed: return NSLocalizedString("offline.ready", comment: "")
        case .paused: return NSLocalizedString("offline.paused", comment: "")
        case .failed: return NSLocalizedString("offline.failed", comment: "")
        }
    }

    private var statusColor: Color {
        if case .failed = item.state { return Theme.danger }
        return Theme.secondary
    }
}

#endif
