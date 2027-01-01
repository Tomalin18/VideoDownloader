// Cutting parts out of a video. The computer does the work and replaces its file.
import AVFoundation
import Observation
import SwiftUI

/// Seconds in "80", "1:20" or "1:02:03.5"; nil for anything else.
func parseTimecode(_ text: String) -> Double? {
    let parts = text.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: "：", with: ":")
        .split(separator: ":", omittingEmptySubsequences: false)
    guard (1...3).contains(parts.count) else { return nil }
    var total = 0.0
    for (index, part) in parts.enumerated() {
        guard part.first?.isASCII == true, part.allSatisfy({ $0.isASCII && ($0.isNumber || $0 == ".") }),
              let value = Double(part), index == 0 || value < 60,
              index == parts.count - 1 || !part.contains(".") else { return nil }
        total = total * 60 + value
    }
    return total
}

struct TrimRange: Identifiable {
    let id = UUID()
    var start = ""
    var end = ""

    var isEmpty: Bool { start.isEmpty && end.isEmpty }

    func seconds(within duration: Double) -> ClosedRange<Double>? {
        guard let from = parseTimecode(start), let to = parseTimecode(end), from < to, from < duration,
              // The shown length is rounded, so its last second may lie just past the end.
              to < duration + 1 else { return nil }
        return from...min(to, duration)
    }
}

/// Follows a cut on the host. Lives with the player's menu button, so the video
/// reloads when the cut ends even if the panel was closed.
@MainActor
@Observable
final class Trimmer {
    private(set) var state: Trim?
    private(set) var message: String?
    private(set) var busy = false
    var ranges = [TrimRange()]
    private var videoID: String?
    private var polling: Task<Void, Never>?

    /// Shows `video`, picking up a cut already running on the host.
    func open(_ video: Video, source: any PlaybackMenuSource, api: API) async {
        if videoID != video.id {
            polling?.cancel()
            polling = nil
            videoID = video.id
            state = nil
            message = nil
            ranges = [TrimRange()]
        }
        guard polling == nil else { return }
        do {
            let current = try await api.trim(video)
            guard videoID == video.id, polling == nil, current.isActive else { return }
            follow(video, current, source: source, api: api)
        } catch { message = errorMessage(error) }
    }

    func start(_ video: Video, cuts: [ClosedRange<Double>], duration: Double, source: any PlaybackMenuSource, api: API) {
        guard !busy, polling == nil else { return }
        busy = true
        message = nil
        Task {
            defer { busy = false }
            do {
                try await api.startTrim(video, ranges: cuts, duration: duration)
                follow(video, Trim(status: "queued", percent: 0, error: nil, cuts: []), source: source, api: api)
            } catch { message = errorMessage(error) }
        }
    }

    func cancel(_ video: Video, api: API) {
        Task {
            do { try await api.cancelTrim(video) } catch { message = errorMessage(error) }
        }
    }

    private func follow(_ video: Video, _ first: Trim, source: any PlaybackMenuSource, api: API) {
        state = first
        message = nil
        polling = Task { [weak self, weak source] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                // Keep trying through network gaps; the host works on regardless.
                guard self != nil, !Task.isCancelled else { return }
                guard let current = try? await api.trim(video) else { continue }
                guard let self, !Task.isCancelled else { return }
                self.state = current
                if current.isActive { continue }
                await self.settle(video, current, source: source, api: api)
                return
            }
        }
    }

    private func settle(_ video: Video, _ result: Trim, source: (any PlaybackMenuSource)?, api: API) async {
        defer { polling = nil }
        state = nil
        switch result.status {
        case "done":
            ranges = [TrimRange()]
            message = NSLocalizedString("player.trim_done", comment: "")
            // The file name and prepared copies may have changed along with the content.
            let job = try? await api.jobs().jobs.first { $0.id == video.job.id }
            guard let source, source.video?.id == video.id else { return }
            let updated = job.map { Video(job: $0, position: video.position) } ?? video
            let now = source.player.currentTime().seconds
            source.reload(updated, at: result.shifted(now.isFinite ? max(0, now) : 0))
        case "canceled": message = NSLocalizedString("player.trim_canceled", comment: "")
        case "failed": message = errorMessage(APIError(code: result.error ?? "trim_failed", status: 409))
        default: message = NSLocalizedString("player.trim_interrupted", comment: "")
        }
    }
}

struct TrimSheet: View {
    let source: any PlaybackMenuSource
    let api: API
    let video: Video
    @Bindable var trimmer: Trimmer
    let back: () -> Void
    let close: () -> Void
    @State private var position: Double = 0
    @State private var confirming = false

