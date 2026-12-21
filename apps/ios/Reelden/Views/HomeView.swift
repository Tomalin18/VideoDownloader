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

    private var isLoading: Bool { model.connection == .connecting }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                hostHeader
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
        .background(Theme.background)
        // Native large titles aren't tappable, so the big `hostHeader` in the
        // scroll content is the host switcher. The nav bar keeps an inline title
        // carrying the same native menu, so the switcher is still reachable once
        // the header scrolls off.
        .navigationTitle(model.hosts.current?.name ?? "Reelden")
        .navigationBarTitleDisplayMode(.inline)
        // Only a real choice gets the inline menu; a single host keeps a plain title.
        .hostTitleMenu(model.hosts.hosts.count > 1) { hostMenu }
        .refreshable { await model.refresh() }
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
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(host.name)
                .font(.largeTitle.bold())
                .foregroundStyle(.primary)
                .lineLimit(1)
                .truncationMode(.tail)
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
    }

    // MARK: Host switcher menu

    /// The paired hosts (checkmark on the current), then "manage hosts…". Used
    /// only when there's more than one host; a single host shows a plain title.
    @ViewBuilder
    private var hostMenu: some View {
        Picker(selection: hostSelection) {
            ForEach(model.hosts.hosts) { host in
                hostLabel(host).tag(host.origin)
            }
        } label: { EmptyView() }
        .pickerStyle(.inline)
        Divider()
        Button { model.tab = 3 } label: { Label("home.manage_hosts", systemImage: "gearshape") }
    }

    /// Switching binding: picking a different host switches to it; re-picking the
    /// current one does nothing (SwiftUI only writes on a real change).
    private var hostSelection: Binding<String> {
        Binding(
            get: { model.hosts.current?.origin ?? "" },
            set: { origin in
                guard origin != model.hosts.current?.origin,
                      let host = model.hosts.hosts.first(where: { $0.origin == origin }) else { return }
                switchHost(host)
            }
        )
    }

    /// A menu row: the host name, with a subtitle only when it needs attention.
    @ViewBuilder
    private func hostLabel(_ host: Host) -> some View {
        switch model.hosts.status(of: host) {
        case .ok:
            Text(host.name)
        case .offline:
            Text(host.name) + Text("\n") + Text("home.host.offline").font(.caption).foregroundColor(.secondary)
        case .needsPairing:
            Text(host.name) + Text("\n") + Text("home.host.needs_pairing").font(.caption).foregroundColor(.secondary)
        }
    }

    private func switchHost(_ host: Host) {
        UISelectionFeedbackGenerator().selectionChanged()
        announce(String(format: NSLocalizedString("home.switching", comment: ""), host.name))
        Task {
            await model.switchTo(host)
            switch model.connection {
            case .offline:
                announce(String(format: NSLocalizedString("home.switch_failed", comment: ""), host.name))
            default:
                announce(String(format: NSLocalizedString("home.switched", comment: ""), host.name))
            }
        }
    }

    private func announce(_ text: String) {
        UIAccessibility.post(notification: .announcement, argument: text)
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

private extension View {
    /// Applies the inline title menu only when there's more than one host, so a
    /// single host keeps a plain, non-interactive inline title.
    @ViewBuilder
    func hostTitleMenu<Menu: View>(_ show: Bool, @ViewBuilder _ menu: () -> Menu) -> some View {
        if show { toolbarTitleMenu(content: menu) } else { self }
    }
}

/// Grey placeholders shown while a newly selected host loads: two shelves of
/// cards and two download rows. The shimmer is dropped under Reduce Motion.
struct HomeSkeleton: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 26) {
            shelf
            VStack(alignment: .leading, spacing: 10) {
                SkeletonBar(width: 120, height: 22).padding(.horizontal)
                ForEach(0..<2, id: \.self) { _ in
                    SkeletonBlock(cornerRadius: 12).frame(height: 56).padding(.horizontal)
                }
            }
            shelf
        }
        .accessibilityElement()
        .accessibilityLabel(Text("home.loading"))
    }

    private var shelf: some View {
        VStack(alignment: .leading, spacing: 10) {
            SkeletonBar(width: 120, height: 22).padding(.horizontal)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: 14) {
                    ForEach(0..<3, id: \.self) { _ in
                        VStack(alignment: .leading, spacing: 8) {
                            SkeletonBlock(cornerRadius: 10).frame(width: 150, height: 84)
                            SkeletonBar(width: 110, height: 12)
                        }
                    }
                }
                .padding(.horizontal)
            }
        }
    }
}

/// A rounded grey block with a left-to-right shimmer (static under Reduce Motion).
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
