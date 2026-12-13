import Foundation
import MysyncCore
import UniformTypeIdentifiers

struct LibraryItem: Identifiable, Decodable {
    struct Fields: Decodable {
        let name: String
        let parent: String
        let folder: Bool
        let favorite: Bool?
        let trashed: Int64?
        let data: Manifest?
    }
    struct Manifest: Codable {
        let key: String
        let chunks: [String]
        let size: Int
        let mime: String
    }
    let id: String
    let fields: Fields
    let dirty: Bool
}

@MainActor
final class FilesModel: SyncedModel {
    override var app: SyncedApp { .files }
    @Published var items: [LibraryItem] = []
    @Published var busy = false
    @Published var failure: String?

    override func refresh() {
        super.refresh()
        do {
            items = try JSONDecoder().decode([LibraryItem].self, from: Data(replica.fileRecords().utf8))
                .sorted { $0.fields.name.localizedStandardCompare($1.fields.name) == .orderedAscending }
        } catch { failure = words(error) }
    }

    func save(_ id: String, _ patch: [String: Any]) {
        do {
            let bytes = try JSONSerialization.data(withJSONObject: patch)
            _ = try replica.saveFile(id: id, patch: String(decoding: bytes, as: UTF8.self),
                                     now: Int64(Date().timeIntervalSince1970 * 1000))
            stored()
        } catch { failure = words(error) }
    }

    private func transfer(_ hash: String, body: Data? = nil) async throws -> Data {
        guard hash.count == 64, hash.allSatisfy({ $0.isHexDigit }),
              let url = URL(string: info.server + "/v1/objects/" + hash),
              Keychain.load()?.token == info.token else { throw URLError(.userAuthenticationRequired) }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData)
        request.httpMethod = body == nil ? "GET" : "POST"
        request.httpBody = body
        request.setValue("Bearer " + info.token, forHTTPHeaderField: "Authorization")
        let (data, response) = try await URLSession.shared.data(for: request)
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode),
              Keychain.load()?.token == info.token else { throw URLError(.badServerResponse) }
        return data
    }

    func upload(_ url: URL, parent: String) async {
        guard !busy else { return }
        busy = true
        let scoped = url.startAccessingSecurityScopedResource()
        defer {
            busy = false
            if scoped { url.stopAccessingSecurityScopedResource() }
        }
        do {
            let file = try FileHandle(forReadingFrom: url)
            defer { try? file.close() }
            let length = try file.seekToEnd()
            guard length <= 128 * 1024 * 1024 else { failure = "Maximum file size is 128 MiB."; return }
            try file.seek(toOffset: 0)
            let mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
            let upload = try FileUpload(size: UInt32(length), mime: mime)
            while let bytes = try file.read(upToCount: 4 * 1024 * 1024), !bytes.isEmpty {
                let sealed = try upload.push(bytes: bytes)
                let manifest = try JSONDecoder().decode(LibraryItem.Manifest.self, from: Data(upload.manifest().utf8))
                guard let hash = manifest.chunks.last else { throw URLError(.cannotDecodeContentData) }
                _ = try await transfer(hash, body: sealed)
            }
            let data = try JSONSerialization.jsonObject(with: Data(upload.manifest().utf8))
            save("", ["folder": false, "parent": parent, "name": url.lastPathComponent, "data": data])
        } catch { failure = words(error) }
    }

    func download(_ item: LibraryItem) async throws -> Data {
        guard let data = item.fields.data else { throw URLError(.cannotDecodeContentData) }
        busy = true
        defer { busy = false }
        let manifest = String(decoding: try JSONEncoder().encode(data), as: UTF8.self)
        var result = Data()
        for (index, hash) in data.chunks.enumerated() {
            let sealed = try await transfer(hash)
            result.append(try fileChunk(manifest: manifest, index: UInt32(index), bytes: sealed))
        }
        guard result.count == data.size else { throw URLError(.cannotDecodeContentData) }
        return result
    }
}
