import CryptoKit
import Foundation
import MysyncCore

/// The replica already journals completed items and abandoned chunks. A single
/// bookmark is enough to rebuild the remaining queue without saving filenames.
/// Bind it to the current login, including across sign-out in a sibling app.
struct SavedImport: Codable {
    let bookmark: Data
    let parent: String
    var paused: Bool

    init(root: URL, parent: String) throws {
        bookmark = try root.bookmarkData(options: .minimalBookmark, includingResourceValuesForKeys: nil, relativeTo: nil)
        self.parent = parent
        paused = false
    }

    func resolve() throws -> URL {
        var stale = false
        return try URL(resolvingBookmarkData: bookmark, options: [], relativeTo: nil, bookmarkDataIsStale: &stale)
    }

    private static var file: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("FolderImport", isDirectory: true).appendingPathComponent("pending")
    }

    private static func key(_ info: SessionInfo) -> SymmetricKey {
        HKDF<SHA256>.deriveKey(inputKeyMaterial: SymmetricKey(data: Data(info.token.utf8)),
                               salt: Data(info.server.utf8), info: Data(("myfiles-import/" + info.username).utf8),
                               outputByteCount: 32)
    }

    func save(_ info: SessionInfo) throws {
        var directory = Self.file.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try directory.setResourceValues(values)
        let box = try AES.GCM.seal(JSONEncoder().encode(self), using: Self.key(info))
        guard let bytes = box.combined else { throw CocoaError(.fileWriteUnknown) }
        try bytes.write(to: Self.file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }

    static func load(_ info: SessionInfo) throws -> Self? {
        guard FileManager.default.fileExists(atPath: file.path) else { return nil }
        let box = try AES.GCM.SealedBox(combined: Data(contentsOf: file))
        guard let bytes = try? AES.GCM.open(box, using: key(info)) else {
            clear()
            return nil
        }
        return try JSONDecoder().decode(Self.self, from: bytes)
    }

    static func clear() { try? FileManager.default.removeItem(at: file) }
}
