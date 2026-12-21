// Pairing with a host from its QR code (`https://<host>/pair#<id>.<token>`).
//
// Same protocol as the host's web pairing page (crates/engine/web/static/pair.js):
// the phone makes up a random claim, sends it with the invitation, and waits for
// the Mac to approve. The approved claim is this device's sign-in.

import Foundation
import Security

struct PairingLink: Equatable {
    let origin: String
    let id: String
    let token: String

    /// Accepts the QR content, the pairing link, `videodownloader://pair?link=…`, or the Mac
    /// library's `reelden-library://signin?link=…` from the menu bar app.
    init?(_ text: String) {
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if let wrapped = URLComponents(string: text), ["videodownloader", "reelden", "reelden-library"].contains(wrapped.scheme ?? ""),
           let link = wrapped.queryItems?.first(where: { $0.name == "link" })?.value {
            text = link
        }
        guard let url = URL(string: text), url.scheme == "https", url.path == "/pair",
              let host = url.host, let fragment = url.fragment else { return nil }
        let parts = fragment.split(separator: ".").map(String.init)
        let hex = CharacterSet(charactersIn: "0123456789abcdef")
        guard parts.count == 2, parts[0].count == 32, parts[1].count == 64,
              parts.allSatisfy({ $0.unicodeScalars.allSatisfy(hex.contains) }) else { return nil }
        origin = url.port.map { "https://\(host):\($0)" } ?? "https://\(host)"
        id = parts[0]
        token = parts[1]
    }
}

enum PairingState: Equatable {
    case idle
    case sending
    /// Waiting for the owner to approve on the Mac.
    case waiting
    case failed(String)
}

struct Pairing {
    let link: PairingLink
    let claim: String = Pairing.randomHex(32)

    private func api() -> API {
        // No sign-in yet; the claim requests are public.
        API(host: Host(origin: link.origin, token: ""))
    }

    func send(name: String) async throws {
        let api = api()
        let body: [String: Any] = ["id": link.id, "token": link.token, "claim": claim, "name": name]
        try await api.send(api.request("/api/pairing/claim", method: "POST", body: body))
    }

    /// Polls until the Mac approves; returns the paired host.
    func waitForApproval() async throws -> Host {
        let api = api()
        while true {
            try Task.checkCancellation()
            let data = try await api.send(api.request("/api/pairing/status", method: "POST", body: ["id": link.id, "claim": claim]))
            let status = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["status"] as? String
            if status == "approved" {
                return Host(origin: link.origin, token: claim)
            }
            try await Task.sleep(for: .seconds(1.5))
        }
    }

    static func randomHex(_ count: Int) -> String {
        var bytes = [UInt8](repeating: 0, count: count)
        _ = SecRandomCopyBytes(kSecRandomDefault, count, &bytes)
        return bytes.map { String(format: "%02x", $0) }.joined()
    }
}
