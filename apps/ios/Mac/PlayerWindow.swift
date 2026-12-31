// A player window per video: system controls (picture in picture, full screen, AirPlay),
// resume where you left off, progress saved to the computer, next episode.

import AVKit
import Observation
import SwiftUI

struct PlayerWindow: View {
    @Environment(AppModel.self) private var model
    let videoID: String?
    @State private var playback = Playback()

    var body: some View {
        ZStack(alignment: .bottomTrailing) {
            Color.black
            PlayerSurface(playback: playback,
                          audio: playback.video?.isAudio ?? false,
                          artKey: playback.video?.artKey ?? "",
                          title: playback.video?.title ?? "")
            if let next = playback.upNext {
                UpNext(model: model, video: next, countdown: playback.countdown,
                       play: { playback.play(next, model: model) },
                       cancel: { playback.cancelNext() })
                    .padding(28)
                    .padding(.trailing, 44)
            }
            if playback.failed {
                ContentUnavailableView("player.failed", systemImage: "exclamationmark.triangle")
            }
        }
        .ignoresSafeArea()
        .frame(minWidth: 480, minHeight: 270)
        .navigationTitle(playback.video?.title ?? "")
        .task(id: videoID) {
            guard let videoID, let video = model.videos.first(where: { $0.id == videoID }) else { return }
            playback.play(video, model: model)
        }
        .onDisappear { playback.stop() }
    }
}

@MainActor
@Observable
final class Playback: PlaybackMenuSource {
    let player = AVPlayer()
    private(set) var video: Video?
    private(set) var upNext: Video?
    private(set) var countdown = 0
    private(set) var failed = false
    private weak var model: AppModel?
    private(set) var api: API?
    private(set) var quality: Quality = .original
    private var timeObserver: Any?
    private var endObserver: NSObjectProtocol?
    private var statusObserver: NSKeyValueObservation?
    private var countdownTask: Task<Void, Never>?
    private var lastSaved: Double = 0

    func play(_ video: Video, model: AppModel) {
        guard let api = model.api else { return }
        save()
        self.model = model
        self.api = api
        self.video = video
        upNext = nil
        failed = false
        countdownTask?.cancel()
        quality = .original
        let item = AVPlayerItem(asset: api.asset(video, quality: quality))
        player.replaceCurrentItem(with: item)
        observe(item)
        if let resume = video.resume {
            player.seek(to: CMTime(seconds: resume, preferredTimescale: 600))
        }
        lastSaved = video.resume ?? 0
        PlaybackSpeed.restore(on: player)
        player.play()
    }

    func changeQuality(_ choice: Quality) {
        guard let video, let api, quality != choice else { return }
        cancelNext()
        failed = false
        quality = choice
        let item = AVPlayerItem(asset: api.asset(video, quality: choice))
        player.switchQuality(to: item)
        observe(item)
    }

    func stop() {
        save()
        player.pause()
        countdownTask?.cancel()
        clearObservers()
        player.replaceCurrentItem(with: nil)
        Task { await model?.refresh() }
    }

    func cancelNext() {
        countdownTask?.cancel()
        upNext = nil
    }

    private func observe(_ item: AVPlayerItem) {
        clearObservers()
        timeObserver = player.addPeriodicTimeObserver(forInterval: CMTime(seconds: 1, preferredTimescale: 1), queue: .main) { [weak self] time in
            MainActor.assumeIsolated {
                guard let self, abs(time.seconds - self.lastSaved) >= 10 else { return }
                self.save()
            }
        }
        endObserver = NotificationCenter.default.addObserver(forName: AVPlayerItem.didPlayToEndTimeNotification, object: item,
                                                             queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.ended() }
        }
        statusObserver = item.observe(\.status, options: [.initial, .new]) { [weak self] item, _ in
            let failed = item.status == .failed
            Task { @MainActor in
                guard self?.player.currentItem === item else { return }
                self?.failed = failed
            }
        }
    }

    private func clearObservers() {
        if let timeObserver { player.removeTimeObserver(timeObserver) }
        if let endObserver { NotificationCenter.default.removeObserver(endObserver) }
        timeObserver = nil
        endObserver = nil
        statusObserver = nil
    }

    /// Saves where playback is, shared with every device.
    private func save() {
        guard let video, let api, let item = player.currentItem else { return }
        let seconds = player.currentTime().seconds
        let duration = item.duration.seconds
        guard seconds.isFinite, duration.isFinite, duration > 0 else { return }
        lastSaved = seconds
        Task { await api.saveProgress(video, seconds: seconds, duration: duration) }
    }

    /// At the end: offer the next episode of the folder, playing it after a short countdown.
    private func ended() {
        save()
        guard let video, let next = model?.next(after: video), next.isPlayable else { return }
        upNext = next
        countdown = 8
        countdownTask = Task { [weak self] in
            while let self, self.countdown > 0 {
                try? await Task.sleep(for: .seconds(1))
                if Task.isCancelled { return }
                self.countdown -= 1
            }
            guard let self, let model = self.model, !Task.isCancelled else { return }
            self.play(next, model: model)
        }
    }
}

