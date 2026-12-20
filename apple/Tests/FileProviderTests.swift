import Foundation
import MysyncCore
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// Exercises the same create/sync/download path as the iOS provider, without
/// an Apple ID. Use a disposable registration-enabled server with object storage.
@main
struct FileProviderTests {
    static func checkListingHistory() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: url) }
        let first = Data([1]), second = Data([2])
        let old = ListingHistory.Listing(anchor: first, versions: [
            "renamed": first, "moved": first, "removed": first, "same": first
        ])
        let new = ListingHistory.Listing(anchor: second, versions: [
            "renamed": second, "moved": second, "folder": first, "same": first
        ])
        var history = ListingHistory(url: url)
        history.remember(old)
        // The extension exited. Files may also request a fresh anchor before
        // asking for changes from the last anchor it actually committed.
        var restarted = ListingHistory(url: url)
        restarted.remember(new)
        restarted.remember(new)
        let retry = ListingHistory(url: url)
        guard let baseline = retry.listing(for: first), let current = retry.listing(for: second) else {
            fatalError("Missing working-set history after restart")
        }
        let changes = current.changes(since: baseline)
        precondition(changes.deleted == ["removed"])
        precondition(changes.updated == ["renamed", "moved", "folder"])
        let unchanged = current.changes(since: new)
        precondition(unchanged.deleted.isEmpty && unchanged.updated.isEmpty)
        let marker = url.appendingPathExtension("rescan")
        defer { try? FileManager.default.removeItem(at: marker) }
        try Data().write(to: marker, options: .atomic)
        let folder = try retry.baseline(for: second, current: new, rescanMarker: nil)
        precondition(folder?.anchor == second)
        let forced = try retry.baseline(for: second, current: new, rescanMarker: marker)
        precondition(forced == nil)
        let next = try retry.baseline(for: second, current: new, rescanMarker: marker)
        precondition(next?.anchor == second)
        let known = try retry.baseline(for: first, current: new, rescanMarker: marker)
        precondition(known?.anchor == first)
        let unknown = try retry.baseline(for: Data([9]), current: new, rescanMarker: marker)
        precondition(unknown == nil)

        restarted.remember(.init(anchor: Data([3]), versions: [:]))
        precondition(ListingHistory(url: url).listing(for: first) == nil)
        try Data([0]).write(to: url)
        precondition(ListingHistory(url: url).listing(for: second) == nil)
    }

    static func main() async throws {
        try checkListingHistory()
        guard let server = ProcessInfo.processInfo.environment["MYSYNC_TEST_SERVER"] else {
            fatalError("Set MYSYNC_TEST_SERVER to a test server")
        }
        let username = "files\(UInt32.random(in: 0 ... .max))"
        let password = UUID().uuidString
        try check(response: await send(try registerRequest(server: server, username: username, password: password)))
        func client() async throws -> Transaction {
            let steps = SignIn(server: server, username: username, device: "Files test")
            let params = await send(steps.paramsRequest())
            let login = await send(try steps.loginRequest(password: password, code: "", params: params))
            let info = try steps.session(login: login)
            return Transaction(info: info, replica: try Replica(masterKey: info.masterKey, records: [])) { info }
        }

        let provider = try await client()
        let outer = try await provider.create(name: "Outer", parent: "", folder: true, url: nil,
                                              size: nil, tree: provider.sync())
        let inner = try await provider.create(name: "Inner", parent: outer.id, folder: true, url: nil,
                                              size: nil, tree: provider.sync())
        let source = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: source) }
        let fixtures = ["empty": Data(), "large.bin": Data(repeating: 37, count: 4 * 1024 * 1024) + Data([99])]
        for (name, bytes) in fixtures {
            try bytes.write(to: source)
            _ = try await provider.create(name: name, parent: inner.id, folder: false, url: source,
                                          size: Int64(bytes.count), tree: provider.sync())
        }
        do {
            _ = try await provider.create(name: "LARGE.bin", parent: inner.id, folder: false, url: source,
                                          size: nil, tree: provider.sync())
            fatalError("Accepted a name collision")
        } catch TransferFailure.collision { }
        do {
            _ = try await provider.create(name: "short", parent: inner.id, folder: false, url: source,
                                          size: 123, tree: provider.sync())
            fatalError("Accepted a truncated source")
        } catch CocoaError.fileReadCorruptFile { }

        let other = try await client()
        let tree = try await other.sync()
        let root = try tree.folder("")
        let nested = try tree.folder(outer.id)
        let files = try tree.folder(inner.id)
        precondition(root.map(\.id) == [outer.id] && nested.map(\.id) == [inner.id])
        precondition(Set(files.map { $0.fields.name }) == Set(fixtures.keys))
        for record in files {
            var copy = Data()
            try await other.download(record) { copy.append($0) }
            precondition(copy == fixtures[record.fields.name])
        }

        guard let large = files.first(where: { $0.fields.name == "large.bin" }) else {
            fatalError("Missing multi-chunk file")
        }
        var delivered = 0
        let interrupted = FileTransfer {
            guard delivered == 0 else { throw URLError(.userAuthenticationRequired) }
            return other.info
        }
        do {
            let manifest = try other.replica.fileManifest(id: large.id, key: large.fields.data?.key ?? "")
            try await interrupted.download(manifest) { delivered += $0.count }
            fatalError("Reported a partial transfer as successful")
        } catch URLError.userAuthenticationRequired {
            precondition(delivered == 4 * 1024 * 1024)
        }

        try await checkStoppedUpload(server: server, info: other.info, parent: inner.id,
                                     bytes: fixtures["large.bin"] ?? Data())

        let locked = Transaction(info: other.info, replica: other.replica) { throw URLError(.userAuthenticationRequired) }
        do {
            _ = try await locked.sync()
            fatalError("Allowed locked enumeration")
        } catch URLError.userAuthenticationRequired { }
        do {
            try await locked.download(files[0]) { _ in fatalError("Wrote locked content") }
            fatalError("Allowed locked download")
        } catch URLError.userAuthenticationRequired { }
        do {
            _ = try await locked.create(name: "locked", parent: inner.id, folder: true, url: nil,
                                        size: nil, tree: tree)
            fatalError("Allowed locked import")
        } catch URLError.userAuthenticationRequired {
            precondition(locked.replica.unsent() == 0)
        }
        let offline = SessionInfo(server: "http://127.0.0.1:9", username: username, token: "test", masterKey: other.info.masterKey)
        do {
            _ = try await Transaction(info: offline, replica: other.replica) { offline }.sync()
            fatalError("Returned stale data as a successful sync")
        } catch URLError.cannotConnectToHost { }
        print("Nested copy, byte comparison, collision, short source, interrupted transfer, stopped upload, lock and offline checks passed.")
    }

    /// An upload that stops half way leaves nothing on the server: what it
    /// sent is written down before it goes, and the extension, started
    /// again with nothing but that, has the server remove it. `bytes` is a
    /// file of two chunks.
    static func checkStoppedUpload(server: String, info: SessionInfo, parent: String, bytes: Data) async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let source = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer {
            try? FileManager.default.removeItem(at: folder)
            try? FileManager.default.removeItem(at: source)
        }
        try bytes.write(to: source)
        let journal = UploadJournal(folder: folder)
        func stored(_ hash: String) async throws -> Bool {
            guard let url = URL(string: server + "/v1/objects/" + hash) else { fatalError("Bad object address") }
            var request = URLRequest(url: url)
            request.setValue("Bearer " + info.token, forHTTPHeaderField: "Authorization")
            let (_, response) = try await credentialData(for: request)
            return (response as? HTTPURLResponse)?.statusCode == 200
        }

        // One that goes through leaves nothing written down.
        let whole = Transaction(info: info, replica: try Replica(masterKey: info.masterKey, records: []), journal: journal) { info }
        let kept = try await whole.create(name: "kept.bin", parent: parent, folder: false, url: source,
                                          size: Int64(bytes.count), tree: whole.sync())
        precondition(journal.all().isEmpty && whole.replica.fileRemovals().isEmpty)

        // The first chunk is sent. From the second on, which is written down
        // and then asks whether it may go, the device is locked: the third
        // time that is asked while something is written down.
        var asked = 0
        let stopped = Transaction(info: info, replica: try Replica(masterKey: info.masterKey, records: []), journal: journal) {
            if !journal.all().isEmpty { asked += 1 }
            guard asked < 3 else { throw URLError(.userAuthenticationRequired) }
            return info
        }
        do {
            _ = try await stopped.create(name: "stopped.bin", parent: parent, folder: false, url: source,
                                         size: Int64(bytes.count), tree: stopped.sync())
            fatalError("Reported an upload that stopped as done")
        } catch URLError.userAuthenticationRequired { }
        // Locked, it cannot ask the server for anything: what it wrote down stays.
        await stopped.tidy()
        precondition(journal.all().count == 1)

        // The extension is started again, with what is written down and
        // what a sync brings. The list names both chunks, the server has one.
        let again = Transaction(info: info, replica: try Replica(masterKey: info.masterKey, records: journal.all()), journal: journal) { info }
        let tree = try await again.sync()
        precondition(tree.records[kept.id] != nil && !tree.records.values.contains { $0.fields.name == "stopped.bin" })
        let lists = again.replica.fileRemovals()
        precondition(lists.count == 1)
        let session = Session(info: info)
        let history = try await sendHistory(session, id: lists[0])
        let requests = try session.fileRemovalRequests(replica: again.replica, id: lists[0], history: history)
        guard requests.count == 1, let body = requests[0].body,
              let named = try JSONSerialization.jsonObject(with: Data(body.utf8)) as? [String: Any],
              let digests = named["digests"] as? [String], digests.count == 2 else {
            fatalError("The stopped upload's chunks are not named")
        }
        var there = 0
        for digest in digests {
            if try await stored(digest) { there += 1 }
        }
        precondition(there == 1)
        await again.tidy()
        there = 0
        for digest in digests {
            if try await stored(digest) { there += 1 }
        }
        precondition(there == 0)
        precondition(journal.all().isEmpty && again.replica.fileRemovals().isEmpty)
        // The file that was kept still has all of its own.
        var copy = Data()
        try await again.download(kept) { copy.append($0) }
        precondition(copy == bytes)
    }
}
