import Foundation

/// A retry walks the tree again. Only committed records count as destinations,
/// so incomplete uploads can be retried even after restarting the app.
@MainActor
public struct FolderImport {
    public struct Progress {
        public fileprivate(set) var current = ""
        public fileprivate(set) var files = 0
        public fileprivate(set) var folders = 0
        public fileprivate(set) var skipped: [String] = []
        public fileprivate(set) var failed: [String] = []
    }

    public enum Destination {
        case missing, folder(String), conflict
    }

    /// Thrown by `createFolder` or `upload` for an item that a retry cannot help.
    public struct Skip: LocalizedError {
        public let reason: String
        public init(_ reason: String) { self.reason = reason }
        public var errorDescription: String? { reason }
    }

    public static func run(
        root: URL, parent: String,
        lookup: (String, String) -> Destination,
        createFolder: (String, String) throws -> String,
        upload: (URL, String) async throws -> Void,
        describe: (Error) -> String,
        update: (Progress) -> Void
    ) async {
        var progress = Progress()
        var pending = [(root, parent, root.lastPathComponent)]
        while let (url, parent, path) = pending.popLast() {
            progress.current = path
            update(progress)
            let name = url.lastPathComponent
            do {
                try Task.checkCancellation()
                let kind = try await Task.detached { try itemKind(url) }.value
                switch (kind, lookup(parent, name)) {
                case (.typeDirectory, let destination):
                    let id: String
                    switch destination {
                    case .missing:
                        id = try createFolder(parent, name)
                        progress.folders += 1
                    case .folder(let existing):
                        id = existing
                    case .conflict:
                        progress.skipped.append("\(path) — conflicting destination, including contents")
                        continue
                    }
                    let children = try await Task.detached {
                        try coordinatedRead(url, read: listing)
                    }.value
                    for child in children.sorted(by: { $0.lastPathComponent > $1.lastPathComponent }) {
                        pending.append((child, id, path + "/" + child.lastPathComponent))
                    }
                case (.typeRegular, .missing):
                    try await upload(url, parent)
                    progress.files += 1
                case (.typeRegular, _):
                    progress.skipped.append("\(path) — name already exists")
                default:
                    progress.skipped.append("\(path) — unsupported item")
                }
            } catch let skip as Skip {
                progress.skipped.append("\(path) — \(skip.reason)")
            } catch {
                progress.failed.append("\(path) — \(describe(error))")
                if Task.isCancelled { break }
            }
        }
        progress.current = ""
        update(progress)
    }
}

private let stubSuffix = ".icloud"

/// The type of an item. An evicted iCloud file may be only a `.name.icloud`
/// stub until a coordinated read fetches it: that is still a regular file.
private func itemKind(_ url: URL) throws -> FileAttributeType? {
    let manager = FileManager.default
    do {
        return try manager.attributesOfItem(atPath: url.path)[.type] as? FileAttributeType
    } catch {
        let stub = url.deletingLastPathComponent().appendingPathComponent("." + url.lastPathComponent + stubSuffix)
        guard manager.fileExists(atPath: stub.path) else { throw error }
        return .typeRegular
    }
}

/// A directory's entries without hidden files such as .DS_Store, and with
/// iCloud stubs replaced by the items they stand for.
private func listing(_ directory: URL) throws -> [URL] {
    var seen = Set<String>()
    return try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil).compactMap { entry in
        var name = entry.lastPathComponent
        if name.hasPrefix("."), name.hasSuffix(stubSuffix), name.count > stubSuffix.count + 1 {
            name = String(name.dropFirst().dropLast(stubSuffix.count))
        }
        guard !name.hasPrefix("."), seen.insert(name).inserted else { return nil }
        return name == entry.lastPathComponent ? entry : directory.appendingPathComponent(name)
    }
}

// File providers materialize remote items on coordinated reads. Never wait
// for a provider on the main thread or hold coordination during HTTP requests.
private func coordinatedRead<T>(_ url: URL, read: (URL) throws -> T) throws -> T {
    var error: NSError?
    var result: Result<T, Error>?
    NSFileCoordinator().coordinate(readingItemAt: url, options: [], error: &error) { local in
        result = Result { try read(local) }
    }
    if let error { throw error }
    guard let result else { throw CocoaError(.fileReadUnknown) }
    return try result.get()
}

private struct TooLarge: LocalizedError {
    var errorDescription: String? { "Maximum file size is 128 MiB." }
}

/// Stage one stable snapshot. Unlink the temporary copy as soon as it is
/// open so even an interrupted upload releases it when the handle closes.
private func snapshot(_ url: URL) throws -> FileHandle {
    let manager = FileManager.default
    if manager.isUbiquitousItem(at: url) {
        try manager.startDownloadingUbiquitousItem(at: url)
    }
    return try coordinatedRead(url) { local in
        let info = try local.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
        guard info.isRegularFile == true else { throw CocoaError(.fileReadUnsupportedScheme) }
        guard (info.fileSize ?? 0) <= 128 * 1024 * 1024 else { throw TooLarge() }
        let copy = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? manager.removeItem(at: copy) }
        try manager.copyItem(at: local, to: copy)
        return try FileHandle(forReadingFrom: copy)
    }
}

public func uploadEncryptedFile(_ url: URL, mime: String,
                                send: (String, Data) async throws -> Void) async throws -> String {
    let file = try await Task.detached { try snapshot(url) }.value
    defer { try? file.close() }
    let length = try file.seekToEnd()
    guard length <= 128 * 1024 * 1024 else { throw TooLarge() }
    try file.seek(toOffset: 0)
    let upload = try FileUpload(size: UInt32(length), mime: mime)
    struct Chunks: Decodable { let chunks: [String] }
    while let bytes = try file.read(upToCount: 4 * 1024 * 1024), !bytes.isEmpty {
        try Task.checkCancellation()
        let sealed = try upload.push(bytes: bytes)
        let manifest = try JSONDecoder().decode(Chunks.self, from: Data(upload.manifest().utf8))
        guard let hash = manifest.chunks.last else { throw URLError(.cannotDecodeContentData) }
        try await send(hash, sealed)
    }
    return try upload.manifest()
}
