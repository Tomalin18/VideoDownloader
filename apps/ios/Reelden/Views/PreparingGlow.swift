// "Preparing" glow: a loading ring that runs around a card or row (like a snake)
// while the host is still preparing a playable copy of a video (!isPlayable).
//
// Shared by the iPhone app and the Mac library window. The numbers here are the
// design spec (v1) and must not drift: period 2.4s, comet tail 30% of the
// perimeter, base-track alpha 0.16, head glow alpha 0.45 / radius 6, line widths
// 2pt (rows & posters) or 1.5pt (Mac table). See GlowMath for the pure maths
// (unit-tested) and GlowRing for the Canvas renderer.

import SwiftUI

/// How a ring is drawn right now.
enum GlowMode { case animated, resting, breathing }

/// Pure, cross-platform maths for the glow, kept free of SwiftUI so it can be
/// unit-tested directly (phase, window wrap, the visible-item cap and the
/// reduce-motion breathing curve).
enum GlowMath {
    /// One lap around the ring, in seconds (clockwise, linear, looping).
    static let period: Double = 2.4
    /// The comet tail length, as a fraction of the perimeter (≈108°).
    static let tail: Double = 0.30
    /// How many cards/rows may animate at once; the rest show a static ring.
    static let cap = 6
    /// Reduce-motion breathing period, in seconds.
    static let breathePeriod: Double = 3.0
    static let breatheLow: Double = 0.35
    static let breatheHigh: Double = 0.65

    /// A stable 32-bit hash of an id, matching the web's `hueOf` (a rolling
    /// `hash*31 + codePoint` kept unsigned 32-bit) so phases line up across
    /// platforms.
    static func stableHash(_ id: String) -> UInt32 {
        var hash: UInt32 = 0
        for scalar in id.unicodeScalars { hash = hash &* 31 &+ scalar.value }
        return hash
    }

    /// Per-item starting phase, in seconds within one lap: `hash mod 2.4s`
    /// (quantised to the millisecond). The web uses the same value as a negative
    /// `animation-delay`.
    static func phaseOffsetSeconds(_ id: String) -> Double {
        Double(stableHash(id) % UInt32(period * 1000)) / 1000.0
    }

    /// Head position as a fraction of the perimeter [0,1): `((t + offset)/2.4) mod 1`.
    static func trimStart(id: String, time: Double) -> Double {
        let f = (time + phaseOffsetSeconds(id)) / period
        return f - floor(f)
    }

    /// Splits a `[start, start+length]` window (clamped into [0,1)) into one or two
    /// non-wrapping ranges a path trim can draw directly.
    static func windows(start: Double, length: Double = tail) -> [(from: Double, to: Double)] {
        let s = start - floor(start)
        let end = s + length
        if end <= 1 { return [(s, end)] }
        return [(0, end - 1), (s, 1)]
    }

    /// The keys that animate right now: the `cap` visible preparing instances with
    /// the smallest layout order (top-to-bottom, left-to-right), the key as a stable
    /// tie-break. Everything else visible shows a static ring. The key is a
    /// per-instance token (not the video id), so the same video shown twice gets two
    /// independent slots.
    static func animated(visible: [(id: String, order: Int)], cap: Int = cap) -> Set<String> {
        let chosen = visible
            .sorted { ($0.order, $0.id) < ($1.order, $1.id) }
            .prefix(cap)
            .map(\.id)
        return Set(chosen)
    }

    /// Resolves the draw mode. Pause and the visible-item cap win first: paused or
    /// past-the-cap instances rest (static ring) even under Reduce Motion; only an
    /// eligible, unpaused instance breathes (Reduce Motion) or runs the comet.
    static func mode(isAnimated: Bool, paused: Bool, reduceMotion: Bool) -> GlowMode {
        if paused { return .resting }
        if !isAnimated { return .resting }
        return reduceMotion ? .breathing : .animated
    }

    /// Reduce-motion resting ring opacity: an ease-in-out breath between
    /// `breatheLow` and `breatheHigh` on a `breathePeriod` cycle (opacity only).
    static func breatheOpacity(time: Double) -> Double {
        let phase = (time.truncatingRemainder(dividingBy: breathePeriod)) / breathePeriod
        let wave = 0.5 - 0.5 * cos(2 * .pi * phase)   // 0→1→0, ease-in-out
        return breatheLow + (breatheHigh - breatheLow) * wave
    }
}

