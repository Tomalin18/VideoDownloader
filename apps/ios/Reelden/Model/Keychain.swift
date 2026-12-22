// Where a paired host's device sign-in token is kept.
//
// The token is the value of the `__Host-video-device` cookie: a 180-day bearer
// credential for the user's computer. It belongs in the Keychain, not in
// UserDefaults (which is an unencrypted plist, readable from a file backup or an
// unlocked device). Earlier builds stored it inline in the App Group defaults;
// `HostStore` migrates those out on first launch and strips the plaintext.
//
// On iOS the item lives in the App Group's keychain access group so the share
// extension reads the same token (an app group identifier is a valid keychain
// access group for a process that holds the matching app-group entitlement). It
// is marked `AfterFirstUnlockThisDeviceOnly`: readable in the background after the
// first unlock, never synced to iCloud and never restored onto another device. On
// macOS the data-protection keychain is used with no access group (the Mac
// library app is its own keychain owner and has no share extension).

import Foundation
import Security

/// Reads and writes paired-host sign-in tokens. A protocol so `HostStore`'s
/// migration and persistence can be unit-tested with an in-memory fake, without
/// touching the real Keychain.
protocol TokenStoring {
    func token(forOrigin origin: String) -> String?
    func setToken(_ token: String, forOrigin origin: String)
    func removeToken(forOrigin origin: String)
}

/// Keychain-backed `TokenStoring` (one generic-password item per host origin).
struct KeychainTokenStore: TokenStoring {
    private static let service = "app.reelden.device-token"

    #if os(iOS)
    private static let accessGroup: String? = "group.app.reelden.mobile"
    #else
    private static let accessGroup: String? = nil
    #endif

    private func query(_ origin: String) -> [String: Any] {
        var query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: origin,
        ]
        if let group = Self.accessGroup {
            query[kSecAttrAccessGroup as String] = group
        }
        #if os(macOS)
        query[kSecUseDataProtectionKeychain as String] = true
        #endif
        return query
    }

    func token(forOrigin origin: String) -> String? {
        var query = query(origin)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data,
              let token = String(data: data, encoding: .utf8) else {
            return nil
        }
        return token
    }

    func setToken(_ token: String, forOrigin origin: String) {
        let data = Data(token.utf8)
        let query = query(origin)
        let update: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let status = SecItemUpdate(query as CFDictionary, update as CFDictionary)
        if status == errSecItemNotFound {
            var insert = query
            insert[kSecValueData as String] = data
            insert[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            SecItemAdd(insert as CFDictionary, nil)
        }
    }

    func removeToken(forOrigin origin: String) {
        SecItemDelete(query(origin) as CFDictionary)
    }
}

/// Reads and writes a paired host's pinned LAN certificate fingerprint (PR-2c
/// #49). A protocol so callers can be unit-tested with an in-memory fake.
protocol PinStoring {
    func pin(forOrigin origin: String) -> String?
    func setPin(_ pin: String, forOrigin origin: String)
    func removePin(forOrigin origin: String)
}

/// Keychain-backed `PinStoring`, kept separate from the sign-in token (its own
/// service) but sharing the token store's access-group and protection rules: the
/// fingerprint is not secret, but it lives beside the token so the share
/// extension sees the same pin and it is cleared with the device on unpairing.
struct KeychainPinStore: PinStoring {
    private static let service = "app.reelden.lan-pin"

    #if os(iOS)
    private static let accessGroup: String? = "group.app.reelden.mobile"
    #else
    private static let accessGroup: String? = nil
    #endif

    private func query(_ origin: String) -> [String: Any] {
        var query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: origin,
        ]
        if let group = Self.accessGroup {
            query[kSecAttrAccessGroup as String] = group
        }
        #if os(macOS)
        query[kSecUseDataProtectionKeychain as String] = true
        #endif
        return query
    }

    func pin(forOrigin origin: String) -> String? {
        var query = query(origin)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data,
              let pin = String(data: data, encoding: .utf8) else {
            return nil
        }
        return pin
    }

    func setPin(_ pin: String, forOrigin origin: String) {
        let data = Data(pin.utf8)
        let query = query(origin)
        let update: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let status = SecItemUpdate(query as CFDictionary, update as CFDictionary)
        if status == errSecItemNotFound {
            var insert = query
            insert[kSecValueData as String] = data
            insert[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            SecItemAdd(insert as CFDictionary, nil)
        }
    }

    func removePin(forOrigin origin: String) {
        SecItemDelete(query(origin) as CFDictionary)
    }
}
