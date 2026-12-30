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
    #if os(macOS)
    // AppKit may lay out a reused table cell outside the library's environment.
    let model: AppModel
    #else
    @Environment(AppModel.self) private var model
    #endif
    let video: Video
    @State private var image: PlatformImage?

    private static let cache = NSCache<NSString, PlatformImage>()

    private var isDemo: Bool { model.hosts.current?.isDemo ?? false }

    /// Larger thumbnails (cards, posters) get a labelled badge; small ones (rows,
    /// tables) only the glyph.
    var badge: AudioBadgeStyle = .compact

    var body: some View {
        // Always 16:9; other shapes fill and crop.
        Theme.surface
            .aspectRatio(16 / 9, contentMode: .fit)
            .overlay {
                if isDemo || video.isAudio {
                    // Demo mode never fetches thumbnails, and audio has no frames to
                    // fetch; both use the stable per-item gradient art (same hue as
                    // the web posters, see GradientArt).
                    GradientArt(key: video.artKey, glyph: glyph)
                } else if let image {
                    Image(platformImage: image).resizable().scaledToFill()
                } else {
                    Image(systemName: glyph).font(.title2).foregroundStyle(Theme.secondary.opacity(0.5))
                }
            }
            // A badge marks audio-only items wherever a thumbnail appears
            // (iPhone cards and rows, Mac posters and tables).
            .overlay(alignment: .topLeading) {
                if video.isAudio { AudioBadge(style: badge).padding(6) }
            }
            .clipped()
        // Audio has no cover frames to fetch; skip the host thumbnail request.
        .task(id: video.id) { if !isDemo && !video.isAudio { await load() } }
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

/// Stable per-item colours shared with the web posters (crates/engine/web/static/app.js
/// `HUES` / `hueOf` and app.css), so the same item is the same colour on iPhone, Mac
/// and the web. The hash and palette are copied from the web verbatim.
enum Palette {
    static let hues = [28, 352, 268, 212, 172, 12, 236, 300, 196, 44]

    /// Matches the web `hueOf`: a rolling `hash*31 + codePoint` over Unicode scalars,
    /// kept unsigned 32-bit, indexing the shared palette.
    static func hue(for text: String) -> Int {
        var hash: UInt32 = 0
        for scalar in text.unicodeScalars { hash = hash &* 31 &+ scalar.value }
        return hues[Int(hash % UInt32(hues.count))]
    }

    /// A brand gradient in this item's poster hue. It shares the hue with the web
    /// (same HUES/hueOf, see `hue(for:)`) and the poster's gradient style, but is a
    /// simpler two-colour linear form, not the web's exact multi-layer gradient
    /// (app.css `.poster-art` uses two radials plus a linear).
    static func gradient(for key: String) -> LinearGradient {
        let hue = Double(hue(for: key))
        return LinearGradient(colors: [Color(hslHue: hue, 0.38, 0.28),
                                       Color(hslHue: hue + 20, 0.22, 0.11)],
                              startPoint: .topLeading, endPoint: .bottomTrailing)
    }
}

extension Color {
    /// A CSS `hsl()` colour (SwiftUI's own `Color(hue:saturation:brightness:)` is
    /// HSB, not HSL), so a value written as a web `hsl()` renders the same here.
    init(hslHue h: Double, _ s: Double, _ l: Double) {
        let hue = (h.truncatingRemainder(dividingBy: 360) + 360).truncatingRemainder(dividingBy: 360) / 60
        let c = (1 - abs(2 * l - 1)) * s
        let x = c * (1 - abs(hue.truncatingRemainder(dividingBy: 2) - 1))
        let m = l - c / 2
        let (r, g, b): (Double, Double, Double)
        switch hue {
        case 0..<1: (r, g, b) = (c, x, 0)
        case 1..<2: (r, g, b) = (x, c, 0)
        case 2..<3: (r, g, b) = (0, c, x)
        case 3..<4: (r, g, b) = (0, x, c)
        case 4..<5: (r, g, b) = (x, 0, c)
        default: (r, g, b) = (c, 0, x)
        }
        self.init(red: r + m, green: g + m, blue: b + m)
    }
}

/// Stable colour-gradient artwork with a glyph — poster art for audio-only items
/// (no video frames) and for the demo library.
struct GradientArt: View {
    let key: String
    var glyph: String = "film"

    var body: some View {
        Palette.gradient(for: key)
            .overlay {
                Image(systemName: glyph).font(.title2).foregroundStyle(.white.opacity(0.65))
            }
    }
}

/// Full-bleed artwork shown behind the system player for an audio item (the player
/// is otherwise a black rectangle): the item's gradient, a large glyph and the title.
struct AudioStage: View {
    let key: String
    let title: String

    var body: some View {
        Palette.gradient(for: key)
            .overlay {
                VStack(spacing: 18) {
                    Image(systemName: "music.note").font(.system(size: 56)).foregroundStyle(.white.opacity(0.75))
                    Text(title).font(.title3.weight(.semibold)).foregroundStyle(.white.opacity(0.9))
                        .multilineTextAlignment(.center).lineLimit(3).padding(.horizontal, 24)
                }
            }
            .ignoresSafeArea()
    }
}

enum AudioBadgeStyle { case full, compact }

/// An "audio" badge on an audio item's thumbnail. The VoiceOver label and the
/// visible text are the same word ("音訊"); the download toggle keeps "只下載音訊".
struct AudioBadge: View {
    var style: AudioBadgeStyle = .compact

    var body: some View {
        content
            .foregroundStyle(.white)
            .padding(.horizontal, 6).padding(.vertical, 4)
            .background(.black.opacity(0.6), in: .capsule)
            // Lock the size so the badge never overruns a thumbnail at large text sizes.
            .dynamicTypeSize(...DynamicTypeSize.large)
            .accessibilityElement()
            .accessibilityLabel(Text("badge.audio"))
    }

    @ViewBuilder
    private var content: some View {
        switch style {
        case .full:
            HStack(spacing: 3) {
                Image(systemName: "music.note")
                Text("badge.audio")
            }
            .font(.caption2.bold())
        case .compact:
            Image(systemName: "music.note").font(.system(size: 10, weight: .bold))
        }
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
