// Playback: one AVPlayerViewController for the whole app.
//
// System controls give picture in picture, AirPlay, lock screen and
// background audio. On top: resume where you left off, progress saved to the
// computer (shared by all devices), the next episode of the folder, and the
// 720p copy on cellular data.

import AVKit
import Network
import Observation
import SwiftUI

@Observable
final class Player: NSObject, AVPlayerViewControllerDelegate, PlaybackMenuSource {
    private(set) var video: Video?
    /// Next episode, offered when the current one ends.
    private(set) var upNext: Video?
    private(set) var countdown = 0
    private(set) var failed = false
    /// End time of the skippable segment the viewer is currently inside, when
    /// auto-skip is off; nil otherwise. Drives the manual "skip" button.
    private(set) var skipTarget: Double?

    let controller = PlayerController()
    private var pictureInPicture = false
    let player = AVPlayer()
    private(set) var quality: Quality = .original
    private weak var model: AppModel?
    private(set) var api: API?
    private var timeObserver: Any?
    private var endObserver: NSObjectProtocol?
    private var statusObserver: NSKeyValueObservation?
    private var countdownTask: Task<Void, Never>?
    private var lastSaved: Double = 0

    private var overlay: UIView?
    private var skipButton: UIView?
    private var chapters: [Chapter] = []
    private var skipObserver: Any?
    /// Auto-skip skippable segments during playback (Settings; default off).
    static let autoSkipKey = "autoSkipSegments"
    /// Artwork shown behind the controls for an audio item (the player is otherwise black).
    private var audioArtwork: UIHostingController<AudioStage>?
    private let network = NWPathMonitor()
    private var cellular = false

    /// Use the 720p copy on cellular data (Settings).
    static let compactKey = "compactOnCellular"
    /// Use the 720p copy on a slow connection, e.g. a relayed one (Settings).
    static let autoCompactKey = "autoCompactOnSlow"

