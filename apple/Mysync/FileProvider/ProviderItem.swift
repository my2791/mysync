import CryptoKit
import FileProvider
import UniformTypeIdentifiers

typealias ItemID = NSFileProviderItemIdentifier

final class ProviderItem: NSObject, NSFileProviderItem {
    let itemIdentifier: ItemID
    let parentItemIdentifier: ItemID
    let filename: String
    let contentType: UTType
    let documentSize: NSNumber?
    let contentModificationDate: Date?
    let itemVersion: NSFileProviderItemVersion

    var capabilities: NSFileProviderItemCapabilities {
        contentType == .folder ? [.allowsContentEnumerating, .allowsAddingSubItems] : [.allowsReading]
    }

    init(_ record: LibraryItem? = nil, name: String? = nil) {
        let fields = record?.fields
        let parent = fields?.parent ?? ""
        itemIdentifier = record.map { ItemID($0.id) } ?? .rootContainer
        parentItemIdentifier = parent.isEmpty ? .rootContainer : ItemID(parent)
        filename = name ?? fields?.name ?? "myfiles"
        if let data = fields?.data {
            let type = UTType(mimeType: data.mime ?? "") ?? .data
            contentType = type.conforms(to: .directory) ? .data : type
            documentSize = NSNumber(value: data.size)
        } else {
            contentType = .folder
            documentSize = nil
        }
        contentModificationDate = record.map { Date(timeIntervalSince1970: Double($0.updated) / 1000) }
        // A new upload always gets a fresh key, so its hash names the content.
        let content = fields?.data.map { "file\0" + $0.key } ?? "folder"
        let metadata = "\(parent)\0\(filename)\0\(record?.updated ?? 0)"
        itemVersion = NSFileProviderItemVersion(contentVersion: Data(SHA256.hash(data: Data(content.utf8))),
                                                metadataVersion: Data(SHA256.hash(data: Data(metadata.utf8))))
    }
}

extension FileTree {
    func item(_ record: LibraryItem) -> ProviderItem {
        ProviderItem(record, name: renamed[record.id])
    }

    func record(_ id: ItemID) throws -> LibraryItem {
        guard let record = records[id.rawValue] else {
            throw NSError.fileProviderErrorForNonExistentItem(withIdentifier: id)
        }
        _ = try folder(record.fields.parent)
        return record
    }
}
