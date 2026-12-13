import Foundation

struct LibraryItem: Identifiable, Decodable {
    struct Fields: Decodable {
        let name: String
        let parent: String
        let folder: Bool
        let favorite: Bool?
        let trashed: Int64?
        let data: Manifest?
    }
    struct Manifest: Codable {
        let key: String
        let chunks: [String]
        let size: Int
        let mime: String
    }
    let id: String
    let fields: Fields
    let updated: Int64
    let dirty: Bool
}