    override init() {
        super.init()
        controller.player = player
        controller.speeds = []
        controller.delegate = self
        controller.allowsPictureInPicturePlayback = true
        controller.canStartPictureInPictureAutomaticallyFromInline = true
        controller.updatesNowPlayingInfoCenter = true
        controller.disappeared = { [weak self] in
            guard let self, !self.pictureInPicture else { return }
            MainActor.assumeIsolated { self.closed() }
        }
        network.pathUpdateHandler = { [weak self] path in self?.cellular = path.isExpensive }
        network.start(queue: .global(qos: .utility))
        UserDefaults.standard.register(defaults: [Self.compactKey: true, Self.autoCompactKey: true])
        // Play audio in the background and over the silent switch (UIBackgroundModes
        // includes audio); needed for audio-only items to keep playing on the lock screen.
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .moviePlayback)
    }

    func attach(_ model: AppModel) { self.model = model }

    @MainActor
    func play(_ video: Video) {
        guard let api = model?.api else { return }
        saveNow()
        self.api = api
        // Back online (or just launched): drain any progress saved while offline.
        Task { await api.flushProgress() }
        self.video = video
        upNext = nil
        countdown = 0
        failed = false
        countdownTask?.cancel()

        // Connection-aware compact decision (#48): compact on cellular and,
        // optionally, on any slow connection.
        let compact = PlaybackPolicy.shouldUseCompact(
            cellular: cellular,
            compactOnCellular: UserDefaults.standard.bool(forKey: Self.compactKey),
            connectionSlow: model?.connectionKind.isSlow ?? false,
            autoOnSlow: UserDefaults.standard.bool(forKey: Self.autoCompactKey))
        quality = compact && video.variants.contains("compact") ? .compact : .original
        let streamed = api.asset(video, quality: quality)
        #if OFFLINE_DOWNLOADS
        // Play the downloaded copy when present (works with no network); otherwise stream.
        let asset = Player.playbackAsset(localFile: model?.offlineFileURL(for: video), streamed: streamed)
        #else
        let asset = streamed
        #endif
        let item = makeItem(video, asset: asset)
        player.replaceCurrentItem(with: item)
        observe(item)
        chapters = []
        loadChapters(for: video, into: item)
        // Audio has no picture and no PiP; show artwork behind the controls instead.
        controller.allowsPictureInPicturePlayback = !video.isAudio
        setAudioArtwork(video)
        try? AVAudioSession.sharedInstance().setActive(true)
        #if OFFLINE_DOWNLOADS
        // Offline sessions have no host to fetch `watched` from, so fall back to the
        // locally-recorded position when the server has none.
        let resumeAt = video.resume ?? model?.offlineResume(for: video)
        #else
        let resumeAt = video.resume
        #endif
        if let resumeAt {
            player.seek(to: CMTime(seconds: resumeAt, preferredTimescale: 600))
        }
        lastSaved = resumeAt ?? 0
        PlaybackSpeed.restore(on: player)
        player.play()
        present()
        showOverlay(false)
    }

    /// Shows the gradient + glyph + title behind the controls for an audio item,
    /// in the player's content overlay (below the controls); removes it for video.
    @MainActor
    private func setAudioArtwork(_ video: Video) {
        audioArtwork?.view.removeFromSuperview()
        audioArtwork = nil
        guard video.isAudio, let overlay = controller.contentOverlayView else { return }
        let host = UIHostingController(rootView: AudioStage(key: video.artKey, title: video.title))
        host.view.backgroundColor = .clear
        host.view.translatesAutoresizingMaskIntoConstraints = false
        overlay.addSubview(host.view)
        NSLayoutConstraint.activate([
            host.view.leadingAnchor.constraint(equalTo: overlay.leadingAnchor),
            host.view.trailingAnchor.constraint(equalTo: overlay.trailingAnchor),
            host.view.topAnchor.constraint(equalTo: overlay.topAnchor),
            host.view.bottomAnchor.constraint(equalTo: overlay.bottomAnchor),
        ])
        audioArtwork = host
    }

    /// Full screen with the system controls (close button, swipe down, PiP, AirPlay).
    @MainActor
    private func present() {
        guard controller.presentingViewController == nil, let top = Self.topController() else { return }
        controller.modalPresentationStyle = .fullScreen
        if overlay == nil { addOverlay() }
        if skipButton == nil { addSkipButton() }
        if controller.optionsButton == nil { addOptionsButton() }
        controller.showOptions(true)
        top.present(controller, animated: true)
    }

    /// Adds the manual skip prompt, pinned above the control bar. It shows itself
    /// only while inside a skippable segment (it observes `player.skipTarget`).
    @MainActor
    private func addSkipButton() {
        let host = UIHostingController(rootView: SkipButton(player: self))
        host.view.backgroundColor = .clear
        host.sizingOptions = .intrinsicContentSize
        host.view.translatesAutoresizingMaskIntoConstraints = false
        controller.addChild(host)
        controller.view.addSubview(host.view)
        host.didMove(toParent: controller)
        NSLayoutConstraint.activate([
            host.view.trailingAnchor.constraint(equalTo: controller.view.safeAreaLayoutGuide.trailingAnchor, constant: -72),
            host.view.bottomAnchor.constraint(equalTo: controller.view.safeAreaLayoutGuide.bottomAnchor, constant: -94),
        ])
        skipButton = host.view
    }

    /// Leave the top toolbar and the bottom timeline to AVKit.
    @MainActor
    private func addOptionsButton() {
        let host = UIHostingController(rootView: PlaybackMenu(source: self) { [weak controller] expanded in
            controller?.menuExpanded = expanded
        })
        host.view.backgroundColor = .clear
        host.sizingOptions = .intrinsicContentSize
        host.view.translatesAutoresizingMaskIntoConstraints = false
        controller.addChild(host)
        controller.view.addSubview(host.view)
        host.didMove(toParent: controller)
        NSLayoutConstraint.activate([
            host.view.trailingAnchor.constraint(equalTo: controller.view.safeAreaLayoutGuide.trailingAnchor, constant: -16),
            host.view.bottomAnchor.constraint(equalTo: controller.view.safeAreaLayoutGuide.bottomAnchor, constant: -94),
        ])
        controller.installOptions(host.view)
    }

    @MainActor
    private func closed() {
        saveNow()
        player.pause()
        countdownTask?.cancel()
        upNext = nil
        skipTarget = nil
        showOverlay(false)
        Task { await model?.refresh() }
    }

    private static func topController() -> UIViewController? {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first { $0.activationState == .foregroundActive }
            ?? UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        var top = scene?.keyWindow?.rootViewController
        while let presented = top?.presentedViewController { top = presented }
        return top
    }

    /// "Next episode" card over the player; hidden (and not catching touches) otherwise.
    @MainActor
    private func addOverlay() {
        let host = UIHostingController(rootView: UpNextCard(player: self))
        host.view.backgroundColor = .clear
        host.sizingOptions = .intrinsicContentSize
        host.view.translatesAutoresizingMaskIntoConstraints = false
        controller.addChild(host)
        controller.view.addSubview(host.view)
        host.didMove(toParent: controller)
        NSLayoutConstraint.activate([
            host.view.trailingAnchor.constraint(equalTo: controller.view.safeAreaLayoutGuide.trailingAnchor, constant: -72),
            host.view.leadingAnchor.constraint(greaterThanOrEqualTo: controller.view.safeAreaLayoutGuide.leadingAnchor, constant: 12),
            host.view.bottomAnchor.constraint(equalTo: controller.view.safeAreaLayoutGuide.bottomAnchor, constant: -72),
            host.view.widthAnchor.constraint(lessThanOrEqualToConstant: 340),
        ])
        overlay = host.view
        showOverlay(false)
    }

    private func showOverlay(_ visible: Bool) {
        overlay?.isHidden = !visible
        if visible, let overlay { overlay.superview?.bringSubviewToFront(overlay) }
    }

    private func makeItem(_ video: Video, asset: AVAsset) -> AVPlayerItem {
        let item = AVPlayerItem(asset: asset)
        let title = AVMutableMetadataItem()
        title.identifier = .commonIdentifierTitle
        title.value = video.title as NSString
        let album = AVMutableMetadataItem()
        album.identifier = .commonIdentifierAlbumName
        album.value = video.folder.leaf as NSString
        item.externalMetadata = [title, album]
        return item
    }

    @MainActor
    func changeQuality(_ choice: Quality) {
        guard let video, let api, quality != choice else { return }
        cancelNext()
        failed = false
        showOverlay(false)
        quality = choice
        let item = makeItem(video, asset: api.asset(video, quality: choice))
        player.switchQuality(to: item)
        observe(item)
        loadChapters(for: video, into: item)
    }

    @MainActor
    func reload(_ video: Video, at seconds: Double) {
        guard let api else { return }
        cancelNext()
        failed = false
        showOverlay(false)
        self.video = video
        if !video.variants.contains("compact") { quality = .original }
        let item = makeItem(video, asset: api.asset(video, quality: quality))
        player.switchQuality(to: item, at: CMTime(seconds: seconds, preferredTimescale: 600))
        lastSaved = seconds
        observe(item)
        chapters = []
        skipTarget = nil
        loadChapters(for: video, into: item)
    }

    @MainActor
    func playNext() {
        guard let next = upNext else { return }
        play(next)
    }

    @MainActor
    func cancelNext() {
        countdownTask?.cancel()
        upNext = nil
        showOverlay(failed)
    }

    // MARK: Progress

    private func observe(_ item: AVPlayerItem) {
        if let timeObserver { player.removeTimeObserver(timeObserver) }
        timeObserver = player.addPeriodicTimeObserver(forInterval: CMTime(seconds: 5, preferredTimescale: 1), queue: .main) { [weak self] time in
            MainActor.assumeIsolated {
                guard let self, abs(time.seconds - self.lastSaved) >= 10 else { return }
                self.saveNow()
            }
        }
        if let endObserver { NotificationCenter.default.removeObserver(endObserver) }
        endObserver = NotificationCenter.default.addObserver(forName: AVPlayerItem.didPlayToEndTimeNotification, object: item, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.finished() }
        }
        statusObserver = item.observe(\.status, options: [.initial, .new]) { [weak self] item, _ in
            if item.status == .failed {
                DispatchQueue.main.async {
                    guard self?.player.currentItem === item else { return }
                    self?.failed = true
                    self?.showOverlay(true)
                }
            }
        }
    }

    // MARK: Chapters

    /// Loads the video's chapters and starts the skip observer. Failures are
    /// ignored (no skip prompt shown). Skippable segments drive both the optional
    /// auto-skip and the manual "skip" button; their titles are never shown.
    @MainActor
    private func loadChapters(for video: Video, into item: AVPlayerItem) {
        guard let api = model?.api else { return }
        Task { @MainActor in
            let loaded = (try? await api.chapters(video)) ?? []
            // Still the same item? (The viewer may have moved on already.)
            guard player.currentItem === item else { return }
            chapters = loaded
            observeSkips()
        }
    }

    /// Watches playback: with auto-skip on, jumps past a skippable segment; with it
    /// off, publishes `skipTarget` so the manual skip button can appear and hide.
    @MainActor
    private func observeSkips() {
        if let skipObserver { player.removeTimeObserver(skipObserver) }
        skipObserver = nil
        skipTarget = nil
        guard chapters.contains(where: { $0.isSkippable }) else { return }
        skipObserver = player.addPeriodicTimeObserver(forInterval: CMTime(seconds: 1, preferredTimescale: 2), queue: .main) { [weak self] time in
            guard let self else { return }
            let target = autoSkipTarget(self.chapters, at: time.seconds)
            if UserDefaults.standard.bool(forKey: Self.autoSkipKey) {
                if let target { self.player.seek(to: CMTime(seconds: target, preferredTimescale: 600)) }
                self.skipTarget = nil
            } else {
                self.skipTarget = target
            }
        }
    }

    /// Skips the current skippable segment (manual "skip" button).
    @MainActor
    func skipCurrentSegment() {
        guard let target = skipTarget else { return }
        player.seek(to: CMTime(seconds: target, preferredTimescale: 600))
        skipTarget = nil
    }

    @MainActor
    private func saveNow() {
        guard let api, let video, let item = player.currentItem else { return }
        let seconds = item.currentTime().seconds
        let duration = item.duration.seconds
        guard seconds.isFinite, seconds > 0, duration.isFinite, duration > 0 else { return }
        lastSaved = seconds
        Task { await api.saveProgress(video, seconds: seconds, duration: duration) }
        #if OFFLINE_DOWNLOADS
        // Also record locally so an offline session's position survives with no
        // network (the saveProgress POST above silently fails offline).
        model?.recordOfflineProgress(video, seconds: seconds, duration: duration)
        #endif
    }

    @MainActor
    private func finished() {
        saveNow()
        guard let video, let next = model?.next(after: video), next.isPlayable else { return }
        upNext = next
        countdown = 8
        showOverlay(true)
        countdownTask = Task { @MainActor in
            while countdown > 0 {
                try? await Task.sleep(for: .seconds(1))
                if Task.isCancelled { return }
                countdown -= 1
            }
            playNext()
        }
    }

    // MARK: Picture in picture

    /// Back from picture in picture: show the player again.
    func playerViewController(_ controller: AVPlayerViewController,
                              restoreUserInterfaceForPictureInPictureStopWithCompletionHandler completion: @escaping (Bool) -> Void) {
        MainActor.assumeIsolated {
            if controller.presentingViewController == nil, let top = Self.topController() {
                top.present(controller, animated: true) { completion(true) }
            } else {
                completion(true)
            }
        }
    }

    func playerViewControllerWillStartPictureInPicture(_ controller: AVPlayerViewController) {
        pictureInPicture = true
    }

    func playerViewControllerDidStopPictureInPicture(_ controller: AVPlayerViewController) {
        pictureInPicture = false
        // Closed from the corner window (not restored to full screen): stop like the close button.
        if controller.presentingViewController == nil {
            MainActor.assumeIsolated { self.closed() }
        }
    }
}

