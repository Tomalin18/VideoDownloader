// Home: continue watching, downloads in progress, recently added.
//
// The host name is a large tappable title (the `hostHeader`): with more than one
// host it is a menu listing the paired hosts (a checkmark on the current one)
// and a "manage hosts…" item that jumps to Settings. (Native large navigation
// titles can't carry a menu, so the switcher lives in the scroll content; the
// nav bar keeps an inline title with the same menu for when it scrolls off.)
// Switching clears the old host's content immediately and shows a skeleton under
// the new title while the new host loads, so an old library can never appear
// under a new name.

import SwiftUI

struct HomeView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// True while the large `hostHeader` is still on screen. While it is, the
    /// inline title is hidden from VoiceOver so the host name isn't announced
    /// twice; once the header scrolls off, the inline title takes over.
    @Environment(TransferCenter.self) private var center
    @State private var headerVisible = true

    private var isLoading: Bool { model.connection == .connecting }

    var body: some View {
        GeometryReader { outer in
            // The global Y of the nav bar's bottom edge (the safe-area top), derived
            // in the same .global space the hero is measured in below — so we never
            // compare an absolute Y against a bare inset length. Works whether the
            // reader spans the full screen (minY 0, inset = bar height) or sits
            // inside the safe area (minY = bar height, inset 0): the sum is the same.
            let navBottom = outer.frame(in: .global).minY + outer.safeAreaInsets.top
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    hostHeader
                        .background(GeometryReader { geo in
                            Color.clear.preference(key: HeaderVisibleKey.self,
                                                   value: geo.frame(in: .global).maxY > navBottom + 4)
                        })
                    Group {
                        if isLoading {
                            HomeSkeleton().transition(.opacity)
                        } else {
                            content.transition(.opacity)
                        }
                    }
                    .animation(reduceMotion ? nil : .easeInOut(duration: 0.2), value: isLoading)
                }
                .padding(.vertical)
            }
        }
        .onPreferenceChange(HeaderVisibleKey.self) { headerVisible = $0 }
        .background(Theme.background)
        // Native large titles aren't tappable, so the big `hostHeader` in the
        // scroll content is the host switcher. The nav bar carries an inline title
        // with the same menu and chevron, so the switcher is still reachable once
        // the header scrolls off — but it's hidden from VoiceOver while the header
        // is on screen, so the name isn't read twice.
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) { AddMenu() }
            if let host = model.hosts.current {
                ToolbarItem(placement: .principal) { inlineTitle(host) }
            }
        }
        .refreshable { await model.refresh() }
    }

    /// The nav-bar title: a compact menu (name + chevron) when there's a real
    /// choice, a plain title for a single host. Hidden from VoiceOver while the
    /// large header is still visible so only the header is announced.
    @ViewBuilder
    private func inlineTitle(_ host: Host) -> some View {
        if model.hosts.hosts.count > 1 {
            Menu { hostMenu } label: {
                HStack(spacing: 4) {
                    Text(host.name).lineLimit(1).truncationMode(.tail)
                    Image(systemName: "chevron.down").font(.caption2.weight(.bold)).accessibilityHidden(true)
                }
                .font(.headline)
            }
            .tint(.primary)
            .accessibilityLabel(Text(String(format: NSLocalizedString("home.host.current", comment: ""), host.name)))
            .accessibilityHint(Text("home.host.switch_hint"))
            .accessibilityHidden(headerVisible)
        } else {
            Text(host.name).font(.headline).lineLimit(1).truncationMode(.tail)
                .accessibilityHidden(headerVisible)
        }
    }

    // MARK: Host switcher (large title)

    /// The host name as a large title. With more than one host it is a tappable
    /// menu with a chevron; with a single host it is a plain title (nothing to
    /// switch to). Shown above the content so it stays put while a switch loads.
    @ViewBuilder
    private var hostHeader: some View {
        if let host = model.hosts.current {
            if model.hosts.hosts.count > 1 {
                Menu { hostMenu } label: { hostTitle(host, chevron: true) }
                    .tint(.primary)
                    .accessibilityLabel(Text(String(format: NSLocalizedString("home.host.current", comment: ""), host.name)))
                    .accessibilityHint(Text("home.host.switch_hint"))
            } else {
                hostTitle(host, chevron: false)
                    .accessibilityLabel(Text(host.name))
            }
        }
    }

    private func hostTitle(_ host: Host, chevron: Bool) -> some View {
        // The name wraps and grows vertically rather than truncating, so a long
        // host name stays fully readable at every Dynamic Type size.
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(host.name)
                .font(.largeTitle.bold())
                .foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
            if chevron {
                Image(systemName: "chevron.down")
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(Theme.secondary)
                    .accessibilityHidden(true)
            }
        }
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .padding(.horizontal)
        .padding(.bottom, 6)
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private var content: some View {
        VStack(alignment: .leading, spacing: 26) {
            let active = model.downloading.filter(\.isActive).count + center.active.count + (center.importing ? 1 : 0)
            let failed = model.downloading.filter { !$0.isActive }.count + center.failed.count
            let resume = model.continueWatching
            if model.videos.isEmpty && active + failed == 0 { empty }
            if !resume.isEmpty {
                Text("home.continue").font(.title3.bold()).padding(.horizontal).padding(.bottom, -16)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(spacing: 12) {
                        ForEach(resume) { video in
                            PlayButton(video: video) { ResumeCover(video: video) }
                                .containerRelativeFrame(.horizontal)
                        }
                    }.scrollTargetLayout()
                }
                .contentMargins(.horizontal, 16, for: .scrollContent)
                .scrollTargetBehavior(.viewAligned)
            }
            if active + failed > 0 {
                Button {
                    center.showAll()
                    model.tab = 2
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: failed > 0 ? "exclamationmark.circle" : "arrow.down.circle")
                            .foregroundStyle(failed > 0 ? Theme.danger : Theme.accent)
                        Text(activity(active, failed)).font(.subheadline.weight(.medium))
                        Spacer()
                        Image(systemName: "chevron.right").font(.caption).foregroundStyle(Theme.secondary)
                    }
                    .padding().background(Theme.surface, in: .rect(cornerRadius: 16))
                }.buttonStyle(.plain).padding(.horizontal)
            }
            if !model.recent.isEmpty {
                VStack(spacing: 12) {
                    Button { model.tab = 1 } label: {
                        HStack {
                            Text("home.recent").font(.title3.bold())
                            Spacer()
                            Image(systemName: "chevron.right").foregroundStyle(Theme.secondary)
                        }.frame(minHeight: 44).contentShape(.rect)
                    }.buttonStyle(.plain)
                    LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], spacing: 16) {
                        ForEach(Array(model.recent.enumerated()), id: \.element.id) { index, video in
                            PlayButton(video: video) { VideoCard(video: video, width: nil, order: index) }
                        }
                    }
                }.padding(.horizontal)
            }
        }
    }

    private func activity(_ active: Int, _ failed: Int) -> String {
        let running = String(format: NSLocalizedString("home.active.count", comment: ""), active)
        let errors = String(format: NSLocalizedString("home.failed.count", comment: ""), failed)
        if active == 0 { return errors }
        if failed == 0 { return running }
        return String(format: NSLocalizedString("home.activity.both", comment: ""), running, errors)
    }

    // MARK: Host switcher menu

    /// The paired hosts (checkmark on the current), then "manage hosts…". Used
    /// only when there's more than one host; a single host shows a plain title.
    @ViewBuilder
    private var hostMenu: some View {
        ForEach(model.hosts.hosts) { host in
            let isCurrent = host.origin == model.hosts.current?.origin
            Button {
                guard !isCurrent else { return }
                switchHost(host)
            } label: { hostRow(host, isCurrent: isCurrent) }
        }
        Divider()
        Button { model.tab = 3 } label: { Label("home.manage_hosts", systemImage: "gearshape") }
    }

    /// A menu row. The current host gets a leading checkmark; a host that needs
    /// attention gets a leading status glyph (distinct shapes, not just colour). A
    /// native menu row caps at two lines and truncates the tail, so a long name can
    /// swallow the status *text* — the glyph is in the action's image slot and is
    /// never truncated, so the signal always shows, with the words there too when
    /// the name is short enough to leave room. The glyph is hidden from VoiceOver;
    /// the row's `accessibilityLabel` speaks the status instead.
    private func hostRow(_ host: Host, isCurrent: Bool) -> some View {
        let status = model.hosts.status(of: host)
        let glyph = isCurrent ? "checkmark" : statusGlyph(status)
        return Label {
            hostLabel(host)
        } icon: {
            if let glyph { Image(systemName: glyph) }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(HostAccessibility.label(name: host.name, status: status)))
        .accessibilityAddTraits(isCurrent ? .isSelected : [])
    }

    private func statusGlyph(_ status: HostStatus) -> String? {
        switch status {
        case .ok: nil
        case .offline: "wifi.slash"
        case .needsPairing: "exclamationmark.triangle"
        }
    }

    /// The host name, plus a status line below it when the host needs attention.
    /// It's one concatenated `Text` (name + newline + status), not a `VStack`,
    /// because a native menu row renders only the label's text and would drop a
    /// stacked subtitle. The glyph in `hostRow` is what guarantees the status is
    /// seen; this second line shows the words too whenever the row has room.
    private func hostLabel(_ host: Host) -> Text {
        switch model.hosts.status(of: host) {
        case .ok:
            return Text(host.name)
        case .offline:
            return statusText(host.name, "home.host.offline")
        case .needsPairing:
            return statusText(host.name, "home.host.needs_pairing")
        }
    }

    private func statusText(_ name: String, _ statusKey: String) -> Text {
        Text(name) + Text("\n")
            + Text(NSLocalizedString(statusKey, comment: "")).font(.caption).foregroundColor(.secondary)
    }

    private func switchHost(_ host: Host) {
        UISelectionFeedbackGenerator().selectionChanged()
        announce(String(format: NSLocalizedString("home.switching", comment: ""), host.name))
        Task {
            let gen = await model.switchTo(host)
            // Only speak for the switch that's still current: a later switch bumps
            // the generation (and the current host), so this one's result is stale.
            let fresh = SwitchAnnouncement.isCurrent(generation: gen, latest: model.refreshToken,
                                                     currentOrigin: model.hosts.current?.origin, target: host.origin)
            if let key = SwitchAnnouncement.key(connection: model.connection, fresh: fresh) {
                announce(String(format: NSLocalizedString(key, comment: ""), host.name))
            }
        }
    }

    private func announce(_ text: String) {
        UIAccessibility.post(notification: .announcement, argument: text)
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

private struct ResumeCover: View {
    let video: Video

    var body: some View {
        Thumbnail(video: video, badge: .full)
            .overlay(alignment: .bottom) {
                VStack(spacing: 10) {
                    HStack {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(video.title).font(.headline).lineLimit(2)
                            if let watched = video.watched {
                                Text(String(format: NSLocalizedString("home.playback", comment: ""),
                                            timecode(watched.seconds), timecode(watched.duration)))
                                    .font(.caption.monospacedDigit())
                            }
                        }
                        Spacer()
                        Image(systemName: video.isPlayable ? "play.circle.fill" : "hourglass")
                            .font(.largeTitle).accessibilityHidden(true)
                    }
                    if let fraction = video.fraction { WatchBar(fraction: fraction) }
                }
                .foregroundStyle(.white).padding()
                .background(LinearGradient(colors: [.clear, .black.opacity(0.85)], startPoint: .top, endPoint: .bottom))
            }
            .clipShape(.rect(cornerRadius: 16))
            .preparingLabel(!video.isPlayable, title: video.title)
    }
}