/// One shared clock/coordinator for every glow ring: it tracks which preparing
/// items are on screen, decides which `cap` of them animate, and pauses them all
/// in the background or in Low Power Mode. Injected via `\.glowClock`; a single
/// default instance means rings always share one clock even without explicit
/// injection. Main-thread only (SwiftUI).
@Observable
final class GlowClock {
    /// True while the scene is not active (background / inactive); set by the
    /// top-level view from `scenePhase`.
    var scenePaused = false
    /// True in Low Power Mode; self-observed.
    private(set) var lowPower = false
    /// Visible preparing instances (per-instance token → layout order), so the same
    /// video shown in two places holds two independent slots and one disappearing
    /// never frees the other's slot.
    private var visible: [String: Int] = [:]
    /// The currently animating tokens, recomputed only when `visible` changes.
    private(set) var animated: Set<String> = []

    /// All rings pause (show a static ring) in the background or Low Power Mode.
    var paused: Bool { scenePaused || lowPower }

    init() {
        lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
        NotificationCenter.default.addObserver(
            forName: .NSProcessInfoPowerStateDidChange, object: nil, queue: .main
        ) { [weak self] _ in
            self?.lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
        }
    }

    func show(_ token: String, order: Int) {
        guard visible[token] != order else { return }
        visible[token] = order
        recompute()
    }

    func hide(_ token: String) {
        guard visible[token] != nil else { return }
        visible[token] = nil
        recompute()
    }

    func isAnimated(_ token: String) -> Bool { animated.contains(token) }

    /// Test seam: whether a token is currently registered as visible.
    func isRegistered(_ token: String) -> Bool { visible[token] != nil }

    /// Test seam: simulate Low Power Mode (normally driven by the system).
    func setLowPowerForTesting(_ on: Bool) { lowPower = on }

    private func recompute() {
        animated = GlowMath.animated(visible: visible.map { ($0.key, $0.value) })
    }
}

private struct GlowClockKey: EnvironmentKey {
    static let defaultValue = GlowClock()
}

extension EnvironmentValues {
    var glowClock: GlowClock {
        get { self[GlowClockKey.self] }
        set { self[GlowClockKey.self] = newValue }
    }
}

/// The Canvas drawing, free of environment/timing so the live ring and the
/// deterministic snapshot harness share one code path.
struct GlowPainter {
    var cornerRadius: CGFloat
    var lineWidth: CGFloat = 2
    var glow: Bool = true
    var light = false

    // Light-mode values are defined per the spec but unused while the apps are
    // dark-only (so a future light theme already has the right colours).
    private var accent: Color {
        light ? Color(red: 199 / 255, green: 127 / 255, blue: 18 / 255) : Theme.accent
    }
    private var trackAlpha: Double { light ? 0.22 : 0.16 }
    private var showGlow: Bool { glow && !light }

    func draw(_ context: GraphicsContext, size: CGSize, mode: GlowMode, id: String, time: Double) {
        switch mode {
        case .animated: comet(context, size: size, id: id, time: time)
        case .resting: resting(context, size: size)
        case .breathing: breathing(context, size: size, time: time)
        }
    }

    private func path(_ size: CGSize) -> Path {
        let inset = lineWidth / 2
        let rect = CGRect(origin: .zero, size: size).insetBy(dx: inset, dy: inset)
        let radius = max(0, cornerRadius - inset)
        return Path(roundedRect: rect, cornerRadius: radius)
    }

    /// Animating comet: static base track, a tapered tail fading from transparent
    /// to the head, a round head cap and a head-only outer glow.
    private func comet(_ context: GraphicsContext, size: CGSize, id: String, time: Double) {
        let ring = path(size)
        context.stroke(ring, with: .color(accent.opacity(trackAlpha)),
                       style: StrokeStyle(lineWidth: lineWidth))

        // The tail is a smooth ramp of butt-capped segments (no beading); the head
        // gets a round cap, and only the head carries the outer glow.
        let start = GlowMath.trimStart(id: id, time: time)   // tail end
        let head = start + GlowMath.tail
        let segments = 40
        let butt = StrokeStyle(lineWidth: lineWidth)
        for i in 0..<segments {
            let lo = start + GlowMath.tail * Double(i) / Double(segments)
            let hi = start + GlowMath.tail * Double(i + 1) / Double(segments)
            // 0 at the tail → 1 at the head.
            let opacity = Double(i + 1) / Double(segments)
            strokeArc(context, ring, from: lo, to: hi,
                      with: .color(accent.opacity(opacity)), style: butt)
        }
        // Rounded head tip.
        strokeArc(context, ring, from: head - 0.004, to: head,
                  with: .color(accent), style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))