@MainActor
private final class OptionsTapDelegate: NSObject, UIGestureRecognizerDelegate {
    weak var button: UIView?

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        var view = touch.view
        while let current = view {
            if current === button || current is UIControl { return false }
            view = current.superview
        }
        return true
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer,
                           shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer) -> Bool {
        true
    }
}

/// Tells the player when it was closed (close button or swipe down).
final class PlayerController: AVPlayerViewController {
    var disappeared: (() -> Void)?
    private(set) weak var optionsButton: UIView?
    var menuExpanded = false {
        didSet { showOptions(true) }
    }
    private var hideOptions: Task<Void, Never>?
    private let optionsTapDelegate = OptionsTapDelegate()

    func installOptions(_ button: UIView) {
        optionsButton = button
        optionsTapDelegate.button = button
        let tap = UITapGestureRecognizer(target: self, action: #selector(toggleOptions))
        tap.cancelsTouchesInView = false
        tap.delegate = optionsTapDelegate
        view.addGestureRecognizer(tap)
    }

    // AVKit's transport-bar visibility callback is tvOS-only. Follow taps
    // without claiming AVKit's gestures, and expire the button independently.
    @objc private func toggleOptions() {
        if !menuExpanded && !UIAccessibility.isVoiceOverRunning { showOptions(optionsButton?.isHidden == true) }
    }

    func showOptions(_ visible: Bool) {
        hideOptions?.cancel()
        optionsButton?.isHidden = !visible
        guard visible, !menuExpanded, !UIAccessibility.isVoiceOverRunning else { return }
        hideOptions = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(3)) } catch { return }
            self?.optionsButton?.isHidden = true
        }
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        showOptions(false)
        if isBeingDismissed || presentingViewController == nil { disappeared?() }
    }
}

