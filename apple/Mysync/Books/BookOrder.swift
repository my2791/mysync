import Foundation
import MysyncCore
import SwiftUI

/// The picture that stands for a genre, in the places and on a book.
let genreImage = "theatermasks"

/// The order a list of books is shown in: by what, and whether the other
/// way round. The core does the ordering; a book that lacks what the list
/// is ordered by comes last either way.
struct BookOrder: Equatable {
    var sort = BookSort.shelf
    var descending = false
}

/// What the books can be put in order by: as the menu calls each, and as
/// this device writes each down.
private let sorts: [(sort: BookSort, name: String, key: String)] = [
    (.shelf, "As shelved", "shelf"), (.title, "Title", "title"), (.author, "Author", "author"),
    (.year, "Year", "year"), (.pages, "Pages", "pages"), (.rating, "Rating", "rating"),
    (.added, "Date added", "added"), (.finished, "Date finished", "finished"),
]

extension BookOrder {
    /// Where this device keeps the order of each kind of list. It is only
    /// how the lists look here: nothing of it is synced, and nothing a
    /// book says is in it.
    private static let memory = "mybooks.sort"

    /// As it is written down: "title", "year desc".
    private var written: String {
        let key = sorts.first { $0.sort == sort }?.key ?? "shelf"
        return descending ? "\(key) desc" : key
    }

    private init?(written: String) {
        let words = written.split(separator: " ")
        guard let key = words.first, let known = sorts.first(where: { $0.key == key }) else { return nil }
        self.init(sort: known.sort, descending: words.dropFirst().first == "desc")
    }

    /// The order last chosen for a kind of list on this device; as shelved
    /// where none was.
    static func remembered(for list: String) -> BookOrder {
        let known = UserDefaults.standard.dictionary(forKey: memory) as? [String: String]
        return known?[list].flatMap { BookOrder(written: $0) } ?? BookOrder()
    }

    func remember(for list: String) {
        var known = UserDefaults.standard.dictionary(forKey: Self.memory) as? [String: String] ?? [:]
        known[list] = written
        UserDefaults.standard.set(known, forKey: Self.memory)
    }

    /// In words, for a list that says how it is ordered: "By year, descending".
    var words: String {
        let name = sorts.first { $0.sort == sort }?.name ?? ""
        if sort == .shelf { return name }
        return "By \(name.lowercased()), \(descending ? "descending" : "ascending")"
    }
}

/// The menu a list's order is chosen in: by what and, for anything but the
/// shelf's own order, which way round.
struct BookSortMenu: View {
    @Binding var order: BookOrder

    var body: some View {
        Menu {
            Picker("Sort by", selection: $order.sort) {
                ForEach(sorts, id: \.key) { each in Text(each.name).tag(each.sort) }
            }
            if order.sort != .shelf {
                Picker("Which way round", selection: $order.descending) {
                    Label("Ascending", systemImage: "arrow.up").tag(false)
                    Label("Descending", systemImage: "arrow.down").tag(true)
                }
            }
        } label: {
            Label("Sort", systemImage: "arrow.up.arrow.down")
        }
        .accessibilityValue(order.words)
    }
}
