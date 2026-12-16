import Foundation

/// Files can ask for changes after the extension exits, or retry the last
/// request if it didn't commit the response. Keep two working-set baselines.
/// Store only opaque item IDs and version hashes, never names or file keys.
struct ListingHistory {
    struct Listing: Codable {
        let anchor: Data
        let versions: [String: Data]

        func changes(since old: Listing) -> (deleted: [String], updated: Set<String>) {
            let deleted = old.versions.keys.filter { versions[$0] == nil }
            let updated = versions.keys.filter { versions[$0] != old.versions[$0] }
            return (deleted, Set(updated))
        }
    }

    private let url: URL?
    private var listings: [Listing]

    init(url: URL? = nil) {
        self.url = url
        if let url, let data = try? Data(contentsOf: url),
           let saved = try? PropertyListDecoder().decode([Listing].self, from: data) {
            listings = saved
        } else {
            listings = []
        }
    }

    func listing(for anchor: Data) -> Listing? {
        listings.first { $0.anchor == anchor }
    }

    func baseline(for anchor: Data, current: Listing, rescanMarker: URL?) throws -> Listing? {
        // Consume the request before the unchanged-anchor shortcut. Only
        // working-set change enumeration receives a marker URL.
        if let rescanMarker {
            do {
                try FileManager.default.removeItem(at: rescanMarker)
                return nil
            } catch CocoaError.fileNoSuchFile {
                // No manual refresh pending.
            }
        }
        return anchor == current.anchor ? current : listing(for: anchor)
    }

    mutating func remember(_ listing: Listing) {
        guard listings.first?.anchor != listing.anchor else { return }
        listings = [listing] + Array(listings.prefix(1))
        // This is a cache. If unavailable, a missing anchor still triggers
        // the system's normal full enumeration.
        guard let url, let data = try? PropertyListEncoder().encode(listings) else { return }
        #if os(iOS)
        try? data.write(to: url, options: [.atomic, .completeFileProtection])
        #else
        try? data.write(to: url, options: .atomic)
        #endif
    }
}
