import Foundation
import MysyncCore
#if canImport(FoundationNetworking)
import FoundationNetworking
#else
import UniformTypeIdentifiers
#endif

/// The core seals/authenticates one chunk at a time. Never send a manifest
/// (which includes the file key) outside the encrypted replica.
struct FileTransfer {
    let authorize: () throws -> SessionInfo

    private func transfer(_ hash: String, body: Data? = nil) async throws -> Data {
        try Task.checkCancellation()
        let info = try authorize()
        guard hash.utf8.count == 64, hash.allSatisfy({ $0.isHexDigit }),
              let url = credentialURL(info.server + "/v1/objects/" + hash) else {
            throw URLError(.cannotDecodeContentData)
        }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData)
        request.httpMethod = body == nil ? "GET" : "POST"
        request.httpBody = body
        request.setValue("Bearer " + info.token, forHTTPHeaderField: "Authorization")
        let (data, response) = try await credentialData(for: request)
        try Task.checkCancellation()
        _ = try authorize()
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        if status == 401 { throw URLError(.userAuthenticationRequired) }
        guard (200..<300).contains(status) else { throw URLError(.badServerResponse) }
        return data
    }

    /// `sending` is told each chunk's digest before the chunk goes: the
    /// server keeps what it is sent until a device asks otherwise, so the
    /// caller writes the digest down, and stores it, first (`Transaction.create`).
    func upload(_ url: URL, name: String, expectedSize: Int64? = nil,
                sending: (String) throws -> Void = { _ in }) async throws -> Any {
        _ = try authorize()
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        let length = try file.seekToEnd()
        guard length <= 256 * 1024 * 1024 * 1024 else { throw CocoaError(.fileReadTooLarge) }
        if let expectedSize, expectedSize != length { throw CocoaError(.fileReadCorruptFile) }
        try file.seek(toOffset: 0)
        #if canImport(UniformTypeIdentifiers)
        let mime = UTType(filenameExtension: (name as NSString).pathExtension)?.preferredMIMEType ?? "application/octet-stream"
        #else
        let mime = "application/octet-stream"
        #endif
        let upload = try FileUpload(size: length, mime: mime)
        var sent: UInt64 = 0
        while sent < length {
            let count = Int(min(length - sent, 4 * 1024 * 1024))
            var bytes = Data()
            while bytes.count < count {
                guard let part = try file.read(upToCount: count - bytes.count), !part.isEmpty else {
                    throw CocoaError(.fileReadCorruptFile)
                }
                bytes.append(part)
            }
            let sealed = try upload.push(bytes: bytes)
            guard let hash = upload.lastHash() else { throw URLError(.cannotDecodeContentData) }
            try sending(hash)
            _ = try await transfer(hash, body: sealed)
            sent += UInt64(count)
        }
        guard try file.offset() == length else { throw CocoaError(.fileReadCorruptFile) }
        _ = try authorize()
        return try JSONSerialization.jsonObject(with: Data(upload.manifest().utf8))
    }

    /// `manifest` is the replica's `fileManifest` for the file.
    func download(_ manifest: String, write: (Data) throws -> Void) async throws {
        _ = try authorize()
        let reader = try FileDownload(manifest: manifest)
        let data = try JSONDecoder().decode(LibraryItem.Manifest.self, from: Data(manifest.utf8))
        var count = 0
        for (index, hash) in data.chunks.enumerated() {
            let sealed = try await transfer(hash)
            let bytes = try reader.read(index: UInt32(index), bytes: sealed)
            _ = try authorize()
            try write(bytes)
            count += bytes.count
        }
        guard count == data.size else { throw URLError(.cannotDecodeContentData) }
        _ = try authorize()
    }
}
