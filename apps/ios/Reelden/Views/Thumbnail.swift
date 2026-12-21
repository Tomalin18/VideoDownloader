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

    private var isDemo: Bool { model.hosts.current?.isDemo ?? false }

    var body: some View {
        // Always 16:9; other shapes fill and crop.
        Theme.surface
            .aspectRatio(16 / 9, contentMode: .fit)
            .overlay {
                if isDemo {
                    // Demo mode never fetches thumbnails over the network; a stable
                    // per-title gradient keeps the sample library looking populated.
                    DemoThumbnail(title: video.title, glyph: glyph)
                } else if let image {
                    Image(platformImage: image).resizable().scaledToFill()
                } else {
                    // Audio downloads have no frames, so the placeholder is the usual art.
                    Image(systemName: glyph).font(.title2).foregroundStyle(Theme.secondary.opacity(0.5))
                }
            }
            // A small badge marks audio-only items wherever a thumbnail appears
            // (iPhone cards and rows, Mac posters).
            .overlay(alignment: .topLeading) {
                if video.isAudio { AudioBadge().padding(6) }
            }
            .clipped()
        .task(id: video.id) { if !isDemo { await load() } }
    }

    private var glyph: String { video.isAudio ? "music.note" : "film" }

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

/// A stable coloured gradient with a glyph, used as the demo library's artwork.
struct DemoThumbnail: View {
    let title: String
    var glyph: String = "film"

    var body: some View {
        let hue = Double(abs(title.hashValue) % 360) / 360
        LinearGradient(colors: [Color(hue: hue, saturation: 0.5, brightness: 0.55),
                                Color(hue: hue, saturation: 0.6, brightness: 0.3)],
                       startPoint: .topLeading, endPoint: .bottomTrailing)
            .overlay {
                Image(systemName: glyph).font(.title2).foregroundStyle(.white.opacity(0.65))
            }
    }
}

/// A small "audio only" badge shown on an audio item's thumbnail.
struct AudioBadge: View {
    var body: some View {
        Image(systemName: "music.note")
            .font(.caption2.bold())
            .foregroundStyle(.white)
            .padding(.horizontal, 6).padding(.vertical, 4)
            .background(.black.opacity(0.6), in: .capsule)
            .accessibilityLabel(Text("badge.audio"))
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
