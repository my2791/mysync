import Foundation
import MysyncCore

enum TransferFailure: Error {
    case unconfirmed
    case collision(LibraryItem)
}

struct Transaction {
    let info: SessionInfo
    let replica: Replica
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
        if !folder {
            guard let url else { throw CocoaError(.fileReadNoSuchFile) }
            fields["data"] = try await transfer.upload(url, name: name, expectedSize: size)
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
        return item
    }
}

extension FileTree {
    func checkName(_ name: String, parent: String, excluding id: String? = nil) throws {
        if let existing = try collision(name, in: parent, excluding: id) {
            throw TransferFailure.collision(existing)
        }
    }
}
