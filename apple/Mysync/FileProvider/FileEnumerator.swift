import CryptoKit
import FileProvider

final class FileEnumerator: NSObject, NSFileProviderEnumerator {
    private let store: ProviderStore
    private let container: ItemID
    // All access to snapshots is serialized by the store. Keep only IDs and
    // version hashes, never file keys, between callbacks.
    private var previous: Snapshot?

    init(_ store: ProviderStore, _ container: ItemID) {
        self.store = store
        self.container = container
    }

    func invalidate() {}

    private func items(_ tree: FileTree) throws -> [ProviderItem] {
        let records: [LibraryItem]
        if container == .workingSet {
            records = Array(tree.records.values)
        } else {
            let parent = container == .rootContainer ? "" : container.rawValue
            if !parent.isEmpty { _ = try tree.record(container) }
            records = try tree.folder(parent)
        }
        var paths = Set<String>()
        return try records.sorted { $0.id < $1.id }.map { record in
            let path = record.fields.parent + "/" + record.fields.name.lowercased()
            guard paths.insert(path).inserted else {
                throw NSError.fileProviderErrorForCollision(with: ProviderItem(record))
            }
            return ProviderItem(record)
        }
    }

    func enumerateItems(for observer: NSFileProviderEnumerationObserver, startingAt page: NSFileProviderPage) {
        store.run { [self] _, tree in
            let all = try items(tree)
            let prefix = Snapshot(all).anchor.rawValue
            var offset = 0
            if page.rawValue.starts(with: prefix) {
                guard let next = Int(String(decoding: page.rawValue.dropFirst(prefix.count), as: UTF8.self)),
                      all.indices.contains(next) else { throw NSFileProviderError(.pageExpired) }
                offset = next
            } else if page.rawValue != NSFileProviderPage.initialPageSortedByName as Data,
                      page.rawValue != NSFileProviderPage.initialPageSortedByDate as Data {
                throw NSFileProviderError(.pageExpired)
            }
            let end = min(offset + max(1, observer.suggestedPageSize ?? 100), all.count)
            let next = end < all.count ? NSFileProviderPage(prefix + Data(String(end).utf8)) : nil
            return (Array(all[offset..<end]), next)
        } completion: { result in
            do {
                let (items, next) = try result.get()
                observer.didEnumerate(items)
                observer.finishEnumerating(upTo: next)
            } catch { observer.finishEnumeratingWithError(error) }
        }
    }

    func currentSyncAnchor(completionHandler: @escaping (NSFileProviderSyncAnchor?) -> Void) {
        store.run { [self] _, tree in
            let snapshot = try Snapshot(items(tree))
            previous = snapshot
            return snapshot.anchor
        } completion: { result in completionHandler(try? result.get()) }
    }

    func enumerateChanges(for observer: NSFileProviderChangeObserver, from anchor: NSFileProviderSyncAnchor) {
        store.run { [self] _, tree in
            let all = try items(tree)
            let current = Snapshot(all)
            // After an extension restart an unchanged anchor is still valid.
            // Otherwise ask iOS for a full rescan if the baseline was lost.
            let baseline = anchor == current.anchor ? current : previous
            guard let old = baseline, anchor == old.anchor else {
                throw NSFileProviderError(.syncAnchorExpired)
            }
            let deleted = old.versions.keys.filter { current.versions[$0] == nil }
            let changed = all.filter { old.versions[$0.itemIdentifier] != current.versions[$0.itemIdentifier] }
            previous = current
            return (deleted, changed, current.anchor)
        } completion: { result in
            do {
                let (deleted, changed, next) = try result.get()
                if !deleted.isEmpty { observer.didDeleteItems(withIdentifiers: deleted) }
                if !changed.isEmpty { observer.didUpdate(changed) }
                observer.finishEnumeratingChanges(upTo: next, moreComing: false)
            } catch { observer.finishEnumeratingWithError(error) }
        }
    }

    private struct Snapshot {
        let anchor: NSFileProviderSyncAnchor
        var versions = [ItemID: Data]()

        init(_ items: [ProviderItem]) {
            var hash = SHA256()
            for item in items {
                let version = item.itemVersion.contentVersion + item.itemVersion.metadataVersion
                versions[item.itemIdentifier] = version
                hash.update(data: Data(item.itemIdentifier.rawValue.utf8))
                hash.update(data: version)
            }
            anchor = NSFileProviderSyncAnchor(Data(hash.finalize()))
        }
    }
}
