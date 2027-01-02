import ActivityKit

// Only counts leave the app. Folder names and file paths are private.
@available(iOS 16.2, *)
struct ImportAttributes: ActivityAttributes {
    struct ContentState: Codable, Hashable {
        let units: Int64
        let detail: String
        var fraction: Double { Double(units) / 10000 }
    }
}
