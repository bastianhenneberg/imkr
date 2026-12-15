import Foundation
import ImkrCore
import Security

/// The pairing in the Keychain, for this device only: readable while it is
/// unlocked, never in a backup or on another device (Android keeps it in
/// the Keystore, with backups off, for the same reason).
struct KeychainPairingStore: PairingStore {
    private let service = "dev.imkr.app.pairing"
    private let account = "machine"

    private var query: [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
    }

    func load() throws -> Paired? {
        var asked = query
        asked[kSecReturnData as String] = true
        asked[kSecMatchLimit as String] = kSecMatchLimitOne
        var found: CFTypeRef?
        let status = SecItemCopyMatching(asked as CFDictionary, &found)
        if status == errSecItemNotFound {
            return nil
        }
        guard status == errSecSuccess, let data = found as? Data else {
            throw KeychainError(status: status)
        }
        return PairingCodec.decode(data)
    }

    func save(_ paired: Paired) throws {
        let data = try PairingCodec.encode(paired)
        let status = SecItemUpdate(query as CFDictionary, [kSecValueData as String: data] as CFDictionary)
        if status == errSecSuccess {
            return
        }
        guard status == errSecItemNotFound else {
            throw KeychainError(status: status)
        }
        var item = query
        item[kSecValueData as String] = data
        item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        let added = SecItemAdd(item as CFDictionary, nil)
        guard added == errSecSuccess else {
            throw KeychainError(status: added)
        }
    }

    func forget() throws {
        let status = SecItemDelete(query as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw KeychainError(status: status)
        }
    }
}

/// The Keychain refused, in its own words.
struct KeychainError: Error, CustomStringConvertible {
    let status: OSStatus

    var description: String {
        let words = SecCopyErrorMessageString(status, nil) as String? ?? "OSStatus \(status)"
        return "Keychain: \(words)"
    }
}