#if OFFLINE_DOWNLOADS
extension Player {
    /// The asset to play: a downloaded local file when present, otherwise the
    /// streamed asset. Pure, so the "prefer local when offline" choice is
    /// unit-testable without a live player or network.
    static func playbackAsset(localFile: URL?, streamed: @autoclosure () -> AVURLAsset) -> AVURLAsset {
        if let localFile { return AVURLAsset(url: localFile) }
        return streamed()
    }
}
#endif

/// "Next episode" countdown and playback errors, over the system controls.
struct UpNextCard: View {
    let player: Player

    var body: some View {
        VStack(alignment: .trailing, spacing: 10) {
            if let next = player.upNext {
                Text("player.next_in \(player.countdown)").font(.caption).foregroundStyle(.white.opacity(0.8))
                Text(next.title).font(.headline).lineLimit(2).multilineTextAlignment(.trailing)
                HStack {
                    Button("player.cancel_next") { player.cancelNext() }.buttonStyle(.bordered)
                    Button("player.next") { player.playNext() }.buttonStyle(.borderedProminent)
                }
            } else if player.failed {
                Text("player.failed").font(.subheadline)
            }
        }
        .padding(16)
        .background(.ultraThinMaterial, in: .rect(cornerRadius: 16))
        .environment(\.colorScheme, .dark)
        .tint(Theme.accent)
    }
}
