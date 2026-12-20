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
///
/// Beside an upload's records is the id of the file it was made into,
/// from before the server is asked to take that file: the answer may be
/// lost, and then only the server can say whether the chunks are a
/// file's (`note(upload:file:)`).
struct UploadJournal {
    private static let recordPrefix = "removal:"
    private static let filePrefix = "file-"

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

    /// Every record stored so far, for `Replica(masterKey:records:)`.
    func all() -> [StoredRecord] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        return names.compactMap { name -> StoredRecord? in
            guard !name.hasPrefix("."), let key = name.removingPercentEncoding, key.hasPrefix(Self.recordPrefix),
                  let value = try? String(contentsOf: folder.appendingPathComponent(name), encoding: .utf8) else {
                return nil
            }
            return StoredRecord(key: key, value: value)
        }
    }

    /// An upload's name from that of one of its lists: the core names a
    /// list as its upload, with a number after a dot for each further one
    /// that a long upload fills.
    static func upload(of list: String) -> String {
        String(list.prefix { $0 != "." })
    }

    private func association(of upload: String) -> URL? {
        upload.addingPercentEncoding(withAllowedCharacters: .alphanumerics).map {
            folder.appendingPathComponent(Self.filePrefix + $0)
        }
    }

    /// Writes down which file an upload is made into, before the server is
    /// asked to take that file. If its answer is lost, what the upload
    /// sent is still listed here as if it had stopped; whether the server
    /// has the file is then asked before anything is removed (`reclaim`).
    func note(upload: String, file id: String) throws {
        // An upload that sent nothing has nothing listed to ask about.
        let lists = all().map { Self.upload(of: String($0.key.dropFirst(Self.recordPrefix.count))) }
        guard lists.contains(upload) else { return }
        guard let place = association(of: upload) else { throw CocoaError(.fileWriteInvalidFileName) }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try Data(id.utf8).write(to: place, options: .atomic)
    }

    /// The file the upload of a list was made into, if it got that far.
    func file(of list: String) -> String? {
        guard let place = association(of: Self.upload(of: list)) else { return nil }
        return try? String(contentsOf: place, encoding: .utf8)
    }

    /// Forgets the files of uploads that have no list left.
    private func sweep() {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        let listed = Set(names.compactMap { name -> String? in
            guard let key = name.removingPercentEncoding, key.hasPrefix(Self.recordPrefix) else { return nil }
            return Self.upload(of: String(key.dropFirst(Self.recordPrefix.count)))
        })
        for name in names where name.hasPrefix(Self.filePrefix) {
            guard let upload = String(name.dropFirst(Self.filePrefix.count)).removingPercentEncoding,
                  !listed.contains(upload) else { continue }
            try? FileManager.default.removeItem(at: folder.appendingPathComponent(name))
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
        if changes.contains(where: { $0.value == nil }) { sweep() }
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
        return underWay.uploads.contains(upload(of: list))
    }
}
