// Cutting a range out of a video, or saving it as a new one. The computer does the work.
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

/// What to do with the chosen range.
enum TrimMode: Hashable {
    case remove, save
}

/// Follows a cut on the host. Lives with the player's menu button, so the video
/// reloads when the cut ends even if the panel was closed.
@MainActor
@Observable
final class Trimmer {
    private(set) var state: Trim?
    private(set) var message: String?
    private(set) var busy = false
    // Losing focus writes the same text again, which must not wipe the message.
    var mode = TrimMode.remove { didSet { if mode != oldValue { message = nil } } }
    var start = "" { didSet { if start != oldValue { message = nil } } }
    var end = "" { didSet { if end != oldValue { message = nil } } }
    var name = "" { didSet { if name != oldValue { message = nil } } }
    private var videoID: String?
    private var polling: Task<Void, Never>?

    /// Shows `video`, picking up a cut already running on the host.
    func open(_ video: Video, source: any PlaybackMenuSource, api: API) async {
        if videoID != video.id {
            polling?.cancel()
            polling = nil
            videoID = video.id
            state = nil
            clear()
        }
        guard polling == nil else { return }
        do {
            let current = try await api.trim(video)
            guard videoID == video.id, polling == nil, current.isActive else { return }
            follow(video, current, source: source, api: api)
        } catch { message = errorMessage(error) }
    }

    /// Starts right away, or says in `message` what is missing.
    func start(_ video: Video, range: ClosedRange<Double>?, duration: Double, source: any PlaybackMenuSource, api: API) {
        guard !busy, polling == nil else { return }
        guard duration > 0 else { return say("player.trim_loading") }
        guard let range else { return say("player.trim_invalid") }
        let name = mode == .save ? name.trimmingCharacters(in: .whitespacesAndNewlines) : nil
        if name?.isEmpty == true { return say("player.trim_name_missing") }
        busy = true
        message = nil
        Task {
            defer { busy = false }
            do {
                if let name {
                    try await api.startClip(video, keeping: range, name: name, duration: duration)
                } else {
                    try await api.startTrim(video, removing: range, duration: duration)
                }
                // Another video may have been opened meanwhile; the host works on regardless.
                guard videoID == video.id else { return }
                follow(video, Trim(status: "queued", percent: 0, error: nil, cuts: []), source: source, api: api)
            } catch { message = errorMessage(error) }
        }
    }

    private func clear() {
        (start, end, name) = ("", "", "")
        message = nil
    }

