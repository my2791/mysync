import Foundation
import MysyncCore

/// What the extension keeps on disk, and all it keeps: which chunks its
/// uploads have sent, as the core's own sealed records. The extension
/// works on a copy of the account in memory (ProviderStore) and iOS stops
/// it when it likes. An upload it is stopped on, or one that fails, has
/// left chunks on the server that no file names, and the server keeps a
/// chunk until a device asks otherwise. So each is written here before it
/// is sent, and the next replica is made from what is here: after a sync
/// it knows what is left to remove (`Transaction.reclaim`).
struct UploadJournal {
    /// A small file for each record. One is written for every chunk; the
    /// core keeps a record short however large the upload.
    let folder: URL

    init(folder: URL) {
        self.folder = folder
    }

    /// An account's, by its domain, in the extension's own Application Support.
    init?(domain: String) {
        guard let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first else {
            return nil
        }
        self.init(folder: support.appendingPathComponent("uploads-" + domain, isDirectory: true))
    }

    /// Where a record is kept: a file named after it.
    private func place(of key: String) -> URL? {
        key.addingPercentEncoding(withAllowedCharacters: .alphanumerics).map { folder.appendingPathComponent($0) }
    }

    /// Everything stored so far, for `Replica(masterKey:records:)`.
    func all() -> [StoredRecord] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        return names.compactMap { name -> StoredRecord? in
            guard !name.hasPrefix("."), let key = name.removingPercentEncoding,
                  let value = try? String(contentsOf: folder.appendingPathComponent(name), encoding: .utf8) else {
                return nil
            }
            return StoredRecord(key: key, value: value)
        }
    }

    /// Stores what the replica's uploads have changed since the last call,
    /// and throws where that fails. A record that could not be removed is
    /// read again by the next replica, which finds nothing left to do for it.
    func save(_ replica: Replica) throws {
        let changes = try replica.drainRemovals()
        if changes.isEmpty { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        for change in changes {
            guard let file = place(of: change.key) else { throw CocoaError(.fileWriteInvalidFileName) }
            if let value = change.value {
                try Data(value.utf8).write(to: file, options: .atomic)
            } else if FileManager.default.fileExists(atPath: file.path) {
                try FileManager.default.removeItem(at: file)
            }
        }
    }

    /// Forgets everything: what is here cannot be read with the account's key.
    func clear() {
        try? FileManager.default.removeItem(at: folder)
    }

    // The uploads under way in this process. A replica made from the
    // records while one runs, by another instance of the extension, takes
    // its list for that of an upload that stopped: it must not have the
    // server remove what a running upload has sent.
    private final class Running: @unchecked Sendable {
        let lock = NSLock()
        var uploads = Set<String>()
    }

    private static let underWay = Running()

    /// Notes that an upload is under way under this name, or that it is over.
    static func mark(_ upload: String, running: Bool) {
        underWay.lock.lock()
        defer { underWay.lock.unlock() }
        if running {
            underWay.uploads.insert(upload)
        } else {
            underWay.uploads.remove(upload)
        }
    }

    /// Whether a list of chunks is that of an upload under way here. The
    /// core names a list as its upload, with a number after a dot for each
    /// further one that a long upload fills.
    static func isRunning(list: String) -> Bool {
        underWay.lock.lock()
        defer { underWay.lock.unlock() }
        return underWay.uploads.contains { list == $0 || list.hasPrefix($0 + ".") }
    }
}