/// The system player view: floating controls, full screen and picture in picture.
/// For an audio item it shows artwork (gradient + glyph + title) behind the controls
/// and turns off picture in picture (there is no picture).
struct PlayerSurface: NSViewRepresentable {
    let playback: Playback
    var audio = false
    var artKey = ""
    var title = ""

    func makeNSView(context: Context) -> AVPlayerView {
        let view = AVPlayerView()
        view.player = playback.player
        view.controlsStyle = .floating
        view.speeds = []
        view.showsFullScreenToggleButton = true
        view.showsSharingServiceButton = false
        context.coordinator.installMenu(for: playback, in: view)
        return view
    }

    func updateNSView(_ view: AVPlayerView, context: Context) {
        if view.player !== playback.player { view.player = playback.player }
        view.allowsPictureInPicturePlayback = !audio
        context.coordinator.update(audio: audio, key: artKey, title: title, in: view)
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    @MainActor
    final class Coordinator: NSObject {
        private weak var options: NSView?
        private weak var tracks: NSView?
        private var menuExpanded = false
        private var hideTask: Task<Void, Never>?

        // AVKit can move its view into a separate fullscreen window. Keep
        // the menu attached to the player, not the original window.
        func installMenu(for playback: Playback, in view: AVPlayerView) {
            let expanded: (Bool) -> Void = { [weak self] open in
                self?.menuExpanded = open
                self?.reveal()
            }
            let button = NSHostingView(rootView: PlaybackMenu(source: playback, onExpansion: expanded))
            let audio = NSHostingView(rootView: AudioTrackMenu(player: playback.player, onExpansion: expanded))
            let safe = view.safeAreaLayoutGuide
            for control: NSView in [button, audio] {
                control.translatesAutoresizingMaskIntoConstraints = false
                view.addSubview(control, positioned: .above, relativeTo: nil)
                control.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -16).isActive = true
            }
            NSLayoutConstraint.activate([
                button.bottomAnchor.constraint(equalTo: safe.bottomAnchor, constant: -90),
                audio.topAnchor.constraint(equalTo: safe.topAnchor, constant: 16),
            ])
            options = button
            tracks = audio
            view.addTrackingArea(NSTrackingArea(rect: .zero,
                options: [.activeInKeyWindow, .inVisibleRect, .mouseMoved, .mouseEnteredAndExited],
                owner: self, userInfo: nil))
            reveal()
        }

        @objc func mouseEntered(with event: NSEvent) { reveal() }
        @objc func mouseMoved(with event: NSEvent) { reveal() }
        @objc func mouseExited(with event: NSEvent) { reveal() }

        private func reveal() {
            hideTask?.cancel()
            options?.isHidden = false
            tracks?.isHidden = false
            guard !menuExpanded, !NSWorkspace.shared.isVoiceOverEnabled else { return }
            hideTask = Task { [weak self] in
                do { try await Task.sleep(for: .seconds(3)) } catch { return }
                self?.options?.isHidden = true
                self?.tracks?.isHidden = true
            }
        }

        private var artwork: NSHostingController<AudioStage>?
        private var shown: String?

        func update(audio: Bool, key: String, title: String, in view: AVPlayerView) {
            let token = audio ? "\(key)\u{1}\(title)" : nil
            guard token != shown else { return }
            shown = token
            artwork?.view.removeFromSuperview()
            artwork = nil
            guard audio, let overlay = view.contentOverlayView else { return }
            let host = NSHostingController(rootView: AudioStage(key: key, title: title))
            host.view.translatesAutoresizingMaskIntoConstraints = false
            overlay.addSubview(host.view)
            NSLayoutConstraint.activate([
                host.view.leadingAnchor.constraint(equalTo: overlay.leadingAnchor),
                host.view.trailingAnchor.constraint(equalTo: overlay.trailingAnchor),
                host.view.topAnchor.constraint(equalTo: overlay.topAnchor),
                host.view.bottomAnchor.constraint(equalTo: overlay.bottomAnchor),
            ])
            artwork = host
        }
    }
}

struct UpNext: View {
    let model: AppModel
    let video: Video
    let countdown: Int
    let play: () -> Void
    let cancel: () -> Void

    var body: some View {
        HStack(spacing: 14) {
            Thumbnail(model: model, video: video).frame(width: 128).clipShape(.rect(cornerRadius: 6))
            VStack(alignment: .leading, spacing: 6) {
                Text("player.next_in \(countdown)").font(.caption).foregroundStyle(Theme.secondary)
                Text(video.title).font(.headline).lineLimit(2)
                HStack {
                    Button("player.next", action: play).buttonStyle(.borderedProminent)
                    Button("player.cancel_next", action: cancel)
                }
            }
        }
        .padding(14)
        .frame(maxWidth: 420)
        .background(.regularMaterial, in: .rect(cornerRadius: 14))
    }
}
