import FileProvider
import UniformTypeIdentifiers

final class FileProviderExtension: NSObject, NSFileProviderReplicatedExtension {
    private let store: ProviderStore

    required init(domain: NSFileProviderDomain) {
        store = ProviderStore(domain)
        super.init()
    }

    func invalidate() { store.invalidate() }

    func enumerator(for containerItemIdentifier: ItemID, request: NSFileProviderRequest) throws -> NSFileProviderEnumerator {
        guard containerItemIdentifier != .trashContainer else { throw CocoaError(.featureUnsupported) }
        return FileEnumerator(store, containerItemIdentifier)
    }

    func item(for identifier: ItemID, request: NSFileProviderRequest,
              completionHandler: @escaping (NSFileProviderItem?, Error?) -> Void) -> Progress {
        store.run { _, tree in
            identifier == .rootContainer ? ProviderItem() : ProviderItem(try tree.record(identifier))
        } completion: { result in
            do { completionHandler(try result.get(), nil) }
            catch { completionHandler(nil, error) }
        }
    }

    func fetchContents(for identifier: ItemID, version requestedVersion: NSFileProviderItemVersion?,
                       request: NSFileProviderRequest,
                       completionHandler: @escaping (URL?, NSFileProviderItem?, Error?) -> Void) -> Progress {
        store.run { [store] transaction, tree in
            let record = try tree.record(identifier)
            let item = ProviderItem(record)
            if let requestedVersion, requestedVersion.contentVersion != item.itemVersion.contentVersion {
                throw NSFileProviderError(.cannotSynchronize)
            }
            guard let manager = NSFileProviderManager(for: store.domain) else {
                throw NSFileProviderError(.providerNotFound)
            }
            let file = try Download(directory: manager.temporaryDirectoryURL())
            let handle = try FileHandle(forWritingTo: file.url)
            do {
                try await transaction.transfer.download(record) { try handle.write(contentsOf: $0) }
                try handle.close()
            } catch {
                try? handle.close()
                throw error
            }
            return (file, item)
        } completion: { result in
            do {
                let (file, item) = try result.get()
                file.handedOff = true
                completionHandler(file.url, item, nil)
            } catch { completionHandler(nil, nil, error) }
        }
    }

    // Files copies directories parent-first, with a separate request for each
    // child. Advertise additions and reads only, never destructive edits.
    func createItem(basedOn itemTemplate: NSFileProviderItem, fields: NSFileProviderItemFields,
                    contents url: URL?, options: NSFileProviderCreateItemOptions, request: NSFileProviderRequest,
                    completionHandler: @escaping (NSFileProviderItem?, NSFileProviderItemFields, Bool, Error?) -> Void) -> Progress {
        store.run { transaction, tree in
            let parent = itemTemplate.parentItemIdentifier
            guard let type = itemTemplate.contentType, type != .symbolicLink, type != .aliasFile else {
                throw CocoaError(.featureUnsupported)
            }
            let folder = type.conforms(to: .directory)
            guard !folder || url == nil else { throw CocoaError(.featureUnsupported) }
            let created = try await transaction.create(name: itemTemplate.filename,
                parent: parent == .rootContainer ? "" : parent.rawValue, folder: folder,
                url: url, size: (itemTemplate.documentSize ?? nil)?.int64Value, tree: tree)
            return ProviderItem(created)
        } completion: { [store] result in
            do {
                completionHandler(try result.get(), [], false, nil)
                NSFileProviderManager(for: store.domain)?.signalEnumerator(for: .workingSet) { _ in }
            } catch { completionHandler(nil, [], false, error) }
        }
    }

    func modifyItem(_ item: NSFileProviderItem, baseVersion version: NSFileProviderItemVersion,
                    changedFields: NSFileProviderItemFields, contents newContents: URL?,
                    options: NSFileProviderModifyItemOptions, request: NSFileProviderRequest,
                    completionHandler: @escaping (NSFileProviderItem?, NSFileProviderItemFields, Bool, Error?) -> Void) -> Progress {
        completionHandler(nil, [], false, CocoaError(.featureUnsupported))
        return Progress(totalUnitCount: 0)
    }

    func deleteItem(identifier: ItemID, baseVersion version: NSFileProviderItemVersion,
                    options: NSFileProviderDeleteItemOptions, request: NSFileProviderRequest,
                    completionHandler: @escaping (Error?) -> Void) -> Progress {
        completionHandler(CocoaError(.featureUnsupported))
        return Progress(totalUnitCount: 0)
    }
}

/// Until the successful callback (when iOS takes ownership), every exit
/// including cancellation or a late lock must remove the partial plaintext.
private final class Download {
    let url: URL
    var handedOff = false

    init(directory: URL) throws {
        url = directory.appendingPathComponent(UUID().uuidString)
        try Data().write(to: url, options: [.withoutOverwriting, .completeFileProtection])
    }

    deinit {
        if !handedOff { try? FileManager.default.removeItem(at: url) }
    }
}
