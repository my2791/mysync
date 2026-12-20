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
        let confirmed = try await sync()
        guard let item = confirmed.records[id], !item.dirty,
              item.fields.name == name, item.fields.parent == parent,
              item.fields.folder == folder else { throw TransferFailure.unconfirmed }
        kept = true
        return item
    }

    /// Has the server remove what uploads that stopped have sent, some
    /// lists at a time. Only right after `sync()`, which leaves this
    /// replica as the server has the account: then a chunk that no file
    /// here names is one that no file names. Where the account has changed
    /// since, the server keeps everything and a list waits for the next time.
    func reclaim() async throws {
        let session = Session(info: info)
        defer { try? journal?.save(replica) }
        for id in replica.fileRemovals().filter({ !UploadJournal.isRunning(list: $0) }).prefix(16) {
            _ = try authorize()
            let history = try await sendHistory(session, id: id)
            var answers: [MysyncCore.Response] = []
            for request in try session.fileRemovalRequests(replica: replica, id: id, history: history) {
                _ = try authorize()
                let answer = await send(request)
                answers.append(answer)
                if !(200..<300).contains(answer.status) { break }
            }
            // A server from before it could remove data: nothing to ask it for now.
            if try !session.finishFileRemoval(replica: replica, id: id, responses: answers) { break }
        }
    }

    /// For when a request is over, however it ended: what an upload of it
    /// or of an earlier one left on the server is removed, where the
    /// server can be reached. Not while something here is unsent: this
    /// replica is then dropped, and what it would send with it.
    func tidy() async {
        guard replica.unsent() == 0, !replica.fileRemovals().isEmpty else { return }
        guard (try? await sync()) != nil else { return }
        try? await reclaim()
    }
}

extension FileTree {
    func checkName(_ name: String, parent: String, excluding id: String? = nil) throws {
        if let existing = try collision(name, in: parent, excluding: id) {
            throw TransferFailure.collision(existing)
        }
    }
}
