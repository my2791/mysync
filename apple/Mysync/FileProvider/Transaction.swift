import Foundation
import MysyncCore

enum TransferFailure: Error {
    case unconfirmed
    case collision(LibraryItem)
}

struct Transaction {
    let info: SessionInfo
    let replica: Replica
    /// Where what uploads send is written down; see UploadJournal.
    var journal: UploadJournal? = nil
    let authorize: () throws -> SessionInfo
    var transfer: FileTransfer { FileTransfer(authorize: authorize) }

    func sync() async throws -> FileTree {
        let session = Session(info: info)
        while true {
            _ = try authorize()
            let response = await send(try session.syncRequest(replica: replica))
            _ = try authorize()
            if response.status == 401 { throw URLError(.userAuthenticationRequired) }
            if response.status == 0 { throw URLError(.cannotConnectToHost) }
            let result = try session.finishSync(replica: replica, response: response)
            guard result.conflicts.isEmpty, result.refused.isEmpty, result.unreadable.isEmpty,
                  !result.serverRolledBack else { throw TransferFailure.unconfirmed }
            if !result.more { break }
        }
        guard replica.unsent() == 0 else { throw TransferFailure.unconfirmed }
        return try FileTree(replica.fileRecords())
    }

    func download(_ item: LibraryItem, write: (Data) throws -> Void) async throws {
        _ = try authorize()
        guard let data = item.fields.data else { throw URLError(.cannotDecodeContentData) }
        try await transfer.download(try replica.fileManifest(id: item.id, key: data.key), write: write)
    }

    func create(name: String, parent: String, folder: Bool, url: URL?, size: Int64?, tree: FileTree) async throws -> LibraryItem {
        try tree.checkName(name, parent: parent)
        var fields: [String: Any] = ["name": name, "parent": parent, "folder": folder]
        // The chunks are sent before there is a file to name them. One that
        // is sent is written down first, and stored. The list is forgotten
        // only once the server has the file: until then the chunks may be
        // left with nothing to name them, and the next replica, which has
        // what the server has, is the one to tell (`reclaim`).
        var upload: String?
        var kept = false
        defer {
            if let upload {
                replica.endUpload(upload: upload, kept: kept)
                try? journal?.save(replica)
                UploadJournal.mark(upload, running: false)
            }
        }
        if !folder {
            guard let url else { throw CocoaError(.fileReadNoSuchFile) }
            let begun = try replica.beginUpload()
            UploadJournal.mark(begun, running: true)
            upload = begun
            fields["data"] = try await transfer.upload(url, name: name, expectedSize: size) { hash in
                try replica.uploadSends(upload: begun, chunk: hash)
                // Not sent unless that is stored: a chunk the server took and
                // nothing here has a record of could never be asked to be removed.
                try journal?.save(replica)
            }
            // A sibling or parent can change during a long upload.
            try await sync().checkName(name, parent: parent)
        }
        _ = try authorize()
        let patch = try JSONSerialization.data(withJSONObject: fields)
        let id = try replica.saveFile(id: "", patch: String(decoding: patch, as: UTF8.self), now: now())
        // Before the server is asked to take the file: its answer may be
        // lost, and what is listed of the upload is then that file's data.
        if let upload { try journal?.note(upload: upload, file: id) }
        let confirmed = try await sync()
        guard let item = confirmed.records[id], !item.dirty,
              item.fields.name == name, item.fields.parent == parent,
              item.fields.folder == folder else { throw TransferFailure.unconfirmed }
        kept = true
        return item
    }

    /// The lists of what uploads that stopped have sent, which the server
    /// can be asked about now.
    private func waiting() -> [String] {
        replica.fileRemovals().filter { !UploadJournal.isRunning(list: $0) }
    }

    /// Whether the server has the file, or ever had it: a version of it,
    /// or its deletion.
    private func taken(_ file: String, by session: Session) async throws -> Bool {
        let history = try await sendHistory(session, id: file)
        guard let page = try JSONSerialization.jsonObject(with: Data(history.body.utf8)) as? [String: Any],
              let revisions = page["revisions"] as? [Any] else { throw URLError(.cannotParseResponse) }
        return !revisions.isEmpty
    }

