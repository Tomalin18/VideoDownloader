// LAN-first direct access (PR-2c #49): the pure trust and routing decisions.
// The TLS handshake, Bonjour discovery and local-network permission prompt are
// validated on device; these tests cover the logic the app relies on around them.

import CryptoKit
import XCTest
@testable import Reelden

final class LanAccessTests: XCTestCase {
    private func sha256Hex(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    func testFingerprintIsLowercaseHexSha256() {
        let der = Data("a certificate".utf8)
        XCTAssertEqual(LanAccess.fingerprint(ofCertificate: der), sha256Hex(der))
        XCTAssertEqual(LanAccess.fingerprint(ofCertificate: der).count, 64)
    }

    func testPinMatchesIsCaseInsensitiveAndFailsClosed() {
        let der = Data("leaf".utf8)
        let pin = sha256Hex(der)
        XCTAssertTrue(LanAccess.pinMatches(leafDER: der, pinned: pin))
        XCTAssertTrue(LanAccess.pinMatches(leafDER: der, pinned: pin.uppercased()))
        XCTAssertFalse(LanAccess.pinMatches(leafDER: der, pinned: ""), "a blank pin never matches")
        XCTAssertFalse(LanAccess.pinMatches(leafDER: Data("other".utf8), pinned: pin))
    }

    func testCandidatesListNameThenAddressesBracketingIPv6() {
        let descriptor = LanDescriptor(
            fingerprint: "ab", service: "_reelden._tcp", name: "reelden-x.local",
            port: 8443, addresses: ["192.168.1.9", "fd00::1"]
        )
        XCTAssertEqual(LanAccess.candidates(descriptor), [
            "https://reelden-x.local:8443",
            "https://192.168.1.9:8443",
            "https://[fd00::1]:8443",
        ])
    }

    func testCandidatesAreEmptyWithoutAUsablePort() {
        let descriptor = LanDescriptor(
            fingerprint: "ab", service: "_reelden._tcp", name: "reelden-x.local",
            port: 0, addresses: ["192.168.1.9"]
        )
        XCTAssertTrue(LanAccess.candidates(descriptor).isEmpty)
    }

    func testRouteNeverLeavesTheAppUnreachable() {
        // Permission denied → remote, whatever the LAN state (design point d).
        XCTAssertEqual(LanAccess.route(permitted: false, connectedOrigin: "https://x:8443", pinMatched: true), .remote)
        // Connected and pinned → use the LAN origin.
        XCTAssertEqual(
            LanAccess.route(permitted: true, connectedOrigin: "https://x:8443", pinMatched: true),
            .lan(origin: "https://x:8443")
        )
        // Connected but the pin no longer matches → refresh, then remote (design point c).
        XCTAssertEqual(
            LanAccess.route(permitted: true, connectedOrigin: "https://x:8443", pinMatched: false),
            .refreshThenRemote
        )
        // No LAN candidate connected → remote.
        XCTAssertEqual(LanAccess.route(permitted: true, connectedOrigin: nil, pinMatched: false), .remote)
    }

    func testDescriptorDecodesTheHostPayload() throws {
        let json = Data("""
        {"fingerprint":"deadbeef","service":"_reelden._tcp","name":"reelden-x.local","port":8443,"addresses":["192.168.1.9"]}
        """.utf8)
        let descriptor = try JSONDecoder().decode(LanDescriptor.self, from: json)
        XCTAssertEqual(descriptor, LanDescriptor(
            fingerprint: "deadbeef", service: "_reelden._tcp", name: "reelden-x.local",
            port: 8443, addresses: ["192.168.1.9"]
        ))
    }

    func testPinStoreRoundTrips() {
        // The in-memory fake stands in for the Keychain-backed store on CI.
        final class FakePins: PinStoring {
            var store: [String: String] = [:]
            func pin(forOrigin origin: String) -> String? { store[origin] }
            func setPin(_ pin: String, forOrigin origin: String) { store[origin] = pin }
            func removePin(forOrigin origin: String) { store[origin] = nil }
        }
        let pins: PinStoring = FakePins()
        XCTAssertNil(pins.pin(forOrigin: "https://host"))
        pins.setPin("deadbeef", forOrigin: "https://host")
        XCTAssertEqual(pins.pin(forOrigin: "https://host"), "deadbeef")
        pins.removePin(forOrigin: "https://host")
        XCTAssertNil(pins.pin(forOrigin: "https://host"))
    }
}
