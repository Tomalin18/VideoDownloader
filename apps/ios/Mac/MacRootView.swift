// Connection states of the Mac library window, and signing in from the menu bar app.

import SwiftUI

struct MacRootView: View {
    @Environment(AppModel.self) private var model
    @State private var signingIn = false
    @State private var failure: String?
    @State private var pasted = ""

    var body: some View {
        Group {
            switch model.connection {
            case .ready:
                LibraryWindow()
            case .connecting:
                ProgressView("connection.connecting").frame(maxWidth: .infinity, maxHeight: .infinity)
            case .unpaired:
                signIn
            case .offline:
                problem("connection.offline.title", "mac.offline.body", "wifi.exclamationmark")
            case .signedOut:
                problem("connection.signed_out.title", "mac.signed_out.body", "person.crop.circle.badge.exclamationmark")
            }
        }
        .background(Theme.background)
        .overlay {
            if signingIn {
                ProgressView("mac.signing_in")
                    .padding(24)
                    .background(.regularMaterial, in: .rect(cornerRadius: 14))
            }
        }
        .onOpenURL { url in Task { await signIn(url.absoluteString, name: name(in: url)) } }
        .alert("manage.failed", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) {
        } message: {
            Text(failure ?? "")
        }
    }

    private var signIn: some View {
        VStack(spacing: 16) {
            Image(systemName: "menubar.rectangle").font(.system(size: 44)).foregroundStyle(Theme.secondary)
            Text("mac.sign_in.title").font(.title2.bold())
            Text("mac.sign_in.body").foregroundStyle(Theme.secondary).multilineTextAlignment(.center)
            HStack {
                TextField("pair.paste", text: $pasted).textFieldStyle(.roundedBorder).frame(width: 360)
                Button("pair.send") { Task { await signIn(pasted, name: nil) } }
                    .disabled(PairingLink(pasted) == nil || signingIn)
            }
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func problem(_ title: LocalizedStringKey, _ body: LocalizedStringKey, _ symbol: String) -> some View {
        ContentUnavailableView {
            Label(title, systemImage: symbol)
        } description: {
            Text(body)
        } actions: {
            Button("connection.retry") { Task { await model.refresh() } }
        }
    }

    private func name(in url: URL) -> String? {
        URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "name" }?.value
    }

    /// Signs in with an invitation unless this window is already signed in to that computer.
    @MainActor
    private func signIn(_ text: String, name: String?) async {
        guard let link = PairingLink(text), !signingIn else { return }
        if let known = model.hosts.hosts.first(where: { $0.origin == link.origin }),
           (try? await API(host: known).jobs()) != nil {
            if model.hosts.current?.origin != known.origin { await model.switchTo(known) }
            return
        }
        signingIn = true
        defer { signingIn = false }
        let pairing = Pairing(link: link)
        do {
            try await pairing.send(name: name ?? Foundation.Host.current().localizedName ?? "Mac")
            let host = try await pairing.waitForApproval()
            await model.paired(host)
        } catch {
            failure = errorMessage(error)
        }
    }
}
