import Foundation

/// A snapshot after the last sync page. Never silently omit a broken branch
/// during a recursive copy, or present two records at the same Files path.
struct FileTree {
    let records: [String: LibraryItem]
    let children: [String: [LibraryItem]]
    /// Names shown for records that share a folder and name with an earlier
    /// record. The apps and sync conflicts allow such duplicates.
    let renamed: [String: String]

    init(_ json: String) throws {
        let items = try JSONDecoder().decode([LibraryItem].self, from: Data(json.utf8))
            .filter { $0.fields.trashed == nil }
        var index = [String: LibraryItem]()
        for item in items {
            guard !item.id.isEmpty, index.updateValue(item, forKey: item.id) == nil,
                  item.fields.folder == (item.fields.data == nil) else { throw CocoaError(.fileReadCorruptFile) }
        }
        records = index
        var taken = Set<String>()
        var shown = [String: String]()
        for item in items.sorted(by: { $0.id < $1.id }) {
            let name = item.fields.name
            if taken.insert(item.fields.parent + "/" + name.lowercased()).inserted { continue }
            let mark = " (\(item.id.prefix(8)))"
            if let dot = name.lastIndex(of: "."), dot != name.startIndex {
                shown[item.id] = String(name[..<dot]) + mark + String(name[dot...])
            } else {
                shown[item.id] = name + mark
            }
        }
        renamed = shown
        children = Dictionary(grouping: items, by: { $0.fields.parent })
    }

    func folder(_ id: String) throws -> [LibraryItem] {
        var seen = Set<String>()
        var parent = id
        while !parent.isEmpty {
            guard seen.insert(parent).inserted, let item = records[parent], item.fields.folder else {
                throw CocoaError(.fileReadCorruptFile)
            }
            parent = item.fields.parent
        }
        return children[id] ?? []
    }

    func collision(_ name: String, in parent: String, excluding id: String? = nil) throws -> LibraryItem? {
        try folder(parent).first { $0.id != id && $0.fields.name.caseInsensitiveCompare(name) == .orderedSame }
    }
}
