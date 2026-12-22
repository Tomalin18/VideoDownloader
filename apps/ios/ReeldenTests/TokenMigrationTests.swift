// The device sign-in token moved from UserDefaults (plaintext) to the Keychain.
// These tests drive HostStore with an injected in-memory token store and a
// throwaway UserDefaults suite, so the migration and persistence are verified
// without touching the real Keychain.

import XCTest
@testable import Reelden

final class TokenMigrationTests: XCTestCase {
    /// In-memory stand-in for the Keychain.
    private final class FakeTokens: TokenStoring {
        var store: [String: String] = [:]
        func token(forOrigin origin: String) -> String? { store[origin] }
        func setToken(_ token: String, forOrigin origin: String) { store[origin] = token }
        func removeToken(forOrigin origin: String) { store[origin] = nil }
    }

    private func freshDefaults() -> UserDefaults {
        let suite = "test.reelden.tokens.\(UUID().uuidString)"
        return UserDefaults(suiteName: suite)!
    }

    private let tokenA = String(repeating: "a", count: 64)
    private let tokenB = String(repeating: "b", count: 64)

    /// A legacy install: tokens are stored inline in the App Group defaults. On
    /// load they must move to the Keychain, the hosts must keep their tokens in
    /// memory, and the on-disk list must no longer carry any plaintext token.
    func testLegacyPlaintextTokensMigrateToKeychainAndAreStripped() {
        let defaults = freshDefaults()
        defaults.set([
            ["origin": "https://a.example.ts.net:8443", "token": tokenA],
            ["origin": "https://b.example", "token": tokenB],
        ], forKey: "hosts")
        defaults.set("https://b.example", forKey: "lastHost")

        let tokens = FakeTokens()
        let store = HostStore(defaults: defaults, tokens: tokens)

        // Moved into the Keychain with the right values.
        XCTAssertEqual(tokens.token(forOrigin: "https://a.example.ts.net:8443"), tokenA)
        XCTAssertEqual(tokens.token(forOrigin: "https://b.example"), tokenB)

        // Still usable in memory, order and current preserved.
        XCTAssertEqual(store.hosts.count, 2)
        XCTAssertEqual(store.current?.origin, "https://b.example")
        XCTAssertEqual(store.hosts.first(where: { $0.origin == "https://b.example" })?.token, tokenB)

        // No plaintext token remains in UserDefaults.
        let stored = defaults.array(forKey: "hosts") as? [[String: String]] ?? []
        XCTAssertEqual(stored.count, 2)
        for entry in stored {
            XCTAssertNotNil(entry["origin"])
            XCTAssertNil(entry["token"], "a plaintext token must not survive migration")
        }
    }

    /// A migrated install: UserDefaults holds origin-only entries and the tokens
    /// come back from the Keychain.
    func testTokensAreReadFromKeychainOnFreshLoad() {
        let defaults = freshDefaults()
        defaults.set([["origin": "https://c.example"]], forKey: "hosts")
        let tokens = FakeTokens()
        tokens.store["https://c.example"] = tokenA
        let store = HostStore(defaults: defaults, tokens: tokens)
        XCTAssertEqual(store.hosts.count, 1)
        XCTAssertEqual(store.hosts.first?.token, tokenA)
    }

    /// A host whose token cannot be recovered (never migrated and absent from the
    /// Keychain) is dropped so it is re-paired, not kept half-signed-in.
    func testHostWithNoRecoverableTokenIsDropped() {
        let defaults = freshDefaults()
        defaults.set([["origin": "https://d.example"]], forKey: "hosts")
        let store = HostStore(defaults: defaults, tokens: FakeTokens())
        XCTAssertTrue(store.hosts.isEmpty)
    }

    /// Pairing a host writes its token to the Keychain only; forgetting it clears
    /// the token, and never writes a plaintext token to UserDefaults.
    func testSaveAndRemoveKeepTokensOnlyInTheKeychain() {
        let defaults = freshDefaults()
        let tokens = FakeTokens()
        let store = HostStore(defaults: defaults, tokens: tokens)

        let host = Host(origin: "https://e.example", token: tokenA)
        store.save(host)
        XCTAssertEqual(tokens.token(forOrigin: "https://e.example"), tokenA)
        let stored = defaults.array(forKey: "hosts") as? [[String: String]] ?? []
        XCTAssertEqual(stored.first?["origin"], "https://e.example")
        XCTAssertNil(stored.first?["token"], "save must not write a plaintext token")

        store.remove(host)
        XCTAssertNil(tokens.token(forOrigin: "https://e.example"), "remove clears the Keychain token")
        XCTAssertTrue((defaults.array(forKey: "hosts") as? [[String: String]] ?? []).isEmpty)
    }

    /// The demo host's sentinel token is derived, never written to the token store.
    func testDemoHostTokenIsNotPersistedToTheKeychain() {
        let defaults = freshDefaults()
        let tokens = FakeTokens()
        let store = HostStore(defaults: defaults, tokens: tokens)
        store.save(Demo.host)
        XCTAssertEqual(store.hosts.first?.token, Demo.token)
        XCTAssertNil(tokens.token(forOrigin: Demo.origin), "the demo sentinel must not touch the token store")

        // Reloads back to the derived token without any stored secret.
        let reloaded = HostStore(defaults: defaults, tokens: tokens)
        XCTAssertEqual(reloaded.hosts.first(where: { $0.origin == Demo.origin })?.token, Demo.token)
    }
}
