import FileProvider
import Foundation
import MysyncCore

@MainActor
final class FilesModel: SyncedModel {
    override var app: SyncedApp { .files }
    @Published var items: [LibraryItem] = []
    @Published var busy = false
    @Published var failure: String?

    override func synced(_ outcome: SyncOutcome) {
        if outcome.pushed > 0 || !outcome.changed.isEmpty {
            NSFileProviderManager(for: FilesDomain.domain(info))?.signalEnumerator(for: .workingSet) { _ in }
        }
    }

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

    private var transfer: FileTransfer {
        FileTransfer { [info] in
            guard let current = Keychain.load(), current.token == info.token,
                  current.server == info.server, current.username == info.username else {
                throw URLError(.userAuthenticationRequired)
            }
            return current
        }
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
            let data = try await transfer.upload(url, name: url.lastPathComponent)
            save("", ["folder": false, "parent": parent, "name": url.lastPathComponent, "data": data])
        } catch CocoaError.fileReadTooLarge {
            failure = "Maximum file size is 128 MiB."
        } catch { failure = words(error) }
    }

    func download(_ item: LibraryItem) async throws -> Data {
        busy = true
        defer { busy = false }
        var result = Data()
        try await transfer.download(item) { result.append($0) }
        return result
    }
}