/// Carries whether the large host-title header is still on screen, so the inline
/// title can be hidden from VoiceOver until the header scrolls away.
private struct HeaderVisibleKey: PreferenceKey {
    static var defaultValue = true
    static func reduce(value: inout Bool, nextValue: () -> Bool) { value = nextValue() }
}

struct HomeSkeleton: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            SkeletonBar(width: 120, height: 22)
            SkeletonBlock(cornerRadius: 16).aspectRatio(16 / 9, contentMode: .fit)
            SkeletonBlock(cornerRadius: 16).frame(height: 52)
            SkeletonBar(width: 120, height: 22)
            HStack {
                ForEach(0..<2, id: \.self) { _ in
                    SkeletonBlock(cornerRadius: 10).aspectRatio(16 / 9, contentMode: .fit)
                }
            }
        }
        .padding(.horizontal)
        .accessibilityElement()
        .accessibilityLabel(Text("home.loading"))
    }
}

struct SkeletonBlock: View {
    var cornerRadius: CGFloat = 8
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var shift = false

    var body: some View {
        RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
            .fill(Theme.surface)
            .overlay {
                if !reduceMotion {
                    GeometryReader { geo in
                        LinearGradient(
                            colors: [.clear, Theme.field.opacity(0.9), .clear],
                            startPoint: .leading, endPoint: .trailing
                        )
                        .frame(width: geo.size.width * 0.6)
                        .offset(x: shift ? geo.size.width : -geo.size.width * 0.6)
                    }
                    .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
                }
            }
            .onAppear {
                guard !reduceMotion else { return }
                withAnimation(.linear(duration: 1.4).repeatForever(autoreverses: false)) { shift = true }
            }
    }
}

/// A short skeleton line (e.g. a shelf heading or a caption).
struct SkeletonBar: View {
    var width: CGFloat
    var height: CGFloat
    var body: some View {
        SkeletonBlock(cornerRadius: height / 2).frame(width: width, height: height)
    }
}
