// Pair with a computer: scan its QR code (or paste the link), name this phone,
// then wait for the owner to approve on the computer.

import AVFoundation
import SwiftUI
import VisionKit

struct PairingView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var dismissible = false

    @State private var link: PairingLink?
    @State private var pasted = ""
    @State private var name = UIDevice.current.name
    @State private var state: PairingState = .idle
    @State private var scanning = false
    @State private var message: String?
    @State private var waiting: Task<Void, Never>?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    Image(systemName: "play.fill")
                        .font(.system(size: 28, weight: .bold))
                        .foregroundStyle(Theme.accentInk)
                        .frame(width: 64, height: 64)
                        .background(LinearGradient(colors: [Theme.accent, Color(red: 0.8, green: 0.55, blue: 0.25)],
                                                   startPoint: .topLeading, endPoint: .bottomTrailing),
                                    in: .rect(cornerRadius: 18))
                        .padding(.top, 24)
                    Text("pair.title").font(.largeTitle.bold())
                    if let link {
                        confirm(link)
                    } else {
                        start
                    }
                    if let message {
                        Text(message).foregroundStyle(Theme.danger).font(.callout)
                    }
                }
                .padding(24)
            }
            .background(Theme.background)
            .toolbar {
                if dismissible {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("pair.cancel") { cancel() }
                    }
                }
            }
        }
        .sheet(isPresented: $scanning) {
            QRScanner { text in
                scanning = false
                use(text)
            }
            .ignoresSafeArea()
        }
        // Links from the host's page in Safari can arrive before or after this screen appears.
        .onAppear { takePendingLink() }
        .onChange(of: model.pairingLink) { takePendingLink() }
        .onDisappear { waiting?.cancel() }
    }

    private var start: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("pair.body").foregroundStyle(Theme.secondary)
            Button {
                Task { await openScanner() }
            } label: {
                Label("pair.scan", systemImage: "qrcode.viewfinder")
            }
            .buttonStyle(PrimaryButtonStyle())
            .padding(.top, 6)
            Text("pair.paste").font(.subheadline).foregroundStyle(Theme.secondary).padding(.top, 10)
            HStack {
                TextField("https://…/pair#…", text: $pasted)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .padding(12)
                    .background(Theme.surface, in: .rect(cornerRadius: 12))
                // The system paste button needs no "allow paste" prompt.
                PasteButton(payloadType: String.self) { strings in
                    if let text = strings.first { use(text) }
                }
                .labelStyle(.iconOnly)
                .buttonBorderShape(.roundedRectangle(radius: 12))
            }
            .onSubmit { use(pasted) }
            Button {
                Task { await model.paired(Demo.host) }
            } label: {
                Label("pair.demo", systemImage: "play.rectangle.on.rectangle")
            }
            .buttonStyle(SecondaryButtonStyle())
            .padding(.top, 10)
            Text("pair.demo.hint").font(.caption).foregroundStyle(Theme.secondary)
        }
    }

    private func confirm(_ link: PairingLink) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Label(URL(string: link.origin)?.host ?? link.origin, systemImage: "desktopcomputer")
                .foregroundStyle(Theme.secondary)
            switch state {
            case .waiting:
                HStack(spacing: 12) {
                    ProgressView()
                    Text("pair.waiting")
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Theme.surface, in: .rect(cornerRadius: 14))
            default:
                Text("pair.name").font(.subheadline).foregroundStyle(Theme.secondary)
                TextField("pair.name_hint", text: $name)
                    .padding(12)
                    .background(Theme.surface, in: .rect(cornerRadius: 12))
                Button {
                    send(link)
                } label: {
                    if state == .sending { ProgressView().tint(Theme.accentInk) } else { Text("pair.send") }
                }
                .buttonStyle(PrimaryButtonStyle())
                .disabled(state == .sending || name.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
    }

    private func takePendingLink() {
        guard let pending = model.pairingLink else { return }
        model.pairingLink = nil
        use(pending)
    }

    private func use(_ text: String) {
        message = nil
        // A reviewer (or anyone) can type "demo" to open the built-in sample library.
        if Demo.isTrigger(text) {
            Task { await model.paired(Demo.host) }
            return
        }
        guard let parsed = PairingLink(text) else {
            message = NSLocalizedString("pair.invalid", comment: "")
            return
        }
        link = parsed
        state = .idle
    }

    private func openScanner() async {
        message = nil
        var granted = AVCaptureDevice.authorizationStatus(for: .video) == .authorized
        if !granted { granted = await AVCaptureDevice.requestAccess(for: .video) }
        if granted && DataScannerViewController.isSupported {
            scanning = true
        } else {
            message = NSLocalizedString("pair.camera_denied", comment: "")
        }
    }

    private func send(_ link: PairingLink) {
        let pairing = Pairing(link: link)
        state = .sending
        message = nil
        waiting = Task {
            do {
                try await pairing.send(name: name.trimmingCharacters(in: .whitespaces))
                state = .waiting
                let host = try await pairing.waitForApproval()
                UINotificationFeedbackGenerator().notificationOccurred(.success)
                await model.paired(host)
                if dismissible { dismiss() }
            } catch is CancellationError {
            } catch {
                state = .failed(errorMessage(error))
                message = errorMessage(error)
                // Expired or used codes can't be retried; start over with a new scan.
                if let api = error as? APIError, api.code.hasPrefix("pairing_") { self.link = nil }
            }
        }
    }

    private func cancel() {
        waiting?.cancel()
        dismiss()
    }
}

/// Full-screen QR scanner (VisionKit).
struct QRScanner: UIViewControllerRepresentable {
    let found: (String) -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])],
                                                isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        try? scanner.startScanning()
        return scanner
    }

    func updateUIViewController(_ controller: DataScannerViewController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(found: found) }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let found: (String) -> Void
        private var done = false
        init(found: @escaping (String) -> Void) { self.found = found }

        func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
            for item in items {
                if case .barcode(let code) = item, let text = code.payloadStringValue, !done {
                    done = true
                    scanner.stopScanning()
                    found(text)
                }
            }
        }
    }
}
