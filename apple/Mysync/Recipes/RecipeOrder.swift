import Foundation
import MysyncCore
import SwiftUI

/// The order a list of recipes is shown in: by what, and whether the other
/// way round. The core does the ordering; a recipe that lacks what the
/// list is ordered by comes last either way.
struct RecipeOrder: Equatable {
    var sort = RecipeSort.title
    var descending = false
}

/// What the recipes can be put in order by: as the menu calls each, and as
/// this device writes each down.
private let sorts: [(sort: RecipeSort, name: String, key: String)] = [
    (.title, "Title", "title"), (.added, "Date added", "added"),
    (.time, "Time it takes", "time"), (.calories, "Calories", "calories"),
]

extension RecipeOrder {
    /// Where this device keeps the order of each kind of list. It is only
    /// how the lists look here: nothing of it is synced, and nothing a
    /// recipe says is in it.
    private static let memory = "myrecipes.sort"

    /// As it is written down: "title", "time desc".
    private var written: String {
        let key = sorts.first { $0.sort == sort }?.key ?? "title"
        return descending ? "\(key) desc" : key
    }

    private init?(written: String) {
        let words = written.split(separator: " ")
        guard let key = words.first, let known = sorts.first(where: { $0.key == key }) else { return nil }
        self.init(sort: known.sort, descending: words.dropFirst().first == "desc")
    }

    /// The order last chosen for a kind of list on this device; by title
    /// where none was.
    static func remembered(for list: String) -> RecipeOrder {
        let known = UserDefaults.standard.dictionary(forKey: memory) as? [String: String]
        return known?[list].flatMap { RecipeOrder(written: $0) } ?? RecipeOrder()
    }

    func remember(for list: String) {
        var known = UserDefaults.standard.dictionary(forKey: Self.memory) as? [String: String] ?? [:]
        known[list] = written
        UserDefaults.standard.set(known, forKey: Self.memory)
    }

    /// In words, for a list that says how it is ordered: "By title, descending".
    var words: String {
        let name = sorts.first { $0.sort == sort }?.name ?? ""
        return "By \(name.lowercased()), \(descending ? "descending" : "ascending")"
    }
}

/// The menu a list's order is chosen in: by what, and which way round.
struct RecipeSortMenu: View {
    @Binding var order: RecipeOrder

    var body: some View {
        Menu {
            Picker("Sort by", selection: $order.sort) {
                ForEach(sorts, id: \.key) { each in Text(each.name).tag(each.sort) }
            }
            Picker("Which way round", selection: $order.descending) {
                Label("Ascending", systemImage: "arrow.up").tag(false)
                Label("Descending", systemImage: "arrow.down").tag(true)
            }
        } label: {
            Label("Sort", systemImage: "arrow.up.arrow.down")
        }
        .accessibilityValue(order.words)
    }
}
