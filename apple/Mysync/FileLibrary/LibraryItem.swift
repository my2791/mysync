import Foundation

struct LibraryItem: Identifiable, Decodable {
    struct Fields: Decodable {
        let name: String
        let parent: String
        let folder: Bool
        let favorite: Bool?
        let trashed: Int64?
        let data: Summary?
    }
    /// What a listing says of a file; the digest list stays in the replica.
    struct Summary: Decodable {
        let key: String
        let size: Int
        let mime: String?
    }
    struct Manifest: Decodable {
        let chunks: [String]
        let size: Int
    }
    let id: String
    let fields: Fields
    let updated: Int64
    let dirty: Bool
}
