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
              let url = URL(string: info.server + "/v1/objects/" + hash) else {
            throw URLError(.cannotDecodeContentData)
        }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData)
        request.httpMethod = body == nil ? "GET" : "POST"
        request.httpBody = body
        request.setValue("Bearer " + info.token, forHTTPHeaderField: "Authorization")
        let (data, response) = try await URLSession.shared.data(for: request)
        try Task.checkCancellation()
        _ = try authorize()
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        if status == 401 { throw URLError(.userAuthenticationRequired) }
        guard (200..<300).contains(status) else { throw URLError(.badServerResponse) }
        return data
    }

    func upload(_ url: URL, name: String, expectedSize: Int64? = nil) async throws -> Any {
        _ = try authorize()
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        let length = try file.seekToEnd()
        guard length <= 128 * 1024 * 1024 else { throw CocoaError(.fileReadTooLarge) }
        if let expectedSize, expectedSize != length { throw CocoaError(.fileReadCorruptFile) }
        try file.seek(toOffset: 0)
        #if canImport(UniformTypeIdentifiers)
        let mime = UTType(filenameExtension: (name as NSString).pathExtension)?.preferredMIMEType ?? "application/octet-stream"
        #else
        let mime = "application/octet-stream"
        #endif
        let upload = try FileUpload(size: UInt32(length), mime: mime)
        while let bytes = try file.read(upToCount: 4 * 1024 * 1024), !bytes.isEmpty {
            let sealed = try upload.push(bytes: bytes)
            let manifest = try JSONDecoder().decode(LibraryItem.Manifest.self, from: Data(upload.manifest().utf8))
            guard let hash = manifest.chunks.last else { throw URLError(.cannotDecodeContentData) }
            _ = try await transfer(hash, body: sealed)
        }
        guard try file.offset() == length else { throw CocoaError(.fileReadCorruptFile) }
        _ = try authorize()
        return try JSONSerialization.jsonObject(with: Data(upload.manifest().utf8))
    }

    func download(_ item: LibraryItem, write: (Data) throws -> Void) async throws {
        _ = try authorize()
        guard let data = item.fields.data else { throw URLError(.cannotDecodeContentData) }
        let manifest = String(decoding: try JSONEncoder().encode(data), as: UTF8.self)
        var count = 0
        for (index, hash) in data.chunks.enumerated() {
            let sealed = try await transfer(hash)
            let bytes = try fileChunk(manifest: manifest, index: UInt32(index), bytes: sealed)
            _ = try authorize()
            try write(bytes)
            count += bytes.count
        }
        guard count == data.size else { throw URLError(.cannotDecodeContentData) }
        _ = try authorize()
    }
}