    /// Has the server remove what uploads that stopped have sent, list
    /// after list, up to the first that it keeps. Only right after
    /// `sync()`, which leaves this replica as the server has the account:
    /// then a chunk that no file here names is one that no file names now.
    /// Where the account has changed since, the server keeps everything
    /// (409) and the list waits for the next sync.
    ///
    /// An upload that was made into a file is another matter. The server
    /// may have taken that file and the answer got lost, and the file may
    /// have another version since: its first is then in the server's
    /// history and in no replica, and its chunks are the ones listed. So
    /// where the server knows the file at all, the list is forgotten and
    /// nothing is removed: those chunks go with the file, when it is
    /// deleted for good.
    ///
    /// And where the server does not know the file, it may yet: the sync
    /// that was to make it may be held up on its way, and arrive when the
    /// chunks are gone. Nothing here can tell, or call it back. So the
    /// server is told which file the chunks were for, and with them it
    /// gives up the file too: it does not make it later. If that sync
    /// arrives first, the account has changed, the server keeps
    /// everything (409), and the next round finds the file there.
    func reclaim() async throws {
        let session = Session(info: info)
        defer { try? journal?.save(replica) }
        var asked = Set<String>()
        while let id = waiting().first(where: { !asked.contains($0) }) {
            asked.insert(id)
            _ = try authorize()
            let file = journal?.file(of: id)
            if let file, try await taken(file, by: session) {
                replica.endUpload(upload: UploadJournal.upload(of: id), kept: true)
                continue
            }
            let history = try await sendHistory(session, id: id)
            // Where the upload was made into a file, the server is told
            // which, and gives the file up with the chunks.
            let requests = try file.map {
                try session.uploadRemovalRequests(replica: replica, id: id, file: $0, history: history)
            } ?? session.fileRemovalRequests(replica: replica, id: id, history: history)
            var answers: [MysyncCore.Response] = []
            for request in requests {
                _ = try authorize()
                let answer = await send(request)
                answers.append(answer)
                if !(200..<300).contains(answer.status) { break }
            }
            // A server from before it could remove data: nothing to ask it for now.
            if try !session.finishFileRemoval(replica: replica, id: id, responses: answers) { break }
            // Kept, because the account has changed: the next sync shows how.
            if replica.fileRemovals().contains(id) { break }
        }
    }

    /// For when a request is over: what an upload of it or of an earlier
    /// one left on the server is removed, where the server can be reached,
    /// and for as long as each round takes some of it away. What is then
    /// still listed is asked about with the next request.
    ///
    /// Says whether this replica can serve another request. A sync that
    /// was begun and got no answer leaves it unfit for the next one: such
    /// a replica is not to be kept. Nothing is done while something here
    /// is unsent, as after a file the server would not take: what it lists
    /// is not what the server has (`afresh`).
    @discardableResult
    func tidy() async -> Bool {
        guard replica.unsent() == 0 else { return true }
        var left = waiting().count
        while left > 0 {
            guard (try? await sync()) != nil else { return false }
            try? await reclaim()
            let still = waiting().count
            if still >= left { break }
            left = still
        }
        return true
    }

    /// The same session over a replica made anew from what is written
    /// down: for after a request that failed. Its own replica may hold a
    /// file that never reached the server, and is dropped. This one has,
    /// once it has synced, the account as the server has it, and what the
    /// failed upload left there can be told from it at once, without
    /// waiting for another request. `nil` where nothing is written down.
    func afresh() -> Transaction? {
        guard let journal else { return nil }
        let records = journal.all()
        guard !records.isEmpty, let replica = try? Replica(masterKey: info.masterKey, records: records) else {
            return nil
        }
        return Transaction(info: info, replica: replica, journal: journal, authorize: authorize)
    }
}

extension FileTree {
    func checkName(_ name: String, parent: String, excluding id: String? = nil) throws {
        if let existing = try collision(name, in: parent, excluding: id) {
            throw TransferFailure.collision(existing)
        }
    }
}
