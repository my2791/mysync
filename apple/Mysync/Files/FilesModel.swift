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
        let data: Summary?
    }
    struct Summary: Decodable {
        let key: String
        let size: Int
    }
    struct Manifest: Decodable {
        let chunks: [String]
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
    @Published private(set) var progress = 0.0

    // Avoid rebuilding the library list on every chunk of a long transfer.
    private func report(_ fraction: Double) {
        if fraction == 1 || fraction - progress >= 0.01 { progress = fraction }
    }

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
        for attempt in 0...3 {
            guard Keychain.load()?.token == info.token else { throw URLError(.userAuthenticationRequired) }
            do {
                let (data, response) = try await URLSession.shared.data(for: request)
                guard let http = response as? HTTPURLResponse, Keychain.load()?.token == info.token else {
                    throw URLError(.badServerResponse)
                }
                if (200..<300).contains(http.statusCode) { return data }
                guard [408, 429, 500, 502, 503, 504].contains(http.statusCode), attempt < 3 else {
                    throw URLError(.badServerResponse)
                }
            } catch let error as URLError {
                guard attempt < 3, [.timedOut, .networkConnectionLost, .notConnectedToInternet,
                                    .cannotConnectToHost].contains(error.code) else { throw error }
            }
            try await Task.sleep(nanoseconds: 500_000_000 << attempt)
        }
        throw URLError(.badServerResponse)
    }

    func upload(_ urls: [URL], parent: String) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            for url in urls {
                progress = 0
                try await uploadFile(url, parent: parent)
                if failure != nil { return }
            }
        } catch { failure = words(error) }
    }

    private func uploadFile(_ url: URL, parent: String) async throws {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        let length = try file.seekToEnd()
        guard length <= 256 * 1024 * 1024 * 1024 else { failure = "Maximum file size is 256 GiB."; return }
        try file.seek(toOffset: 0)
        let mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
        let upload = try FileUpload(size: length, mime: mime)
        var sent: UInt64 = 0
        while sent < length {
            let count = Int(min(length - sent, 4 * 1024 * 1024))
            let sealed = try await Task.detached {
                var bytes = Data()
                while bytes.count < count {
                    guard let part = try file.read(upToCount: count - bytes.count), !part.isEmpty else {
                        throw URLError(.cannotDecodeContentData)
                    }
                    bytes.append(part)
                }
                return try upload.push(bytes: bytes)
            }.value
            guard let hash = upload.lastHash() else { throw URLError(.cannotDecodeContentData) }
            _ = try await transfer(hash, body: sealed)
            sent += UInt64(count)
            report(Double(sent) / Double(length))
        }
        guard try file.seekToEnd() == length else { throw URLError(.cannotDecodeContentData) }
        let data = try JSONSerialization.jsonObject(with: Data(upload.manifest().utf8))
        save("", ["folder": false, "parent": parent, "name": url.lastPathComponent, "data": data])
    }

    func download(_ item: LibraryItem, to folder: URL) async throws {
        guard !busy, let data = item.fields.data else { throw URLError(.cannotDecodeContentData) }
        let name = item.fields.name
        guard !name.isEmpty, name != ".", name != "..", !name.contains("/"), !name.contains("\0") else {
            throw URLError(.badURL)
        }
        progress = 0
        busy = true
        let scoped = folder.startAccessingSecurityScopedResource()
        defer {
            busy = false
            if scoped { folder.stopAccessingSecurityScopedResource() }
        }
        let destination = folder.appendingPathComponent(name)
        guard !FileManager.default.fileExists(atPath: destination.path) else {
            throw CocoaError(.fileWriteFileExists)
        }
        let manifest = try replica.fileManifest(id: item.id, key: data.key)
        let reader = try FileDownload(manifest: manifest)
        let chunks = try JSONDecoder().decode(LibraryItem.Manifest.self, from: Data(manifest.utf8)).chunks
        // Stage beside the destination so finishing needs no second full-size copy.
        // A terminated download cannot clean up; clear what earlier ones left here.
        for stale in (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
        where stale.lastPathComponent.hasPrefix(".mysync-") && stale.lastPathComponent.hasSuffix(".partial") {
            try? FileManager.default.removeItem(at: stale)
        }
        let partial = folder.appendingPathComponent(".mysync-\(UUID().uuidString).partial")
        try Data().write(to: partial, options: .withoutOverwriting)
        defer { try? FileManager.default.removeItem(at: partial) }
        let file = try FileHandle(forWritingTo: partial)
        defer { try? file.close() }
        for (index, hash) in chunks.enumerated() {
            let sealed = try await transfer(hash)
            try await Task.detached {
                let bytes = try reader.read(index: UInt32(index), bytes: sealed)
                try file.write(contentsOf: bytes)
            }.value
            report(Double(index + 1) / Double(chunks.count))
        }
        guard try file.offset() == UInt64(data.size) else { throw URLError(.cannotDecodeContentData) }
        try file.close()
        try FileManager.default.moveItem(at: partial, to: destination)
    }
}
