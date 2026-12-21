// Video thumbnails, shared by the iPhone and Mac apps.

import SwiftUI

#if canImport(UIKit)
import UIKit
typealias PlatformImage = UIImage
extension Image {
    init(platformImage: UIImage) { self.init(uiImage: platformImage) }
}
#else
import AppKit
typealias PlatformImage = NSImage
extension Image {
    init(platformImage: NSImage) { self.init(nsImage: platformImage) }
}
#endif

/// Thumbnail from the host (needs the device cookie, so AsyncImage can't load it).
struct Thumbnail: View {
    @Environment(AppModel.self) private var model
    let video: Video
    @State private var image: PlatformImage?

    private static let cache = NSCache<NSString, PlatformImage>()

    var body: some View {
        // Always 16:9; other shapes fill and crop.
        Theme.surface
            .aspectRatio(16 / 9, contentMode: .fit)
            .overlay {
                if let image {
                    Image(platformImage: image).resizable().scaledToFill()
                } else {
                    Image(systemName: "film").font(.title2).foregroundStyle(Theme.secondary.opacity(0.5))
                }
            }
            .clipped()
        .task(id: video.id) { await load() }
    }

    private func load() async {
        let key = "\(model.hosts.current?.origin ?? "")/\(video.id)" as NSString
        if let cached = Self.cache.object(forKey: key) {
            image = cached
            return
        }
        guard let api = model.api,
              let data = try? await api.send(api.thumbnail(video)),
              let loaded = PlatformImage(data: data) else { return }
        Self.cache.setObject(loaded, forKey: key)
        image = loaded
    }
}

/// Watched fraction under a thumbnail.
struct WatchBar: View {
    let fraction: Double
    var body: some View {
        GeometryReader { geometry in
            ZStack(alignment: .leading) {
                Rectangle().fill(.white.opacity(0.25))
                Rectangle().fill(Theme.accent).frame(width: geometry.size.width * fraction)
            }
        }
        .frame(height: 3)
    }
}
