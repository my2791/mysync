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
    @Published var folderProgress: FolderImport.Progress?
    private var retrySource: (URL, String)?
    private var importTask: Task<Void, Never>?
    var importing: Bool { importTask != nil }
    /// Live items by parent and name, rebuilt with `items`.
    private var index: [String: [LibraryItem]] = [:]
    /// What a running import created since the last `stored()`.
    private var added: [String: FolderImport.Destination] = [:]
    private var unstored = 0

    private static func key(_ parent: String, _ name: String) -> String { parent + "/" + name }

    override func refresh() {
        super.refresh()
        do {
            items = try JSONDecoder().decode([LibraryItem].self, from: Data(replica.fileRecords().utf8))
                .sorted { $0.fields.name.localizedStandardCompare($1.fields.name) == .orderedAscending }
            index = Dictionary(grouping: items.filter { $0.fields.trashed == nil }) {
                Self.key($0.fields.parent, $0.fields.name)
            }
        } catch { failure = words(error) }
    }

    func save(_ id: String, _ patch: [String: Any]) {
        do { _ = try write(id, patch) }
        catch { failure = words(error) }
    }

    private func write(_ id: String, _ patch: [String: Any]) throws -> String {
        let bytes = try JSONSerialization.data(withJSONObject: patch)
        let saved = try replica.saveFile(id: id, patch: String(decoding: bytes, as: UTF8.self), now: now())
        // An import stores and refreshes once for many records, not for each.
        if importing, id.isEmpty, let parent = patch["parent"] as? String, let name = patch["name"] as? String {
            added[Self.key(parent, name)] = patch["folder"] as? Bool == true ? .folder(saved) : .conflict
            unstored += 1
            if unstored >= 50 { flush() }
        } else {
            flush()
        }
        return saved
    }

    private func flush() {
        unstored = 0
        added = [:]
        stored()
    }

    /// The core's own rules for a name, checked before any chunk is sent.
    private func checkName(_ name: String) throws {
        if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || name == "." || name == ".."
            || name.utf8.count > 255 || name.contains(where: { $0 == "/" || $0 == "\\" || $0 == "\0" }) {
            throw FolderImport.Skip("unsupported name")
        }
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
        do { try await uploadFile(url, parent: parent) }
        catch { failure = words(error) }
    }

    private func uploadFile(_ url: URL, parent: String, importing: Bool = false) async throws {
        try checkName(url.lastPathComponent)
        let mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
        let manifest = try await uploadEncryptedFile(url, mime: mime) { hash, sealed in
            _ = try await self.transfer(hash, body: sealed)
        }
        try Task.checkCancellation()
        // A sync may have added a sibling while the chunks were in flight.
        if importing {
            guard case .missing = destination(parent, url.lastPathComponent) else {
                throw FolderImport.Skip("name already exists")
            }
        }
        let data = try JSONSerialization.jsonObject(with: Data(manifest.utf8))
        _ = try write("", ["folder": false, "parent": parent, "name": url.lastPathComponent, "data": data])
    }

    private func destination(_ parent: String, _ name: String) -> FolderImport.Destination {
        if let created = added[Self.key(parent, name)] { return created }
        let matches = index[Self.key(parent, name)] ?? []
        guard let first = matches.first else { return .missing }
        return matches.count == 1 && first.fields.folder ? .folder(first.id) : .conflict
    }

    func importFolder(_ root: URL, parent: String) async {
        guard !busy else { return }
        // Until the first sync is through, what the account already holds is unknown.
        guard !fetching else {
            failure = "Wait for the first sync to finish, then import the folder."
            return
        }
        busy = true
        retrySource = (root, parent)
        let scoped = root.startAccessingSecurityScopedResource()
        let task = Task {
            await FolderImport.run(root: root, parent: parent, lookup: destination, createFolder: { parent, name in
                try self.checkName(name)
                return try self.write("", ["folder": true, "parent": parent, "name": name])
            }, upload: { url, parent in
                try await self.uploadFile(url, parent: parent, importing: true)
            }, describe: words, update: { self.folderProgress = $0 })
        }
        importTask = task
        await task.value
        importTask = nil
        flush()
        if scoped { root.stopAccessingSecurityScopedResource() }
        busy = false
    }

    func cancelImport() {
        importTask?.cancel()
    }

    func retryImport() async {
        if let (root, parent) = retrySource { await importFolder(root, parent: parent) }
    }

    func dismissImport() {
        retrySource = nil
        folderProgress = nil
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