        if showGlow {
            context.drawLayer { layer in
                layer.addFilter(.blur(radius: 6))
                strokeArc(layer, ring, from: head - 0.02, to: head,
                          with: .color(accent.opacity(0.45)),
                          style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))
            }
        }
    }

    private func resting(_ context: GraphicsContext, size: CGSize) {
        context.stroke(path(size), with: .color(accent.opacity(0.5)),
                       style: StrokeStyle(lineWidth: lineWidth))
    }

    private func breathing(_ context: GraphicsContext, size: CGSize, time: Double) {
        context.stroke(path(size), with: .color(accent.opacity(GlowMath.breatheOpacity(time: time))),
                       style: StrokeStyle(lineWidth: lineWidth))
    }

    /// Strokes an absolute perimeter range `[from, to]` (with `to - from < 1`),
    /// splitting it when it wraps past the path's start so corners stay continuous.
    private func strokeArc(_ context: GraphicsContext, _ ring: Path,
                           from: Double, to: Double,
                           with shading: GraphicsContext.Shading, style: StrokeStyle) {
        let a = from - floor(from)
        let b = a + (to - from)
        if b <= 1 {
            context.stroke(ring.trimmedPath(from: a, to: b), with: shading, style: style)
        } else {
            context.stroke(ring.trimmedPath(from: a, to: 1), with: shading, style: style)
            context.stroke(ring.trimmedPath(from: 0, to: b - 1), with: shading, style: style)
        }
    }
}

/// The ring itself: a Canvas that strokes a rounded-rectangle path so the comet
/// moves along the real perimeter (corners included), driven by a `TimelineView`
/// only while it animates. Decorative, so it is hidden from VoiceOver.
struct GlowRing: View {
    /// Video id — used only for the starting phase.
    let id: String
    /// Per-instance registration token — decides whether this instance animates.
    let token: String
    let cornerRadius: CGFloat
    var lineWidth: CGFloat = 2
    /// The outer glow on the comet head (dropped on the Mac table and in light mode).
    var glow: Bool = true

    @Environment(\.glowClock) private var clock
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme

    private var mode: GlowMode {
        GlowMath.mode(isAnimated: clock.isAnimated(token), paused: clock.paused,
                      reduceMotion: reduceMotion)
    }

    private var painter: GlowPainter {
        GlowPainter(cornerRadius: cornerRadius, lineWidth: lineWidth, glow: glow, light: scheme == .light)
    }

    var body: some View {
        let mode = self.mode
        let painter = self.painter
        Group {
            if mode == .resting {
                Canvas { context, size in painter.draw(context, size: size, mode: mode, id: id, time: 0) }
            } else {
                TimelineView(.animation) { timeline in
                    Canvas { context, size in
                        painter.draw(context, size: size, mode: mode, id: id,
                                     time: timeline.date.timeIntervalSinceReferenceDate)
                    }
                }
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

extension View {
    /// Wraps a card or row in the preparing glow while `active`. Registers the item
    /// with the shared clock so only the first `cap` visible items animate; when not
    /// active it adds nothing and leaves layout unchanged (the ring is an inset
    /// overlay, so it never resizes the content).
    func preparingGlow(active: Bool, cornerRadius: CGFloat, id: String, order: Int,
                       lineWidth: CGFloat = 2, glow: Bool = true) -> some View {
        modifier(PreparingGlowModifier(active: active, cornerRadius: cornerRadius, id: id,
                                       order: order, lineWidth: lineWidth, glow: glow))
    }

    /// While preparing, collapses a card/row into one VoiceOver element labelled
    /// "{title}，準備中" (the ring is decorative and hidden), so the state is spoken
    /// even when another branch would otherwise take the subtitle. Other states are
    /// left untouched.
    @ViewBuilder
    func preparingLabel(_ active: Bool, title: String) -> some View {
        if active {
            accessibilityElement(children: .combine)
                .accessibilityLabel(Text(verbatim: "\(title)，") + Text("library.preparing"))
        } else {
            self
        }
    }
}

private struct PreparingGlowModifier: ViewModifier {
    let active: Bool
    let cornerRadius: CGFloat
    let id: String
    let order: Int
    let lineWidth: CGFloat
    let glow: Bool

    @Environment(\.glowClock) private var clock
    /// A token unique to this on-screen instance; the same video shown twice gets
    /// two tokens, so one disappearing never frees the other's animation slot.
    @State private var token = UUID().uuidString

    func body(content: Content) -> some View {
        content
            .overlay {
                if active {
                    GlowRing(id: id, token: token, cornerRadius: cornerRadius,
                             lineWidth: lineWidth, glow: glow)
                }
            }
            .onAppear { if active { clock.show(token, order: order) } }
            .onDisappear { clock.hide(token) }
            .onChange(of: active) { _, isActive in
                if isActive { clock.show(token, order: order) } else { clock.hide(token) }
            }
            .onChange(of: order) { _, newOrder in
                if active { clock.show(token, order: newOrder) }
            }
    }
}
