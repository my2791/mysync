import Foundation
import MysyncCore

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
        print("Nested copy, byte comparison, collision, short source, interrupted transfer, lock and offline checks passed.")
    }
}
