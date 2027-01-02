import Foundation

/// A retry walks the tree again. Only committed records count as destinations,
/// so incomplete uploads can be retried even after restarting the app.
@MainActor
public struct FolderImport {
    public struct Progress {
        public fileprivate(set) var current = ""
        public fileprivate(set) var scanning = true
        public fileprivate(set) var total = 0
        public fileprivate(set) var processed = 0
        public fileprivate(set) var totalBytes: Int64? = 0
        public fileprivate(set) var processedBytes: Int64 = 0
        public fileprivate(set) var currentBytes: Int64 = 0
        public fileprivate(set) var files = 0
        public fileprivate(set) var folders = 0
        public fileprivate(set) var skipped: [String] = []
        public fileprivate(set) var failed: [String] = []

        /// Use file counts when a provider has yet to reveal cloud item sizes.
        public func fraction(currentFile: Double) -> Double {
            if let totalBytes, totalBytes > 0 {
                return (Double(processedBytes) + Double(currentBytes) * currentFile) / Double(totalBytes)
            }
            return (Double(processed) + currentFile) / Double(max(1, total))
        }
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
        // Discover files before sending so progress has a stable denominator.
        // Only URLs and destinations are queued, never file contents.
        var files: [(URL, String, String, Int64)] = []
        // Publishing the growing skip list on every existing item would
        // copy the entire list on the next append during a large retry.
        var nextScanUpdate = Date.distantPast
        while let (url, parent, path) = pending.popLast() {
            if Date() >= nextScanUpdate {
                progress.current = path
                update(progress)
                nextScanUpdate = Date().addingTimeInterval(0.2)
            }
            let name = url.lastPathComponent
            do {
                try Task.checkCancellation()
                let (kind, size) = try await Task.detached { try itemInfo(url) }.value
                try Task.checkCancellation()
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
                        try coordinatedRead(url, read: listing).sorted { $0.lastPathComponent > $1.lastPathComponent }
                    }.value
                    try Task.checkCancellation()
                    for child in children {
                        pending.append((child, id, path + "/" + child.lastPathComponent))
                    }
                case (.typeRegular, .missing):
                    files.append((url, parent, path, size ?? 0))
                    if let sum = progress.totalBytes, let size, size >= 0, size <= Int64.max - sum {
                        progress.totalBytes = sum + size
                    } else {
                        progress.totalBytes = nil
                    }
                    progress.total += 1
                case (.typeRegular, _):
                    progress.skipped.append("\(path) — name already exists")
                default:
                    progress.skipped.append("\(path) — unsupported item")
                }
            } catch let skip as Skip {
                progress.skipped.append("\(path) — \(skip.reason)")
            } catch {
                if Task.isCancelled { break }
                progress.failed.append("\(path) — \(describe(error))")
            }
        }
        progress.scanning = false
        for (url, parent, path, size) in files {
            if Task.isCancelled { break }
            progress.currentBytes = size
            progress.current = path
            update(progress)
            do {
                guard case .missing = lookup(parent, url.lastPathComponent) else {
                    throw Skip("name already exists")
                }
                try await upload(url, parent)
                progress.files += 1
            } catch let skip as Skip {
                progress.skipped.append("\(path) — \(skip.reason)")
            } catch {
                if Task.isCancelled { break }
                progress.failed.append("\(path) — \(describe(error))")
            }
            if progress.totalBytes != nil { progress.processedBytes += size }
            progress.processed += 1
        }
        progress.currentBytes = 0
        progress.current = ""
        update(progress)
    }
}

private let stubSuffix = ".icloud"

/// The type of an item. An evicted iCloud file may be only a `.name.icloud`
/// stub until a coordinated read fetches it: that is still a regular file.
private func itemInfo(_ url: URL) throws -> (FileAttributeType?, Int64?) {
    let manager = FileManager.default
    do {
        let attributes = try manager.attributesOfItem(atPath: url.path)
        return (attributes[.type] as? FileAttributeType, (attributes[.size] as? NSNumber)?.int64Value)
    } catch {
        let stub = url.deletingLastPathComponent().appendingPathComponent("." + url.lastPathComponent + stubSuffix)
        guard manager.fileExists(atPath: stub.path) else { throw error }
        return (.typeRegular, nil)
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

private let maxFileSize: UInt64 = 256 * 1024 * 1024 * 1024

private struct TooLarge: LocalizedError {
    var errorDescription: String? { "Maximum file size is 256 GiB." }
}

/// Fetches the file if it is in the cloud and opens it. The handle stays
/// readable after coordination ends, so no second full-size copy is staged.
private func openForUpload(_ url: URL) throws -> FileHandle {
    let manager = FileManager.default
    if manager.isUbiquitousItem(at: url) {
        try manager.startDownloadingUbiquitousItem(at: url)
    }
    return try coordinatedRead(url) { local in
        let info = try local.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
        guard info.isRegularFile == true else { throw CocoaError(.fileReadUnsupportedScheme) }
        guard UInt64(info.fileSize ?? 0) <= maxFileSize else { throw TooLarge() }
        return try FileHandle(forReadingFrom: local)
    }
}

/// Seals a file chunk by chunk and hands each to `send`, with its digest;
/// gives the file's manifest when all are sent. The chunks are on the
/// server before any file names them, and it keeps what it has until a
/// device asks otherwise: so `send` writes each digest down and stores it
/// before the chunk goes (`Replica.beginUpload`, `uploadSends`), and the
/// caller ends the upload however this returns (`endUpload`), for what a
/// stopped one has sent to be removed again.
public func uploadEncryptedFile(_ url: URL, mime: String,
                                send: (String, Data) async throws -> Void,
                                progress: (Double) async -> Void = { _ in }) async throws -> String {
    let file = try await Task.detached { try openForUpload(url) }.value
    defer { try? file.close() }
    let length = try file.seekToEnd()
    guard length <= maxFileSize else { throw TooLarge() }
    try file.seek(toOffset: 0)
    let upload = try FileUpload(size: length, mime: mime)
    var sent: UInt64 = 0
    while sent < length {
        try Task.checkCancellation()
        let count = Int(min(length - sent, 4 * 1024 * 1024))
        var bytes = Data()
        while bytes.count < count {
            guard let part = try file.read(upToCount: count - bytes.count), !part.isEmpty else {
                throw URLError(.cannotDecodeContentData)
            }
            bytes.append(part)
        }
        let sealed = try upload.push(bytes: bytes)
        guard let hash = upload.lastHash() else { throw URLError(.cannotDecodeContentData) }
        try await send(hash, sealed)
        sent += UInt64(count)
        await progress(Double(sent) / Double(length))
    }
    // The file changed size while it was read: what was sent is not it.
    guard try file.seekToEnd() == length else { throw URLError(.cannotDecodeContentData) }
    return try upload.manifest()
}