    private var duration: Double {
        let seconds = source.player.currentItem?.duration.seconds ?? 0
        return seconds.isFinite ? seconds : 0
    }

    /// The entered ranges, or nil while any of them is not usable.
    private var cuts: [ClosedRange<Double>]? {
        let entered = trimmer.ranges.filter { !$0.isEmpty }
        let valid = entered.compactMap { $0.seconds(within: duration) }
        guard !valid.isEmpty, valid.count == entered.count, left(valid) >= 1 else { return nil }
        return valid
    }

    private func left(_ cuts: [ClosedRange<Double>]) -> Double {
        var (removed, reached) = (0.0, 0.0)
        for cut in cuts.sorted(by: { $0.lowerBound < $1.lowerBound }) {
            removed += max(0, cut.upperBound - max(cut.lowerBound, reached))
            reached = max(reached, cut.upperBound)
        }
        return duration - removed
    }

    var body: some View {
        NavigationStack {
            Form {
                if let message = trimmer.message {
                    Section { Text(message) }
                }
                if let state = trimmer.state {
                    running(state)
                } else {
                    editor
                }
            }
            .formStyle(.grouped)
            .navigationTitle(Text("player.trim"))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(action: back) { Label("player.options", systemImage: "chevron.left") }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("player.bookmark_done", action: close)
                }
            }
            .task { await trimmer.open(video, source: source, api: api) }
            .onReceive(Timer.publish(every: 0.5, on: .main, in: .common).autoconnect()) { _ in readPosition() }
            .onAppear(perform: readPosition)
        }
    }

    @ViewBuilder
    private func running(_ state: Trim) -> some View {
        Section {
            if state.status == "queued" {
                ProgressView { Text("player.trim_waiting") }
            } else {
                ProgressView(value: Double(state.percent), total: 100) { Text("player.trim_running \(state.percent)") }
            }
            Button("player.trim_cancel", role: .destructive) { trimmer.cancel(video, api: api) }
        } footer: {
            Text("player.trim_background")
        }
    }

    @ViewBuilder
    private var editor: some View {
        Section {
            ForEach($trimmer.ranges) { $range in
                VStack(spacing: 4) {
                    field("player.trim_start", text: $range.start,
                          use: Text("player.trim_use_start \(timecode(position))"))
                    field("player.trim_end", text: $range.end,
                          use: Text("player.trim_use_end \(timecode(position))"))
                    if trimmer.ranges.count > 1 {
                        Button(role: .destructive) { trimmer.ranges.removeAll { $0.id == range.id } } label: {
                            Label("player.trim_delete", systemImage: "trash").frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        }
                    }
                }
                .buttonStyle(.borderless)
            }
            Button { trimmer.ranges.append(TrimRange()) } label: { Label("player.trim_add", systemImage: "plus") }
                .disabled(trimmer.ranges.count >= 50)
        } header: {
            Text("player.trim_remove")
        } footer: {
            if let cuts {
                Text("player.trim_result \(timecode(left(cuts))) \(timecode(duration))")
            } else if trimmer.ranges.contains(where: { !$0.start.isEmpty && !$0.end.isEmpty }) {
                Text("player.trim_invalid")
            } else {
                Text("player.trim_format")
            }
        }
        Section {
            Button(role: .destructive) { confirming = true } label: {
                Label("player.trim_apply", systemImage: "scissors")
            }
            .disabled(cuts == nil || trimmer.busy)
            .confirmationDialog("player.trim_confirm", isPresented: $confirming, titleVisibility: .visible) {
                Button("player.trim_apply", role: .destructive) {
                    guard let cuts else { return }
                    trimmer.start(video, cuts: cuts, duration: duration, source: source, api: api)
                }
            } message: {
                Text("player.trim_confirm_message")
            }
        }
    }

    private func field(_ title: LocalizedStringKey, text: Binding<String>, use: Text) -> some View {
        HStack {
            TextField(title, text: text, prompt: Text(verbatim: "0:00"))
                .monospacedDigit()
                #if os(iOS)
                .keyboardType(.numbersAndPunctuation)
                #endif
                .autocorrectionDisabled()
                .accessibilityLabel(Text(title))
            Button { text.wrappedValue = timecode(position) } label: {
                Label { Text(verbatim: timecode(position)).monospacedDigit() } icon: { Image(systemName: "timer") }
                    .frame(minHeight: 44)
            }
            .accessibilityLabel(use)
        }
    }

    private func readPosition() {
        let seconds = source.player.currentTime().seconds
        position = seconds.isFinite ? max(0, seconds) : 0
    }
}
