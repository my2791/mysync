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
        try await checkLostAnswer(server: server, info: other.info, parent: inner.id,
                                  bytes: fixtures["large.bin"] ?? Data())
        try await checkManyLists(info: other.info)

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
        print("Nested copy, byte comparison, collision, short source, interrupted transfer, stopped upload, lost answer, lock and offline checks passed.")
    }

    /// How many of the chunks the server has for the account.
    static func stored(_ digests: [String], server: String, info: SessionInfo) async throws -> Int {
        var there = 0
        for digest in digests {
            guard let url = URL(string: server + "/v1/objects/" + digest) else { fatalError("Bad object address") }
            var request = URLRequest(url: url)
            request.setValue("Bearer " + info.token, forHTTPHeaderField: "Authorization")
            let (_, response) = try await credentialData(for: request)
            if (response as? HTTPURLResponse)?.statusCode == 200 { there += 1 }
        }
        return there
    }

    /// The chunks that the one list of a replica which has just synced
    /// would have the server remove.
    static func listed(_ transaction: Transaction) async throws -> [String] {
        let lists = transaction.replica.fileRemovals()
        precondition(lists.count == 1)
        let session = Session(info: transaction.info)
        let history = try await sendHistory(session, id: lists[0])
        let requests = try session.fileRemovalRequests(replica: transaction.replica, id: lists[0], history: history)
        guard requests.count == 1, let body = requests[0].body,
              let named = try JSONSerialization.jsonObject(with: Data(body.utf8)) as? [String: Any],
              let digests = named["digests"] as? [String] else {
            fatalError("The upload's chunks are not named")
        }
        return digests
    }

    /// The server is asked to take a file, and what becomes of the answer
    /// is not known here. Where it never was asked, what the upload sent
    /// is removed, at once and from a replica that has the account as the
    /// server has it; and the request, which may only have been held up,
    /// makes no file when it arrives after that, with its data gone.
    /// Where it took the file and only the answer was lost,
    /// nothing is removed, though the upload is still listed: the file's
    /// first version stays whole after another device has replaced it.
    /// `bytes` is a file of two chunks.
    static func checkLostAnswer(server: String, info: SessionInfo, parent: String, bytes: Data) async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let source = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer {
            try? FileManager.default.removeItem(at: folder)
            try? FileManager.default.removeItem(at: source)
        }
        try bytes.write(to: source)
        let journal = UploadJournal(folder: folder)
        let kept = { (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? [] }
        // A transaction that loses the connection once: the `failing`th
        // time it is asked once the file to be made is written down. The
        // sync that carries the file asks before it sends, and again when
        // the answer is there.
        func cut(at failing: Int) throws -> Transaction {
            var asked = 0
            return Transaction(info: info, replica: try Replica(masterKey: info.masterKey, records: []), journal: journal) {
                let lists = journal.all().map { String($0.key.dropFirst("removal:".count)) }
                if lists.contains(where: { journal.file(of: $0) != nil }) {
                    asked += 1
                    if asked == failing { throw URLError(.networkConnectionLost) }
                }
                return info
            }
        }

        // The sync is never sent. The transaction's own replica holds the
        // file that did not leave, and is asked nothing.
        let unsent = try cut(at: 1)
        do {
            _ = try await unsent.create(name: "never-sent.bin", parent: parent, folder: false, url: source,
                                        size: Int64(bytes.count), tree: unsent.sync())
            fatalError("Reported a file that was not sent as made")
        } catch URLError.networkConnectionLost { }
        precondition(unsent.replica.unsent() > 0)
        // The request as it would have gone out: held up on its way, it
        // arrives when all of the below is over.
        let heldUp = try Session(info: info).syncRequest(replica: unsent.replica)
        let idle = await unsent.tidy()
        precondition(idle && journal.all().count == 1 && kept().count == 2)
        // One made anew from what is written down is: the server has no
        // such file, and what the upload sent goes.
        guard let fresh = unsent.afresh() else { fatalError("Nothing was written down") }
        let tree = try await fresh.sync()
        precondition(!tree.records.values.contains { $0.fields.name == "never-sent.bin" })
        let left = try await listed(fresh)
        let before = try await stored(left, server: server, info: info)
        precondition(left.count == 2 && before == 2)
        let fit = await fresh.tidy()
        let after = try await stored(left, server: server, info: info)
        precondition(fit && after == 0 && kept().isEmpty)
        // Now the request arrives. The server takes nothing of it, and no
        // device gets a file whose data is gone.
        let late = await send(heldUp)
        guard late.status == 200,
              let answer = try JSONSerialization.jsonObject(with: Data(late.body.utf8)) as? [String: Any],
              let accepted = answer["accepted"] as? [Any] else { fatalError("The late request was not answered") }
        precondition(accepted.isEmpty)
        let peer = Transaction(info: info, replica: try Replica(masterKey: info.masterKey, records: [])) { info }
        let seen = try await peer.sync()
        precondition(!seen.records.values.contains { $0.fields.name == "never-sent.bin" })

        // The server takes the file, and the answer is lost.
        let lost = try cut(at: 2)
        do {
            _ = try await lost.create(name: "lost-answer.bin", parent: parent, folder: false, url: source,
                                      size: Int64(bytes.count), tree: lost.sync())
            fatalError("Reported a file whose answer was lost as made")
        } catch URLError.networkConnectionLost { }
        precondition(journal.all().count == 1 && kept().count == 2)
        // Another device has the file, and gives it other content.
        let other = Transaction(info: info, replica: try Replica(masterKey: info.masterKey, records: [])) { info }
        guard let made = try await other.sync().records.values.first(where: { $0.fields.name == "lost-answer.bin" }),
              let data = made.fields.data else {
            fatalError("The server did not take the file")
        }
        let first = try other.replica.fileManifest(id: made.id, key: data.key)
        let newer = Data(repeating: 5, count: 1000)
        try newer.write(to: source)
        let content = try await other.transfer.upload(source, name: "lost-answer.bin")
        let patch = try JSONSerialization.data(withJSONObject: ["data": content])
        _ = try other.replica.saveFile(id: made.id, patch: String(decoding: patch, as: UTF8.self), now: now())
        _ = try await other.sync()

        // The extension is started again, with what it wrote down. No file
        // it knows names the chunks listed: they are the first version's.
        let again = Transaction(info: info, replica: try Replica(masterKey: info.masterKey, records: journal.all()),
                                journal: journal) { info }
        guard let current = try await again.sync().records[made.id] else { fatalError("The file is gone") }
        let old = try await listed(again)
        let whole = try await stored(old, server: server, info: info)
        precondition(old.count == 2 && whole == 2)
        let done = await again.tidy()
        let still = try await stored(old, server: server, info: info)
        precondition(done && still == 2 && again.replica.fileRemovals().isEmpty && kept().isEmpty)
        // Both versions can be had.
        var earlier = Data()
        try await FileTransfer { info }.download(first) { earlier.append($0) }
        var latest = Data()
        try await again.download(current) { latest.append($0) }
        precondition(earlier == bytes && latest == newer)
    }

    /// What many uploads left goes in one visit, and a visit that cannot
    /// reach the server says that its replica is not fit for another.
    static func checkManyLists(info: SessionInfo) async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let journal = UploadJournal(folder: folder)
        let replica = try Replica(masterKey: info.masterKey, records: [])
        for index in 0..<20 {
            let upload = try replica.beginUpload()
            try replica.uploadSends(upload: upload, chunk: String(repeating: "0", count: 62) + String(format: "%02x", index))
            replica.endUpload(upload: upload, kept: false)
        }
        try journal.save(replica)
        precondition(journal.all().count == 20)

        let offline = SessionInfo(server: "http://127.0.0.1:9", username: info.username, token: "test", masterKey: info.masterKey)
        let away = Transaction(info: offline, replica: try Replica(masterKey: info.masterKey, records: journal.all()),
                               journal: journal) { offline }
        let fit = await away.tidy()
        precondition(!fit && journal.all().count == 20)

        let back = Transaction(info: info, replica: try Replica(masterKey: info.masterKey, records: journal.all()),
                               journal: journal) { info }
        let done = await back.tidy()
        precondition(done && journal.all().isEmpty && back.replica.fileRemovals().isEmpty)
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
        let digests = try await listed(again)
        let there = try await stored(digests, server: server, info: info)
        precondition(digests.count == 2 && there == 1)
        await again.tidy()
        let left = try await stored(digests, server: server, info: info)
        precondition(left == 0 && journal.all().isEmpty && again.replica.fileRemovals().isEmpty)
        // The file that was kept still has all of its own.
        var copy = Data()
        try await again.download(kept) { copy.append($0) }
        precondition(copy == bytes)
    }
}