    private func say(_ key: String) {
        message = NSLocalizedString(key, comment: "")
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
            clear()
            if let name = result.saved_as {
                message = String(format: NSLocalizedString("player.trim_saved", comment: ""), name)
                return
            }
            say("player.trim_done")
            // The file name and prepared copies may have changed along with the content.
            let job = try? await api.jobs().jobs.first { $0.id == video.job.id }
            guard let source, source.video?.id == video.id else { return }
            let updated = job.map { Video(job: $0, position: video.position) } ?? video
            let now = source.player.currentTime().seconds
            source.reload(updated, at: result.shifted(now.isFinite ? max(0, now) : 0))
        case "canceled": say("player.trim_canceled")
        case "failed": message = errorMessage(APIError(code: result.error ?? "trim_failed", status: 409))
        default: say("player.trim_interrupted")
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
    private enum Field: Hashable {
        case start, end, name
    }
    @FocusState private var focus: Field?

    private var duration: Double {
        let seconds = source.player.currentItem?.duration.seconds ?? 0
        return seconds.isFinite ? seconds : 0
    }

    /// The entered range, or nil while it is not usable.
    private var range: ClosedRange<Double>? {
        guard let from = parseTimecode(trimmer.start), let to = parseTimecode(trimmer.end), from < to, from < duration,
              // The shown length is rounded, so its last second may lie just past the end.
              to < duration + 1 else { return nil }
        return from...min(to, duration)
    }

    var body: some View {
        NavigationStack {
            ScrollViewReader { scroll in
                Form {
                    if let state = trimmer.state {
                        running(state)
                    } else {
                        editor
                    }
                }
                .formStyle(.grouped)
                #if os(iOS)
                // In landscape the keyboard leaves room for two rows. The system shows the
                // edited one at the bottom, hiding the next; move it up once the keyboard is in.
                .task(id: focus) {
                    guard let focus, (try? await Task.sleep(for: .milliseconds(400))) != nil else { return }
                    withAnimation { scroll.scrollTo(focus, anchor: .top) }
                }
                #endif
            }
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
            Picker("player.trim", selection: $trimmer.mode) {
                Text("player.trim_remove").tag(TrimMode.remove)
                Text("player.trim_save").tag(TrimMode.save)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            time("player.trim_start", text: $trimmer.start, .start)
            time("player.trim_end", text: $trimmer.end, .end)
            if trimmer.mode == .save {
                row("player.trim_name", .name) {
                    TextField("player.trim_name", text: $trimmer.name, prompt: Text("player.trim_name_prompt"))
                }
            }
        }
        Section {
            // Never disabled for bad input: pressing it says what to fix.
            Button(action: submit) {
                Label(action, systemImage: "scissors").frame(maxWidth: .infinity, minHeight: 32)
            }
            .buttonStyle(.borderedProminent)
            .tint(trimmer.mode == .remove ? .red : Theme.accent)
            .disabled(trimmer.busy)
        } footer: {
            if let message = trimmer.message {
                Text(message).font(.callout).foregroundStyle(.primary)
            } else {
                Text(trimmer.mode == .remove ? "player.trim_remove_note" : "player.trim_save_note")
            }
        }
    }

    /// Spells out the range as understood, since pressing the button starts right away.
    private var action: LocalizedStringKey {
        guard let range else { return "player.trim_apply" }
        let (from, to) = (timecode(range.lowerBound), timecode(range.upperBound))
        return trimmer.mode == .remove ? "player.trim_remove_range \(from) \(to)" : "player.trim_save_range \(from) \(to)"
    }

    private func submit() {
        focus = nil
        trimmer.start(video, range: range, duration: duration, source: source, api: api)
    }

    private func time(_ title: LocalizedStringKey, text: Binding<String>, _ field: Field) -> some View {
        row(title, field) {
            TextField(title, text: text, prompt: Text(verbatim: "0:00"))
                .monospacedDigit()
                #if os(iOS)
                .keyboardType(.numbersAndPunctuation)
                #endif
                .autocorrectionDisabled()
        }
    }

    /// A field whose whole row can be tapped, not just its line of text.
    private func row(_ title: LocalizedStringKey, _ field: Field, @ViewBuilder input: () -> some View) -> some View {
        let next = next(after: field)
        return LabeledContent(title) {
            input()
                .labelsHidden()
                .multilineTextAlignment(.trailing)
                .focused($focus, equals: field)
                .submitLabel(next == nil ? .done : .next)
                .onSubmit { focus = next }
        }
        #if os(iOS)
        .frame(minHeight: 44)
        .listRowInsets(EdgeInsets(top: 0, leading: 20, bottom: 0, trailing: 20))
        #endif
        .contentShape(.rect)
        .onTapGesture { focus = field }
        .id(field)
    }

    private func next(after field: Field) -> Field? {
        switch field {
        case .start: .end
        case .end: trimmer.mode == .save ? .name : nil
        case .name: nil
        }
    }
}

/// A cut in the downloads list: what it does, how far it is, or why it failed.
struct TrimRow: View {
    let trim: TrimTask

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(trim.title).font(.subheadline.weight(.medium)).lineLimit(2)
            HStack {
                if let name = trim.saved_as { Text("trim.saving_as \(name)").lineLimit(1) } else { Text("trim.removing") }
                Spacer()
                status.foregroundStyle(trim.status == "failed" ? Theme.danger : Theme.secondary).monospacedDigit()
            }
            .font(.caption).foregroundStyle(Theme.secondary)
            if trim.status == "running" { ProgressView(value: Double(trim.percent), total: 100).controlSize(.small) }
            if trim.status == "failed" {
                Text(errorMessage(APIError(code: trim.error ?? "trim_failed", status: 409)))
                    .font(.caption).foregroundStyle(Theme.secondary)
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }

    private var status: Text {
        switch trim.status {
        case "queued": Text("downloads.queued")
        case "running": Text("trim.running \(trim.percent)")
        case "done": Text("trim.done")
        default: Text("downloads.failed")
        }
    }
}
