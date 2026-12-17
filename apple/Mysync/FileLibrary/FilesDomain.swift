import CryptoKit
import FileProvider
import MysyncCore
import Security

enum FilesDomain {
    static func domain(_ info: SessionInfo) -> NSFileProviderDomain {
        let hash = SHA256.hash(data: Data((info.server + "\0" + info.username).utf8))
        let id = hash.map { String(format: "%02x", $0) }.joined()
        return NSFileProviderDomain(identifier: NSFileProviderDomainIdentifier(id), displayName: "myfiles")
    }

    // The app and extension share a one-shot request per account.
    static func rescanMarker(_ domain: NSFileProviderDomain) throws -> URL {
        guard let group = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: "group.xyz.matasci.myfiles"
        ) else { throw NSFileProviderError(.providerNotFound) }
        return group.appendingPathComponent("rescan-" + domain.identifier.rawValue)
    }

    // The shared session allows background sync after first unlock. Gate the
    // provider separately without changing that policy for the other apps.
    private static let gate: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "xyz.matasci.myfiles",
        kSecAttrAccount as String: "provider",
    ]

    static func enable(_ info: SessionInfo) throws {
        let value = Data(SHA256.hash(data: Data(info.token.utf8)))
        var status = SecItemUpdate(gate as CFDictionary, [kSecValueData as String: value] as CFDictionary)
        if status == errSecItemNotFound {
            var item = gate
            item[kSecValueData as String] = value
            item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
            status = SecItemAdd(item as CFDictionary, nil)
        }
        // The gate cannot be written while the device is locked (a background
        // launch). The next time the app comes to front it is written again.
        guard status == errSecSuccess || status == errSecInteractionNotAllowed else { throw NSFileProviderError(.notAuthenticated) }
    }

    static func disable() {
        SecItemDelete(gate as CFDictionary)
    }

    static func session(for id: NSFileProviderDomainIdentifier) throws -> SessionInfo {
        try Task.checkCancellation()
        var query = gate
        query[kSecReturnData as String] = true
        var result: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let info = Keychain.load(), !info.token.isEmpty, !info.masterKey.isEmpty,
              result as? Data == Data(SHA256.hash(data: Data(info.token.utf8))),
              domain(info).identifier == id else { throw NSFileProviderError(.notAuthenticated) }
        return info
    }
}
