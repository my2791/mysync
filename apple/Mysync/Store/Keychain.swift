import Foundation
import MysyncCore
import Security

/// The session (token and master key) between runs. It is kept in the iOS
/// Keychain and nowhere else, readable on this device only.
///
/// The apps share it: all name the same Keychain group first in their
/// entitlements (Mysync.entitlements; Mycontacts.entitlements for the
/// contacts and their extension, Myvault.entitlements for the vault and
/// its AutoFill extension), and an item saved without naming a group
/// goes to the first one. So signing in to one app signs the other in, and
/// signing out of one signs the other out.
enum Keychain {
    private static let group = "xyz.matasci.mysync.shared"

    private static let item: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "xyz.matasci.mysync",
        kSecAttrAccount as String: "session",
    ]

    private struct Stored: Codable {
        var server, username, token, masterKey: String
    }

    static func load() -> SessionInfo? {
        var query = item
        query[kSecReturnData as String] = true
        query[kSecReturnAttributes as String] = true
        var found: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &found) == errSecSuccess,
              let result = found as? [String: Any],
              let data = result[kSecValueData as String] as? Data,
              let stored = try? JSONDecoder().decode(Stored.self, from: data)
        else { return nil }
        let info = SessionInfo(server: stored.server, username: stored.username, token: stored.token, masterKey: stored.masterKey)
        // A session kept before the apps shared one is in this app's own
        // group, where the other app cannot see it: move it.
        if let kept = result[kSecAttrAccessGroup as String] as? String, !kept.hasSuffix(group) {
            try? save(info)
        }
        return info
    }

    static func save(_ info: SessionInfo) throws {
        let stored = Stored(server: info.server, username: info.username, token: info.token, masterKey: info.masterKey)
        var fresh = item
        fresh[kSecValueData as String] = try JSONEncoder().encode(stored)
        fresh[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        clear()
        let status = SecItemAdd(fresh as CFDictionary, nil)
        guard status == errSecSuccess else {
            throw NSError(domain: NSOSStatusErrorDomain, code: Int(status), userInfo: [
                NSLocalizedDescriptionKey: "The sign-in could not be kept in the Keychain (\(status)).",
            ])
        }
    }

    /// Signing out: nothing of the session stays on the device, in either group.
    static func clear() {
        while SecItemDelete(item as CFDictionary) == errSecSuccess {}
    }
}

/// The mysync apps, as the account screen names them.
enum SyncedApp: String, CaseIterable, Codable {
    case notes, vault, tasks, contacts, repos, files, books, recipes, finance

    var name: String {
        switch self {
        case .notes: "Notes"
        case .vault: "Passwords"
        case .tasks: "Tasks"
        case .contacts: "Contacts"
        case .repos: "Repos"
        case .finance: "Finance"
        case .files: "Files"
        case .books: "Books"
        case .recipes: "Recipes"
        }
    }
}

/// When each app last synced on this device, so that the account screen of
/// every app can say it for all of them, as the web's account page does. In
/// the Keychain because it is the one place the apps share.
enum SyncTimes {
    private static let item: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "xyz.matasci.mysync",
        kSecAttrAccount as String: "synced",
    ]

    private struct Synced: Codable {
        /// "username@server": a time from another account is not this one's.
        var account: String
        var at: Date
    }

    private static func accountOf(_ info: SessionInfo) -> String { "\(info.username)@\(info.server)" }

    private static func all() -> [SyncedApp: Synced] {
        var query = item
        query[kSecReturnData as String] = true
        var found: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &found) == errSecSuccess,
              let data = found as? Data,
              let all = try? JSONDecoder().decode([SyncedApp: Synced].self, from: data)
        else { return [:] }
        return all
    }

    /// When each app last synced for this account; an app missing has not yet.
    static func load(for info: SessionInfo) -> [SyncedApp: Date] {
        all().filter { $0.value.account == accountOf(info) }.mapValues(\.at)
    }

    static func save(_ app: SyncedApp, at: Date, for info: SessionInfo) {
        var all = all()
        all[app] = Synced(account: accountOf(info), at: at)
        guard let data = try? JSONEncoder().encode(all) else { return }
        if SecItemUpdate(item as CFDictionary, [kSecValueData as String: data] as CFDictionary) == errSecItemNotFound {
            var fresh = item
            fresh[kSecValueData as String] = data
            fresh[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            SecItemAdd(fresh as CFDictionary, nil)
        }
    }

    /// Signing out, which is of every app.
    static func clear() {
        while SecItemDelete(item as CFDictionary) == errSecSuccess {}
    }
}
